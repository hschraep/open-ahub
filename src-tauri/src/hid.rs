use hidapi::{DeviceInfo, HidApi, HidDevice};
use serde::{Deserialize, Serialize};

use crate::hidtopo::{find_on_page, find_with_collection};
use crate::models;

pub const VID: u16 = 0x24AE;
/// VT3 Gen-2 wireless PID — reference model only. The actual device filter
/// uses models::supported_pids() (all PIDs from device-models.json).
#[allow(dead_code)]
pub const PID: u16 = 0x1412;

const REPORT_OUT: u8 = 0x06;
const REPORT_FEAT: u8 = 0x08;
const CMD_READ: u8 = 0xA4;
const CMD_WRITE: u8 = 0xA5;
const CONN_WIRELESS: u8 = 0xA5;
/// MCU firmware version query (0xA3, arg 1 = Nordic main MCU).
const FW_VERSION_CMD: u8 = 0xA3;

const USAGE_OUT: u16 = 0x000E;
const USAGE_FEAT: u16 = 0x000F;

pub const PROFILE_BASE: u32 = 0x0600;
pub const PROFILE_STEP: u32 = 0x0400;

// Offsets relative to profile base
pub const OFF_POLLING: u32 = 640;
pub const OFF_SCAN_RATE: u32 = 641;
pub const OFF_LOD: u32 = 644;
pub const OFF_MOTION_SYNC: u32 = 645;
pub const OFF_DPI_X: u32 = 648;
pub const OFF_DPI_ENABLE: u32 = 662;
pub const OFF_DPI_ACTIVE: u32 = 664;
pub const OFF_DEBOUNCE_PRESS: u32 = 704;
pub const OFF_DEBOUNCE_RELEASE: u32 = 705;
pub const OFF_SLEEP: u32 = 706;
pub const OFF_FLAGS: u32 = 707;
pub const OFF_ANGLE: u32 = 708;
pub const OFF_GLASS: u32 = 709;
pub const OFF_DPI_Y: u32 = 712;
pub const OFF_RF_STRATEGY: u32 = 728;
pub const OFF_LOW_BATT_LED: u32 = 729;
pub const OFF_SENSOR_MODE: u32 = 732;

// Global offsets
pub const OFF_RF_PROTOCOL: u32 = 96;

// Button/key map: 15 slots per profile, 4 bytes each (official AHUB_WEB table).
pub const KEY_SLOTS: [u32; 15] = [0, 4, 8, 12, 16, 20, 24, 28, 32, 36, 40, 44, 48, 52, 56];
// Official slot names (reference; the UI uses German labels).
#[allow(dead_code)]
pub const KEY_SLOT_NAMES: [&str; 15] = [
    "MOUSE_LEFT", "MOUSE_MID", "MOUSE_RIGHT", "MOUSE_CPIADD", "MOUSE_CPIREDUCE",
    "MOUSE_FORWARD", "MOUSE_BACK", "KEY_28", "KEY_32",
    "MOUSE_ROLLFORWARD", "MOUSE_ROLLBACK", "MOUSE_ROLLRIGHT", "MOUSE_ROLLLEFT",
    "MOUSE_BOTTOM", "MOUSE_BLE",
];
// Profile names: 16 bytes at profile base + 1004 (CONFIG_NAME), 0-terminated.
pub const NAME_OFFSET: u32 = 1004;
// Active profile pointer: bank 0x01, address 0x0C -> 32-bit address 0x010C
// (frame layout: addr32 = bank << 8 | addr; cf. Thirt927/rapoo-vt3s-autoswitch).
// A 1-byte write [idx] switches the active profile group immediately.
// Address 12 (0x000C) is bank 0x00 (COMM bank): writes there are ACKed
// but ignored (verified live on 09.12.2026).
pub const CURRENT_PROFILE_ADDR: u32 = 0x010C;
// Status reports (ID 7) arrive on the system collection (usage page 0xFF00, usage 0x02).
pub const STATUS_USAGE: u16 = 0x0002;

// ---- Key/Button mapping (official AHUB_WEB keyAttr format, 4 bytes LE) ----
// Type system (verified on device 09.12.2026, source: official
// AHUB web driver VTNrf54LKeys):
//   0 = single keyboard key   [00 00 <HID-Usage> 00]  (F5 = 0x3E)
//   1 = empty
//   2 = key combination       [02 <code1> <mod-bits> <code2>] (bit i = mod 0xE0+i)
//   3 = mouse button(s)       [03 <double-click> <bitmask L/R/M/Back/Fwd> 00]
//   4 = media key             [04 00 <code hi> <code lo>] (16-bit, big-endian)
//   5 = macro                 [05 00 <index> 00]
//   7 = disable key           [07 00 00 00]
//   8 = DPI                   [08 00 <stage> 00]
//   9 = sniping               [09 <fireType> <type> 00]
//   10 = DIY                  [0A 00 <type> 00]
//   11/12/255 = wheel, 13 = 3-code combo (bytes 1-3 = three codes)
//   FF FF FF FF = empty/clear
#[derive(Debug, Clone, Serialize)]
pub struct KeyDto {
    pub index: u8,
    pub raw: [u8; 4],
    /// keyboard | combined | media | disable | mouse | dpi | macro | wheel |
    /// clear | empty | sniping | diy | combo3 | unknown
    pub kind: String,
    pub mouse_mask: Option<u8>,
    pub double: Option<bool>,
    pub dpi_code: Option<u8>,
    /// Type 0: single keyboard key (HID usage, e.g. F5 = 0x3E)
    pub kb_code: Option<u8>,
    /// Type 2: combination — first key (HID usage)
    pub kb_code1: Option<u8>,
    /// Type 2: combination — second key (usually 0)
    pub kb_code2: Option<u8>,
    /// Type 2: modifier bitfield (bit i = modifier HID 0xE0+i, bit 0 = left Ctrl)
    pub kb_modifiers: Option<u8>,
    /// Type 4: media key (16-bit code)
    pub media_code: Option<u16>,
    /// Type 5: macro slot index (0-11, global macro area)
    pub macro_index: Option<u8>,
    /// Type 9: sniping fire type (raw[1])
    pub snipe_fire_type: Option<u8>,
    /// Type 9: sniping type (raw[2])
    pub snipe_type: Option<u8>,
    /// Type 10: DIY type (raw[2])
    pub diy_type: Option<u8>,
    /// Type 13: three-code combo (raw[1..4])
    pub combo3: Option<[u8; 3]>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(tag = "kind", content = "data", rename_all = "lowercase")]
pub enum KeyAction {
    /// type 3: mouse button bitmask (bit0=L, bit1=R, bit2=M, bit3=Back, bit4=Fwd), byte1 = double-click
    Mouse { mask: u8, double: Option<bool> },
    /// type 8: DPI (5 = up, 6 = down)
    Dpi { code: u8 },
    /// type 0: single keyboard key (HID usage, e.g. F5 = 0x3E)
    Keyboard { code: u8 },
    /// type 2: modifier + key (modifiers: bit i = HID usage 0xE0+i, bit 0 = left Ctrl)
    Combined { code: u8, modifiers: u8, code2: Option<u8> },
    /// type 4: media key (16-bit code, big-endian in wire format)
    Media { code: u16 },
    /// type 7: disable key
    Disable,
    /// type 5: macro (index into the 12 global macro slots)
    Macro { index: u8 },
    /// FF FF FF FF
    Clear,
    /// passthrough of raw 4 bytes
    Raw([u8; 4]),
}

pub fn decode_key(index: u8, raw: [u8; 4]) -> KeyDto {
    let mut dto = KeyDto {
        index,
        raw,
        kind: "unknown".into(),
        mouse_mask: None,
        double: None,
        dpi_code: None,
        kb_code: None,
        kb_code1: None,
        kb_code2: None,
        kb_modifiers: None,
        media_code: None,
        macro_index: None,
        snipe_fire_type: None,
        snipe_type: None,
        diy_type: None,
        combo3: None,
    };
    if raw == [0xFF, 0xFF, 0xFF, 0xFF] {
        dto.kind = "clear".into();
        return dto;
    }
    match raw[0] {
        0 => {
            dto.kind = "keyboard".into();
            dto.kb_code = Some(raw[2]);
        }
        // Type 1: empty — no payload (official driver: kein Payload).
        1 => dto.kind = "empty".into(),
        2 => {
            dto.kind = "combined".into();
            dto.kb_code1 = Some(raw[1]);
            dto.kb_modifiers = Some(raw[2]);
            dto.kb_code2 = Some(raw[3]);
        }
        3 => {
            dto.kind = "mouse".into();
            dto.mouse_mask = Some(raw[2]);
            dto.double = Some(raw[1] & 1 == 1);
        }
        4 => {
            dto.kind = "media".into();
            dto.media_code = Some(u16::from_be_bytes([raw[2], raw[3]]));
        }
        5 => {
            dto.kind = "macro".into();
            dto.macro_index = Some(raw[2]);
        }
        // Type 6: no payload, same wire shape as 7 (disable). The official UI
        // only offers 7; we surface 6 as "disable" too rather than "unknown".
        6 | 7 => dto.kind = "disable".into(),
        8 => {
            dto.kind = "dpi".into();
            dto.dpi_code = Some(raw[2]);
        }
        // Type 9: sniping — [09 <fireType> <type> 00].
        9 => {
            dto.kind = "sniping".into();
            dto.snipe_fire_type = Some(raw[1]);
            dto.snipe_type = Some(raw[2]);
        }
        // Type 10: DIY — [0A 00 <type> 00].
        10 => {
            dto.kind = "diy".into();
            dto.diy_type = Some(raw[2]);
        }
        11 | 12 | 255 => dto.kind = "wheel".into(),
        // Type 13: three-code combo — bytes 1-3 are three codes.
        13 => {
            dto.kind = "combo3".into();
            dto.combo3 = Some([raw[1], raw[2], raw[3]]);
        }
        _ => {}
    }
    dto
}

pub fn encode_key(action: &KeyAction) -> [u8; 4] {
    match action {
        KeyAction::Mouse { mask, double } => [3, if *double == Some(true) { 1 } else { 0 }, *mask, 0],
        KeyAction::Dpi { code } => [8, 0, *code, 0],
        KeyAction::Keyboard { code } => [0, 0, *code, 0],
        KeyAction::Combined { code, modifiers, code2 } => [2, *code, *modifiers, code2.unwrap_or(0)],
        // Media keys: 16-bit code big-endian from byte 2 (official driver).
        KeyAction::Media { code } => [4, 0, (code >> 8) as u8, (code & 0xFF) as u8],
        KeyAction::Disable => [7, 0, 0, 0],
        KeyAction::Macro { index } => [5, 0, *index, 0],
        KeyAction::Clear => [0xFF, 0xFF, 0xFF, 0xFF],
        KeyAction::Raw(b) => *b,
    }
}

// ---------------------------------------------------------------------------
// Macro storage (official AHUB web driver, VT3 manifest "Sx" macro profile)
//
// 12 GLOBAL macro slots (shared by all 8 profiles; a button only stores the
// slot index as keyAttr type 5):
//   name    : 64768 + 16*i   (16-byte ASCII, empty = first byte 0x00/0x0A)
//   payload : 65536 + 4096*i (written in 24-byte packets at +24*p)
// Payload layout: [total_len u16 LE (incl. itself)][loop u16 LE][actions…].
// Action encoding (official oy/ry):
//   [delay<<1 | press (u16 LE)] [key]
//     key < 247      : keyboard HID usage                (3 bytes)
//     key 247 (0xF7) : mouse move, 12-bit signed x/y     (+3 bytes)
//     key 248 (0xF8) : mouse button/wheel: mask, x lo/hi,
//                      y lo/hi, vWheel, hWheel           (+7 bytes)
//   loop 65534 = "forever": zero delays are forced to 20 ms (official ry).
// ---------------------------------------------------------------------------

pub const MACRO_COUNT: usize = 12;
pub const MACRO_NAME_BASE: u32 = 64768;
pub const MACRO_NAME_STEP: u32 = 16;
pub const MACRO_PKG_BASE: u32 = 65536;
pub const MACRO_PKG_STEP: u32 = 4096;
pub const MACRO_MAX_PAYLOAD: usize = 4096;
pub const MACRO_PACKET_LEN: usize = 24;

/// One macro action — 1:1 the wire format (also what the UI edits).
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Default)]
pub struct MacroStepDto {
    /// Delay in ms before this action (0-32767 on the wire).
    pub delay: u16,
    /// true = press, false = release (wire bit 0 of the delay word).
    #[serde(default)]
    pub press: bool,
    /// Keyboard HID usage, 247 = mouse move, 248 = mouse button/wheel.
    pub key: u8,
    /// key 248: button bitmask (1 L, 2 R, 4 M, 8 Back, 16 Fwd).
    #[serde(default)]
    pub mask: u8,
    /// key 247/248: movement delta.
    #[serde(default)]
    pub x: i16,
    #[serde(default)]
    pub y: i16,
    /// key 248: vertical wheel (-1 down, +1 up).
    #[serde(default)]
    pub v_wheel: i8,
    /// key 248: horizontal wheel.
    #[serde(default)]
    pub h_wheel: i8,
}

#[derive(Debug, Clone, Serialize)]
pub struct MacroDto {
    pub index: u8,
    pub name: Option<String>,
    pub loop_count: u16,
    pub ignore_delay: bool,
    pub steps: Vec<MacroStepDto>,
}

pub fn macro_name_addr(index: u8) -> u32 {
    MACRO_NAME_BASE + index as u32 * MACRO_NAME_STEP
}

pub fn macro_pkg_addr(index: u8) -> u32 {
    MACRO_PKG_BASE + index as u32 * MACRO_PKG_STEP
}

/// Official empty-name markers: first byte 0x00/0x0A (list) or all 0xFF (detail).
pub fn decode_macro_name(raw: &[u8]) -> Option<String> {
    if raw.is_empty()
        || raw[0] == 0x00
        || raw[0] == 0x0A
        || raw.iter().all(|&b| b == 0xFF)
    {
        return None;
    }
    let end = raw.iter().position(|&b| b == 0).unwrap_or(raw.len());
    let s = String::from_utf8_lossy(&raw[..end]).trim().to_string();
    if s.is_empty() {
        None
    } else {
        Some(s)
    }
}

/// Encode steps into the stored payload (official ry()), length-prefixed.
pub fn encode_macro_payload(loop_count: u16, steps: &[MacroStepDto]) -> Vec<u8> {
    // Official: loop 65534 ("forever") forces zero delays to 20 ms.
    let force_delay = loop_count == 65534;
    let mut body: Vec<u8> = vec![(loop_count & 0xFF) as u8, (loop_count >> 8) as u8];
    for s in steps {
        let size: usize = if s.key == 247 {
            6
        } else if s.key == 248 {
            10
        } else {
            3
        };
        // Official guard: stop before exceeding the max payload.
        if 2 + body.len() + size > MACRO_MAX_PAYLOAD {
            break;
        }
        let delay = if force_delay && s.delay == 0 {
            20
        } else {
            s.delay.min(32767)
        };
        let h = (delay << 1) | (s.press as u16);
        body.push((h & 0xFF) as u8);
        body.push((h >> 8) as u8);
        body.push(s.key);
        match s.key {
            247 => {
                let vx = (s.x.clamp(-2048, 2047) as u16) & 0x0FFF;
                let vy = (s.y.clamp(-2048, 2047) as u16) & 0x0FFF;
                let nibbles = ((((vx >> 8) & 0xF) << 4) | ((vy >> 8) & 0xF)) as u8;
                body.push(nibbles);
                body.push((vx & 0xFF) as u8);
                body.push((vy & 0xFF) as u8);
            }
            248 => {
                body.push(s.mask & 0x1F);
                body.push((s.x as u16 & 0xFF) as u8);
                body.push(((s.x as u16 >> 8) & 0xFF) as u8);
                body.push((s.y as u16 & 0xFF) as u8);
                body.push(((s.y as u16 >> 8) & 0xFF) as u8);
                body.push(s.v_wheel as u8);
                body.push(s.h_wheel as u8);
            }
            _ => {}
        }
    }
    let total = body.len() + 2; // length field includes itself
    let mut out = vec![(total & 0xFF) as u8, ((total >> 8) & 0xFF) as u8];
    out.extend_from_slice(&body);
    if out.len() > MACRO_MAX_PAYLOAD {
        out.truncate(MACRO_MAX_PAYLOAD);
    }
    out
}

/// Parse a stored payload back into steps (official oy()).
pub fn decode_macro_payload(payload: &[u8]) -> (bool, Vec<MacroStepDto>) {
    let mut steps = Vec::new();
    if payload.len() < 4 {
        return (false, steps);
    }
    let mut s = 4usize; // skip [len u16][loop u16]
    while s + 3 <= payload.len() {
        let h = payload[s] as u16 | ((payload[s + 1] as u16) << 8);
        let press = (h & 1) == 1;
        let delay = (h >> 1) & 0x7FFF;
        if s + 2 >= payload.len() {
            break;
        }
        let key = payload[s + 2];
        let mut size = 3usize;
        let mut step = MacroStepDto {
            delay,
            press,
            key,
            mask: 0,
            x: 0,
            y: 0,
            v_wheel: 0,
            h_wheel: 0,
        };
        if key == 247 && s + 5 < payload.len() {
            let g = payload[s + 3];
            let vx = (((g >> 4) & 0xF) as u16) << 8 | payload[s + 4] as u16;
            let vy = ((g & 0xF) as u16) << 8 | payload[s + 5] as u16;
            // 12-bit signed: values above 2047 are negative (two's complement).
            step.x = if vx > 2047 { (vx as i32 - 4096) as i16 } else { vx as i16 };
            step.y = if vy > 2047 { (vy as i32 - 4096) as i16 } else { vy as i16 };
            size = 6;
        } else if key == 248 && s + 5 < payload.len() {
            step.mask = payload[s + 3] & 0x1F;
            let x = payload[s + 4] as u16 | ((payload[s + 5] as u16) << 8);
            // Two's-complement cast: 0xFFFF -> -1 etc.
            step.x = x as i16;
            if s + 9 < payload.len() {
                let y = payload[s + 6] as u16 | ((payload[s + 7] as u16) << 8);
                step.y = y as i16;
                step.v_wheel = payload[s + 8] as i8;
                step.h_wheel = payload[s + 9] as i8;
            }
            size = 10;
        }
        steps.push(step);
        s += size;
    }
    let ignore_delay = !steps.is_empty() && steps.iter().all(|st| st.delay == 2);
    (ignore_delay, steps)
}

// ---- Live status (status report ID 7, ~3s heartbeat) ----
#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
pub struct StatusInfo {
    /// 0 = wireless (2.4G), 2 = wired (USB)
    pub connection: u8,
    pub dpi_stage: u8,
    pub dpi_x: u16,
    pub dpi_y: u16,
    pub battery_percent: u8,
    /// true = mouse is charging (on the charging dock or cable). Source:
    /// status report byte 7 bit 1 — verified 12/2026 on VT3 Gen 2 + P5
    /// dock, see parse_status().
    pub charging: bool,
    pub rf_connected: bool,
    pub rf_rssi: u8,
    pub polling_code: u8,
    pub active_profile: u8,
    pub sensor_mode: u8,
}

/// Parses a raw 0x07 status report (report-ID byte + payload, ≥ 19 bytes).
/// Pure function so the byte layout is unit-testable against captured
/// frames (see tests below).
///
/// Charging = byte 7 bit 1 (`0x02`) — hardware-verified 12/2026 on VT3
/// Gen 2 + P5 dock: captured reports toggle byte 7 exactly with docking
/// (0x01 idle ↔ 0x02 charging; a short 0x00 burst right after undocking is
/// a wake-up transient, not charging). The VT3S reference protocol
/// additionally lists a charging flag in byte 9 (0x01/0x02); on this model
/// byte 9 was 0x00 in every captured frame, but the check is kept for
/// cable-charging compatibility.
pub fn parse_status(raw: &[u8]) -> Option<StatusInfo> {
    if raw.len() < 19 || raw[0] != 0x07 {
        return None;
    }
    let b = &raw[1..];
    Some(StatusInfo {
        connection: b[0] & 0x0F,
        dpi_stage: b[1],
        dpi_x: u16::from_le_bytes([b[2], b[3]]),
        dpi_y: u16::from_le_bytes([b[4], b[5]]),
        battery_percent: b[7],
        charging: b[6] & 0x02 != 0 || b[8] & 0x03 != 0,
        rf_connected: b[17] & 0x80 != 0,
        rf_rssi: b[17] & 0x7F,
        polling_code: b[10],
        active_profile: b[11],
        sensor_mode: b[16],
    })
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DeviceInfoDto {
    pub vid: String,
    pub pid: String,
    pub firmware: String,
    pub serial: String,
    pub manufacturer: String,
    pub product: String,
    pub connected: bool,
    /// Detected model name from device-models.json ("" = unknown).
    pub model: String,
    pub model_id: String,
    pub family: String,
    /// true = register layout verified on real hardware (writes unrestricted).
    pub verified: bool,
    pub sensor: String,
}

pub struct RapooDevice {
    pub(crate) out: HidDevice,
    pub(crate) feat: HidDevice,
    pub(crate) status: Option<HidDevice>,
    info: DeviceInfo,
    /// Model registry entry detected from the USB PID at open time.
    pub model: models::DeviceModel,
}

// SAFETY: Access is serialized through a Mutex in Tauri state.
unsafe impl Send for RapooDevice {}
unsafe impl Sync for RapooDevice {}

impl RapooDevice {
    pub fn open() -> Result<Self, String> {
        let api = HidApi::new().map_err(|e| format!("HID init failed: {}", e))?;

        let devices: Vec<DeviceInfo> = api
            .device_list()
            .filter(|d| d.vendor_id() == VID && models::supported_pids().contains(&d.product_id()))
            .cloned()
            .collect();

        if devices.is_empty() {
            return Err("No supported Rapoo device found (24AE family — see device-models.json).".into());
        }

        // Collection lookup is platform-aware (hidtopo.rs): Windows reads
        // hidapi's usage fields, Linux parses the report descriptor from
        // sysfs (hidapi reports usage 0 there). On the VT3 Gen-2 all three
        // vendor collections share one hidraw node — opening it three times
        // is fine (input reports are delivered to every open handle).
        let out_info = find_with_collection(&devices, 0xFF00, USAGE_OUT)
            .or_else(|| find_on_page(&devices, 0xFF00))
            .ok_or("No output collection found")?;

        let feat_info = find_with_collection(&devices, 0xFF00, USAGE_FEAT)
            .or_else(|| find_on_page(&devices, 0xFF00))
            .ok_or("No feature collection found")?;

        let out = out_info
            .open_device(&api)
            .map_err(|e| format!("Output-Handle failed: {}", e))?;
        let feat = feat_info
            .open_device(&api)
            .map_err(|e| format!("Feature-Handle failed: {}", e))?;

        let status_info = find_with_collection(&devices, 0xFF00, STATUS_USAGE);
        let status = match status_info {
            Some(si) => Some(
                si.open_device(&api)
                    .map_err(|e| format!("Status-Handle failed: {e}"))?,
            ),
            None => None,
        };

        let model = models::detect(out_info.product_id())
            .cloned()
            .ok_or_else(|| format!("Unknown device PID 0x{:04X}", out_info.product_id()))?;

        Ok(Self {
            out,
            feat,
            status,
            info: out_info.clone(),
            model,
        })
    }

    pub fn info_dto(&self) -> DeviceInfoDto {
        DeviceInfoDto {
            vid: format!("0x{:04X}", self.info.vendor_id()),
            pid: format!("0x{:04X}", self.info.product_id()),
            firmware: format!("0x{:04X}", self.info.release_number()),
            serial: self.info.serial_number().unwrap_or("unknown").to_string(),
            manufacturer: self
                .info
                .manufacturer_string()
                .unwrap_or("Rapoo")
                .to_string(),
            product: self
                .info
                .product_string()
                .unwrap_or("Rapoo Gaming Device")
                .to_string(),
            connected: true,
            model: self.model.name.clone(),
            model_id: self.model.id.clone(),
            family: self.model.family.clone(),
            verified: self.model.verified,
            sensor: self.model.sensor.clone(),
        }
    }

    fn send_command(&self, cmd: u8, addr: u32, data: &[u8]) -> Result<Vec<u8>, String> {
        // Multi-model write gate: models whose register layout was not
        // verified on real hardware (registry flag `verified`, currently
        // VT3 only) reject writes unless expert mode is on. Reads are
        // never gated. The "UNVERIFIED_MODEL:" prefix is recognized by
        // the frontend, which offers the expert-mode confirmation.
        if cmd == CMD_WRITE {
            models::check_write_allowed(&self.model)?;
        }
        let mut packet = vec![0u8; 33];
        packet[0] = REPORT_OUT;
        packet[1] = CONN_WIRELESS;
        packet[2] = cmd;
        packet[3] = data.len() as u8;
        packet[4] = (addr & 0xFF) as u8;
        packet[5] = ((addr >> 8) & 0xFF) as u8;
        packet[6] = ((addr >> 16) & 0xFF) as u8;
        packet[7] = ((addr >> 24) & 0xFF) as u8;
        let n = data.len().min(25);
        packet[8..8 + n].copy_from_slice(&data[..n]);

        self.out
            .write(&packet)
            .map_err(|e| format!("HID write failed: {}", e))?;

        // Poll feature report until we get ACK (device may be busy)
        for _ in 0..20 {
            let mut buf = [0u8; 33];
            buf[0] = REPORT_FEAT;
            let read = self
                .feat
                .get_feature_report(&mut buf)
                .map_err(|e| format!("HID feature read failed: {}", e))?;

            if read < 4 {
                std::thread::sleep(std::time::Duration::from_millis(10));
                continue;
            }

            // Layout detection: report ID present or stripped
            let (ack, payload_offset) = if buf[0] == REPORT_FEAT {
                (buf[1], 5usize)
            } else {
                (buf[0], 4usize)
            };

            if ack == 0x01 {
                let len = data.len().min(read.saturating_sub(payload_offset));
                return Ok(buf[payload_offset..payload_offset + len].to_vec());
            }
            if ack == 0x02 {
                std::thread::sleep(std::time::Duration::from_millis(15));
                continue;
            }
            std::thread::sleep(std::time::Duration::from_millis(5));
        }

        Err("Device did not respond (ACK timeout)".into())
    }

    pub fn read_eeprom(&self, addr: u32, len: usize) -> Result<Vec<u8>, String> {
        self.send_command(CMD_READ, addr, &vec![0u8; len])
    }

    pub fn write_eeprom(&self, addr: u32, data: &[u8]) -> Result<(), String> {
        self.send_command(CMD_WRITE, addr, data)?;
        let verify = self.read_eeprom(addr, data.len())?;
        if verify != data {
            return Err(format!(
                "Verify failed at 0x{:04X}: {:?} != {:?}",
                addr, verify, data
            ));
        }
        Ok(())
    }

    pub fn backup(&self) -> Result<Vec<u8>, String> {
        let mut dump = Vec::with_capacity(2048);
        // 16-byte chunks: proven reliable with 33-byte feature reports.
        for chunk_addr in (0x0600u32..0x0E00).step_by(16) {
            let data = self.read_eeprom(chunk_addr, 16)?;
            dump.extend_from_slice(&data);
        }
        Ok(dump)
    }

    pub fn restore(&self, dump: &[u8]) -> Result<(), String> {
        let expected = (0x0E00u32 - 0x0600) as usize;
        if dump.len() != expected {
            return Err(format!("Wrong backup size: {} (expected {})", dump.len(), expected));
        }
        for (i, chunk) in dump.chunks(16).enumerate() {
            let addr = 0x0600u32 + (i * 16) as u32;
            self.write_eeprom(addr, chunk)?;
        }
        Ok(())
    }

    pub fn read_key_map(&self, profile: u8) -> Result<Vec<KeyDto>, String> {
        let base = profile_base(profile);
        let mut out = Vec::with_capacity(KEY_SLOTS.len());
        for (i, &off) in KEY_SLOTS.iter().enumerate() {
            let raw = self.read_eeprom(base + off, 4)?;
            if raw.len() < 4 {
                return Err("Key entry too short".into());
            }
            out.push(decode_key(i as u8, [raw[0], raw[1], raw[2], raw[3]]));
        }
        Ok(out)
    }

    pub fn write_key(&self, profile: u8, slot: u8, action: &KeyAction) -> Result<KeyDto, String> {
        if slot as usize >= KEY_SLOTS.len() {
            return Err("Slot out of range (0-14)".into());
        }
        let addr = profile_base(profile) + KEY_SLOTS[slot as usize];
        let data = encode_key(action);
        self.write_eeprom(addr, &data)?;
        let raw = self.read_eeprom(addr, 4)?;
        if raw.len() < 4 {
            return Err("Verification read too short".into());
        }
        Ok(decode_key(slot, [raw[0], raw[1], raw[2], raw[3]]))
    }

    // ---- Macros (12 global slots; see macro storage docs above) ----

    /// Names of all macro slots (None = empty slot). Cheap: 12 × 16-byte reads.
    pub fn read_macro_names(&self) -> Result<Vec<Option<String>>, String> {
        let mut out = Vec::with_capacity(MACRO_COUNT);
        for i in 0..MACRO_COUNT as u8 {
            let raw = self.read_eeprom(macro_name_addr(i), 16)?;
            out.push(decode_macro_name(&raw));
        }
        Ok(out)
    }

    /// Full macro: name, loop count and parsed steps.
    pub fn read_macro(&self, index: u8) -> Result<MacroDto, String> {
        if index as usize >= MACRO_COUNT {
            return Err("Macro index out of range (0-11)".into());
        }
        let name = decode_macro_name(&self.read_eeprom(macro_name_addr(index), 16)?);
        let addr = macro_pkg_addr(index);
        let hdr = self.read_eeprom(addr, 8)?;
        let len = u16::from_le_bytes([hdr[0], hdr[1]]) as usize;
        let loop_count = u16::from_le_bytes([hdr[2], hdr[3]]);
        // Official allowEmptyMacroPayload: len 0 (or garbage) = empty macro.
        if len == 0 || len > MACRO_MAX_PAYLOAD {
            return Ok(MacroDto {
                index,
                name,
                loop_count: 0,
                ignore_delay: false,
                steps: vec![],
            });
        }
        let mut payload: Vec<u8> = Vec::with_capacity(len);
        let packets = len.div_ceil(MACRO_PACKET_LEN);
        for p in 0..packets {
            let chunk = self.read_eeprom(addr + p as u32 * MACRO_PACKET_LEN as u32, MACRO_PACKET_LEN)?;
            payload.extend(chunk.iter().copied().take(MACRO_PACKET_LEN.min(len - payload.len())));
        }
        let (ignore_delay, steps) = decode_macro_payload(&payload);
        Ok(MacroDto {
            index,
            name,
            loop_count,
            ignore_delay,
            steps,
        })
    }

    /// Write name + payload (+ official "activation" writes) and read back.
    ///
    /// Device quirks measured on firmware 0x0105 (probe_macro_e2e):
    /// - The FIRST write to the macro area after opening the device can be
    ///   swallowed (ACKed but not committed) -> verify + retry loop.
    /// - Payload writes are not immediately readable; the official driver
    ///   writes all packets, then activates (empty write to addr+1) and waits
    ///   ~200 ms before reading -> same here, with a full readback verify.
    pub fn write_macro(
        &self,
        index: u8,
        name: Option<&str>,
        loop_count: u16,
        steps: &[MacroStepDto],
    ) -> Result<MacroDto, String> {
        if index as usize >= MACRO_COUNT {
            return Err("Macro index out of range (0-11)".into());
        }
        if let Some(n) = name {
            if n.len() > 16 {
                return Err("Macro name too long (max. 16 bytes)".into());
            }
            validate_name_chars(n)?;
        }
        let payload = encode_macro_payload(loop_count, steps);
        let addr = macro_pkg_addr(index);
        let packets = payload.len().div_ceil(MACRO_PACKET_LEN);

        // Kick read before the first write (device wake / cache refresh).
        let _ = self.read_eeprom(addr, 8);

        for attempt in 0..3 {
            // Write all packets — no per-packet verify (official behavior).
            for p in 0..packets {
                let start = p * MACRO_PACKET_LEN;
                let end = (start + MACRO_PACKET_LEN).min(payload.len());
                self.write_no_verify(
                    addr + p as u32 * MACRO_PACKET_LEN as u32,
                    &payload[start..end],
                )?;
            }
            // Official "activation": empty write to addr+1, then settle.
            self.write_no_verify(addr + 1, &[])?;
            std::thread::sleep(std::time::Duration::from_millis(300));

            // Full readback verify.
            let mut got: Vec<u8> = Vec::with_capacity(payload.len());
            for p in 0..packets {
                let chunk =
                    self.read_eeprom(addr + p as u32 * MACRO_PACKET_LEN as u32, MACRO_PACKET_LEN)?;
                got.extend(
                    chunk
                        .iter()
                        .copied()
                        .take(MACRO_PACKET_LEN.min(payload.len() - got.len())),
                );
            }
            if got == payload {
                break;
            }
            if attempt == 2 {
                return Err(format!(
                    "Macro verify failed at 0x{:05X} after 3 attempts: wrote {:?}, read {:?}",
                    addr, payload, got
                ));
            }
            // Kick again before retrying (first writes can be swallowed).
            let _ = self.read_eeprom(addr, 8);
        }

        // Name (empty name = zeroed 16 bytes → slot reads as unused).
        let mut name_buf = [0u8; 16];
        if let Some(n) = name {
            name_buf[..n.len()].copy_from_slice(n.as_bytes());
        }
        self.write_no_verify(macro_name_addr(index), &name_buf)?;
        self.write_no_verify(macro_name_addr(index) + 1, &[])?;
        std::thread::sleep(std::time::Duration::from_millis(300));
        self.read_macro(index)
    }

    pub fn get_profile_names(&self) -> Result<Vec<String>, String> {
        (0..8)
            .map(|i| {
                let raw = self.read_eeprom(profile_base(i as u8) + NAME_OFFSET, 16)?;
                Ok::<String, String>(decode_name(&raw))
            })
            .collect()
    }

    /// Reads a single profile name (used by the profile OSD). Returns an
    /// empty string when the profile has no name set.
    pub fn get_profile_name(&self, index: u8) -> Result<String, String> {
        if index > 7 {
            return Err("Profile index must be 0-7".into());
        }
        let raw = self.read_eeprom(profile_base(index) + NAME_OFFSET, 16)?;
        Ok(decode_name(&raw))
    }

    pub fn set_profile_name(&self, index: u8, name: &str) -> Result<String, String> {
        if index > 7 {
            return Err("Profile index must be 0-7".into());
        }
        let mut bytes: Vec<u8> = name.as_bytes().to_vec();
        if bytes.len() > 16 {
            return Err("Name too long (max. 16 bytes)".into());
        }
        validate_name_chars(name)?;
        bytes.resize(16, 0);
        let addr = profile_base(index) + NAME_OFFSET;
        self.write_eeprom(addr, &bytes)?;
        let raw = self.read_eeprom(addr, 16)?;
        Ok(decode_name(&raw))
    }

    pub fn get_current_profile(&self) -> Result<u8, String> {
        let raw = self.read_eeprom(CURRENT_PROFILE_ADDR, 1)?;
        if raw.is_empty() {
            return Err("Could not read the active-profile register".into());
        }
        Ok(raw[0])
    }

    pub fn set_current_profile(&self, index: u8) -> Result<u8, String> {
        if index > 7 {
            return Err("Profile index must be 0-7".into());
        }
        // Pointer register 0x010C (bank 0x01, addr 0x0C): a 1-byte write
        // switches the active profile group immediately (verified live on
        // 09.12.2026 on firmware 0x0105: write 1 -> status prof=1, DPI/polling
        // change along with it).
        // Earlier writes to "address 12" (0x000C = bank 0x00/COMM) were
        // ACKed but ignored — hence the old faulty behavior.
        self.send_command(CMD_WRITE, CURRENT_PROFILE_ADDR, &[index])
            .map_err(|e| format!("Profile write failed: {}", e))?;
        for _ in 0..15 {
            if let Some(s) = self.read_status() {
                if s.active_profile == index {
                    return Ok(index);
                }
            }
        }
        Err("Profile switch not confirmed (device may be in sleep mode or \
             disconnected – move a mouse button and try again).".into())
    }

    /// Write without read-back verification (for experiments / registers that
    /// cannot be read back reliably – e.g. the active-profile register).
    #[allow(dead_code)] // only used in probes/tests
    pub fn write_no_verify(&self, addr: u32, data: &[u8]) -> Result<(), String> {
        self.send_command(CMD_WRITE, addr, data).map(|_| ())
    }

    /// Waits (up to ~800 ms) for the next status report (ID 7).
    pub fn read_status(&self) -> Option<StatusInfo> {
        self.read_status_raw_timeout(800).as_deref().and_then(parse_status)
    }

    /// Like read_status, but with a longer wait – returns the raw
    /// bytes (including the 0x07 header), e.g. for probes.
    ///
    /// Linux: the vendor status collection shares its hidraw node with the
    /// mouse and keyboard collections, so this handle receives their input
    /// reports too — movement/button noise floods in whenever the mouse is
    /// moved (especially at high polling rates). Anything that is not a
    /// 0x07 status report is therefore skipped and the wait continues
    /// until the deadline. On Windows the status device delivers only 0x07
    /// reports, so the behavior there is unchanged.
    pub fn read_status_raw_timeout(&self, timeout_ms: i32) -> Option<Vec<u8>> {
        let status = self.status.as_ref()?;
        let mut buf = [0u8; 32];
        let deadline =
            std::time::Instant::now() + std::time::Duration::from_millis(timeout_ms.max(0) as u64);
        loop {
            let now = std::time::Instant::now();
            if now >= deadline {
                return None;
            }
            let remaining = (deadline - now).as_millis().max(1) as i32;
            let n = match status.read_timeout(&mut buf, remaining) {
                Ok(n) if n > 0 => n,
                Ok(_) => continue, // poll timeout — the deadline check exits
                Err(_) => return None, // device error (disconnected)
            };
            if n >= 19 && buf[0] == 0x07 {
                return Some(buf[..n].to_vec());
            }
            // Non-status report (mouse/keyboard share the hidraw node on
            // Linux) — skip it and keep waiting for the 0x07 heartbeat.
        }
    }

    /// Read the MCU firmware version (Nordic main MCU, command 0xA3 arg 1).
    /// Returns (version_raw, chip_id); `format_version()` turns the raw u32
    /// into e.g. "1.45". Mirrors the official driver's version query — the
    /// raw value is what the update manifest comparison uses.
    pub fn read_firmware_version(&self) -> Option<(u32, u8)> {
        // Baseline: current feature report content (likely stale from a
        // previous command), so the response is detected by its change.
        let mut baseline = [0u8; 40];
        let baseline_len = {
            baseline[0] = REPORT_FEAT;
            match self.feat.get_feature_report(&mut baseline) {
                Ok(n) => n.min(40),
                Err(_) => 0,
            }
        };

        // Full 33-byte frame like send_command — the HID output report
        // expects the fixed size (a short write is rejected by the Windows
        // HID driver). Layout: [id, conn, cmd=0xA3, arg, zeros...].
        let mut packet = [0u8; 33];
        packet[0] = REPORT_OUT;
        packet[1] = CONN_WIRELESS;
        packet[2] = FW_VERSION_CMD;
        packet[3] = 1; // arg 1 = Nordic main MCU
        self.out.write(&packet).ok()?;
        std::thread::sleep(std::time::Duration::from_millis(10));

        let mut buf = [0u8; 40];
        for _ in 0..100 {
            buf[0] = REPORT_FEAT;
            let read = self.feat.get_feature_report(&mut buf).ok()?;
            let len = read.min(40);
            if len >= 9 && buf[0] == 0x01 && buf[..len] != baseline[..baseline_len] {
                let version = u32::from_le_bytes([buf[1], buf[2], buf[3], buf[4]]);
                return Some((version, buf[7]));
            }
            std::thread::sleep(std::time::Duration::from_millis(15));
        }
        None
    }
}

/// Is the mouse (VID/PID) currently enumerated on the system?
/// Distinguishes sleep mode (device still present — connection kept) from
/// a real disconnect (receiver removed / mouse off).
pub fn device_enumerated() -> bool {
    hidapi::HidApi::new()
        .map(|api| {
            api.device_list()
                .any(|d| d.vendor_id() == VID && models::supported_pids().contains(&d.product_id()))
        })
        .unwrap_or(false)
}

/// Format a raw firmware version u32 as "major.minor" (145 -> "1.45").
/// Same scheme the official driver and the update manifest use.
pub fn format_version(v: u32) -> String {
    format!("{}.{}", v / 100, v % 100)
}

/// True if `server` (e.g. "1.46") is newer than the device's raw firmware
/// value. Component-wise comparison after formatting the device value
/// identically to the manifest string.
pub fn version_newer(server: &str, device_raw: u32) -> bool {
    let dev_parts: Vec<u32> = format_version(device_raw)
        .split('.')
        .map(|p| p.parse().unwrap_or(0))
        .collect();
    let srv_parts: Vec<u32> = server
        .trim()
        .trim_start_matches(['v', 'V'])
        .split('.')
        .map(|p| p.parse().unwrap_or(0))
        .collect();
    let n = dev_parts.len().max(srv_parts.len());
    for i in 0..n {
        let d = dev_parts.get(i).copied().unwrap_or(0);
        let s = srv_parts.get(i).copied().unwrap_or(0);
        if s != d {
            return s > d;
        }
    }
    false
}

pub fn profile_base(index: u8) -> u32 {
    PROFILE_BASE + index as u32 * PROFILE_STEP
}

/// Device names are rendered into the UI from EEPROM content, so only
/// allow printable ASCII that is inert in HTML/markup contexts: space to
/// tilde, minus < > & " ' (those five would let a stored name break out
/// of the element/attribute it is interpolated into).
pub fn validate_name_chars(name: &str) -> Result<(), String> {
    if name
        .bytes()
        .any(|b| !(0x20..=0x7e).contains(&b) || matches!(b, b'<' | b'>' | b'&' | b'"' | b'\''))
    {
        return Err(
            "Name may only contain printable characters (no < > & \" ' or control characters)".into(),
        );
    }
    Ok(())
}

fn decode_name(raw: &[u8]) -> String {
    if raw.first() == Some(&0xFF) || raw.first() == Some(&0) {
        return String::new();
    }
    let end = raw.iter().position(|&b| b == 0).unwrap_or(raw.len());
    String::from_utf8_lossy(&raw[..end]).into_owned()
}

pub fn polling_code_to_hz(code: u8) -> u16 {
    match code {
        8 => 125,
        4 => 250,
        2 => 500,
        1 => 1000,
        132 => 2000,
        130 => 4000,
        129 => 8000,
        _ => 0,
    }
}

pub fn hz_to_polling_code(hz: u16) -> Option<u8> {
    match hz {
        125 => Some(8),
        250 => Some(4),
        500 => Some(2),
        1000 => Some(1),
        2000 => Some(132),
        4000 => Some(130),
        8000 => Some(129),
        _ => None,
    }
}

pub fn scan_index_to_hz(index: u8) -> u16 {
    match index {
        0 => 125,
        1 => 250,
        2 => 500,
        3 => 1000,
        4 => 2000,
        5 => 4000,
        6 => 8000,
        _ => 0,
    }
}

/// LOD register index -> millimetres, on the official VT3 scale (AHUB 2.0
/// manifest `liftoffHeight`: 1.0 .. 2.0 mm, 11 steps; register = step+1,
/// verified against the official driver's nearest-step snapping).
/// Index 0 = unused/invalid.
pub fn lod_index_to_mm(index: u8) -> f32 {
    if index == 0 {
        return 0.0;
    }
    0.9 + index as f32 * 0.1
}

pub const SENSOR_MODES: [&str; 6] = [
    "office",
    "balanced",
    "firepower",
    "hyperCore",
    "competitive",
    "frenzy",
];

pub fn allowed_sensor_modes(polling_code: u8) -> Vec<usize> {
    match polling_code {
        8 | 4 => vec![1, 0],
        2 => vec![2, 1, 0],
        1 => vec![5, 4, 3, 2, 1],
        132 => vec![5, 4, 3, 2],
        130 | 129 => vec![5, 4, 3],
        _ => vec![],
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn name_chars_reject_markup_breakers() {
        assert!(validate_name_chars("PUBG 2026").is_ok());
        assert!(validate_name_chars("").is_ok());
        for bad in ["<script>", "a>b", "a&b", "a\"b", "a'b", "tab\there", "del\u{7f}", "uml\u{e4}"] {
            assert!(validate_name_chars(bad).is_err(), "should reject {bad:?}");
        }
    }

    /// Byte layout of the 0x07 status report, pinned to frames captured
    /// 12/2026 from /dev/hidraw5 (VT3 Gen 2, ~3 s heartbeat, P5 dock).
    #[test]
    fn parse_status_layout_and_charging_bit() {
        // Wireless, NOT on the dock (baseline before docking):
        let idle: Vec<u8> = vec![
            0x07, 0x10, 0x03, 0x40, 0x06, 0x40, 0x06, 0x01, 0x40, 0x00, 0x03,
            0x01, 0x00, 0x12, 0x46, 0x01, 0x02, 0x02, 0xC3,
        ];
        let s = parse_status(&idle).expect("idle frame");
        assert!(!s.charging, "byte 7 = 0x01 → not charging");
        assert_eq!(s.battery_percent, 0x40);
        assert_eq!(s.connection, 0x10 & 0x0F);
        assert_eq!((s.dpi_x, s.dpi_y), (1600, 1600));
        assert!(s.rf_connected);
        assert_eq!(s.rf_rssi, 0x43);
        assert_eq!(s.polling_code, 0x01);
        assert_eq!(s.active_profile, 0x00);
        // On the P5 dock (charging): byte 7 toggles 0x01 → 0x02, battery
        // climbing (64 → 67 % within minutes of contact charging).
        let docked: Vec<u8> = vec![
            0x07, 0x10, 0x03, 0x40, 0x06, 0x40, 0x06, 0x02, 0x43, 0x00, 0x03,
            0x01, 0x00, 0x12, 0x46, 0x01, 0x02, 0x02, 0xAA,
        ];
        let c = parse_status(&docked).expect("docked frame");
        assert!(c.charging, "byte 7 = 0x02 → charging");
        assert_eq!(c.battery_percent, 67);
        // Wake-up transient right after undocking (byte 7 = 0x00 burst):
        // not charging either.
        let mut transient = docked.clone();
        transient[7] = 0x00;
        transient[8] = 0x46;
        assert!(!parse_status(&transient).expect("transient frame").charging);
        // Malformed frames are rejected.
        assert!(parse_status(&idle[..18]).is_none());
        assert!(parse_status(&[0x0A, 0x00]).is_none());
    }

    #[test]
    fn key_action_serde_shapes() {
        // UI form: {kind:"keyboard", data:{code:…}} (internally tagged, lowercase).
        let nested: KeyAction =
            serde_json::from_str(r#"{"kind":"keyboard","data":{"code":62}}"#).expect("nested");
        assert!(matches!(nested, KeyAction::Keyboard { code: 0x3E }));
        let c: KeyAction =
            serde_json::from_str(r#"{"kind":"combined","data":{"code":62,"modifiers":1,"code2":null}}"#)
                .expect("combined");
        assert!(matches!(c, KeyAction::Combined { code: 0x3E, modifiers: 1, code2: None }));
        let d: KeyAction = serde_json::from_str(r#"{"kind":"disable"}"#).expect("disable");
        assert!(matches!(d, KeyAction::Disable));
        let cl: KeyAction = serde_json::from_str(r#"{"kind":"clear"}"#).expect("clear");
        assert!(matches!(cl, KeyAction::Clear));
        let m: KeyAction =
            serde_json::from_str(r#"{"kind":"mouse","data":{"mask":3,"double":true}}"#).expect("mouse");
        assert!(matches!(m, KeyAction::Mouse { mask: 3, double: Some(true) }));
        let r: KeyAction =
            serde_json::from_str(r#"{"kind":"raw","data":[7,0,8,0]}"#).expect("raw");
        assert!(matches!(r, KeyAction::Raw([7, 0, 8, 0])));
        // Alt form (flat, like the old UI) must fail clearly — not silently.
        let flat = serde_json::from_str::<KeyAction>(r#"{"kind":"keyboard","code":62}"#);
        assert!(flat.is_err());
    }

    #[test]
    fn encode_decode_roundtrip() {
        let a = KeyAction::Keyboard { code: 0x3E };
        let raw = encode_key(&a);
        assert_eq!(raw, [0, 0, 0x3E, 0]);
        let d = decode_key(7, raw);
        assert_eq!(d.kind, "keyboard");
        assert_eq!(d.kb_code, Some(0x3E));

        let a2 = KeyAction::Combined { code: 0x3E, modifiers: 0x01, code2: None };
        let raw2 = encode_key(&a2);
        assert_eq!(raw2, [2, 0x3E, 0x01, 0]);
        let d2 = decode_key(7, raw2);
        assert_eq!(d2.kind, "combined");
        assert_eq!(d2.kb_code1, Some(0x3E));
        assert_eq!(d2.kb_modifiers, Some(0x01));
        assert_eq!(d2.kb_code2, Some(0));

        let d3 = decode_key(7, [7, 0, 8, 0]);
        assert_eq!(d3.kind, "disable");
        let d4 = decode_key(7, [0xFF; 4]);
        assert_eq!(d4.kind, "clear");
        let d5 = decode_key(7, [3, 0, 1, 0]);
        assert_eq!(d5.kind, "mouse");
        assert_eq!(d5.mouse_mask, Some(1));

        // Macro action → type 5 wire format.
        let am = KeyAction::Macro { index: 3 };
        assert_eq!(encode_key(&am), [5, 0, 3, 0]);
        let dm = decode_key(7, [5, 0, 3, 0]);
        assert_eq!(dm.kind, "macro");
        assert_eq!(dm.macro_index, Some(3));
        let am_json: KeyAction =
            serde_json::from_str(r#"{"kind":"macro","data":{"index":11}}"#).expect("macro");
        assert!(matches!(am_json, KeyAction::Macro { index: 11 }));
    }

    #[test]
    fn decode_extended_key_types() {
        // Type 1: empty (no payload).
        let d = decode_key(0, [1, 0, 0, 0]);
        assert_eq!(d.kind, "empty");
        // Type 6: no payload, surfaced as disable (same wire shape as 7).
        let d = decode_key(0, [6, 0, 0, 0]);
        assert_eq!(d.kind, "disable");
        // Type 9: sniping [09 <fireType> <type> 00].
        let d = decode_key(0, [9, 0x02, 0x01, 0]);
        assert_eq!(d.kind, "sniping");
        assert_eq!(d.snipe_fire_type, Some(0x02));
        assert_eq!(d.snipe_type, Some(0x01));
        // Type 10: DIY [0A 00 <type> 00].
        let d = decode_key(0, [0x0A, 0, 0x03, 0]);
        assert_eq!(d.kind, "diy");
        assert_eq!(d.diy_type, Some(0x03));
        // Type 13: three-code combo (bytes 1-3).
        let d = decode_key(0, [13, 0x1E, 0x1F, 0x20]);
        assert_eq!(d.kind, "combo3");
        assert_eq!(d.combo3, Some([0x1E, 0x1F, 0x20]));
        // Unknown types stay "unknown" (e.g. 14).
        let d = decode_key(0, [14, 0, 0, 0]);
        assert_eq!(d.kind, "unknown");
    }

    #[test]
    fn macro_payload_roundtrip() {
        // Hand-computed vector: loop=1, one keyboard press (Space=0x2C, delay 10).
        // h = 10<<1 | 1 = 21 → [0x15, 0x00]; total = 2(len)+2(loop)+3 = 7.
        let steps = vec![MacroStepDto {
            delay: 10,
            press: true,
            key: 0x2c,
            ..Default::default()
        }];
        let payload = encode_macro_payload(1, &steps);
        assert_eq!(payload, vec![0x07, 0x00, 0x01, 0x00, 0x15, 0x00, 0x2c]);
        let (ign, decoded) = decode_macro_payload(&payload);
        assert!(!ign);
        assert_eq!(decoded, steps);

        // Mixed macro: keyboard release, mouse button press (248), move (247),
        // wheel up (248 with v_wheel). Round-trip must preserve all fields.
        let steps2 = vec![
            MacroStepDto { delay: 0, press: false, key: 0x04, ..Default::default() },
            MacroStepDto { delay: 50, press: true, key: 248, mask: 1, ..Default::default() },
            MacroStepDto { delay: 50, press: false, key: 248, mask: 1, ..Default::default() },
            MacroStepDto { delay: 30, press: false, key: 247, x: -300, y: 150, ..Default::default() },
            MacroStepDto { delay: 20, press: false, key: 248, mask: 0, v_wheel: 1, ..Default::default() },
        ];
        let p2 = encode_macro_payload(3, &steps2);
        assert_eq!(u16::from_le_bytes([p2[0], p2[1]]) as usize, p2.len());
        let (_, decoded2) = decode_macro_payload(&p2);
        assert_eq!(decoded2, steps2);

        // Loop 65534 ("forever") forces zero delays to 20 ms (official ry).
        let p3 = encode_macro_payload(65534, &steps2);
        let (_, decoded3) = decode_macro_payload(&p3);
        assert_eq!(decoded3[0].delay, 20);
        assert_eq!(decoded3[1].delay, 50);

        // Empty macro.
        let p4 = encode_macro_payload(0, &[]);
        assert_eq!(p4, vec![0x04, 0x00, 0x00, 0x00]);
        let (ign4, decoded4) = decode_macro_payload(&p4);
        assert!(!ign4);
        assert!(decoded4.is_empty());

        // Name markers (official isEmptyListName / isEmptyDetailName).
        assert_eq!(decode_macro_name(&[0x00; 16]), None);
        assert_eq!(decode_macro_name(&[0x0A, 0x00, 0x00, 0x00]), None);
        assert_eq!(decode_macro_name(&[0xFF; 16]), None);
        let mut named = [0u8; 16];
        named[..6].copy_from_slice(b"Combo1");
        assert_eq!(decode_macro_name(&named).as_deref(), Some("Combo1"));
    }

    #[test]
    fn format_version_splits_major_minor() {
        assert_eq!(format_version(145), "1.45");
        assert_eq!(format_version(105), "1.5");
        assert_eq!(format_version(207), "2.7");
        assert_eq!(format_version(0), "0.0");
    }

    #[test]
    fn version_newer_compares_components() {
        // Device at 1.45 (raw 145).
        assert!(version_newer("1.46", 145));
        assert!(version_newer("2.0", 145));
        assert!(version_newer("v1.46", 145)); // v-prefix tolerated
        assert!(!version_newer("1.45", 145)); // equal
        assert!(!version_newer("1.44", 145)); // server older
        assert!(!version_newer("1.44", 200)); // device (2.0) newer than server
    }
}