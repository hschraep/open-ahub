// WebHID fallback – November 2026:Chrome/Edge. Spiegelt die Tauri-Commands.
const VID = 0x24ae;
const PID = 0x1412;
const REPORT_OUT = 0x06;
const REPORT_FEAT = 0x08;
const CMD_READ = 0xa4;
const CMD_WRITE = 0xa5;
const CONN = 0xa5;
const PROFILE_BASE = 0x0600;
const PROFILE_STEP = 0x0400;

let device = null;
let outCollection = null;
let featCollection = null;
let attachedDevice = null;

const OFF = {
  POLLING: 640, SCAN: 641, LOD: 644, MOTION: 645, DPI_X: 648,
  DPI_ENABLE: 662, DPI_ACTIVE: 664, DEB_PRESS: 704, DEB_REL: 705,
  SLEEP: 706, FLAGS: 707, ANGLE: 708, GLASS: 709, DPI_Y: 712,
  RF_STRATEGY: 728, LOW_BATT: 729, SENSOR_MODE: 732, RF_PROTOCOL: 96,
};

// Key map: 15 slots per profile, 4 bytes each; names 16 B at base+1004;
// active profile pointer at 0x010C (bank 0x01, addr 0x0C; addr32 = bank<<8|addr);
// status report ID 7.
const KEY_SLOTS = [0, 4, 8, 12, 16, 20, 24, 28, 32, 36, 40, 44, 48, 52, 56];
const NAME_OFFSET = 1004;
const CURRENT_PROFILE_ADDR = 0x010C;
const STATUS_REPORT_ID = 7;

const POLL_CODES = { 8: 125, 4: 250, 2: 500, 1: 1000, 132: 2000, 130: 4000, 129: 8000 };
const HZ_CODES = Object.fromEntries(Object.entries(POLL_CODES).map(([c, h]) => [h, Number(c)]));
const SCAN_HZ = { 0: 125, 1: 250, 2: 500, 3: 1000, 4: 2000, 5: 4000, 6: 8000 };
const MODES = ["office", "balanced", "firepower", "hyperCore", "competitive", "frenzy"];

const sleep = (ms) => new Promise((r) => setTimeout(r, ms));
const base = (p) => PROFILE_BASE + p * PROFILE_STEP;

async function ensureOpen() {
  if (device && device.opened) return;
  let devices = await navigator.hid.getDevices();
  devices = devices.filter((d) => d.vendorId === VID && d.productId === PID);
  if (!devices.length) {
    devices = await navigator.hid.requestDevice({
      filters: [{ vendorId: VID, productId: PID }],
    });
  }
  if (!devices.length) throw new Error("Kein VT3 Gen-2 gefunden");
  device = devices[0];
  await device.open();

  for (const c of device.collections) {
    if (c.usagePage !== 0xff00) continue;
    if (c.usage === 0x0e && c.outputReports?.some((r) => r.reportId === REPORT_OUT)) outCollection = c;
    if (c.usage === 0x0f && c.featureReports?.some((r) => r.reportId === REPORT_FEAT)) featCollection = c;
  }
  if (!outCollection || !featCollection) throw new Error("HID-Collections nicht gefunden");

  if (device !== attachedDevice) {
    attachedDevice = device;
    device.addEventListener("inputreport", onInputReport);
    device.addEventListener("disconnect", onDisconnect);
  }
}

// ---------------------------------------------------------------------------
// Live status (report ID 7, ~3 s heartbeat)
// ---------------------------------------------------------------------------
const statusListeners = new Set();
const lostListeners = new Set();

function parseStatus(d) {
  if (d.length < 18) return null;
  return {
    connection: d[0] & 0x0f,
    dpi_stage: d[1],
    dpi_x: d[2] | (d[3] << 8),
    dpi_y: d[4] | (d[5] << 8),
    battery_percent: d[7],
    rf_connected: (d[17] & 0x80) !== 0,
    rf_rssi: d[17] & 0x7f,
    polling_code: d[10],
    active_profile: d[11],
    sensor_mode: d[16],
  };
}

function onInputReport(e) {
  if (e.reportId !== STATUS_REPORT_ID) return;
  const st = parseStatus(new Uint8Array(e.data));
  if (st) statusListeners.forEach((cb) => { try { cb(st); } catch { /* ignore */ } });
}

function onDisconnect() {
  lostListeners.forEach((cb) => { try { cb(); } catch { /* ignore */ } });
}

export function registerStatusListener(cb) {
  statusListeners.add(cb);
  return () => statusListeners.delete(cb);
}

export function registerLostListener(cb) {
  lostListeners.add(cb);
  return () => lostListeners.delete(cb);
}

async function sendCommand(cmd, addr, data) {
  await ensureOpen();
  const packet = new Uint8Array(32);
  packet[0] = CONN;
  packet[1] = cmd;
  packet[2] = data.length;
  packet[3] = addr & 0xff;
  packet[4] = (addr >> 8) & 0xff;
  packet[5] = (addr >> 16) & 0xff;
  packet[6] = (addr >> 24) & 0xff;
  packet.set(data.slice(0, 25), 7);
  await device.sendReport(REPORT_OUT, packet);

  for (let i = 0; i < 30; i++) {
    const view = await device.receiveFeatureReport(REPORT_FEAT);
    const buf = new Uint8Array(view.buffer, view.byteOffset, view.byteLength);
    if (buf.length < 4) { await sleep(10); continue; }
    // WebHID returns report data without the ID: ACK at 0, echo 1..3, payload 4..
    if (buf[0] === 0x01) return Array.from(buf.slice(4, 4 + data.length));
    if (buf[0] === 0x02) { await sleep(15); continue; }
    await sleep(5);
  }
  throw new Error("ACK timeout");
}

async function readEeprom(addr, len) { return sendCommand(CMD_READ, addr, new Uint8Array(len)); }

async function writeEeprom(addr, data) {
  await sendCommand(CMD_WRITE, addr, data);
  const verify = await readEeprom(addr, data.length);
  if (verify.join(",") !== Array.from(data).join(",")) {
    throw new Error(`Verify fehlgeschlagen bei 0x${addr.toString(16)}`);
  }
}

function u16(bytes, i) { return bytes[i] | (bytes[i + 1] << 8); }
function allowedModes(code) {
  if (code === 8 || code === 4) return [1, 0];
  if (code === 2) return [2, 1, 0];
  if (code === 1) return [5, 4, 3, 2, 1];
  if (code === 132) return [5, 4, 3, 2];
  if (code === 130 || code === 129) return [5, 4, 3];
  return [];
}

// ---------------------------------------------------------------------------
// Key mapping (official keyAttr format, 4 bytes)
// Typ-System (offizieller AHUB-Webdriver VTNrf54LKeys, geräteseitig verifiziert):
//   0 = Einzelne Tastaturtaste [00 00 <HID-Usage> 00] (F5 = 0x3E)
//   2 = Tastenkombination      [02 <code1> <Mod-Bits> <code2>] (Bit i = Mod 0xE0+i)
//   3 = Maustaste(n)           4 = Medientaste (16-Bit BE)   5 = Makro
//   7 = deaktivieren           8 = DPI                      11/12/255 = Rad
//   FF FF FF FF = leer
// ---------------------------------------------------------------------------
function decodeKey(index, raw) {
  const dto = {
    index, raw, kind: "unknown",
    mouse_mask: null, double: null, dpi_code: null,
    kb_code: null, kb_code1: null, kb_code2: null, kb_modifiers: null, media_code: null,
  };
  if (raw.length === 4 && raw.every((b) => b === 0xff)) {
    dto.kind = "clear";
    return dto;
  }
  switch (raw[0]) {
    case 0: dto.kind = "keyboard"; dto.kb_code = raw[2]; break;
    case 2:
      dto.kind = "combined";
      dto.kb_code1 = raw[1]; dto.kb_modifiers = raw[2]; dto.kb_code2 = raw[3];
      break;
    case 3: dto.kind = "mouse"; dto.mouse_mask = raw[2]; dto.double = (raw[1] & 1) === 1; break;
    case 4: dto.kind = "media"; dto.media_code = (raw[2] << 8) | raw[3]; break;
    case 5: dto.kind = "macro"; break;
    case 7: dto.kind = "disable"; break;
    case 8: dto.kind = "dpi"; dto.dpi_code = raw[2]; break;
    case 11: case 12: case 255: dto.kind = "wheel"; break;
    default: break;
  }
  return dto;
}

function encodeKey(action) {
  // Web-Modus: Actions können verschachtelt ({kind, data:{…}}, wie serde im
  // Desktop-Backend) oder flach ({kind, mask, …}) ankommen — beides stützen.
  const a = action.data ?? action;
  switch (action.kind) {
    case "mouse": return [3, a.double ? 1 : 0, a.mask & 0x1f, 0];
    case "dpi": return [8, 0, a.code, 0];
    case "keyboard": return [0, 0, a.code & 0xff, 0];
    case "combined": return [2, a.code & 0xff, a.modifiers & 0xff, a.code2 ? a.code2 & 0xff : 0];
    case "media": return [4, 0, (a.code >> 8) & 0xff, a.code & 0xff];
    case "disable": return [7, 0, 0, 0];
    case "clear": return [0xff, 0xff, 0xff, 0xff];
    case "raw": return [...(a.data ?? a)];
    default: throw new Error(`Unbekannte Aktion: ${action.kind}`);
  }
}

async function readButtons(profile) {
  const b = base(profile);
  const keys = [];
  for (let i = 0; i < KEY_SLOTS.length; i++) {
    const raw = await readEeprom(b + KEY_SLOTS[i], 4);
    keys.push(decodeKey(i, raw));
  }
  return keys;
}

async function writeButton(profile, slot, action) {
  if (slot < 0 || slot >= KEY_SLOTS.length) throw new Error("Slot muss 0-14 sein");
  const addr = base(profile) + KEY_SLOTS[slot];
  const data = encodeKey(action);
  await writeEeprom(addr, data);
  const raw = await readEeprom(addr, 4);
  return decodeKey(slot, raw);
}

function decodeName(raw) {
  if (!raw.length || raw[0] === 0xff || raw[0] === 0) return "";
  const end = raw.indexOf(0);
  return new TextDecoder().decode(new Uint8Array(raw.slice(0, end === -1 ? raw.length : end)));
}

async function getProfileNames() {
  const names = [];
  for (let i = 0; i < 8; i++) {
    names.push(decodeName(await readEeprom(base(i) + NAME_OFFSET, 16)));
  }
  return names;
}

async function setProfileName(index, name) {
  if (index < 0 || index > 7) throw new Error("Index muss 0-7 sein");
  const bytes = new TextEncoder().encode(name);
  if (bytes.length > 16) throw new Error("Name zu lang (max. 16 Bytes)");
  const buf = new Uint8Array(16);
  buf.set(bytes);
  await writeEeprom(base(index) + NAME_OFFSET, buf);
  return decodeName(await readEeprom(base(index) + NAME_OFFSET, 16));
}

async function getCurrentProfile() {
  return (await readEeprom(CURRENT_PROFILE_ADDR, 1))[0];
}

async function setCurrentProfile(p) {
  if (p < 0 || p > 7) throw new Error("Index muss 0-7 sein");
  // Pointer-Register 0x010C (Bank 0x01, Addr 0x0C): 1-Byte-Write schaltet die
  // aktive Profil-Gruppe sofort. Verifikation über den Live-Status-Report.
  await sendCommand(CMD_WRITE, CURRENT_PROFILE_ADDR, [p]);
  return await new Promise((resolve, reject) => {
    const t0 = Date.now();
    const un = registerStatusListener((st) => {
      if (st.active_profile === p) {
        cleanup();
        resolve(p);
      } else if (Date.now() - t0 > 5000) {
        cleanup();
        reject(new Error("Profil-Wechsel nicht bestätigt (Maus evtl. im Sleep)"));
      }
    });
    const iv = setInterval(() => {
      if (Date.now() - t0 > 5000) {
        cleanup();
        reject(new Error("Profil-Wechsel nicht bestätigt (Maus evtl. im Sleep)"));
      }
    }, 250);
    function cleanup() {
      un();
      clearInterval(iv);
    }
  });
}

async function readSettings(profile) {
  const b = base(profile);
  const perf = await readEeprom(b + OFF.POLLING, 8);
  const sensor = await readEeprom(b + OFF.LOD, 4);
  const dpiRaw = await readEeprom(b + OFF.DPI_X, 16);
  const activeRaw = await readEeprom(b + OFF.DPI_ACTIVE, 2);
  const timing = await readEeprom(b + OFF.DEB_PRESS, 8);
  const extra = await readEeprom(b + OFF.RF_STRATEGY, 4);
  const dpiYRaw = await readEeprom(b + OFF.DPI_Y, 16);
  const global = await readEeprom(OFF.RF_PROTOCOL, 4);
  const modeRaw = await readEeprom(b + OFF.SENSOR_MODE, 7);

  const code = perf[0];
  const hz = POLL_CODES[code] ?? 0;
  const slot = ({ 125: 0, 250: 1, 500: 2, 1000: 3, 2000: 4, 4000: 5, 8000: 6 })[hz] ?? 3;
  const modeIdx = modeRaw[slot] ?? 1;
  const dpiX = Array.from({ length: 7 }, (_, i) => u16(dpiRaw, i * 2));
  const dpiY = Array.from({ length: 7 }, (_, i) => u16(dpiYRaw, i * 2));

  return {
    profile, polling_hz: hz, polling_code: code,
    scan_index: perf[1], scan_hz: SCAN_HZ[perf[1]] ?? 0,
    lod_index: sensor[0], lod_mm: sensor[0] ? 0.6 + sensor[0] * 0.1 : 0,
    motion_sync: sensor[1] === 1, dpi_x: dpiX, dpi_y: dpiY,
    dpi_count: dpiX.filter((d) => d > 0 && d !== 0xffff).length,
    active_stage: activeRaw[0],
    debounce_press: timing[0], debounce_release: timing[1], sleep_minutes: timing[2],
    sensor_angle: (timing[4] << 24) >> 24,
    linear_correction: (timing[3] & 1) !== 0, ripple_correction: (timing[3] & 2) !== 0,
    glass_mode: timing[5] === 1, rf_strategy: extra[0], low_battery_led: extra[1] === 1,
    rf_protocol: global[0], sensor_mode: MODES[modeIdx] ?? null,
    allowed_sensor_modes: allowedModes(code).map((i) => MODES[i]),
  };
}

async function applySetting(profile, val) {
  const b = base(profile);
  const cur = await readSettings(profile);
  switch (val.key) {
    case "PollingHz": {
      const c = HZ_CODES[val.value];
      if (!c) throw new Error("Ungültige Polling-Rate");
      await writeEeprom(b + OFF.POLLING, [c]); break;
    }
    case "ScanIndex":
      if (val.value < 3 || val.value > 6) throw new Error("Index 3..6");
      await writeEeprom(b + OFF.SCAN, [val.value]); break;
    case "LodIndex":
      if (val.value < 1 || val.value > 11) throw new Error("Index 1..11");
      await writeEeprom(b + OFF.LOD, [val.value]); break;
    case "MotionSync": await writeEeprom(b + OFF.MOTION, [val.value ? 1 : 0]); break;
    case "DpiStages": {
      const stages = val.value;
      if (stages.length !== 7 || stages.some((d) => d > 26000)) throw new Error("Ungültige DPI-Stufen");
      const x = [], y = [];
      stages.forEach((d) => { x.push(d & 0xff, (d >> 8) & 0xff); y.push(d & 0xff, (d >> 8) & 0xff); });
      await writeEeprom(b + OFF.DPI_X, x);
      await writeEeprom(b + OFF.DPI_Y, y);
      await writeEeprom(b + OFF.DPI_ENABLE, [stages.filter((d) => d > 0).length - 1]);
      break;
    }
    case "ActiveStage": await writeEeprom(b + OFF.DPI_ACTIVE, [val.value, 0, 0, 0]); break;
    case "DebouncePress": await writeEeprom(b + OFF.DEB_PRESS, [val.value]); break;
    case "DebounceRelease": await writeEeprom(b + OFF.DEB_REL, [val.value]); break;
    case "SleepMinutes": await writeEeprom(b + OFF.SLEEP, [val.value]); break;
    case "SensorAngle": await writeEeprom(b + OFF.ANGLE, [val.value & 0xff]); break;
    case "LinearCorrection": {
      const f = (cur.linear_correction ? 1 : 0) | (cur.ripple_correction ? 2 : 0);
      await writeEeprom(b + OFF.FLAGS, [val.value ? f | 1 : f & ~1]); break;
    }
    case "RippleCorrection": {
      const f = (cur.linear_correction ? 1 : 0) | (cur.ripple_correction ? 2 : 0);
      await writeEeprom(b + OFF.FLAGS, [val.value ? f | 2 : f & ~2]); break;
    }
    case "GlassMode": await writeEeprom(b + OFF.GLASS, [val.value ? 1 : 0]); break;
    case "RfStrategy": await writeEeprom(b + OFF.RF_STRATEGY, [val.value]); break;
    case "LowBatteryLed": await writeEeprom(b + OFF.LOW_BATT, [val.value ? 1 : 0]); break;
    case "RfProtocol": await writeEeprom(OFF.RF_PROTOCOL, [val.value]); break;
    case "SensorMode": {
      const idx = MODES.findIndex((m) => m.toLowerCase() === String(val.value).toLowerCase());
      if (idx < 0 || !allowedModes(cur.polling_code).includes(idx)) throw new Error("Modus nicht erlaubt");
      const modes = await readEeprom(b + OFF.SENSOR_MODE, 7);
      const slot = ({ 125: 0, 250: 1, 500: 2, 1000: 3, 2000: 4, 4000: 5, 8000: 6 })[cur.polling_hz] ?? 3;
      modes[slot] = idx;
      await writeEeprom(b + OFF.SENSOR_MODE, modes); break;
    }
    default: throw new Error(`Unbekannter Key: ${val.key}`);
  }
}

async function backup() {
  const dump = [];
  for (let a = 0x0600; a < 0x0e00; a += 16) {
    dump.push(...await readEeprom(a, 16));
  }
  return dump;
}

async function restore(data) {
  if (data.length !== 0x0800) throw new Error("Falsche Backup-Größe");
  for (let i = 0; i < data.length; i += 16) {
    await writeEeprom(0x0600 + i, data.slice(i, i + 16));
  }
}

// ---------------------------------------------------------------------------
// RGB-Ladedock (P5 PLUS / P6 PLUS) — Telink_Base-Protokoll, Spiegel zu
// src-tauri/src/dock.rs. Output-Report 0xBA [opcode, args...]; Antwort =
// Feature-Report 0x08 (WebHID ohne Report-ID → [ACK, payload...], ACK 2 = Busy).
// ---------------------------------------------------------------------------
const DOCK_PIDS = [0x4827, 0x4825];
const DOCK_REPORT_OUT = 0xba;
const DOCK_REPORT_FEAT = 0x08;
const DOCK_OK = 0x01;
const DOCK_BUSY = 0x02;

let dockDevice = null;

async function ensureDockOpen() {
  if (dockDevice?.opened) return;
  let devices = await navigator.hid.getDevices();
  devices = devices.filter((d) => d.vendorId === VID && DOCK_PIDS.includes(d.productId));
  if (!devices.length) {
    devices = await navigator.hid.requestDevice({
      filters: DOCK_PIDS.map((pid) => ({ vendorId: VID, productId: pid })),
    });
  }
  if (!devices.length) throw new Error("Kein Rapoo RGB-Ladedock gefunden (P5 PLUS/P6 PLUS)");
  dockDevice = devices[0];
  await dockDevice.open();
}

async function dockCommand(op, args = []) {
  await ensureDockOpen();
  await dockDevice.sendReport(DOCK_REPORT_OUT, new Uint8Array([op, ...args]));
  for (let i = 0; i < 30; i++) {
    const view = await dockDevice.receiveFeatureReport(DOCK_REPORT_FEAT);
    const buf = new Uint8Array(view.buffer, view.byteOffset, view.byteLength);
    if (buf.length < 2) { await sleep(10); continue; }
    if (buf[0] === DOCK_OK) return Array.from(buf.slice(1));
    if (buf[0] === DOCK_BUSY) { await sleep(15); continue; }
    await sleep(5);
  }
  throw new Error("Dock ACK timeout");
}

async function dockStatus() {
  await ensureDockOpen();
  const fw = await dockCommand(0xa1);
  const firmware = fw.length >= 5
    ? `${fw[4]}.${fw[3]}.${fw[2]}.${fw[1]}`
    : fw.map((b) => b.toString(16).padStart(2, "0")).join(" ");
  const cur = await dockCommand(0xc3);
  if (cur.length < 3) throw new Error("Dock-Antwort 0xC3 zu kurz");
  const mode = cur[1];
  const light_on = cur[3] === 1;
  let brightness = 0, speed = 0, r = 0, g = 0, b = 0, r2 = 0, g2 = 0, b2 = 0;
  if (mode === 6) {
    const g0 = await dockCommand(0xc5, [6, 0]);
    const g15 = await dockCommand(0xc5, [6, 15]);
    if (g0.length < 5 || g15.length < 3) throw new Error("Dock-Antwort 0xC5 zu kurz");
    brightness = g0[4]; r = g0[1]; g = g0[2]; b = g0[3];
    r2 = g15[1]; g2 = g15[2]; b2 = g15[3];
  } else {
    const p = await dockCommand(0xc1, [mode]);
    if (p.length < 6) throw new Error("Dock-Antwort 0xC1 zu kurz");
    brightness = p[2]; speed = p[3]; r = p[4]; g = p[5]; b = p[6];
  }
  const pid = dockDevice.productId;
  return {
    connected: true,
    pid: "0x" + pid.toString(16).toUpperCase().padStart(4, "0"),
    model: pid === 0x4827 ? "P5 PLUS" : "P6 PLUS",
    firmware, light_on, mode, brightness, speed, r, g, b, r2, g2, b2,
  };
}

function dockValidateMode(mode) {
  if (mode < 1 || mode > 6) throw new Error(`Ungültiger Effekt-Modus ${mode} (erlaubt 1-6)`);
}

export async function invoke(cmd, args = {}) {
  switch (cmd) {
    case "connect_device":
      await ensureOpen();
      return {
        vid: "0x24AE", pid: "0x1412", firmware: "0x0105",
        serial: device.serialNumber ?? "unbekannt",
        manufacturer: device.manufacturerName ?? "Rapoo",
        product: device.productName ?? "Rapoo Gaming Device",
        connected: true,
      };
    case "disconnect_device":
      if (device?.opened) await device.close();
      device = null; outCollection = null; featCollection = null;
      return null;
    case "get_device_info":
      if (!device) throw new Error("Kein Gerät verbunden");
      return { vid: "0x24AE", pid: "0x1412", firmware: "0x0105", serial: device.serialNumber ?? "", manufacturer: "Rapoo", product: device.productName ?? "", connected: true };
    case "read_all_settings": return readSettings(args.profile);
    case "set_setting": await applySetting(args.profile, args.value); return readSettings(args.profile);
    case "backup_eeprom": return backup();
    case "restore_eeprom": return restore(args.data);
    case "read_raw": return readEeprom(args.address, Math.min(args.length, 24));
    case "write_raw": await writeEeprom(args.address, args.data); return readEeprom(args.address, args.data.length);
    case "read_buttons": return readButtons(args.profile);
    case "write_button": return writeButton(args.profile, args.slot, args.action);
    case "get_profile_names": return getProfileNames();
    case "set_profile_name": return setProfileName(args.index, args.name);
    case "get_current_profile": return getCurrentProfile();
    case "set_current_profile": return setCurrentProfile(args.profile);
    case "autoswitch_get_config": throw new Error("Auto-Switch ist nur im Desktop-Modus verfügbar");
    case "autoswitch_set_config": throw new Error("Auto-Switch ist nur im Desktop-Modus verfügbar");
    case "dock_status": return dockStatus();
    case "dock_apply_effect": {
      dockValidateMode(args.mode);
      await dockCommand(0xc0, [args.mode, args.brightness, args.speed, args.r, args.g, args.b]);
      await dockCommand(0xc2, [args.mode]);
      return null;
    }
    case "dock_set_power":
      await dockCommand(0xd0, [args.on ? 1 : 0]);
      return null;
    case "dock_set_gradient": {
      dockValidateMode(args.mode);
      await dockCommand(0xc4, [args.mode, 0, args.r1, args.g1, args.b1, args.brightness]);
      await dockCommand(0xc4, [args.mode, 15, args.r2, args.g2, args.b2, args.brightness]);
      await dockCommand(0xc2, [args.mode]);
      return null;
    }
    default: throw new Error(`Unbekannter Command: ${cmd}`);
  }
}
