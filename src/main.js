import "./style.css";
import {
  invoke,
  isTauri,
  onDeviceStatus,
  onActiveProfile,
  onDeviceLost,
  onDeviceFound,
  onAutoSwitchFailed,
  onAutostartChanged,
} from "./bridge.js";

// ---------- State ----------
let connected = false;
let deviceInfo = null;
let settings = null;
let currentProfile = 0;
let currentView = "dashboard";
let backupData = null;
let profileNames = [];
let autoCfg = null;
let keyData = [];
let lastStatus = null;
let settingsLoading = false;

const $ = (sel) => document.querySelector(sel);
const $$ = (sel) => Array.from(document.querySelectorAll(sel));

// ---------- Toast ----------
function toast(msg, type = "info") {
  const el = document.createElement("div");
  el.className = `toast ${type}`;
  const icons = { success: "✓", error: "✕", info: "ℹ" };
  el.innerHTML = `<span style="color:var(--${type === 'success' ? 'green' : type === 'error' ? 'red' : 'cyan'})">${icons[type]}</span><span>${msg}</span>`;
  $("#toasts").appendChild(el);
  setTimeout(() => { el.style.opacity = "0"; el.style.transform = "translateX(30px)"; }, 3500);
  setTimeout(() => el.remove(), 3900);
}

function loading(show, text = "Lade…") {
  $("#loadingText").textContent = text;
  $("#loading").classList.toggle("show", show);
}

// ---------- Navigation ----------
const titles = {
  dashboard: ["Dashboard", "Geräteübersicht & Schnellzugriff"],
  performance: ["Performance", "Polling, Sensor & Wireless-Tuning"],
  dpi: ["DPI Stufen", "7-stufige DPI-Konfiguration"],
  buttons: ["Tasten", "Button-Mapping & Belegung"],
  rgb: ["RGB Licht", "Ladedock P5 PLUS / P6 PLUS"],
  profiles: ["Profile", "Profilverwaltung & Auto-Switch"],
  advanced: ["Advanced", "EEPROM, Backup & Debug"],
};

$$(".nav-item").forEach((btn) => {
  btn.addEventListener("click", () => {
    $$(".nav-item").forEach((b) => b.classList.remove("active"));
    btn.classList.add("active");
    currentView = btn.dataset.view;
    $$(".view").forEach((v) => v.classList.remove("active"));
    $(`#view-${currentView}`).classList.add("active");
    $("#viewTitle").textContent = titles[currentView][0];
    $("#viewSubtitle").textContent = titles[currentView][1];
    if (currentView === "dpi") drawDpiChart();
    if (currentView === "rgb") refreshDock(false);
  });
});

// ---------- Connection ----------
async function connect() {
  loading(true, "Verbinde mit Gerät…");
  try {
    deviceInfo = await invoke("connect_device");
    connected = true;
    toast("Gerät verbunden", "success");
    await afterConnect();
  } catch (e) {
    toast(`Verbindung fehlgeschlagen: ${e}`, "error");
  } finally {
    loading(false);
  }
}

// Gemeinsamer Anschluss-Ablauf (manueller Connect + Auto-Connect beim Start).
async function afterConnect() {
  updateConnectionUI();
  // Tatsächlich aktives Profil vom Gerät lesen statt Profil 1 anzunehmen.
  try {
    currentProfile = await invoke("get_current_profile");
  } catch (_) {
    /* bleibe bei aktuellem Stand */
  }
  renderProfileLive();
  await loadSettings();
  await loadButtonMapping();
  await loadProfileNames();
  await loadAutoSwitch();
}

function updateConnectionUI() {
  $("#connectionMini").classList.toggle("connected", connected);
  $("#connectionMini .label").textContent = connected ? "Verbunden" : "Nicht verbunden";
  $("#deviceChip").classList.toggle("connected", connected);
  $("#deviceChipText").textContent = connected
    ? `${deviceInfo.manufacturer} ${deviceInfo.product}`
    : "Kein Gerät";
  $("#connectBtn").innerHTML = connected
    ? `<svg viewBox="0 0 24 24" width="16" height="16"><path d="M18 6L6 18M6 6l12 12"/></svg> Trennen`
    : `<svg viewBox="0 0 24 24" width="16" height="16"><path d="M12 2v20M2 12h20"/></svg> Verbinden`;
  $("#heroFw").textContent = deviceInfo?.firmware ?? "—";
  $("#heroSerial").textContent = deviceInfo?.serial ?? "—";
}

$("#connectBtn").addEventListener("click", async () => {
  if (connected) {
    await invoke("disconnect_device");
    connected = false;
    deviceInfo = null;
    settings = null;
    lastStatus = null;
    updateConnectionUI();
    renderProfileLive();
    renderBatteryLive(null);
    toast("Gerät getrennt", "info");
  } else {
    await connect();
  }
});

// ---------- Live-Chips (Topbar) & Dashboard-Anzeigen ----------
// Demo-Modus: deviceInfo ist gesetzt, obwohl kein echtes Gerät verbunden ist.
const isLive = () => connected || !!deviceInfo;

function renderProfileLive() {
  const chip = $("#profileChip");
  if (!chip) return;
  chip.classList.toggle("connected", isLive());
  const name = profileNames[currentProfile];
  $("#profileChipText").textContent = isLive()
    ? `Profil ${currentProfile + 1}${name ? ` · ${name}` : ""}`
    : "Profil —";
  renderDashProfiles();
}

function battClass(pct) {
  return pct < 20 ? "crit" : pct <= 50 ? "warn" : "";
}

function renderBatteryLive(st) {
  const chip = $("#batteryChip");
  if (!chip) return;
  chip.classList.toggle("connected", isLive() && !!st);
  const pctEl = $("#batteryChipText");
  const fill = $("#batteryFill");
  const iconFill = $("#batteryIconFill");
  const pct = $("#batteryPct");
  const link = $("#batteryLink");
  const rssi = $("#batteryRssi");
  const hb = $("#batteryHeartbeat");
  if (!st) {
    pctEl.textContent = "Akku —";
    fill.style.width = "0%";
    fill.className = "mini-fill";
    if (iconFill) { iconFill.style.height = "0%"; iconFill.className = ""; }
    if (pct) pct.textContent = "—";
    if (link) link.textContent = connected ? "Warte auf Status-Report…" : "Nicht verbunden";
    if (rssi) rssi.textContent = "RSSI —";
    if (hb) hb.textContent = connected ? "warte…" : "—";
    return;
  }
  const p = Math.max(0, Math.min(100, st.battery_percent));
  const cls = battClass(p);
  pctEl.textContent = `Akku ${p} %`;
  fill.style.width = `${p}%`;
  fill.className = `mini-fill ${cls}`;
  if (iconFill) { iconFill.style.height = `${p}%`; iconFill.className = cls; }
  if (pct) pct.textContent = `${p} %`;
  if (link) {
    link.textContent =
      st.connection === 2
        ? "USB (kabelgebunden)"
        : st.rf_connected
          ? "2.4G verbunden"
          : "2.4G getrennt";
  }
  if (rssi) rssi.textContent = st.connection === 0 ? `RSSI ${st.rf_rssi}` : "RSSI — (USB)";
  if (hb) hb.textContent = `Letzter Report ${new Date().toLocaleTimeString()}`;
}

// Dashboard: 8 Profil-Buttons mit Schnellauswahl.
function renderDashProfiles() {
  const grid = $("#dashProfileGrid");
  if (!grid) return;
  grid.innerHTML = "";
  for (let i = 0; i < 8; i++) {
    const btn = document.createElement("button");
    btn.className = "dash-profile-btn" + (i === currentProfile && isLive() ? " active" : "");
    btn.disabled = !connected; // Demo: keine Hardware-Schreibvorgänge
    btn.innerHTML = `<strong>${i + 1}</strong><span>${escHtml(profileNames[i] || "")}</span>`;
    btn.title = connected ? `Wechsle zu Profil ${i + 1}` : "Kein Gerät verbunden";
    btn.addEventListener("click", () => switchProfile(i));
    grid.appendChild(btn);
  }
  const nameEl = $("#dashProfileName");
  const badge = $("#dashProfileBadge");
  if (nameEl) {
    nameEl.innerHTML = isLive()
      ? `${escHtml(profileLabel(currentProfile))}<small>Aktiv am Gerät · Settings & Tasten gelten für dieses Profil</small>`
      : "Kein Gerät verbunden";
  }
  if (badge) badge.textContent = isLive() ? `P${currentProfile + 1} / 8` : "—";
}

// Profilwechsel (geteilt zwischen Dashboard-Grid und Profile-Ansicht).
async function switchProfile(i) {
  if (!connected || i === currentProfile) return;
  try {
    await invoke("set_current_profile", { profile: i });
    currentProfile = i;
    renderProfileLive();
    await loadSettings(true);
    await loadButtonMapping();
    toast(`Profil ${i + 1} aktiviert`, "info");
  } catch (err) {
    toast(`Profil-Switch fehlgeschlagen: ${err}`, "error");
  }
}

// ---------- Settings ----------
async function loadSettings(silent = false) {
  if (!connected) return;
  if (settingsLoading) return;
  settingsLoading = true;
  if (!silent) loading(true, "Lese Einstellungen…");
  try {
    settings = await invoke("read_all_settings", { profile: currentProfile });
    renderSettings();
    if (!silent) toast("Einstellungen geladen", "success");
  } catch (e) {
    if (!silent) toast(`Lesen fehlgeschlagen: ${e}`, "error");
  } finally {
    settingsLoading = false;
    if (!silent) loading(false);
  }
}

async function setSetting(key, value, label = null) {
  if (!connected) { toast("Kein Gerät verbunden", "error"); return; }
  try {
    settings = await invoke("set_setting", { profile: currentProfile, value: { key, value } });
    renderSettings();
    if (label) toast(`${label} übernommen`, "success");
  } catch (e) {
    toast(`Schreiben fehlgeschlagen: ${e}`, "error");
  }
}

function setActive(selector, attr, value) {
  $$(selector).forEach((b) => b.classList.toggle("active", String(b.dataset[attr]) === String(value)));
}

function setToggle(id, on) { $(id).dataset.on = String(!!on); }

function renderSettings() {
  if (!settings) return;
  const s = settings;

  // Dashboard stats
  $("#statPolling").textContent = s.polling_hz;
  $("#statPollingSub").textContent = "Hz · 2.4G";
  $("#statDpi").textContent = s.dpi_x[s.active_stage] ?? 0;
  $("#statDpiSub").textContent = `Stufe ${s.active_stage + 1}`;
  $("#statStages").textContent = s.dpi_count;
  $("#statLod").textContent = s.lod_mm.toFixed(1);
  $("#statLodSub").textContent = "mm · LV-Skala";

  $("#infoScan").textContent = `${s.scan_hz} Hz`;
  $("#infoSensorMode").textContent = s.sensor_mode ?? "—";
  $("#infoDebounce").textContent = `${s.debounce_press} / ${s.debounce_release} ms`;
  $("#infoSleep").textContent = `${s.sleep_minutes} min`;
  $("#infoRf").textContent = s.rf_protocol === 0 ? "Turbo" : s.rf_protocol === 2 ? "Initial" : `0x${s.rf_protocol.toString(16)}`;
  $("#infoAngle").textContent = `${s.sensor_angle}°`;

  setActive("#quickPolling button", "hz", s.polling_hz);
  setActive("#perfPolling button", "hz", s.polling_hz);
  setActive("#perfScan button", "idx", s.scan_index);
  $("#quickStageVal").textContent = s.active_stage + 1;

  setToggle("#quickMotion", s.motion_sync);
  setToggle("#perfMotion", s.motion_sync);
  setToggle("#flagMotion", s.motion_sync);
  setToggle("#flagLinear", s.linear_correction);
  setToggle("#flagRipple", s.ripple_correction);
  setToggle("#flagGlass", s.glass_mode);
  setToggle("#flagLowBatt", s.low_battery_led);
  setToggle("#flagRf", s.rf_strategy === 1);

  $("#perfProfile").textContent = s.profile;
  $("#pollingValue").textContent = `${s.polling_hz} Hz`;
  $("#scanValue").textContent = `${s.scan_hz} Hz`;
  $("#modeValue").textContent = s.sensor_mode ?? "—";
  $("#lodValue").textContent = `${s.lod_mm.toFixed(1)} mm`;
  $("#lodSlider").value = s.lod_index;
  $("#debPress").value = s.debounce_press;
  $("#debRelease").value = s.debounce_release;
  $("#sleepSlider").value = s.sleep_minutes;
  $("#angleSlider").value = s.sensor_angle;
  $("#debPressValue").textContent = `${s.debounce_press} ms`;
  $("#debReleaseValue").textContent = `${s.debounce_release} ms`;
  $("#sleepValue").textContent = `${s.sleep_minutes} min`;
  $("#angleValue").textContent = `${s.sensor_angle}°`;

  renderPresets();
  renderDpiStages();
  drawDpiChart();
  renderProfiles();
}

// ---------- Polling / Scan / Presets ----------
$$('#quickPolling button, #perfPolling button').forEach((b) => {
  b.addEventListener("click", () => {
    const hz = Number(b.dataset.hz);
    setSetting("PollingHz", hz, `Polling ${hz} Hz`);
  });
});

$$('#perfScan button').forEach((b) => {
  b.addEventListener("click", () => {
    const idx = Number(b.dataset.idx);
    setSetting("ScanIndex", idx, `Key-Scan ${b.textContent}`);
  });
});

function renderPresets() {
  const wrap = $("#perfModes");
  wrap.innerHTML = "";
  const allowed = settings.allowed_sensor_modes ?? [];
  const all = ["office", "balanced", "firepower", "hyperCore", "competitive", "frenzy"];
  const labels = { office: "Office", balanced: "Balanced", firepower: "Firepower", hyperCore: "HyperCore", competitive: "Competitive", frenzy: "Frenzy" };
  all.forEach((mode) => {
    const btn = document.createElement("button");
    btn.className = "preset-btn";
    btn.textContent = labels[mode];
    btn.disabled = !allowed.includes(mode);
    btn.classList.toggle("active", settings.sensor_mode === mode);
    btn.addEventListener("click", () => setSetting("SensorMode", mode, `Preset ${labels[mode]}`));
    wrap.appendChild(btn);
  });
  $("#pollingHint").textContent = settings.polling_hz === 8000
    ? "8K aktiv – empfohlen: USB 3.0 Port und Dual-8K-Empfänger."
    : "8K benötigt den Dual-8K-Empfänger im USB 3.0 Port.";
}

// ---------- Toggles ----------
const toggleMap = {
  quickMotion: ["MotionSync", null],
  perfMotion: ["MotionSync", null],
  flagMotion: ["MotionSync", null],
  flagLinear: ["LinearCorrection", null],
  flagRipple: ["RippleCorrection", null],
  flagGlass: ["GlassMode", null],
  flagLowBatt: ["LowBatteryLed", null],
  flagRf: ["RfStrategy", "rf"],
};
Object.entries(toggleMap).forEach(([id, [key, special]]) => {
  $(`#${id}`).addEventListener("click", (e) => {
    const next = e.currentTarget.dataset.on !== "true";
    e.currentTarget.dataset.on = String(next);
    if (special === "rf") setSetting(key, next ? 1 : 0);
    else setSetting(key, next);
  });
});

// ---------- Sliders ----------
const sliderMap = {
  lodSlider: ["LodIndex", "lod"],
  debPress: ["DebouncePress", "debPress"],
  debRelease: ["DebounceRelease", "debRelease"],
  sleepSlider: ["SleepMinutes", "sleep"],
  angleSlider: ["SensorAngle", "angle"],
};
Object.entries(sliderMap).forEach(([id, [key, kind]]) => {
  $(`#${id}`).addEventListener("change", (e) => {
    const v = Number(e.target.value);
    const label = {
      lod: `LOD ${(0.6 + v * 0.1).toFixed(1)} mm`,
      debPress: `Debounce Press ${v} ms`,
      debRelease: `Debounce Release ${v} ms`,
      sleep: `Sleep ${v} min`,
      angle: `Winkel ${v}°`,
    }[kind];
    setSetting(key, v, label);
  });
  $(`#${id}`).addEventListener("input", (e) => {
    const v = Number(e.target.value);
    const out = {
      lodSlider: "#lodValue", debPress: "#debPressValue", debRelease: "#debReleaseValue",
      sleepSlider: "#sleepValue", angleSlider: "#angleValue",
    }[id];
    const txt = {
      lod: `${(0.6 + v * 0.1).toFixed(1)} mm`,
      debPress: `${v} ms`, debRelease: `${v} ms`, sleep: `${v} min`, angle: `${v}°`,
    }[kind];
    $(out).textContent = txt;
  });
});

// ---------- Quick stage ----------
$("#quickStage").addEventListener("click", (e) => {
  const dir = Number(e.target.closest("button")?.dataset.dir ?? 0);
  if (!dir || !settings) return;
  const next = Math.max(0, Math.min(6, settings.active_stage + dir));
  setSetting("ActiveStage", next, `DPI Stufe ${next + 1}`);
});

// ---------- DPI ----------
let dpiDraft = [];

function renderDpiStages() {
  dpiDraft = [...settings.dpi_x];
  const wrap = $("#dpiStages");
  wrap.innerHTML = "";
  dpiDraft.forEach((dpi, i) => {
    const el = document.createElement("div");
    el.className = "dpi-stage" + (i === settings.active_stage ? " active" : "");
    el.innerHTML = `<small>STUFE ${i + 1}</small><input type="number" value="${dpi}" min="50" max="26000" step="50" data-i="${i}" /><button data-set="${i}">Aktiv</button>`;
    wrap.appendChild(el);
  });
  $("#dpiCountBadge").textContent = `${dpiDraft.filter((d) => d > 0).length} STUFEN`;

  wrap.querySelectorAll("input").forEach((inp) => {
    inp.addEventListener("change", () => {
      dpiDraft[Number(inp.dataset.i)] = Number(inp.value);
      drawDpiChart();
    });
    inp.addEventListener("input", () => {
      dpiDraft[Number(inp.dataset.i)] = Number(inp.value);
      drawDpiChart();
    });
  });
  wrap.querySelectorAll("button[data-set]").forEach((btn) => {
    btn.addEventListener("click", () => setSetting("ActiveStage", Number(btn.dataset.set), `Stufe ${Number(btn.dataset.set) + 1} aktiv`));
  });
}

function drawDpiChart() {
  const canvas = $("#dpiChart");
  if (!canvas) return;
  const ctx = canvas.getContext("2d");
  const rect = canvas.getBoundingClientRect();
  canvas.width = rect.width * window.devicePixelRatio;
  canvas.height = 220 * window.devicePixelRatio;
  ctx.scale(window.devicePixelRatio, window.devicePixelRatio);
  const w = rect.width, h = 220;
  ctx.clearRect(0, 0, w, h);

  const pad = { l: 50, r: 20, t: 20, b: 30 };
  const cw = w - pad.l - pad.r;
  const ch = h - pad.t - pad.b;
  const max = Math.max(3200, ...dpiDraft) * 1.1;

  // Grid
  ctx.strokeStyle = "#202838"; ctx.lineWidth = 1;
  ctx.font = "10px JetBrains Mono";
  ctx.fillStyle = "#5c6678";
  for (let i = 0; i <= 4; i++) {
    const y = pad.t + (ch / 4) * i;
    ctx.beginPath(); ctx.moveTo(pad.l, y); ctx.lineTo(w - pad.r, y); ctx.stroke();
    const val = Math.round(max - (max / 4) * i);
    ctx.fillText(String(val), 8, y + 3);
  }

  if (!dpiDraft.length) return;
  const step = cw / (dpiDraft.length - 1);
  const pts = dpiDraft.map((d, i) => ({ x: pad.l + i * step, y: pad.t + ch - (d / max) * ch }));

  // Area
  const grad = ctx.createLinearGradient(0, pad.t, 0, pad.t + ch);
  grad.addColorStop(0, "rgba(0,212,255,0.25)");
  grad.addColorStop(1, "rgba(0,212,255,0)");
  ctx.beginPath();
  ctx.moveTo(pts[0].x, pad.t + ch);
  pts.forEach((p) => ctx.lineTo(p.x, p.y));
  ctx.lineTo(pts[pts.length - 1].x, pad.t + ch);
  ctx.closePath();
  ctx.fillStyle = grad; ctx.fill();

  // Line
  ctx.beginPath();
  pts.forEach((p, i) => i === 0 ? ctx.moveTo(p.x, p.y) : ctx.lineTo(p.x, p.y));
  ctx.strokeStyle = "#00d4ff"; ctx.lineWidth = 2; ctx.stroke();

  // Points
  pts.forEach((p, i) => {
    ctx.beginPath(); ctx.arc(p.x, p.y, 4, 0, Math.PI * 2);
    ctx.fillStyle = i === (settings?.active_stage ?? 0) ? "#22c55e" : "#0a0d13";
    ctx.fill(); ctx.strokeStyle = "#00d4ff"; ctx.lineWidth = 2; ctx.stroke();
    ctx.fillStyle = "#8a94a6"; ctx.font = "10px JetBrains Mono";
    ctx.fillText(String(dpiDraft[i]), p.x - 14, p.y - 10);
  });

  // X labels
  ctx.fillStyle = "#5c6678";
  pts.forEach((p, i) => ctx.fillText(`${i + 1}`, p.x - 3, h - 8));
}

$("#dpiReset").addEventListener("click", () => {
  dpiDraft = [400, 800, 1200, 1600, 3200, 6400, 26000];
  renderDpiStagesFromDraft();
  toast("Standard-DPI wiederhergestellt (noch nicht geschrieben)", "info");
});

function renderDpiStagesFromDraft() {
  const wrap = $("#dpiStages");
  wrap.querySelectorAll("input").forEach((inp, i) => { inp.value = dpiDraft[i]; });
  $("#dpiCountBadge").textContent = `${dpiDraft.filter((d) => d > 0).length} STUFEN`;
  drawDpiChart();
}

$("#dpiApply").addEventListener("click", () => setSetting("DpiStages", dpiDraft, "DPI-Stufen geschrieben"));

// ---------- Button mapping (programmierbar) ----------
const BTN_DEFS = [
  { slot: 0, label: "Linke Taste" },
  { slot: 1, label: "Mittlere Taste" },
  { slot: 2, label: "Rechte Taste" },
  { slot: 3, label: "DPI +" },
  { slot: 4, label: "DPI −" },
  { slot: 5, label: "Front-Taste (Forward)" },
  { slot: 6, label: "Zurück-Taste (Back)" },
  { slot: 7, label: "Zusatz-Taste 1" },
  { slot: 8, label: "Zusatz-Taste 2" },
  { slot: 9, label: "Rad Hoch" },
  { slot: 10, label: "Rad Runter" },
  { slot: 11, label: "Rad Rechts" },
  { slot: 12, label: "Rad Links" },
  { slot: 13, label: "Unterseite" },
  { slot: 14, label: "BLE-Taste" },
];
const MOUSE_BITS = [
  { mask: 1, label: "Linke Taste" },
  { mask: 2, label: "Rechte Taste" },
  { mask: 4, label: "Mittlere Taste" },
  { mask: 8, label: "Back" },
  { mask: 16, label: "Forward" },
];

// Tastaturtasten (Typ 0) — HID-Usage-Codes wie im offiziellen AHUB-Katalog
// (F5 = 0x3E usw.). Beschriftungen nach US-Layout; das OS mappt die physische
// Taste gemäß aktivem Tastaturlayout. Modifikatoren für Kombinationen (Typ 2):
// Bit i = HID-Usage 0xE0+i (Strg L, Umschalt L, Alt L, Win L, Strg R, …).
const KB_GROUPS = [
  {
    label: "F-Tasten",
    keys: [
      ["F1", 0x3a], ["F2", 0x3b], ["F3", 0x3c], ["F4", 0x3d], ["F5", 0x3e], ["F6", 0x3f],
      ["F7", 0x40], ["F8", 0x41], ["F9", 0x42], ["F10", 0x43], ["F11", 0x44], ["F12", 0x45],
    ],
  },
  {
    label: "Navigation & Bearbeitung",
    keys: [
      ["Esc", 0x29], ["Tab", 0x2b], ["Eingabe", 0x28], ["Leertaste", 0x2c], ["Rücktaste", 0x2a],
      ["Einfg", 0x49], ["Entf", 0x4c], ["Pos 1", 0x4a], ["Ende", 0x4d],
      ["Bild hoch", 0x4b], ["Bild runter", 0x4e], ["Druck", 0x46], ["Scroll Lock", 0x47],
      ["Pause", 0x48], ["Feststelltaste", 0x39], ["Zahlenblock", 0x53], ["Menü", 0x65],
    ],
  },
  { label: "Pfeiltasten", keys: [["↑", 0x52], ["↓", 0x51], ["←", 0x50], ["→", 0x4f]] },
  {
    label: "Buchstaben",
    keys: [
      ["A", 0x04], ["B", 0x05], ["C", 0x06], ["D", 0x07], ["E", 0x08], ["F", 0x09],
      ["G", 0x0a], ["H", 0x0b], ["I", 0x0c], ["J", 0x0d], ["K", 0x0e], ["L", 0x0f],
      ["M", 0x10], ["N", 0x11], ["O", 0x12], ["P", 0x13], ["Q", 0x14], ["R", 0x15],
      ["S", 0x16], ["T", 0x17], ["U", 0x18], ["V", 0x19], ["W", 0x1a], ["X", 0x1b],
      ["Y", 0x1c], ["Z", 0x1d],
    ],
  },
  {
    label: "Ziffern",
    keys: [
      ["1", 0x1e], ["2", 0x1f], ["3", 0x20], ["4", 0x21], ["5", 0x22],
      ["6", 0x23], ["7", 0x24], ["8", 0x25], ["9", 0x26], ["0", 0x27],
    ],
  },
  {
    label: "Symbole (ohne Umschalt)",
    keys: [
      ["° / ^", 0x35], ["ß / −", 0x2d], ["+ / =", 0x2e], ["[", 0x2f], ["]", 0x30],
      ["\\", 0x31], ["ö / ;", 0x33], ["ä / '", 0x34], [",", 0x36], [".", 0x37], ["− / ?", 0x38],
    ],
  },
  {
    label: "Ziffernblock",
    keys: [
      ["Num-Eingabe", 0x58], ["/", 0x54], ["*", 0x55], ["−", 0x56], ["+", 0x57],
      ["7", 0x5f], ["8", 0x60], ["9", 0x61], ["4", 0x5c], ["5", 0x5d], ["6", 0x5e],
      ["1", 0x59], ["2", 0x5a], ["3", 0x5b], ["0", 0x62], [".", 0x63],
    ],
  },
];
// Alle Tastaturtasten als flache Liste (für das Kombinations-Dropdown).
const KB_FLAT = KB_GROUPS.flatMap((g) => g.keys.map(([name, code]) => ({ name, code })));
const MOD_LABELS = ["Strg", "Umschalt", "Alt", "Win"];

function kbName(code) {
  const hit = KB_FLAT.find((k) => k.code === code);
  return hit ? hit.name : `Taste 0x${code.toString(16).padStart(2, "0")}`;
}

function modNames(bits) {
  const out = [];
  for (let i = 0; i < 4; i++) if (bits & (1 << i)) out.push(MOD_LABELS[i]);
  return out.join(" + ");
}

function combinedLabel(k) {
  const mods = k.kb_modifiers ? modNames(k.kb_modifiers) : "";
  const key = k.kb_code1 != null ? kbName(k.kb_code1) : "?";
  return [mods, key].filter(Boolean).join(" + ");
}

async function loadButtonMapping() {
  if (!connected) return;
  const wrap = $("#buttonList");
  if (!wrap) return;
  wrap.innerHTML = '<p class="hint">Lese Tasten-Map…</p>';
  try {
    keyData = await invoke("read_buttons", { profile: currentProfile });
    $("#btnProfileBadge").textContent = `PROFIL ${currentProfile + 1}`;
    renderButtonEditor();
  } catch (e) {
    wrap.innerHTML = `<p class="hint">Laden fehlgeschlagen: ${e}</p>`;
  }
}

function maskNames(mask) {
  return MOUSE_BITS.filter((b) => mask & b.mask)
    .map((b) => b.label)
    .join(" + ");
}

function hex4(raw) {
  return raw.map((b) => b.toString(16).padStart(2, "0")).join(" ");
}

function keyOptions(k) {
  // Aktions-Form für das Backend: {kind, data:{…}} (serde internally tagged).
  const esc = (kind, data) =>
    JSON.stringify(data === undefined ? { kind } : { kind, data }).replace(/'/g, "&#39;");
  const opt = (v, label, sel) => `<option value='${v}'${sel ? " selected" : ""}>${label}</option>`;
  const parts = [];
  let anySel = false;

  // Maus-Kombination, die keine einzelne Option ist → eigene Option.
  if (k.kind === "mouse" && !MOUSE_BITS.some((b) => b.mask === k.mouse_mask)) {
    parts.push(opt(esc("mouse", { mask: k.mouse_mask, double: !!k.double }),
      `Maus-Kombination (${maskNames(k.mouse_mask)})${k.double ? " · Doppelklick" : ""}`, true));
    anySel = true;
  }
  MOUSE_BITS.forEach(({ mask, label }) => {
    const sel = k.kind === "mouse" && k.mouse_mask === mask;
    if (sel) anySel = true;
    parts.push(opt(esc("mouse", { mask, double: !!k.double }),
      `Maus: ${label}${k.double === true ? " · Doppelklick" : ""}`, sel));
  });
  {
    const sel = k.kind === "dpi" && k.dpi_code === 5;
    if (sel) anySel = true;
    parts.push(opt(esc("dpi", { code: 5 }), "DPI + (Stufe hoch)", sel));
  }
  {
    const sel = k.kind === "dpi" && k.dpi_code === 6;
    if (sel) anySel = true;
    parts.push(opt(esc("dpi", { code: 6 }), "DPI − (Stufe runter)", sel));
  }
  if (k.kind === "dpi" && k.dpi_code != null && ![5, 6].includes(k.dpi_code)) {
    parts.push(opt(esc("dpi", { code: k.dpi_code }), `DPI (Raw ${k.dpi_code})`, true));
    anySel = true;
  }

  // Tastaturtasten (inkl. F1–F12) — Typ 0, gruppiert.
  parts.push(
    KB_GROUPS.map((g) => {
      const opts = g.keys
        .map(([name, code]) => {
          const sel = k.kind === "keyboard" && k.kb_code === code;
          if (sel) anySel = true;
          return opt(esc("keyboard", { code }), name, sel);
        })
        .join("");
      return `<optgroup label="Tastatur: ${g.label}">${opts}</optgroup>`;
    }).join("")
  );

  // Vorhandene Kombination / Medientaste / Unbekanntes → erhalten, lesbar beschriftet.
  if (!["mouse", "dpi", "keyboard", "clear", "disable"].includes(k.kind)) {
    let keep = `Behalten (Raw ${hex4(k.raw)})`;
    if (k.kind === "combined") keep = `Behalten: ${combinedLabel(k)}`;
    else if (k.kind === "media") keep = `Behalten: Medientaste 0x${((k.media_code ?? 0) >>> 0).toString(16)}`;
    parts.push(opt(esc("raw", k.raw), keep, true));
    anySel = true;
  }
  parts.push(opt(esc("disable"), "Deaktivieren (Taste ohne Funktion)", k.kind === "disable"));
  parts.push(opt(esc("clear"), "Leeren (keine Funktion)", k.kind === "clear"));

  if (!anySel && parts.length) {
    // Standardauswahl: erster Eintrag (Linke Taste).
    parts[0] = parts[0].replace("<option ", "<option selected ");
  }
  return parts.join("");
}

function renderButtonEditor() {
  const wrap = $("#buttonList");
  if (!wrap) return;
  wrap.innerHTML = "";
  BTN_DEFS.forEach(({ slot, label }) => {
    const k = keyData[slot];
    const row = document.createElement("div");
    row.className = "key-row";
    const hex = k ? k.raw.map((b) => b.toString(16).padStart(2, "0")).join(" ") : "— — — —";
    const kbSelect = KB_FLAT.map(
      ({ name, code }) =>
        `<option value="${code}"${k && k.kind === "combined" && k.kb_code1 === code ? " selected" : ""}>${name}</option>`
    ).join("");
    row.innerHTML = `
      <span class="key-label">${label} <em>S${slot}</em></span>
      <select class="key-select" data-slot="${slot}">${k ? keyOptions(k) : ""}</select>
      <button class="mini-btn key-combo" data-slot="${slot}" title="Kombination aus mehreren Maustasten oder Tasten">⚙ Kombi</button>
      <button class="mini-btn key-apply" data-slot="${slot}">Schreiben</button>
      <span class="key-raw">${hex}</span>
      <div class="key-combo-panel" data-panel="${slot}">
        <div class="key-combo-title">Maustasten-Kombination</div>
        <div class="key-combo-grid">
          ${MOUSE_BITS.map(({ mask, label }) =>
            `<label class="ck"><input type="checkbox" data-mask="${mask}" ${k && k.kind === "mouse" && (k.mouse_mask & mask) ? "checked" : ""}>${label}</label>`
          ).join("")}
          <label class="ck"><input type="checkbox" data-dbl="1" ${k && k.double ? "checked" : ""}>Doppelklick</label>
        </div>
        <button class="mini-btn key-combo-apply" data-slot="${slot}">Kombi schreiben</button>
        <div class="key-combo-title" style="margin-top:12px">Tastenkombination (z. B. Strg + F5)</div>
        <div class="key-combo-grid">
          ${MOD_LABELS.map((m, i) =>
            `<label class="ck"><input type="checkbox" data-mod="${i}" ${k && k.kind === "combined" && (k.kb_modifiers & (1 << i)) ? "checked" : ""}>${m}</label>`
          ).join("")}
          <select class="key-select key-kbd-select">
            <option value="">— Taste —</option>
            ${kbSelect}
          </select>
        </div>
        <button class="mini-btn key-kbd-apply" data-slot="${slot}">Tasten-Kombi schreiben</button>
      </div>`;
    wrap.appendChild(row);
  });

  wrap.querySelectorAll(".key-combo").forEach((btn) =>
    btn.addEventListener("click", () => {
      const panel = wrap.querySelector(`[data-panel="${btn.dataset.slot}"]`);
      panel.classList.toggle("show");
    })
  );
  wrap.querySelectorAll(".key-apply").forEach((btn) =>
    btn.addEventListener("click", async () => {
      const slot = Number(btn.dataset.slot);
      const sel = wrap.querySelector(`.key-select[data-slot="${slot}"]`);
      let action;
      try { action = JSON.parse(sel.value); } catch { return; }
      await applyKey(slot, action);
    })
  );
  wrap.querySelectorAll(".key-combo-apply").forEach((btn) =>
    btn.addEventListener("click", async () => {
      const slot = Number(btn.dataset.slot);
      const panel = wrap.querySelector(`[data-panel="${slot}"]`);
      let mask = 0, dbl = false;
      panel.querySelectorAll("input[data-mask]").forEach((c) => { if (c.checked) mask |= Number(c.dataset.mask); });
      dbl = panel.querySelector("input[data-dbl]")?.checked ?? false;
      if (!mask) { toast("Mindestens eine Maustaste auswählen", "error"); return; }
      await applyKey(slot, { kind: "mouse", data: { mask, double: dbl } });
    })
  );
  wrap.querySelectorAll(".key-kbd-apply").forEach((btn) =>
    btn.addEventListener("click", async () => {
      const slot = Number(btn.dataset.slot);
      const panel = wrap.querySelector(`[data-panel="${slot}"]`);
      let mods = 0;
      panel.querySelectorAll("input[data-mod]").forEach((c) => { if (c.checked) mods |= 1 << Number(c.dataset.mod); });
      const code = Number(panel.querySelector(".key-kbd-select").value);
      if (!mods) { toast("Mindestens ein Modifikator wählen (Strg/Umschalt/Alt/Win)", "error"); return; }
      if (!code) { toast("Bitte eine Taste auswählen", "error"); return; }
      await applyKey(slot, { kind: "combined", data: { code, modifiers: mods, code2: null } });
    })
  );
}

async function applyKey(slot, action) {
  if (!connected) { toast("Kein Gerät verbunden", "error"); return; }
  try {
    const updated = await invoke("write_button", { profile: currentProfile, slot, action });
    keyData[slot] = updated;
    renderButtonEditor();
    toast(`Taste S${slot} geschrieben`, "success");
  } catch (e) {
    toast(`Schreiben fehlgeschlagen: ${e}`, "error");
  }
}

// ---------- Profiles ----------
function profileLabel(i) {
  return profileNames[i] ? `P${i + 1} · ${profileNames[i]}` : `Profil ${i + 1}`;
}

function profOptions(selected) {
  return Array.from({ length: 8 }, (_, i) =>
    `<option value="${i}"${i === selected ? " selected" : ""}>${profileLabel(i)}</option>`
  ).join("");
}

async function loadProfileNames() {
  if (!connected) return;
  try {
    profileNames = await invoke("get_profile_names");
  } catch (e) {
    profileNames = [];
    toast(`Profil-Namen nicht lesbar: ${e}`, "error");
  }
  renderProfiles();
}

async function saveProfileName(i, name) {
  if (!connected) return;
  try {
    const saved = await invoke("set_profile_name", { index: i, name });
    profileNames[i] = saved;
    renderProfiles();
    toast(`Profil ${i + 1} heißt jetzt „${saved || "(leer)"}“`, "success");
  } catch (e) {
    toast(`Name speichern fehlgeschlagen: ${e}`, "error");
  }
}

function renderProfiles() {
  const grid = $("#profileGrid");
  if (!grid) return;
  grid.innerHTML = "";
  for (let i = 0; i < 8; i++) {
    const el = document.createElement("div");
    el.className = "profile-card" + (i === currentProfile ? " active" : "");
    el.innerHTML = `
      <div class="num">${String(i + 1).padStart(2, "0")}<span> / 08</span></div>
      <div class="desc" data-desc="${i}">${profileNames[i] || `Profil ${i + 1}`}</div>
      <div class="profile-name-edit" data-edit="${i}">
        <input type="text" maxlength="12" placeholder="Name (max. 12)" value="${(profileNames[i] || "").replace(/"/g, "&quot;")}" data-ipt="${i}">
        <button class="mini-btn" data-save="${i}">OK</button>
      </div>
      <span class="tag">${i === currentProfile ? "AKTIV" : "VERFÜGBAR"}</span>
      <button class="mini-btn profile-rename" data-rename="${i}" title="Profil umbenennen">✎</button>`;
    el.addEventListener("click", (e) => {
      if (e.target.closest(".profile-name-edit, .profile-rename")) return;
      switchProfile(i);
    });
    el.querySelector(`[data-rename="${i}"]`).addEventListener("click", (e) => {
      e.stopPropagation();
      el.querySelector(`[data-edit="${i}"]`).classList.toggle("show");
      const ipt = el.querySelector(`[data-ipt="${i}"]`);
      ipt.focus();
    });
    el.querySelector(`[data-save="${i}"]`).addEventListener("click", async (e) => {
      e.stopPropagation();
      const ipt = el.querySelector(`[data-ipt="${i}"]`);
      const name = ipt.value.trim();
      if (name.length > 12) { toast("Max. 12 Zeichen", "error"); return; }
      await saveProfileName(i, name);
    });
    el.querySelector(`[data-ipt="${i}"]`).addEventListener("keydown", (e) => {
      if (e.key === "Enter") {
        e.stopPropagation();
        saveProfileName(i, e.target.value.trim());
      }
      e.stopPropagation();
    });
    grid.appendChild(el);
  }
  $("#activeProfileValue").textContent = profileLabel(currentProfile);
  renderProfileLive();
  const asDef = $("#asDefault");
  if (asDef) asDef.innerHTML = profOptions(autoCfg?.default_profile ?? 0);
  renderAsList();
}

// ---------- Auto-Switch (Vordergrund-Prozess → Profil) ----------
async function loadAutoSwitch() {
  try {
    autoCfg = await invoke("autoswitch_get_config");
  } catch (e) {
    autoCfg = null;
  }
  renderAutoSwitch();
}

function renderAutoSwitch() {
  const panel = $("#autoSwitchPanel");
  if (!panel) return;
  if (!autoCfg) {
    panel.innerHTML = `<p class="hint">Auto-Switch ist nur im Desktop-Modus (Tauri) verfügbar.</p>`;
    return;
  }
  panel.innerHTML = `
    <div class="as-row">
      <span>Auto-Profil-Switch</span>
      <button id="asToggle" class="toggle ${autoCfg.enabled ? "on" : ""}" data-on="${autoCfg.enabled}"></button>
    </div>
    <div class="as-row">
      <span>Nur bei gemappten Programmen wechseln</span>
      <button id="asOnlyMatch" class="toggle" data-on="${!!autoCfg.only_on_match}"><span></span></button>
    </div>
    <div class="as-row">
      <span>Nach Spiel-Ende auf Standard zurück</span>
      <button id="asRestore" class="toggle" data-on="${!!autoCfg.restore_on_exit}"><span></span></button>
    </div>
    <div class="as-row">
      <span>Desktop-Profil (Standard)</span>
      <select id="asDefault">${profOptions(autoCfg.default_profile)}</select>
    </div>
    <div class="as-head">
      <span>Prozess → Profil</span>
      <span>
        <button id="asSteamBtn" class="mini-btn">Steam-Spiele…</button>
        <button id="asAdd" class="mini-btn">+ Mapping</button>
      </span>
    </div>
    <div id="asSteamBox" class="as-steam" hidden>
      <select id="asSteamGame"></select>
      <select id="asSteamExe"></select>
      <select id="asSteamProfile">${profOptions(0)}</select>
      <button id="asSteamAdd" class="mini-btn">Übernehmen</button>
    </div>
    <div id="asList"></div>
    <p class="hint">Prozessname ohne oder mit „.exe“, Groß-/Kleinschreibung egal (z. B. „pubg“ oder „chrome.exe“).
    ${autoCfg.only_on_match
      ? "Es wird nur bei gemappten Programmen gewechselt – sonst bleibt das aktuelle Profil aktiv."
      : "Ohne Mapping gilt das Standard-Profil."}
    Erkennung: alle 2 s, Switch erst nach 2 stabilen Ticks.</p>
    <p class="hint">Steam-Spiel zuordnen: „Steam-Spiele…“ → Spiel + .exe wählen (größte = Empfehlung) → Profil wählen → „Übernehmen“.
    ${autoCfg.restore_on_exit
      ? "Verlässt du das Spiel (z. B. zurück zum Desktop), wechselt Auto-Switch auf das Desktop-Profil."
      : "„Nach Spiel-Ende auf Standard zurück“ ist aus – nach Spielende bleibt das Spiel-Profil aktiv."}</p>
    <p class="hint">Der Wechsel erfolgt über das Pointer-Register (Bank 0x01, Addr 0x0C) direkt in die
    Maus – DPI, Polling &amp; Co. folgen dem Profil und sind im Live-Status sofort sichtbar.
    Schlägt ein Switch dreimal fehl (z. B. Maus im Schlafmodus), meldet Auto-Switch den Fehler.</p>`;
  renderAsList();
  $("#asToggle").addEventListener("click", () => {
    autoCfg.enabled = !autoCfg.enabled;
    saveAutoCfg();
  });
  $("#asDefault").addEventListener("change", (e) => {
    autoCfg.default_profile = Number(e.target.value);
    saveAutoCfg();
  });
  $("#asAdd").addEventListener("click", () => {
    autoCfg.mappings.push({ process: "", profile: 0 });
    saveAutoCfg();
  });
  $("#asOnlyMatch").addEventListener("click", () => {
    autoCfg.only_on_match = !autoCfg.only_on_match;
    saveAutoCfg();
  });
  $("#asRestore").addEventListener("click", () => {
    autoCfg.restore_on_exit = !autoCfg.restore_on_exit;
    saveAutoCfg();
  });
  $("#asSteamBtn").addEventListener("click", () => toggleSteamBox());
  $("#asSteamGame").addEventListener("change", fillSteamExes);
  $("#asSteamAdd").addEventListener("click", addSteamMapping);
}

// ---------- Steam-Spieler-Auswahl (nur Desktop-Modus) ----------
let steamGames = [];

async function toggleSteamBox() {
  const box = $("#asSteamBox");
  if (!box.hidden) {
    box.hidden = true;
    return;
  }
  box.hidden = false;
  const gs = $("#asSteamGame");
  const es = $("#asSteamExe");
  if (steamGames.length) {
    renderSteamGames();
    return;
  }
  gs.innerHTML = `<option value="">Scane Steam-Bibliotheken…</option>`;
  es.innerHTML = "";
  try {
    steamGames = await invoke("steam_scan");
    if (!steamGames.length) {
      gs.innerHTML = `<option value="">Keine installierten Steam-Spiele gefunden</option>`;
      return;
    }
    renderSteamGames();
  } catch (e) {
    gs.innerHTML = `<option value="">Steam-Scan fehlgeschlagen</option>`;
    toast(`Steam-Scan: ${e}`, "error");
  }
}

function renderSteamGames() {
  const gs = $("#asSteamGame");
  gs.innerHTML = steamGames
    .map((g, i) => `<option value="${i}">${escHtml(g.name)} (${g.appid})</option>`)
    .join("");
  fillSteamExes();
}

function fillSteamExes() {
  const es = $("#asSteamExe");
  const g = steamGames[Number($("#asSteamGame").value)];
  if (!g) {
    es.innerHTML = "";
    return;
  }
  if (!g.exes.length) {
    es.innerHTML = `<option value="">Keine .exe gefunden</option>`;
    return;
  }
  // Größte .exe zuerst — das ist fast immer die Game-Executable.
  es.innerHTML = g.exes
    .map(
      (e, i) =>
        `<option value="${i}">${escHtml(e.name)} · ${e.size_mb} MB${i === 0 ? " (empfohlen)" : ""}</option>`
    )
    .join("");
}

function addSteamMapping() {
  const g = steamGames[Number($("#asSteamGame").value)];
  const e = g && g.exes[Number($("#asSteamExe").value)];
  if (!e) {
    toast("Bitte Spiel und .exe wählen", "error");
    return;
  }
  const proc = e.name; // z. B. "TslGame.exe" — Matching ignoriert Groß/Klein und .exe
  const profile = Number($("#asSteamProfile").value);
  const existing = autoCfg.mappings.find((m) => (m.process || "").toLowerCase() === proc.toLowerCase());
  if (existing) {
    existing.profile = profile;
  } else {
    autoCfg.mappings.push({ process: proc, profile });
  }
  saveAutoCfg();
}

function escHtml(s) {
  return String(s)
    .replace(/&/g, "&amp;")
    .replace(/</g, "&lt;")
    .replace(/>/g, "&gt;")
    .replace(/"/g, "&quot;");
}

function renderAsList() {
  const list = $("#asList");
  if (!list || !autoCfg) return;
  list.innerHTML = "";
  autoCfg.mappings.forEach((m, i) => {
    const row = document.createElement("div");
    row.className = "as-mapping";
    row.innerHTML = `
      <input class="as-proc" value="${(m.process || "").replace(/"/g, "&quot;")}" placeholder="z. B. pubg oder chrome.exe" maxlength="40" data-ipt="${i}">
      <select class="as-prof">${profOptions(m.profile)}</select>
      <button class="mini-btn as-del" title="Entfernen" data-del="${i}">✕</button>`;
    row.querySelector(".as-proc").addEventListener("change", (e) => {
      autoCfg.mappings[i].process = e.target.value.trim();
      saveAutoCfg();
    });
    row.querySelector(".as-prof").addEventListener("change", (e) => {
      autoCfg.mappings[i].profile = Number(e.target.value);
      saveAutoCfg();
    });
    row.querySelector(".as-del").addEventListener("click", () => {
      autoCfg.mappings.splice(i, 1);
      saveAutoCfg();
    });
    list.appendChild(row);
  });
  if (!autoCfg.mappings.length) {
    list.innerHTML = autoCfg.only_on_match
      ? `<p class="hint">Noch keine Mappings – mit „Nur bei gemappten Programmen“ wechselt das Profil sonst nicht automatisch.</p>`
      : `<p class="hint">Noch keine Mappings – ohne Mapping gilt immer das Standard-Profil.</p>`;
  }
}

async function saveAutoCfg() {
  if (!autoCfg) return;
  try {
    autoCfg = await invoke("autoswitch_set_config", { config: autoCfg });
    renderAutoSwitch();
    toast(`Auto-Switch ${autoCfg.enabled ? "aktiviert" : "gespeichert (deaktiviert)"}`, "success");
  } catch (e) {
    toast(`Auto-Switch: ${e}`, "error");
  }
}

// ---------- Advanced ----------
$("#backupBtn").addEventListener("click", async () => {
  if (!connected) { toast("Kein Gerät verbunden", "error"); return; }
  loading(true, "Lese EEPROM…");
  try {
    backupData = await invoke("backup_eeprom");
    $("#downloadBtn").disabled = false;
    $("#restoreBtn").disabled = false;
    $("#backupInfo").textContent = `✓ Backup erstellt: ${backupData.length} Bytes (0x0600 – 0x0E00)`;
    toast("EEPROM-Backup erstellt", "success");
  } catch (e) { toast(`Backup fehlgeschlagen: ${e}`, "error"); }
  finally { loading(false); }
});

$("#downloadBtn").addEventListener("click", () => {
  if (!backupData) return;
  const blob = new Blob([new Uint8Array(backupData)], { type: "application/octet-stream" });
  const url = URL.createObjectURL(blob);
  const a = document.createElement("a");
  a.href = url; a.download = `vt3-gen2-eeprom-${Date.now()}.bin`; a.click();
  URL.revokeObjectURL(url);
});

$("#restoreBtn").addEventListener("click", () => $("#restoreFile").click());
$("#restoreFile").addEventListener("change", async (e) => {
  const file = e.target.files[0];
  if (!file) return;
  if (!confirm(`EEPROM wirklich aus „${file.name}" wiederherstellen? Alle Profile werden überschrieben.`)) {
    e.target.value = "";
    return;
  }
  loading(true, "Stelle EEPROM wieder her…");
  try {
    const buf = await file.arrayBuffer();
    const data = Array.from(new Uint8Array(buf));
    await invoke("restore_eeprom", { data });
    $("#backupInfo").textContent = `✓ Restore abgeschlossen: ${data.length} Bytes geschrieben`;
    toast("EEPROM wiederhergestellt", "success");
    await loadSettings();
  } catch (err) {
    toast(`Restore fehlgeschlagen: ${err}`, "error");
  } finally {
    loading(false);
    e.target.value = "";
  }
});

$("#rawReadBtn").addEventListener("click", async () => {
  if (!connected) { toast("Kein Gerät verbunden", "error"); return; }
  try {
    const addr = parseInt($("#rawAddr").value, 16);
    const len = Math.min(Number($("#rawLen").value), 24);
    if (isNaN(addr)) throw new Error("Ungültige Adresse");
    const data = await invoke("read_raw", { address: addr, length: len });
    const hex = data.map((b, i) => (i % 8 === 0 ? `\n0x${(addr + i).toString(16).padStart(4, "0").toUpperCase()}: ` : "") + b.toString(16).padStart(2, "0")).join(" ");
    $("#rawOutput").textContent = hex;
  } catch (err) { $("#rawOutput").textContent = `FEHLER: ${err}`; }
});

// ---------- Live Status (Report 7, ~3 s) ----------
function handleStatus(st) {
  const prev = lastStatus;
  lastStatus = st;

  // Akku, Verbindung & Profil-Chips sofort aktualisieren.
  renderBatteryLive(st);

  // System-Status-Panel (Dashboard) mitwerten.
  const batt = $("#infoBattery");
  if (batt) batt.textContent = `${st.battery_percent} %`;
  const rf = $("#infoRfLink");
  if (rf) {
    rf.textContent =
      st.connection === 0
        ? st.rf_connected ? "2.4G verbunden" : "2.4G getrennt"
        : st.connection === 2
          ? "USB (kabelgebunden)"
          : `0x${st.connection.toString(16)}`;
  }

  // Profilwechsel am Gerät (Maus-Taste, Auto-Switch oder externe App):
  // auch ohne vorherigen Vergleichsstand übernehmen und nachladen.
  if (
    connected &&
    st.active_profile >= 0 &&
    st.active_profile <= 7 &&
    st.active_profile !== currentProfile
  ) {
    currentProfile = st.active_profile;
    renderProfileLive();
    loadSettings(true);
    loadButtonMapping();
    return;
  }

  if (!settings) return;

  const dpiChanged =
    prev !== null && (prev.dpi_stage !== st.dpi_stage || prev.dpi_x !== st.dpi_x);

  if (dpiChanged) {
    // DPI-Wechsel (Taste am Gerät) → sofortige Anzeige, ohne Eingaben zu stören.
    loadSettings(true);
  }
}

onDeviceStatus(handleStatus);
onActiveProfile((p) => {
  if (!connected || !p || p.profile == null) return;
  currentProfile = p.profile;
  renderProfileLive();
  loadSettings(true);
  loadButtonMapping();
  toast(`Auto-Switch → ${profileLabel(p.profile)}`, "info");
});
onDeviceLost(() => {
  if (!connected) return;
  connected = false;
  lastStatus = null;
  updateConnectionUI();
  toast("Gerät getrennt – Receiver entfernt oder Maus ausgeschaltet? Die App stellt die Verbindung automatisch wieder her.", "error");
});
// Backend hat den Handle nach einer Trennung neu geöffnet (Re-Plug oder
// Maus aufgewacht): UI wieder verbinden und Zustände nachladen.
onDeviceFound(() => {
  if (connected) return;
  connected = true;
  lastStatus = null;
  updateConnectionUI();
  toast("Gerät wieder verbunden", "success");
  afterConnect();
});
onAutoSwitchFailed((p) => {
  if (!connected || !p) return;
  toast(
    `Auto-Switch: Profil ${p.profile != null ? p.profile + 1 : "?"} – ${p.reason || "Schreibfehler"}. ` +
      "Maus evtl. im Schlafmodus – Taste bewegen und erneut versuchen.",
    "error"
  );
});

// ---------- RGB-Ladedock (P5 PLUS / P6 PLUS) ----------
// Die VT3-Maus selbst hat kein RGB und das normale P5 keine USB-Steuerung —
// diese Seite ist ausschließlich für das P5 PLUS / P6 PLUS Ladedock da
// (Telink_Base-Protokoll; Commands dock_* in main.rs bzw. hid-web.js).
const DOCK_EFFECTS = [
  { id: 1, name: "Spektrum-Zyklus", desc: "Regenbogen durchläuft die LEDs", fields: ["brightness", "speed"] },
  { id: 2, name: "Zauberfarbe", desc: "Wechselt automatisch die Farbe", fields: ["brightness"] },
  { id: 3, name: "Sternchen", desc: "Funkelnde Lichtpunkte", fields: ["brightness", "speed", "color"] },
  { id: 4, name: "Einfarbig-Atmen", desc: "Gewählte Farbe atmet", fields: ["brightness", "speed", "color"] },
  { id: 5, name: "Einfarbig-Konstant", desc: "Feste Farbe, ohne Animation", fields: ["brightness", "color"] },
  { id: 6, name: "Verlauf", desc: "Zwei Farben über LED 1–16", fields: ["brightness", "gradient"] },
];

let dockStatus = null;
let dockBusy = false;
const dockUi = { mode: 1, brightness: 80, speed: 50, color: "#00d4ff", color1: "#00d4ff", color2: "#ff0055" };

function hexToRgb(hex) {
  const n = parseInt(hex.slice(1), 16);
  return { r: (n >> 16) & 255, g: (n >> 8) & 255, b: n & 255 };
}
function rgbToHex(r, g, b) {
  return "#" + [r, g, b].map((v) => Number(v).toString(16).padStart(2, "0")).join("");
}

// Web-Modus: Dock nur ansprechen, wenn der Zugriff schon freigegeben wurde —
// kein requestDevice-Prompt beim reinen View-Wechsel.
async function webDockGranted() {
  try {
    const ds = await navigator.hid.getDevices();
    return ds.some((d) => d.vendorId === 0x24ae && (d.productId === 0x4827 || d.productId === 0x4825));
  } catch (_) {
    return false;
  }
}

// ask=true: Fehler als Toast zeigen (manuelles „Dock suchen").
async function refreshDock(ask = false) {
  if (!isTauri && !(ask || (await webDockGranted()))) {
    renderDockNotFound();
    return;
  }
  try {
    dockStatus = await invoke("dock_status");
    renderDock();
  } catch (e) {
    dockStatus = null;
    renderDockNotFound();
    if (ask) toast(`Dock nicht gefunden: ${e.message || e}`, "error");
  }
}

function renderDockNotFound() {
  $("#dockBadge").textContent = "NICHT GEFUNDEN";
  $("#dockEmpty").hidden = false;
  $("#dockControls").hidden = true;
}

function renderDock() {
  const s = dockStatus;
  if (!s) return renderDockNotFound();
  $("#dockBadge").textContent = `${s.model} · ${s.pid}`;
  $("#dockEmpty").hidden = true;
  $("#dockControls").hidden = false;
  $("#dockModel").textContent = `${s.model} · ${s.pid}`;
  $("#dockFw").textContent = s.firmware;
  setToggle("#dockPowerToggle", s.light_on);
  // Gerätezustand in die UI-Werte übernehmen.
  dockUi.mode = s.mode >= 1 && s.mode <= 6 ? s.mode : 1;
  dockUi.brightness = s.brightness >= 1 && s.brightness <= 100 ? s.brightness : 80;
  dockUi.speed = s.speed >= 1 && s.speed <= 100 ? s.speed : 50;
  dockUi.color = rgbToHex(s.r, s.g, s.b);
  dockUi.color1 = dockUi.color;
  dockUi.color2 = rgbToHex(s.r2, s.g2, s.b2);
  syncDockInputs();
  renderDockEffects();
}

function syncDockInputs() {
  $("#dockBrightness").value = String(dockUi.brightness);
  $("#dockBrightVal").textContent = `${dockUi.brightness} %`;
  $("#dockSpeed").value = String(dockUi.speed);
  $("#dockSpeedVal").textContent = `${dockUi.speed} %`;
  $("#dockColor").value = dockUi.color;
  $("#dockColorVal").textContent = dockUi.color.toUpperCase();
  $("#dockColor1").value = dockUi.color1;
  $("#dockColor2").value = dockUi.color2;
}

function renderDockEffects() {
  const grid = $("#dockEffects");
  grid.innerHTML = "";
  DOCK_EFFECTS.forEach((ef) => {
    const btn = document.createElement("button");
    btn.className = "preset-btn";
    btn.textContent = ef.name;
    btn.title = ef.desc;
    btn.classList.toggle("active", ef.id === dockUi.mode);
    btn.addEventListener("click", () => {
      if (dockBusy || !dockStatus || dockUi.mode === ef.id) return;
      dockUi.mode = ef.id;
      $$("#dockEffects .preset-btn").forEach((b, i) =>
        b.classList.toggle("active", DOCK_EFFECTS[i].id === dockUi.mode)
      );
      updateDockFieldVisibility();
      applyDock();
    });
    grid.appendChild(btn);
  });
  updateDockFieldVisibility();
}

function updateDockFieldVisibility() {
  const ef = DOCK_EFFECTS.find((e) => e.id === dockUi.mode);
  const has = (f) => !!ef && ef.fields.includes(f);
  $("#dockSpeedField").hidden = !has("speed");
  $("#dockColorField").hidden = !has("color");
  $("#dockGradientField").hidden = !has("gradient");
  $("#dockModeName").textContent = ef ? ef.name : "—";
}

async function applyDock() {
  if (!dockStatus || dockBusy) return;
  dockBusy = true;
  const ef = DOCK_EFFECTS.find((e) => e.id === dockUi.mode);
  try {
    if (ef && ef.fields.includes("gradient")) {
      const c1 = hexToRgb(dockUi.color1);
      const c2 = hexToRgb(dockUi.color2);
      await invoke("dock_set_gradient", {
        mode: dockUi.mode, brightness: dockUi.brightness,
        r1: c1.r, g1: c1.g, b1: c1.b, r2: c2.r, g2: c2.g, b2: c2.b,
      });
    } else {
      const c = hexToRgb(dockUi.color);
      await invoke("dock_apply_effect", {
        mode: dockUi.mode, brightness: dockUi.brightness,
        speed: dockUi.speed, r: c.r, g: c.g, b: c.b,
      });
    }
    await refreshDock(false);
  } catch (e) {
    toast(`Dock-Steuerung fehlgeschlagen: ${e.message || e}`, "error");
  } finally {
    dockBusy = false;
  }
}

$("#dockRefreshBtn").addEventListener("click", () => refreshDock(true));

$("#dockPowerToggle").addEventListener("click", async () => {
  if (!dockStatus || dockBusy) return;
  dockBusy = true;
  const next = $("#dockPowerToggle").dataset.on !== "true";
  setToggle("#dockPowerToggle", next);
  try {
    await invoke("dock_set_power", { on: next });
    await refreshDock(false);
  } catch (e) {
    toast(`Licht schalten fehlgeschlagen: ${e.message || e}`, "error");
    setToggle("#dockPowerToggle", !next);
  } finally {
    dockBusy = false;
  }
});

$("#dockBrightness").addEventListener("input", (e) => {
  dockUi.brightness = Number(e.target.value);
  $("#dockBrightVal").textContent = `${dockUi.brightness} %`;
});
$("#dockBrightness").addEventListener("change", applyDock);

$("#dockSpeed").addEventListener("input", (e) => {
  dockUi.speed = Number(e.target.value);
  $("#dockSpeedVal").textContent = `${dockUi.speed} %`;
});
$("#dockSpeed").addEventListener("change", applyDock);

$("#dockColor").addEventListener("input", (e) => {
  dockUi.color = e.target.value;
  $("#dockColorVal").textContent = dockUi.color.toUpperCase();
});
$("#dockColor").addEventListener("change", applyDock);

$("#dockColor1").addEventListener("change", (e) => {
  dockUi.color1 = e.target.value;
  applyDock();
});
$("#dockColor2").addEventListener("change", (e) => {
  dockUi.color2 = e.target.value;
  applyDock();
});

$("#dockApplyBtn").addEventListener("click", applyDock);

// ---------- Demo Mode ----------
$("#demoBtn").addEventListener("click", () => {
  connected = false;
  deviceInfo = {
    vid: "0x24AE", pid: "0x1412", firmware: "0x0105", serial: "2607-54L",
    manufacturer: "Rapoo", product: "Gaming Device (Demo)", connected: false,
  };
  settings = {
    profile: 0, polling_hz: 1000, polling_code: 1, scan_index: 3, scan_hz: 1000,
    lod_index: 2, lod_mm: 0.8, motion_sync: true,
    dpi_x: [400, 800, 1200, 1600, 3200, 6400, 26000],
    dpi_y: [400, 800, 1200, 1600, 3200, 6400, 26000],
    dpi_count: 7, active_stage: 0, debounce_press: 8, debounce_release: 16,
    sleep_minutes: 10, sensor_angle: 0, linear_correction: false,
    ripple_correction: true, glass_mode: false, rf_strategy: 0,
    low_battery_led: true, rf_protocol: 0, sensor_mode: "balanced",
    allowed_sensor_modes: ["balanced", "firepower", "hyperCore", "competitive", "frenzy"],
  };
  updateConnectionUI();
  $("#deviceChip").classList.add("connected");
  $("#deviceChipText").textContent = "Demo-Modus (kein Gerät)";
  $("#connectionMini").classList.add("connected");
  $("#connectionMini .label").textContent = "Demo-Modus";
  renderSettings();
  renderProfileLive();
  renderBatteryLive({
    connection: 0, rf_connected: true, rf_rssi: 42,
    battery_percent: 87, active_profile: currentProfile,
  });
  toast("Demo-Daten geladen – keine Hardware-Zugriffe möglich", "info");
});

// ---------- Init ----------
$("#modeLabel").textContent = isTauri ? "Desktop · A-HUB" : "Browser · WebHID";
updateConnectionUI();
renderProfileLive();
renderBatteryLive(null);
window.addEventListener("resize", () => { if (currentView === "dpi") drawDpiChart(); });

// ---------- Autostart (nur Desktop-Modus) ----------
if (isTauri) {
  const row = $("#autostartRow");
  const toggle = $("#autostartToggle");
  row.hidden = false;
  invoke("autostart_get")
    .then((on) => { toggle.dataset.on = String(!!on); })
    .catch(() => {});
  toggle.addEventListener("click", async () => {
    const next = toggle.dataset.on !== "true";
    try {
      const on = await invoke("autostart_set", { enabled: next });
      toggle.dataset.on = String(!!on);
      toast(
        on ? "Autostart aktiviert – App startet mit Windows" : "Autostart deaktiviert",
        "info"
      );
    } catch (e) {
      toast(`Autostart fehlgeschlagen: ${e}`, "error");
    }
  });
  // Tray-Menü-Änderungen in der UI spiegeln.
  onAutostartChanged((on) => { toggle.dataset.on = String(!!on); });
}

// ---------- CPU: Endlos-Animationen pausieren, solange das Fenster
// unsichtbar ist (minimiert/verdeckt) — spart Renderer- und
// Compositor-Last in WebView2. ----------
document.addEventListener("visibilitychange", () => {
  document.body.classList.toggle("animations-paused", document.hidden);
});

// Auto-connect on startup (silent failure)
window.addEventListener("DOMContentLoaded", async () => {
  try {
    deviceInfo = await invoke("connect_device");
    connected = true;
    await afterConnect();
  } catch (_) {
    // Kein Gerät – manueller Connect bleibt möglich
  }
});
