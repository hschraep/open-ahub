import "./style.css";
// Self-hosted fonts (@fontsource variable) — no external font CDN (privacy + offline).
import "@fontsource-variable/inter";
import "@fontsource-variable/jetbrains-mono";
import "@fontsource-variable/oswald";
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
import { THEMES, themeById, resolveThemeId, applyTheme } from "./themes.js";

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
// Layout-aware key labels: usage -> character the key produces on the ACTIVE
// keyboard layout (from backend keyboard_layout_map; null = US fallback).
let kbLayout = null;
let macroNames = [];
let lastStatus = null;
let settingsLoading = false;
let themeCfg = null;

const $ = (sel) => document.querySelector(sel);
const $$ = (sel) => Array.from(document.querySelectorAll(sel));

// ---------- Toast ----------
function toast(msg, type = "info") {
  const el = document.createElement("div");
  el.className = `toast ${type}`;
  const icons = { success: "✓", error: "✕", info: "ℹ" };
  el.innerHTML = `<span style="color:var(--${type === 'success' ? 'green' : type === 'error' ? 'red' : 'cyan'})">${icons[type]}</span><span>${escHtml(msg)}</span>`;
  $("#toasts").appendChild(el);
  setTimeout(() => { el.style.opacity = "0"; el.style.transform = "translateX(30px)"; }, 3500);
  setTimeout(() => el.remove(), 3900);
}

function loading(show, text = "Loading…") {
  $("#loadingText").textContent = text;
  $("#loading").classList.toggle("show", show);
}

// ---------- Navigation ----------
const titles = {
  dashboard: ["Dashboard", "Device overview & quick access"],
  performance: ["Performance", "Polling, sensor & wireless tuning"],
  dpi: ["DPI Stages", "7-stage DPI configuration"],
  buttons: ["Buttons", "Button mapping & assignment"],
  rgb: ["RGB Light", "Charging dock P5 PLUS / P6 PLUS"],
  profiles: ["Profiles", "Profile management & auto-switch"],
  advanced: ["Advanced", "EEPROM, backup & debug"],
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
  loading(true, "Connecting to device…");
  try {
    deviceInfo = await invoke("connect_device");
    connected = true;
    toast("Device connected", "success");
    await afterConnect();
  } catch (e) {
    toast(`Connection failed: ${e}`, "error");
  } finally {
    loading(false);
  }
}

// Shared connect flow (manual connect + auto-connect on startup).
async function afterConnect() {
  updateConnectionUI();
  // Read the actually active profile from the device instead of assuming profile 1.
  try {
    currentProfile = await invoke("get_current_profile");
  } catch (_) {
    /* keep current value */
  }
  renderProfileLive();
  applyCurrentTheme();
  await loadSettings();
  await loadButtonMapping();
  await loadProfileNames();
  await loadAutoSwitch();
  refreshBatteryHistory();
  // Check for a mouse firmware update in the background; it drives the
  // dashboard banner + tray blink together with the app update check.
  checkMouseFirmware();
}

function updateConnectionUI() {
  $("#connectionMini").classList.toggle("connected", connected);
  $("#connectionMini .label").textContent = connected ? "Connected" : "Not connected";
  $("#deviceChip").classList.toggle("connected", connected);
  $("#deviceChipText").textContent = connected
    ? `${deviceInfo.manufacturer} ${deviceInfo.product}`
    : "No device";
  $("#connectBtn").innerHTML = connected
    ? `<svg viewBox="0 0 24 24" width="16" height="16"><path d="M18 6L6 18M6 6l12 12"/></svg> Disconnect`
    : `<svg viewBox="0 0 24 24" width="16" height="16"><path d="M12 2v20M2 12h20"/></svg> Connect`;
  $("#heroFw").textContent = deviceInfo?.firmware ?? "—";
  $("#heroSerial").textContent = deviceInfo?.serial ?? "—";
  // Multi-model: hero title/tagline/PID + unverified-model banner
  // (model fields come from the device-models.json registry — DTO in
  // desktop mode, modelDto() in WebHID mode, demo mode fills them too).
  const heroName = $("#heroModelName");
  if (heroName) {
    const m = deviceInfo?.model || "";
    if (!deviceInfo || m === "VT3") heroName.innerHTML = "Rapoo VT3 <span>Gen-2</span>";
    else if (m) heroName.innerHTML = `Rapoo <span>${escHtml(m)}</span>`;
    else heroName.textContent = `${deviceInfo.manufacturer} ${deviceInfo.product}`.trim() || "Rapoo Device";
  }
  const heroTagline = $("#heroTagline");
  if (heroTagline) {
    heroTagline.textContent = deviceInfo?.sensor
      ? `${deviceInfo.sensor} Sensor · Wireless`
      : "True 8K Wireless · PAW3398 Sensor · 26,000 DPI";
  }
  const heroPid = $("#heroPid");
  if (heroPid) {
    heroPid.textContent = deviceInfo
      ? `24AE : ${deviceInfo.pid.replace(/^0x/i, "")}`
      : "24AE : 1412";
  }
  const modelBanner = $("#modelBanner");
  if (modelBanner) {
    const unverified = !!(deviceInfo && deviceInfo.model && deviceInfo.verified === false);
    modelBanner.hidden = !unverified;
    if (unverified) {
      $("#modelBannerTitle").textContent = `Unverified model: ${deviceInfo.model}`;
      $("#modelBannerDetail").textContent =
        "Register layout not verified on real hardware — reads are safe, writes ask for expert-mode confirmation first.";
    }
  }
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
    mouseUpdate = null;
    refreshUpdateNotification();
    toast("Device disconnected", "info");
  } else {
    await connect();
  }
});

// ---------- Battery runtime history (forward tracking) ----------
// The mouse does not report its last-charge time — the backend (battery.rs)
// logs since the first status report it ever saw: tracking start, when the
// level last changed, and accumulated awake time. Refresh on connect and
// every 60 s.
function fmtBatteryDateTime(ts) {
  if (!ts) return "—";
  return new Date(ts * 1000).toLocaleString(undefined, {
    day: "2-digit",
    month: "short",
    year: "numeric",
    hour: "2-digit",
    minute: "2-digit",
  });
}

function fmtBatteryDuration(secs) {
  if (secs == null) return "—";
  const d = Math.floor(secs / 86400);
  const h = Math.floor((secs % 86400) / 3600);
  const m = Math.floor((secs % 3600) / 60);
  if (d > 0) return `${d} d ${h} h`;
  if (h > 0) return `${h} h ${m} min`;
  return `${m} min`;
}

async function refreshBatteryHistory() {
  if (!isTauri) return; // WebHID mode: no backend tracker.
  try {
    const h = await invoke("battery_history");
    $("#batteryTrackSince").textContent = h.first_seen ? fmtBatteryDateTime(h.first_seen) : "—";
    $("#batteryUnchanged").textContent = !h.first_seen
      ? "—"
      : h.last_change_ts > h.first_seen
        ? fmtBatteryDateTime(h.last_change_ts)
        : "since tracking started";
    $("#batteryAwake").textContent = h.first_seen ? fmtBatteryDuration(h.awake_seconds) : "—";
  } catch (_) {
    /* backend not available (WebHID mode) */
  }
}
refreshBatteryHistory();
setInterval(refreshBatteryHistory, 60_000);

// ---------- Live chips (topbar) & dashboard displays ----------
// Demo mode: deviceInfo is set even though no real device is connected.
const isLive = () => connected || !!deviceInfo;

function renderProfileLive() {
  const chip = $("#profileChip");
  if (!chip) return;
  chip.classList.toggle("connected", isLive());
  const name = profileNames[currentProfile];
  $("#profileChipText").textContent = isLive()
    ? `Profile ${currentProfile + 1}${name ? ` · ${name}` : ""}`
    : "Profile —";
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
  const bolt = $("#batteryBolt");
  const chargeRow = $("#batteryCharging");
  if (!st) {
    pctEl.textContent = "Battery —";
    fill.style.width = "0%";
    fill.className = "mini-fill";
    if (iconFill) { iconFill.style.height = "0%"; iconFill.className = ""; }
    if (pct) pct.textContent = "—";
    if (link) link.textContent = connected ? "Waiting for status report…" : "Not connected";
    if (rssi) rssi.textContent = "RSSI —";
    if (hb) hb.textContent = connected ? "waiting…" : "—";
    if (bolt) bolt.style.display = "none";
    if (chargeRow) chargeRow.textContent = "—";
    return;
  }
  const p = Math.max(0, Math.min(100, st.battery_percent));
  const cls = battClass(p);
  pctEl.textContent = `Battery ${p} %`;
  fill.style.width = `${p}%`;
  fill.className = `mini-fill ${cls}`;
  if (iconFill) { iconFill.style.height = `${p}%`; iconFill.className = cls; }
  if (pct) pct.textContent = `${p} %`;
  if (link) {
    link.textContent =
      st.connection === 2
        ? "USB (wired)"
        : st.rf_connected
          ? "2.4G connected"
          : "2.4G disconnected";
  }
  if (rssi) rssi.textContent = st.connection === 0 ? `RSSI ${st.rf_rssi}` : "RSSI — (USB)";
  if (hb) hb.textContent = `Last report ${new Date().toLocaleTimeString()}`;
  if (bolt) bolt.style.display = st.charging ? "" : "none";
  if (chargeRow) chargeRow.textContent = st.charging ? "Charging" : "Not charging";
}

// Dashboard: 8 profile buttons with quick selection.
function renderDashProfiles() {
  const grid = $("#dashProfileGrid");
  if (!grid) return;
  grid.innerHTML = "";
  for (let i = 0; i < 8; i++) {
    const btn = document.createElement("button");
    btn.className = "dash-profile-btn" + (i === currentProfile && isLive() ? " active" : "");
    btn.disabled = !connected; // Demo: no hardware writes
    btn.innerHTML = `<strong>${i + 1}</strong><span>${escHtml(profileNames[i] || "")}</span>`;
    btn.title = connected ? `Switch to profile ${i + 1}` : "No device connected";
    btn.addEventListener("click", () => switchProfile(i));
    grid.appendChild(btn);
  }
  const nameEl = $("#dashProfileName");
  const badge = $("#dashProfileBadge");
  if (nameEl) {
    nameEl.innerHTML = isLive()
      ? `${escHtml(profileLabel(currentProfile))}<small>Active on device · settings & buttons apply to this profile</small>`
      : "No device connected";
  }
  if (badge) badge.textContent = isLive() ? `P${currentProfile + 1} / 8` : "—";
}

// Profile switch (shared between dashboard grid and profiles view).
async function switchProfile(i) {
  if (!connected || i === currentProfile) return;
  try {
    await invoke("set_current_profile", { profile: i });
    currentProfile = i;
    renderProfileLive();
    applyCurrentTheme();
    await loadSettings(true);
    await loadButtonMapping();
    toast(`Profile ${i + 1} activated`, "info");
  } catch (err) {
    toast(`Profile switch failed: ${err}`, "error");
  }
}

// ---------- Settings ----------
async function loadSettings(silent = false) {
  if (!connected) return;
  if (settingsLoading) return;
  settingsLoading = true;
  if (!silent) loading(true, "Reading settings…");
  try {
    settings = await invoke("read_all_settings", { profile: currentProfile });
    renderSettings();
    if (!silent) toast("Settings loaded", "success");
  } catch (e) {
    if (!silent) toast(`Read failed: ${e}`, "error");
  } finally {
    settingsLoading = false;
    if (!silent) loading(false);
  }
}

async function setSetting(key, value, label = null) {
  if (!connected) { toast("No device connected", "error"); return; }
  try {
    settings = await invoke("set_setting", { profile: currentProfile, value: { key, value } });
    renderSettings();
    if (label) toast(`${label} applied`, "success");
  } catch (e) {
    toast(`Write failed: ${e}`, "error");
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
  $("#statDpiSub").textContent = `Stage ${s.active_stage + 1}`;
  $("#statStages").textContent = s.dpi_count;
  $("#statLod").textContent = s.lod_mm.toFixed(1);
  $("#statLodSub").textContent = "mm · LV scale";

  $("#infoScan").textContent = `${s.scan_hz} Hz`;
  $("#infoSensorMode").textContent = s.sensor_mode ?? "—";
  $("#infoDebounce").textContent = `${s.debounce_press} / ${s.debounce_release} ms`;
  $("#infoSleep").textContent = s.sleep_minutes === 255 ? "No Sleep" : `${s.sleep_minutes} min`;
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

  $("#perfProfile").textContent = s.profile + 1;
  $("#pollingValue").textContent = `${s.polling_hz} Hz`;
  $("#scanValue").textContent = `${s.scan_hz} Hz`;
  $("#modeValue").textContent = s.sensor_mode ?? "—";
  $("#lodValue").textContent = `${s.lod_mm.toFixed(1)} mm`;
  $("#lodSlider").value = s.lod_index;
  $("#debPress").value = s.debounce_press;
  $("#debRelease").value = s.debounce_release;
  // Sleep: 255 = "No Sleep" (official AHUB encoding) — slider disabled,
  // toggle on; otherwise the slider holds the minute value (2..120).
  const noSleep = s.sleep_minutes === 255;
  setToggle("#sleepNone", noSleep);
  $("#sleepSlider").disabled = noSleep;
  if (!noSleep) $("#sleepSlider").value = s.sleep_minutes;
  $("#angleSlider").value = s.sensor_angle;
  $("#debPressValue").textContent = `${s.debounce_press} ms`;
  $("#debReleaseValue").textContent = `${s.debounce_release} ms`;
  $("#sleepValue").textContent = noSleep ? "No Sleep" : `${s.sleep_minutes} min`;
  $("#angleValue").textContent = `${s.sensor_angle}°`;

  renderPresets();
  renderDpiStages();
  drawDpiChart();
  renderProfiles();
}

// ---------- Polling / Scan / Presets ----------
$$("#quickPolling button, #perfPolling button").forEach((b) => {
  b.addEventListener("click", () => {
    const hz = Number(b.dataset.hz);
    setSetting("PollingHz", hz, `Polling ${hz} Hz`);
  });
});

$$("#perfScan button").forEach((b) => {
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
    ? "8K active – recommended: USB 3.0 port and Dual-8K receiver."
    : "8K requires the Dual-8K receiver in a USB 3.0 port.";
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

// No Sleep toggle: SleepMinutes = 255 disables the sleep timer entirely
// (official AHUB encoding). The slider keeps the value to restore when
// sleep is re-enabled.
$("#sleepNone").addEventListener("click", () => {
  const next = $("#sleepNone").dataset.on !== "true";
  const v = next ? 255 : Number($("#sleepSlider").value) || 10;
  setSetting("SleepMinutes", v, next ? "No Sleep" : `Sleep ${v} min`);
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
      lod: `LOD ${(0.9 + v * 0.1).toFixed(1)} mm`,
      debPress: `Debounce Press ${v} ms`,
      debRelease: `Debounce Release ${v} ms`,
      sleep: `Sleep ${v} min`,
      angle: `Angle ${v}°`,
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
      lod: `${(0.9 + v * 0.1).toFixed(1)} mm`,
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
  setSetting("ActiveStage", next, `DPI stage ${next + 1}`);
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
    el.innerHTML = `<small>STAGE ${i + 1}</small><input type="number" value="${dpi}" min="50" max="26000" step="50" data-i="${i}" /><button data-set="${i}">Active</button>`;
    wrap.appendChild(el);
  });
  $("#dpiCountBadge").textContent = `${dpiDraft.filter((d) => d > 0).length} STAGES`;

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
    btn.addEventListener("click", () => setSetting("ActiveStage", Number(btn.dataset.set), `Stage ${Number(btn.dataset.set) + 1} active`));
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

  // Theme-aware colors: read the live CSS variables so the chart follows the
  // active theme (palettes in style.css, registry in themes.js).
  const cssVars = getComputedStyle(document.documentElement);
  const cv = (name, fb) => cssVars.getPropertyValue(name).trim() || fb;
  const cAccent = cv("--cyan", "#00d4ff");
  const cAccentRgb = cv("--accent-rgb", "0, 212, 255");
  const cGrid = cv("--border", "#202838");
  const cMuted = cv("--text-muted", "#5c6678");
  const cDim = cv("--text-dim", "#8a94a6");
  const cBg = cv("--bg", "#0a0d13");
  const cGreen = cv("--green", "#22c55e");

  const pad = { l: 50, r: 20, t: 20, b: 30 };
  const cw = w - pad.l - pad.r;
  const ch = h - pad.t - pad.b;
  const max = Math.max(3200, ...dpiDraft) * 1.1;

  // Grid
  ctx.strokeStyle = cGrid; ctx.lineWidth = 1;
  ctx.font = "10px JetBrains Mono";
  ctx.fillStyle = cMuted;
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
  grad.addColorStop(0, `rgba(${cAccentRgb},0.25)`);
  grad.addColorStop(1, `rgba(${cAccentRgb},0)`);
  ctx.beginPath();
  ctx.moveTo(pts[0].x, pad.t + ch);
  pts.forEach((p) => ctx.lineTo(p.x, p.y));
  ctx.lineTo(pts[pts.length - 1].x, pad.t + ch);
  ctx.closePath();
  ctx.fillStyle = grad; ctx.fill();

  // Line
  ctx.beginPath();
  pts.forEach((p, i) => i === 0 ? ctx.moveTo(p.x, p.y) : ctx.lineTo(p.x, p.y));
  ctx.strokeStyle = cAccent; ctx.lineWidth = 2; ctx.stroke();

  // Points
  pts.forEach((p, i) => {
    ctx.beginPath(); ctx.arc(p.x, p.y, 4, 0, Math.PI * 2);
    ctx.fillStyle = i === (settings?.active_stage ?? 0) ? cGreen : cBg;
    ctx.fill(); ctx.strokeStyle = cAccent; ctx.lineWidth = 2; ctx.stroke();
    ctx.fillStyle = cDim; ctx.font = "10px JetBrains Mono";
    ctx.fillText(String(dpiDraft[i]), p.x - 14, p.y - 10);
  });

  // X labels
  ctx.fillStyle = cMuted;
  pts.forEach((p, i) => ctx.fillText(`${i + 1}`, p.x - 3, h - 8));
}

$("#dpiReset").addEventListener("click", () => {
  dpiDraft = [400, 800, 1200, 1600, 3200, 6400, 26000];
  renderDpiStagesFromDraft();
  toast("Default DPI restored (not written yet)", "info");
});

function renderDpiStagesFromDraft() {
  const wrap = $("#dpiStages");
  wrap.querySelectorAll("input").forEach((inp, i) => { inp.value = dpiDraft[i]; });
  $("#dpiCountBadge").textContent = `${dpiDraft.filter((d) => d > 0).length} STAGES`;
  drawDpiChart();
}

$("#dpiApply").addEventListener("click", () => setSetting("DpiStages", dpiDraft, "DPI stages written"));

// ---------- Button mapping (programmable) ----------
// The official VT3 manifest (PID 0x4612/0x1412) exposes exactly these 10
// programmable buttons. EEPROM slots 7/8 (unnamed KEY_28/KEY_32), 11/12
// (wheel tilt — the VT3 wheel has none) and 14 (BLE — not dual-mode) exist
// in the key table but are NOT buttons on this mouse (verified against the
// official AHUB web-driver manifest layout, 13.12.2026).
const BTN_DEFS = [
  { slot: 0, label: "Left button" },
  { slot: 1, label: "Middle button" },
  { slot: 2, label: "Right button" },
  { slot: 3, label: "DPI +" },
  { slot: 4, label: "DPI −" },
  { slot: 5, label: "Front button (Forward)" },
  { slot: 6, label: "Back button (Back)" },
  { slot: 9, label: "Wheel up" },
  { slot: 10, label: "Wheel down" },
  { slot: 13, label: "DIY button (bottom)" },
];
const MOUSE_BITS = [
  { mask: 1, label: "Left button" },
  { mask: 2, label: "Right button" },
  { mask: 4, label: "Middle button" },
  { mask: 8, label: "Back" },
  { mask: 16, label: "Forward" },
];

// Keyboard keys (type 0) — HID usage codes as in the official AHUB catalog
// (F5 = 0x3E etc.). The catalog itself is US-layout based: a usage names a
// PHYSICAL key position (0x1D = bottom-left = US "Z"). Windows maps that
// position through the ACTIVE keyboard layout — on German QWERTZ the
// bottom-left position is the Y key, so a button stored as usage 0x1D types Y
// there (diagnosed 27.12.2026: the PUBG "Z" button opened the map with Y).
// kbLabel() below therefore shows the character each key actually produces on
// the current layout (backend: keyboard_layout_map), and the stored usage
// follows that choice. Modifiers for combinations (type 2):
// bit i = HID usage 0xE0+i (Ctrl L, Shift L, Alt L, Win L, Ctrl R, …).
const KB_GROUPS = [
  {
    label: "Function keys",
    keys: [
      ["F1", 0x3a], ["F2", 0x3b], ["F3", 0x3c], ["F4", 0x3d], ["F5", 0x3e], ["F6", 0x3f],
      ["F7", 0x40], ["F8", 0x41], ["F9", 0x42], ["F10", 0x43], ["F11", 0x44], ["F12", 0x45],
    ],
  },
  {
    label: "Navigation & editing",
    keys: [
      ["Esc", 0x29], ["Tab", 0x2b], ["Enter", 0x28], ["Space", 0x2c], ["Backspace", 0x2a],
      ["Insert", 0x49], ["Delete", 0x4c], ["Home", 0x4a], ["End", 0x4d],
      ["Page up", 0x4b], ["Page down", 0x4e], ["Print", 0x46], ["Scroll Lock", 0x47],
      ["Pause", 0x48], ["Caps Lock", 0x39], ["Num Lock", 0x53], ["Menu", 0x65],
    ],
  },
  { label: "Arrow keys", keys: [["↑", 0x52], ["↓", 0x51], ["←", 0x50], ["→", 0x4f]] },
  {
    label: "Letters",
    keys: [
      ["A", 0x04], ["B", 0x05], ["C", 0x06], ["D", 0x07], ["E", 0x08], ["F", 0x09],
      ["G", 0x0a], ["H", 0x0b], ["I", 0x0c], ["J", 0x0d], ["K", 0x0e], ["L", 0x0f],
      ["M", 0x10], ["N", 0x11], ["O", 0x12], ["P", 0x13], ["Q", 0x14], ["R", 0x15],
      ["S", 0x16], ["T", 0x17], ["U", 0x18], ["V", 0x19], ["W", 0x1a], ["X", 0x1b],
      ["Y", 0x1c], ["Z", 0x1d],
    ],
  },
  {
    label: "Digits",
    keys: [
      ["1", 0x1e], ["2", 0x1f], ["3", 0x20], ["4", 0x21], ["5", 0x22],
      ["6", 0x23], ["7", 0x24], ["8", 0x25], ["9", 0x26], ["0", 0x27],
    ],
  },
  {
    label: "Symbols (without shift)",
    keys: [
      ["` / ~", 0x35], ["- / _", 0x2d], ["+ / =", 0x2e], ["[", 0x2f], ["]", 0x30],
      ["\\", 0x31], ["; / :", 0x33], ["' / \"", 0x34], [",", 0x36], [".", 0x37], ["/ / ?", 0x38],
    ],
  },
  {
    label: "Numpad",
    keys: [
      ["Num Enter", 0x58], ["/", 0x54], ["*", 0x55], ["-", 0x56], ["+", 0x57],
      ["7", 0x5f], ["8", 0x60], ["9", 0x61], ["4", 0x5c], ["5", 0x5d], ["6", 0x5e],
      ["1", 0x59], ["2", 0x5a], ["3", 0x5b], ["0", 0x62], [".", 0x63],
    ],
  },
];
// All keyboard keys as a flat list (for the combination dropdown).
const KB_FLAT = KB_GROUPS.flatMap((g) => g.keys.map(([name, code]) => ({ name, code })));
const MOD_LABELS = ["Ctrl", "Shift", "Alt", "Win"];

// Character a catalog usage produces on the CURRENT keyboard layout (from the
// backend); falls back to the US catalog name when unavailable (WebHID mode,
// dead keys). Letters are shown upper-case like the static catalog.
function kbLabel(code, fallback) {
  const ch = kbLayout && kbLayout.get(code);
  if (!ch) return fallback;
  return ch.length === 1 && /[a-z]/i.test(ch) ? ch.toUpperCase() : ch;
}

function kbName(code) {
  const hit = KB_FLAT.find((k) => k.code === code);
  return kbLabel(code, hit ? hit.name : `Key 0x${code.toString(16).padStart(2, "0")}`);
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
  wrap.innerHTML = '<p class="hint">Reading button map…</p>';
  try {
    // Layout-aware key labels (what each key actually types on the user's
    // keyboard layout). Non-fatal: without it the UI falls back to US labels.
    try {
      const layoutKeys = await invoke("keyboard_layout_map");
      kbLayout = new Map(layoutKeys.filter((x) => x.ch).map((x) => [x.usage, x.ch]));
    } catch (_) {
      kbLayout = null;
    }
    keyData = await invoke("read_buttons", { profile: currentProfile });
    $("#btnProfileBadge").textContent = String(currentProfile + 1);
    // Macro names are global (shared by all profiles) — load once per refresh,
    // non-fatal: buttons still work if the macro area is unreadable.
    try {
      macroNames = await invoke("read_macro_list");
    } catch (_) {
      macroNames = macroNames ?? [];
    }
    renderButtonEditor();
    renderMacroGrid();
  } catch (e) {
    wrap.innerHTML = `<p class="hint">Load failed: ${escHtml(e)}</p>`;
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
  // Action form for the backend: {kind, data:{…}} (serde internally tagged).
  const esc = (kind, data) =>
    JSON.stringify(data === undefined ? { kind } : { kind, data }).replace(/'/g, "&#39;");
  const opt = (v, label, sel) => `<option value='${v}'${sel ? " selected" : ""}>${label}</option>`;
  const parts = [];
  let anySel = false;

  // Mouse combination that is not a single option → its own option.
  if (k.kind === "mouse" && !MOUSE_BITS.some((b) => b.mask === k.mouse_mask)) {
    parts.push(opt(esc("mouse", { mask: k.mouse_mask, double: !!k.double }),
      `Mouse combo (${maskNames(k.mouse_mask)})${k.double ? " · double click" : ""}`, true));
    anySel = true;
  }
  MOUSE_BITS.forEach(({ mask, label }) => {
    const sel = k.kind === "mouse" && k.mouse_mask === mask;
    if (sel) anySel = true;
    parts.push(opt(esc("mouse", { mask, double: !!k.double }),
      `Mouse: ${label}${k.double === true ? " · double click" : ""}`, sel));
  });
  {
    const sel = k.kind === "dpi" && k.dpi_code === 5;
    if (sel) anySel = true;
    parts.push(opt(esc("dpi", { code: 5 }), "DPI + (stage up)", sel));
  }
  {
    const sel = k.kind === "dpi" && k.dpi_code === 6;
    if (sel) anySel = true;
    parts.push(opt(esc("dpi", { code: 6 }), "DPI − (stage down)", sel));
  }
  if (k.kind === "dpi" && k.dpi_code != null && ![5, 6].includes(k.dpi_code)) {
    parts.push(opt(esc("dpi", { code: k.dpi_code }), `DPI (Raw ${k.dpi_code})`, true));
    anySel = true;
  }

  // Keyboard keys (incl. F1–F12) — type 0, grouped.
  parts.push(
    KB_GROUPS.map((g) => {
      const opts = g.keys
        .map(([name, code]) => {
          const sel = k.kind === "keyboard" && k.kb_code === code;
          if (sel) anySel = true;
          return opt(esc("keyboard", { code }), escHtml(kbLabel(code, name)), sel);
        })
        .join("");
      return `<optgroup label="Keyboard: ${g.label}">${opts}</optgroup>`;
    }).join("")
  );

  // Macros (type 5) — the 12 global slots, named when available.
  if (macroNames.length) {
    const opts = macroNames
      .map((name, i) => {
        const sel = k.kind === "macro" && k.macro_index === i;
        if (sel) anySel = true;
        return opt(
          esc("macro", { index: i }),
          `Macro ${i + 1}${name ? ` · ${escHtml(name)}` : " (empty)"}`,
          sel
        );
      })
      .join("");
    parts.push(`<optgroup label="Macros (global)">${opts}</optgroup>`);
  }

  // Existing combination / media key / unknown → keep, labeled readably.
  const macroHandled = macroNames.length > 0 && k.kind === "macro";
  if (!["mouse", "dpi", "keyboard", "clear", "disable", "empty"].includes(k.kind) && !macroHandled) {
    let keep = `Keep (Raw ${hex4(k.raw)})`;
    if (k.kind === "combined") keep = `Keep: ${combinedLabel(k)}`;
    else if (k.kind === "media") keep = `Keep: media key 0x${((k.media_code ?? 0) >>> 0).toString(16)}`;
    else if (k.kind === "macro") keep = `Keep: macro ${k.macro_index != null ? k.macro_index + 1 : "?"}`;
    else if (k.kind === "sniping") keep = `Keep: sniping (fire 0x${(k.snipe_fire_type ?? 0).toString(16)}, type 0x${(k.snipe_type ?? 0).toString(16)})`;
    else if (k.kind === "diy") keep = `Keep: DIY (type 0x${(k.diy_type ?? 0).toString(16)})`;
    else if (k.kind === "combo3" && k.combo3) keep = `Keep: 3-code combo (${k.combo3.map((b) => b.toString(16).padStart(2, "0")).join(" ")})`;
    parts.push(opt(esc("raw", k.raw), keep, true));
    anySel = true;
  }
  parts.push(opt(esc("disable"), "Disable (button without function)", k.kind === "disable"));
  parts.push(opt(esc("clear"), "Clear (no function)", k.kind === "clear" || k.kind === "empty"));

  if (!anySel && parts.length) {
    // Default selection: first entry (left button).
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
        `<option value="${code}"${k && k.kind === "combined" && k.kb_code1 === code ? " selected" : ""}>${escHtml(kbLabel(code, name))}</option>`
    ).join("");
    row.innerHTML = `
      <span class="key-label">${label} <em>S${slot}</em></span>
      <select class="key-select" data-slot="${slot}">${k ? keyOptions(k) : ""}</select>
      <button class="mini-btn key-combo" data-slot="${slot}" title="Combination of several mouse buttons or keys">⚙ Combo</button>
      <button class="mini-btn key-apply" data-slot="${slot}">Write</button>
      <span class="key-raw">${hex}</span>
      <div class="key-combo-panel" data-panel="${slot}">
        <div class="key-combo-title">Mouse button combination</div>
        <div class="key-combo-grid">
          ${MOUSE_BITS.map(({ mask, label }) =>
            `<label class="ck"><input type="checkbox" data-mask="${mask}" ${k && k.kind === "mouse" && (k.mouse_mask & mask) ? "checked" : ""}>${label}</label>`
          ).join("")}
          <label class="ck"><input type="checkbox" data-dbl="1" ${k && k.double ? "checked" : ""}>Double click</label>
        </div>
        <button class="mini-btn key-combo-apply" data-slot="${slot}">Write combo</button>
        <div class="key-combo-title" style="margin-top:12px">Key combination (e.g. Ctrl + F5)</div>
        <div class="key-combo-grid">
          ${MOD_LABELS.map((m, i) =>
            `<label class="ck"><input type="checkbox" data-mod="${i}" ${k && k.kind === "combined" && (k.kb_modifiers & (1 << i)) ? "checked" : ""}>${m}</label>`
          ).join("")}
          <select class="key-select key-kbd-select">
            <option value="">— Key —</option>
            ${kbSelect}
          </select>
        </div>
        <button class="mini-btn key-kbd-apply" data-slot="${slot}">Write key combo</button>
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
      if (!mask) { toast("Select at least one mouse button", "error"); return; }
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
      if (!mods) { toast("Select at least one modifier (Ctrl/Shift/Alt/Win)", "error"); return; }
      if (!code) { toast("Please select a key", "error"); return; }
      await applyKey(slot, { kind: "combined", data: { code, modifiers: mods, code2: null } });
    })
  );
}

async function applyKey(slot, action) {
  if (!connected) { toast("No device connected", "error"); return; }
  try {
    const updated = await invoke("write_button", { profile: currentProfile, slot, action });
    keyData[slot] = updated;
    renderButtonEditor();
    toast(`Button S${slot} written`, "success");
  } catch (e) {
    toast(`Write failed: ${e}`, "error");
  }
}

// ---------- Macros (12 global slots, shared by all profiles) ----------
let macroDraft = null; // { index, name, loop_count, steps: [...] }

function macroStepLabel(s) {
  const ms = `· ${s.delay} ms`;
  if (s.key === 247) return `Move ${s.x}, ${s.y} ${ms}`;
  if (s.key === 248) {
    if (s.v_wheel) return `Wheel ${s.v_wheel > 0 ? "up" : "down"} ${ms}`;
    const bits = MOUSE_BITS.filter((b) => s.mask & b.mask).map((b) => b.label).join("+");
    return `${bits || "?"} ${s.press ? "press" : "release"} ${ms}`;
  }
  return `${kbName(s.key)} ${s.press ? "press" : "release"} ${ms}`;
}

function renderMacroGrid() {
  const wrap = $("#macroGrid");
  if (!wrap) return;
  wrap.innerHTML = "";
  for (let i = 0; i < 12; i++) {
    const name = macroNames[i];
    const el = document.createElement("div");
    el.className = "macro-slot" + (name ? " used" : "");
    el.innerHTML = `
      <strong>M${i + 1}</strong>
      <span>${name ? escHtml(name) : "empty"}</span>
      <button class="mini-btn" data-edit="${i}">Edit</button>
      ${name ? `<button class="mini-btn macro-clear" data-clear="${i}" title="Delete macro">✕</button>` : ""}`;
    wrap.appendChild(el);
  }
  wrap.querySelectorAll("[data-edit]").forEach((b) =>
    b.addEventListener("click", () => editMacro(Number(b.dataset.edit)))
  );
  wrap.querySelectorAll("[data-clear]").forEach((b) =>
    b.addEventListener("click", () => clearMacro(Number(b.dataset.clear)))
  );
}

async function editMacro(i) {
  if (!connected) { toast("No device connected", "error"); return; }
  try {
    const m = await invoke("read_macro", { index: i });
    macroDraft = {
      index: i,
      name: m.name ?? "",
      loop_count: m.loop_count || 1,
      steps: (m.steps ?? []).map((s) => ({ ...s })),
    };
    renderMacroEditor();
  } catch (e) {
    toast(`Macro load failed: ${e}`, "error");
  }
}

async function clearMacro(i) {
  if (!connected) return;
  if (!confirm(`Delete macro M${i + 1}${macroNames[i] ? ` "${macroNames[i]}"` : ""}?`)) return;
  try {
    await invoke("write_macro", { index: i, name: null, loopCount: 0, steps: [] });
    toast(`Macro M${i + 1} deleted`, "success");
    macroDraft = null;
    await loadButtonMapping();
  } catch (e) {
    toast(`Delete failed: ${e}`, "error");
  }
}

function renderMacroEditor() {
  const wrap = $("#macroEditor");
  if (!wrap) return;
  if (!macroDraft) { wrap.innerHTML = ""; return; }
  const d = macroDraft;
  wrap.innerHTML = `
    <div class="macro-editor">
      <div class="field-head">
        <label>Edit macro M${d.index + 1}</label>
        <span class="value-badge">${d.steps.length} step${d.steps.length === 1 ? "" : "s"}</span>
      </div>
      <div class="macro-editor-row">
        <input type="text" id="macroName" maxlength="16" placeholder="Name (max. 16 chars)" value="${escHtml(d.name)}" />
        <label class="macro-loop">Loop <input type="number" id="macroLoop" min="1" max="65535" value="${d.loop_count}" /></label>
        <span class="hint">65534 = repeat forever</span>
      </div>
      <div class="macro-steps" id="macroSteps">
        ${d.steps.length
          ? d.steps.map((s, i) => `
            <div class="macro-step"><span>${escHtml(macroStepLabel(s))}</span>
              <button class="mini-btn" data-del="${i}" title="Remove step">✕</button></div>`).join("")
          : '<p class="hint">No steps yet — add key/mouse actions below.</p>'}
      </div>
      <div class="macro-add">
        <select id="macroAddType">
          <option value="keyboard">Keyboard key</option>
          <option value="mouse">Mouse button</option>
          <option value="wheel">Wheel</option>
          <option value="move">Mouse move</option>
        </select>
        <select id="macroAddKey">${KB_FLAT.map((k) => `<option value="${k.code}">${k.name}</option>`).join("")}</select>
        <select id="macroAddMask" hidden>${MOUSE_BITS.map((b) => `<option value="${b.mask}">${b.label}</option>`).join("")}</select>
        <select id="macroAddWheel" hidden><option value="1">Up</option><option value="-1">Down</option></select>
        <input type="number" id="macroAddX" class="macro-move-in" hidden placeholder="X" min="-2048" max="2047" />
        <input type="number" id="macroAddY" class="macro-move-in" hidden placeholder="Y" min="-2048" max="2047" />
        <select id="macroAddPress"><option value="1">Press</option><option value="0">Release</option></select>
        <input type="number" id="macroAddDelay" min="0" max="32767" value="50" title="Delay before the action (ms)" />
        <button class="mini-btn" id="macroAddBtn">+ Add step</button>
      </div>
      <div class="action-row">
        <button class="btn btn-primary" id="macroSave">Save macro</button>
        <button class="btn btn-ghost" id="macroCancel">Cancel</button>
      </div>
    </div>`;

  const syncVisibility = () => {
    const t = $("#macroAddType").value;
    $("#macroAddKey").hidden = t !== "keyboard";
    $("#macroAddMask").hidden = t !== "mouse";
    $("#macroAddWheel").hidden = t !== "wheel";
    $$("#macroEditor .macro-move-in").forEach((el) => (el.hidden = t !== "move"));
    $("#macroAddPress").hidden = t === "wheel" || t === "move";
  };
  $("#macroAddType").addEventListener("change", syncVisibility);
  syncVisibility();

  $("#macroSteps").querySelectorAll("[data-del]").forEach((b) =>
    b.addEventListener("click", () => {
      d.steps.splice(Number(b.dataset.del), 1);
      renderMacroEditor();
    })
  );
  $("#macroAddBtn").addEventListener("click", () => {
    const t = $("#macroAddType").value;
    const delay = Math.max(0, Math.min(32767, Number($("#macroAddDelay").value) || 0));
    const press = $("#macroAddPress").value === "1";
    let step;
    if (t === "keyboard") {
      step = { delay, press, key: Number($("#macroAddKey").value) & 0xff };
    } else if (t === "mouse") {
      step = { delay, press, key: 248, mask: Number($("#macroAddMask").value) & 0x1f };
    } else if (t === "wheel") {
      step = { delay, press: false, key: 248, mask: 0, v_wheel: Number($("#macroAddWheel").value) };
    } else {
      step = {
        delay, press: false, key: 247,
        x: Math.max(-2048, Math.min(2047, Number($("#macroAddX").value) || 0)),
        y: Math.max(-2048, Math.min(2047, Number($("#macroAddY").value) || 0)),
      };
    }
    d.steps.push(step);
    renderMacroEditor();
  });
  $("#macroSave").addEventListener("click", async () => {
    const name = $("#macroName").value.trim();
    const loop = Math.max(1, Math.min(65535, Number($("#macroLoop").value) || 1));
    try {
      // Tauri v2 maps Rust `loop_count` to JS `loopCount` (camelCase).
      await invoke("write_macro", { index: d.index, name: name || null, loopCount: loop, steps: d.steps });
      toast(`Macro M${d.index + 1} saved`, "success");
      macroDraft = null;
      await loadButtonMapping();
    } catch (e) {
      toast(`Macro save failed: ${e}`, "error");
    }
  });
  $("#macroCancel").addEventListener("click", () => {
    macroDraft = null;
    renderMacroEditor();
  });
}

// ---------- Profiles ----------
function profileLabel(i) {
  return profileNames[i] ? `P${i + 1} · ${profileNames[i]}` : `Profile ${i + 1}`;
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
    toast(`Profile names unreadable: ${e}`, "error");
  }
  renderProfiles();
}

async function saveProfileName(i, name) {
  if (!connected) return;
  try {
    const saved = await invoke("set_profile_name", { index: i, name });
    profileNames[i] = saved;
    renderProfiles();
    toast(`Profile ${i + 1} is now named "${saved || "(empty)"}"`, "success");
  } catch (e) {
    toast(`Failed to save name: ${e}`, "error");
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
      <div class="desc" data-desc="${i}">${escHtml(profileNames[i] || `Profile ${i + 1}`)}</div>
      <div class="profile-name-edit" data-edit="${i}">
        <input type="text" maxlength="12" placeholder="Name (max. 12)" value="${escHtml(profileNames[i] || "")}" data-ipt="${i}">
        <button class="mini-btn" data-save="${i}">OK</button>
      </div>
      <span class="tag">${i === currentProfile ? "ACTIVE" : "AVAILABLE"}</span>
      <button class="mini-btn profile-rename" data-rename="${i}" title="Rename profile">✎</button>`;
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
      if (name.length > 12) { toast("Max. 12 characters", "error"); return; }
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
  renderThemes();
}

// ---------- Auto-switch (foreground process → profile) ----------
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
    panel.innerHTML = `<p class="hint">Auto-switch is only available in desktop mode (Tauri).</p>`;
    return;
  }
  panel.innerHTML = `
    <div class="as-row">
      <span>Auto profile switch</span>
      <button id="asToggle" class="toggle ${autoCfg.enabled ? "on" : ""}" data-on="${autoCfg.enabled}"></button>
    </div>
    <div class="as-row">
      <span>Only switch on mapped programs</span>
      <button id="asOnlyMatch" class="toggle" data-on="${!!autoCfg.only_on_match}"><span></span></button>
    </div>
    <div class="as-row">
      <span>Return to default after game ends</span>
      <button id="asRestore" class="toggle" data-on="${!!autoCfg.restore_on_exit}"><span></span></button>
    </div>
    <div class="as-row">
      <span>Desktop profile (default)</span>
      <select id="asDefault">${profOptions(autoCfg.default_profile)}</select>
    </div>
    <div class="as-head">
      <span>Process → profile</span>
      <span>
        <button id="asSteamBtn" class="mini-btn">Steam games…</button>
        <button id="asAdd" class="mini-btn">+ Mapping</button>
      </span>
    </div>
    <div id="asSteamBox" class="as-steam" hidden>
      <select id="asSteamGame"></select>
      <select id="asSteamExe"></select>
      <select id="asSteamProfile">${profOptions(0)}</select>
      <button id="asSteamAdd" class="mini-btn">Apply</button>
    </div>
    <div id="asList"></div>
    <p class="hint">Process name with or without ".exe", case-insensitive (e.g. "pubg" or "chrome.exe").
    ${autoCfg.only_on_match
      ? "Switches only on mapped programs — otherwise the current profile stays active."
      : "Without a mapping the default profile applies."}
    Detection: every 2 s, switch only after 2 stable ticks.</p>
    <p class="hint">Assign a Steam game: "Steam games…" → pick game + .exe (largest = recommended) → pick profile → "Apply".
    ${autoCfg.restore_on_exit
      ? "When you leave the game (e.g. back to desktop), auto-switch moves to the desktop profile."
      : "\"Return to default after game ends\" is off — the game profile stays active after the game ends."}</p>
    <p class="hint">The switch is written via the pointer register (bank 0x01, addr 0x0C) directly into the
    mouse — DPI, polling &amp; co. follow the profile and are visible in the live status immediately.
    If a switch fails three times (e.g. mouse in sleep mode), auto-switch reports the error.</p>`;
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

// ---------- Steam game picker (desktop mode only) ----------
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
  gs.innerHTML = `<option value="">Scanning Steam libraries…</option>`;
  es.innerHTML = "";
  try {
    steamGames = await invoke("steam_scan");
    if (!steamGames.length) {
      gs.innerHTML = `<option value="">No installed Steam games found</option>`;
      return;
    }
    renderSteamGames();
  } catch (e) {
    gs.innerHTML = `<option value="">Steam scan failed</option>`;
    toast(`Steam scan: ${e}`, "error");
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
    es.innerHTML = `<option value="">No .exe found</option>`;
    return;
  }
  // Largest .exe first — that is almost always the game executable.
  es.innerHTML = g.exes
    .map(
      (e, i) =>
        `<option value="${i}">${escHtml(e.name)} · ${e.size_mb} MB${i === 0 ? " (recommended)" : ""}</option>`
    )
    .join("");
}

function addSteamMapping() {
  const g = steamGames[Number($("#asSteamGame").value)];
  const e = g && g.exes[Number($("#asSteamExe").value)];
  if (!e) {
    toast("Please select a game and .exe", "error");
    return;
  }
  const proc = e.name; // e.g. "TslGame.exe" — matching ignores case and .exe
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
      <input class="as-proc" value="${escHtml(m.process || "")}" placeholder="e.g. pubg or chrome.exe" maxlength="40" data-ipt="${i}">
      <select class="as-prof">${profOptions(m.profile)}</select>
      <button class="mini-btn as-del" title="Remove" data-del="${i}">✕</button>`;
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
      ? `<p class="hint">No mappings yet — with "Only switch on mapped programs" the profile otherwise won't switch automatically.</p>`
      : `<p class="hint">No mappings yet — without a mapping the default profile always applies.</p>`;
  }
}

async function saveAutoCfg() {
  if (!autoCfg) return;
  try {
    autoCfg = await invoke("autoswitch_set_config", { config: autoCfg });
    renderAutoSwitch();
    toast(`Auto-switch ${autoCfg.enabled ? "enabled" : "saved (disabled)"}`, "success");
  } catch (e) {
    toast(`Auto-switch: ${e}`, "error");
  }
}

// ---------- Advanced ----------
$("#backupBtn").addEventListener("click", async () => {
  if (!connected) { toast("No device connected", "error"); return; }
  loading(true, "Reading EEPROM…");
  try {
    backupData = await invoke("backup_eeprom");
    $("#downloadBtn").disabled = false;
    $("#restoreBtn").disabled = false;
    $("#backupInfo").textContent = `✓ Backup created: ${backupData.length} bytes (0x0600 – 0x0E00)`;
    toast("EEPROM backup created", "success");
  } catch (e) { toast(`Backup failed: ${e}`, "error"); }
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
  if (!confirm(`Really restore EEPROM from "${file.name}"? All profiles will be overwritten.`)) {
    e.target.value = "";
    return;
  }
  loading(true, "Restoring EEPROM…");
  try {
    const buf = await file.arrayBuffer();
    const data = Array.from(new Uint8Array(buf));
    try {
      await invoke("restore_eeprom", { data });
    } catch (err) {
      // Desktop backend gates full restores behind expert mode: ask once,
      // then enable it and retry (mirrors the UNVERIFIED_MODEL flow).
      if (!String(err).includes("Expert mode required")) throw err;
      if (!confirm("EEPROM restore overwrites all profiles. Enable expert mode and continue?")) {
        e.target.value = "";
        return;
      }
      await invoke("set_expert_writes", { enabled: true });
      await invoke("restore_eeprom", { data });
    }
    $("#backupInfo").textContent = `✓ Restore complete: ${data.length} bytes written`;
    toast("EEPROM restored", "success");
    await loadSettings();
  } catch (err) {
    toast(`Restore failed: ${err}`, "error");
  } finally {
    loading(false);
    e.target.value = "";
  }
});

$("#rawReadBtn").addEventListener("click", async () => {
  if (!connected) { toast("No device connected", "error"); return; }
  try {
    const addr = parseInt($("#rawAddr").value, 16);
    const len = Math.min(Number($("#rawLen").value), 24);
    if (isNaN(addr)) throw new Error("Invalid address");
    const data = await invoke("read_raw", { address: addr, length: len });
    const hex = data.map((b, i) => (i % 8 === 0 ? `\n0x${(addr + i).toString(16).padStart(4, "0").toUpperCase()}: ` : "") + b.toString(16).padStart(2, "0")).join(" ");
    $("#rawOutput").textContent = hex;
  } catch (err) { $("#rawOutput").textContent = `ERROR: ${err}`; }
});

// ---------- Live Status (Report 7, ~3 s) ----------
function handleStatus(st) {
  const prev = lastStatus;
  lastStatus = st;

  // Update battery, connection & profile chips immediately.
  renderBatteryLive(st);

  // Also update the system status panel (dashboard).
  const batt = $("#infoBattery");
  if (batt) batt.textContent = `${st.battery_percent} %`;
  const rf = $("#infoRfLink");
  if (rf) {
    rf.textContent =
      st.connection === 0
        ? st.rf_connected ? "2.4G connected" : "2.4G disconnected"
        : st.connection === 2
          ? "USB (wired)"
          : `0x${st.connection.toString(16)}`;
  }

  // Profile switch on the device (mouse button, auto-switch or external app):
  // adopt and reload even without a previous comparison state.
  if (
    connected &&
    st.active_profile >= 0 &&
    st.active_profile <= 7 &&
    st.active_profile !== currentProfile
  ) {
    currentProfile = st.active_profile;
    renderProfileLive();
    applyCurrentTheme();
    loadSettings(true);
    loadButtonMapping();
    return;
  }

  if (!settings) return;

  const dpiChanged =
    prev !== null && (prev.dpi_stage !== st.dpi_stage || prev.dpi_x !== st.dpi_x);

  if (dpiChanged) {
    // DPI change (button on the device) → immediate display without disturbing input.
    loadSettings(true);
  }
}

onDeviceStatus(handleStatus);
onActiveProfile((p) => {
  if (!connected || !p || p.profile == null) return;
  currentProfile = p.profile;
  renderProfileLive();
  applyCurrentTheme();
  loadSettings(true);
  loadButtonMapping();
  toast(`Auto-switch → ${profileLabel(p.profile)}`, "info");
});
onDeviceLost(() => {
  if (!connected) return;
  connected = false;
  lastStatus = null;
  updateConnectionUI();
  toast("Device disconnected — receiver removed or mouse turned off? The app will reconnect automatically.", "error");
});
// Backend reopened the handle after a disconnect (re-plug or mouse woke up):
// reconnect the UI and reload states.
onDeviceFound(() => {
  if (connected) return;
  connected = true;
  lastStatus = null;
  updateConnectionUI();
  toast("Device reconnected", "success");
  afterConnect();
});
onAutoSwitchFailed((p) => {
  if (!connected || !p) return;
  toast(
    `Auto-switch: profile ${p.profile != null ? p.profile + 1 : "?"} — ${p.reason || "write error"}. ` +
      "Mouse may be in sleep mode — move it and try again.",
    "error"
  );
});

// ---------- RGB charging dock (P5 PLUS / P6 PLUS) ----------
// The VT3 mouse itself has no RGB and the regular P5 has no USB control —
// this page is exclusively for the P5 PLUS / P6 PLUS charging dock
// (Telink_Base protocol; dock_* commands in main.rs and hid-web.js).
const DOCK_EFFECTS = [
  { id: 1, name: "Spectrum cycle", desc: "Rainbow cycles through the LEDs", fields: ["brightness", "speed"] },
  { id: 2, name: "Magic color", desc: "Automatically cycles through colors", fields: ["brightness"] },
  { id: 3, name: "Sparkles", desc: "Twinkling light points", fields: ["brightness", "speed", "color"] },
  { id: 4, name: "Solid breathe", desc: "Selected color breathes", fields: ["brightness", "speed", "color"] },
  { id: 5, name: "Solid constant", desc: "Fixed color, no animation", fields: ["brightness", "color"] },
  { id: 6, name: "Gradient", desc: "Two colors across LEDs 1–16", fields: ["brightness", "gradient"] },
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

// Web mode: only talk to the dock if access was already granted —
// no requestDevice prompt on a plain view switch.
async function webDockGranted() {
  try {
    const ds = await navigator.hid.getDevices();
    return ds.some((d) => d.vendorId === 0x24ae && (d.productId === 0x4827 || d.productId === 0x4825));
  } catch (_) {
    return false;
  }
}

// ask=true: show errors as a toast (manual "Find dock").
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
    if (ask) toast(`Dock not found: ${e.message || e}`, "error");
  }
}

function renderDockNotFound() {
  $("#dockBadge").textContent = "NOT FOUND";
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
  // Take device state into the UI values.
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
    toast(`Dock control failed: ${e.message || e}`, "error");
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
    toast(`Failed to toggle light: ${e.message || e}`, "error");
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

// ---------- Themes (per profile; follow the active profile automatically) ----------
// Config lives in the backend (theme.json, desktop) or localStorage (WebHID);
// palettes live in style.css / themes.js. See themes.js for the registry.
async function loadThemeConfig() {
  try {
    themeCfg = await invoke("theme_get_config");
  } catch (e) {
    themeCfg = { default_theme: "default", profiles: Array(8).fill("") };
  }
  applyCurrentTheme();
  renderThemes();
}

function applyCurrentTheme() {
  if (!themeCfg) return;
  const id = applyTheme(resolveThemeId(themeCfg, currentProfile));
  const badge = $("#themeActiveBadge");
  if (badge) badge.textContent = themeById(id)?.name ?? id;
  if (currentView === "dpi") drawDpiChart(); // canvas colors follow the theme
}

async function saveThemeConfig() {
  if (!themeCfg) return;
  try {
    themeCfg = await invoke("theme_set_config", { config: themeCfg });
  } catch (e) {
    toast(`Theme save failed: ${e}`, "error");
  }
  applyCurrentTheme();
  renderThemes();
}

function renderThemes() {
  const chips = $("#themeChips");
  const rows = $("#themeProfileRows");
  if (!chips || !rows) return;
  if (!themeCfg) {
    chips.innerHTML = `<span class="hint">Theme configuration unavailable.</span>`;
    rows.innerHTML = "";
    return;
  }
  chips.innerHTML = THEMES.map((t) => `
    <button class="theme-chip${t.id === themeCfg.default_theme ? " active" : ""}" data-theme-chip="${t.id}" title="${escHtml(t.desc)}">
      <span class="swatch"><i style="background:${t.swatch[0]}"></i><i style="background:${t.swatch[1]}"></i></span>${escHtml(t.name)}
    </button>`).join("");
  chips.querySelectorAll("[data-theme-chip]").forEach((btn) => {
    btn.addEventListener("click", async () => {
      if (btn.dataset.themeChip === themeCfg.default_theme) return;
      themeCfg.default_theme = btn.dataset.themeChip;
      await saveThemeConfig();
    });
  });
  rows.innerHTML = "";
  for (let i = 0; i < 8; i++) {
    const row = document.createElement("div");
    row.className = "theme-prof-row" + (i === currentProfile ? " current" : "");
    const cur = themeCfg.profiles?.[i] ?? "";
    row.innerHTML = `<span class="tp-name">${escHtml(profileLabel(i))}</span>`;
    const sel = document.createElement("select");
    sel.innerHTML =
      `<option value=""${cur === "" ? " selected" : ""}>Follow default</option>` +
      THEMES.map((t) => `<option value="${t.id}"${cur === t.id ? " selected" : ""}>${escHtml(t.name)}</option>`).join("");
    sel.addEventListener("change", async () => {
      themeCfg.profiles[i] = sel.value;
      await saveThemeConfig();
    });
    row.appendChild(sel);
    rows.appendChild(row);
  }
}

loadThemeConfig();

// ---------- Demo Mode ----------
$("#demoBtn").addEventListener("click", () => {
  connected = false;
  deviceInfo = {
    vid: "0x24AE", pid: "0x1412", firmware: "0x0105", serial: "2607-54L",
    manufacturer: "Rapoo", product: "Gaming Device (Demo)", connected: false,
    model: "VT3", model_id: "vt3", family: "nrf54l", verified: true, sensor: "PAW3398",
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
  $("#deviceChipText").textContent = "Demo mode (no device)";
  $("#connectionMini").classList.add("connected");
  $("#connectionMini .label").textContent = "Demo mode";
  renderSettings();
  renderProfileLive();
  renderBatteryLive({
    connection: 0, rf_connected: true, rf_rssi: 42,
    battery_percent: 87, active_profile: currentProfile, charging: false,
  });
  toast("Demo data loaded — no hardware access possible", "info");
});

// ---------- Init ----------
$("#modeLabel").textContent = isTauri ? "Desktop · A-HUB" : "Browser · WebHID";
updateConnectionUI();
renderProfileLive();
renderBatteryLive(null);
window.addEventListener("resize", () => { if (currentView === "dpi") drawDpiChart(); });

// ---------- Autostart (desktop mode only) ----------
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
        on ? "Autostart enabled — app starts at login" : "Autostart disabled",
        "info"
      );
    } catch (e) {
      toast(`Autostart failed: ${e}`, "error");
    }
  });
  // Mirror tray menu changes in the UI.
  onAutostartChanged((on) => { toggle.dataset.on = String(!!on); });
}

// ---------- Scroll speed (desktop mode, Windows hosts only) ----------
// The wheel speed is a Windows system parameter (SPI_SETWHEELSCROLLLINES),
// not a device register — same approach as the official AHUB 2.0. On other
// OSes there is no portable equivalent, so the panel stays hidden.
const isWindowsHost = /win/i.test(navigator.platform || "");
if (isTauri && isWindowsHost) {
  const panel = $("#wheelPanel");
  const slider = $("#wheelSlider");
  const valueBadge = $("#wheelValue");
  const modeBadge = $("#wheelModeValue");
  const modeButtons = $$("#wheelMode button");
  panel.hidden = false;

  // lines: -1 = one page per notch, otherwise 1..=100 lines per notch.
  function renderWheel(lines) {
    const mode = lines < 0 ? "page" : "line";
    modeButtons.forEach((b) => b.classList.toggle("active", b.dataset.mode === mode));
    modeBadge.textContent = mode === "page" ? "One page" : `${lines} lines`;
    if (mode === "line") slider.value = lines;
    slider.disabled = mode === "page";
    valueBadge.textContent = mode === "page" ? "—" : `${slider.value} lines`;
  }

  async function applyWheel(lines) {
    try {
      const applied = await invoke("wheel_speed_set", { lines });
      renderWheel(applied);
      toast(`Scroll speed: ${applied < 0 ? "one page" : `${applied} lines`}`, "info");
    } catch (e) {
      toast(`Scroll speed failed: ${e}`, "error");
    }
  }

  invoke("wheel_speed_get").then(renderWheel).catch(() => {});

  slider.addEventListener("input", () => {
    valueBadge.textContent = `${slider.value} lines`;
  });
  slider.addEventListener("change", () => applyWheel(Number(slider.value)));
  modeButtons.forEach((b) =>
    b.addEventListener("click", () => {
      if (b.dataset.mode === "page") applyWheel(-1);
      else applyWheel(Number(slider.value) || 3);
    })
  );
}

// ---------- Pointer speed (desktop mode, Windows hosts only) ----------
// Same family as the scroll speed: a Windows system parameter
// (SPI_SETMOUSESPEED, 1..20, default 10), not a device register — the
// official AHUB 2.0 exposes the same slider as "Windows Pointer Speed".
if (isTauri && isWindowsHost) {
  const panel = $("#pointerPanel");
  const slider = $("#pointerSlider");
  const valueBadge = $("#pointerValue");
  panel.hidden = false;

  const renderPointer = (speed) => {
    slider.value = speed;
    valueBadge.textContent = String(speed);
  };

  async function applyPointer(speed) {
    try {
      const applied = await invoke("pointer_speed_set", { speed });
      renderPointer(applied);
      toast(`Pointer speed: ${applied}`, "info");
    } catch (e) {
      toast(`Pointer speed failed: ${e}`, "error");
    }
  }

  invoke("pointer_speed_get").then(renderPointer).catch(() => {});

  slider.addEventListener("input", () => {
    valueBadge.textContent = slider.value;
  });
  slider.addEventListener("change", () => applyPointer(Number(slider.value)));
}

// ---------- App update (desktop mode only — GitHub Releases) ----------
// ---------- Update notifications (mouse firmware + app) ----------
// Two independent checks feed one notification: the mouse firmware (backend
// check_firmware_update) and the app itself (Tauri updater). Either one
// shows the dashboard banner and makes the tray icon blink.
let mouseUpdate = null; // {device_version, server_version, update_available} | null
let appUpdate = null; // updater update object | null
let currentAppVersion = null;

// Debug hook (dev builds only): run with VITE_FAKE_UPDATE=1 to preview the
// dashboard banner + tray blink without a real update being available.
// Never active in a normal build (the env var is unset -> false).
const DEBUG_FAKE_UPDATE = import.meta.env.VITE_FAKE_UPDATE === "1";
function applyDebugFakeUpdate() {
  mouseUpdate = { device_version: "1.45", server_version: "99.0", update_available: true };
  appUpdate = { version: "99.0.0" };
  currentAppVersion = "0.3.3";
  refreshUpdateNotification();
}

function refreshUpdateNotification() {
  const banner = $("#updateBanner");
  if (!banner) return;
  const parts = [];
  if (mouseUpdate && mouseUpdate.update_available) {
    parts.push(`Mouse firmware v${mouseUpdate.server_version} — you have v${mouseUpdate.device_version}`);
  }
  if (appUpdate) {
    const cur = currentAppVersion ? ` (you have v${currentAppVersion})` : "";
    parts.push(`App v${appUpdate.version}${cur}`);
  }
  const hasUpdate = parts.length > 0;
  if (hasUpdate) {
    $("#updateBannerTitle").textContent =
      parts.length > 1 ? "Updates available" : "Update available";
    $("#updateBannerDetail").textContent = parts.join("   ·   ");
    banner.hidden = false;
  } else {
    banner.hidden = true;
  }
  // Keep the tray in sync: blink while an update is pending.
  if (isTauri) invoke("set_update_blink", { active: hasUpdate }).catch(() => {});
}

async function checkMouseFirmware() {
  if (DEBUG_FAKE_UPDATE) {
    applyDebugFakeUpdate();
    return;
  }
  if (!isTauri || !connected) {
    mouseUpdate = null;
    refreshUpdateNotification();
    return;
  }
  try {
    mouseUpdate = await invoke("check_firmware_update");
  } catch (e) {
    // No device response or no network — stay quiet rather than nag.
    mouseUpdate = null;
    console.warn("Mouse firmware check failed:", e);
  }
  refreshUpdateNotification();
}

// Banner "View" button: jump to the Advanced view (app update panel).
const _updateBannerBtn = $("#updateBannerBtn");
if (_updateBannerBtn) {
  _updateBannerBtn.addEventListener("click", () => {
    const nav = document.querySelector('.nav-item[data-view="advanced"]');
    if (nav) nav.click();
  });
}

let pendingUpdate = null;

async function initUpdater() {
  const { check } = await import("@tauri-apps/plugin-updater");
  $("#updatePanel").hidden = false;

  const statusEl = $("#updateStatus");
  const checkBtn = $("#updateCheckBtn");
  const installBtn = $("#updateInstallBtn");
  const progress = $("#updateProgress");
  const progressFill = $("#updateProgressFill");
  const progressText = $("#updateProgressText");

  async function refreshVersion() {
    try {
      const v = await invoke("app_version");
      currentAppVersion = v;
      $("#appVersion").textContent = v;
      $("#updateVersion").textContent = `v${v}`;
    } catch (_) {
      /* keep placeholders */
    }
  }

  async function checkForUpdate(manual) {
    if (DEBUG_FAKE_UPDATE) {
      applyDebugFakeUpdate();
      return;
    }
    checkBtn.disabled = true;
    statusEl.textContent = "Checking…";
    try {
      const update = await check();
      if (update) {
        pendingUpdate = update;
        appUpdate = update;
        statusEl.textContent = `New version ${update.version} available`;
        installBtn.hidden = false;
        toast(`Update v${update.version} available — see Advanced → App Update`, "info");
      } else {
        pendingUpdate = null;
        appUpdate = null;
        installBtn.hidden = true;
        statusEl.textContent = "Up to date";
        if (manual) toast("No update — you are up to date", "success");
      }
    } catch (e) {
      statusEl.textContent = `Check failed: ${e}`;
      if (manual) toast(`Update check failed: ${e}`, "error");
    } finally {
      checkBtn.disabled = false;
      refreshUpdateNotification();
    }
  }

  async function installUpdate() {
    if (!pendingUpdate) return;
    installBtn.disabled = true;
    checkBtn.disabled = true;
    progress.hidden = false;
    progressFill.style.width = "0%";
    let downloaded = 0;
    let total = 0;
    try {
      await pendingUpdate.downloadAndInstall((event) => {
        switch (event.event) {
          case "Started":
            total = event.data.contentLength || 0;
            progressText.textContent = "Downloading…";
            break;
          case "Progress":
            downloaded += event.data.chunkLength;
            if (total > 0) {
              const pct = Math.min(100, Math.round((downloaded / total) * 100));
              progressFill.style.width = `${pct}%`;
              progressText.textContent = `${pct} % · ${(downloaded / 1e6).toFixed(1)} / ${(total / 1e6).toFixed(1)} MB`;
            }
            break;
          case "Finished":
            progressFill.style.width = "100%";
            progressText.textContent = "Download finished — installing…";
            break;
        }
      });
      // The app exits here; the platform installer (or the new AppImage
      // binary on Linux) takes over.
    } catch (e) {
      progressText.textContent = `Install failed: ${e}`;
      installBtn.disabled = false;
      checkBtn.disabled = false;
    }
  }

  checkBtn.addEventListener("click", () => checkForUpdate(true));
  installBtn.addEventListener("click", installUpdate);
  await refreshVersion();
  // Silent startup check, delayed so it never competes with device connect.
  setTimeout(() => checkForUpdate(false), 4000);
}

if (DEBUG_FAKE_UPDATE) applyDebugFakeUpdate();
if (isTauri) {
  initUpdater().catch((e) => console.error("updater init failed", e));
} else {
  // Browser mode: no updater, but the sidebar shows the build version
  // (Vite define __APP_VERSION__ <- package.json, served by hid-web.js).
  invoke("app_version")
    .then((v) => { $("#appVersion").textContent = v; })
    .catch(() => { $("#appVersion").textContent = "—"; });
}

// ---------- CPU: pause endless animations while the window is
// invisible (minimized/hidden) — saves renderer and compositor
// load in WebView2. ----------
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
    // No device — manual connect remains possible
  }
});
