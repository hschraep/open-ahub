use hidapi::{DeviceInfo, HidApi, HidDevice};
use serde::{Deserialize, Serialize};

pub const VID: u16 = 0x24AE;
pub const PID: u16 = 0x1412;

const REPORT_OUT: u8 = 0x06;
const REPORT_FEAT: u8 = 0x08;
const CMD_READ: u8 = 0xA4;
const CMD_WRITE: u8 = 0xA5;
const CONN_WIRELESS: u8 = 0xA5;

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
// Offizielle Slot-Bezeichnungen (Referenz, in der UI werden deutsche Labels genutzt).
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
// (frame layout: addr32 = bank << 8 | addr; vgl. Thirt927/rapoo-vt3s-autoswitch).
// Ein 1-Byte-Write [idx] schaltet die aktive Profil-Gruppe sofort um.
// Adresse 12 (0x000C) ist Bank 0x00 (COMM-Bank): Writes dort werden ge-ACKt,
// aber ignoriert (Stand 09.12.2026 live verifiziert).
pub const CURRENT_PROFILE_ADDR: u32 = 0x010C;
// Status reports (ID 7) arrive on the system collection (usage page 0xFF00, usage 0x02).
pub const STATUS_USAGE: u16 = 0x0002;

// ---- Key/Button mapping (official AHUB_WEB keyAttr format, 4 bytes LE) ----
// Typ-System (verifiziert am Gerät 09.12.2026, Quelle: offizieller
// AHUB-Webdriver VTNrf54LKeys):
//   0 = Einzelne Tastaturtaste  [00 00 <HID-Usage> 00]  (F5 = 0x3E)
//   1 = leer
//   2 = Tastenkombination       [02 <code1> <Mod-Bits> <code2>] (Bit i = Mod 0xE0+i)
//   3 = Maustaste(n)            [03 <Doppelklick> <Bitmaske L/R/M/Zurück/Forward> 00]
//   4 = Medientaste             [04 00 <Code hi> <Code lo>] (16-Bit, big-endian)
//   5 = Makro                   [05 00 <Index> 00]
//   7 = Taste deaktivieren     [07 00 00 00]
//   8 = DPI                     [08 00 <Stufe> 00]
//   9/10 = Sniping/DIY, 11/12/255 = Rad, 13 = 3-Code-Kombi
//   FF FF FF FF = leer/clear
#[derive(Debug, Clone, Serialize)]
pub struct KeyDto {
    pub index: u8,
    pub raw: [u8; 4],
    /// keyboard | combined | media | disable | mouse | dpi | macro | wheel | clear | unknown
    pub kind: String,
    pub mouse_mask: Option<u8>,
    pub double: Option<bool>,
    pub dpi_code: Option<u8>,
    /// Typ 0: einzelne Tastaturtaste (HID-Usage, z. B. F5 = 0x3E)
    pub kb_code: Option<u8>,
    /// Typ 2: Kombination — erste Taste (HID-Usage)
    pub kb_code1: Option<u8>,
    /// Typ 2: Kombination — zweite Taste (meist 0)
    pub kb_code2: Option<u8>,
    /// Typ 2: Modifikator-Bitfeld (Bit i = Modifikator-HID 0xE0+i, Bit 0 = Strg L)
    pub kb_modifiers: Option<u8>,
    /// Typ 4: Medientaste (16-Bit-Code)
    pub media_code: Option<u16>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(tag = "kind", content = "data", rename_all = "lowercase")]
pub enum KeyAction {
    /// type 3: mouse button bitmask (bit0=L, bit1=R, bit2=M, bit3=Back, bit4=Fwd), byte1 = double-click
    Mouse { mask: u8, double: Option<bool> },
    /// type 8: DPI (5 = up, 6 = down)
    Dpi { code: u8 },
    /// type 0: einzelne Tastaturtaste (HID-Usage, z. B. F5 = 0x3E)
    Keyboard { code: u8 },
    /// type 2: Modifikator + Taste (modifiers: Bit i = HID-Usage 0xE0+i, Bit 0 = Strg L)
    Combined { code: u8, modifiers: u8, code2: Option<u8> },
    /// type 4: Medientaste (16-Bit-Code, big-endian im Wire-Format)
    Media { code: u16 },
    /// type 7: Taste deaktivieren
    Disable,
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
        5 => dto.kind = "macro".into(),
        7 => dto.kind = "disable".into(),
        8 => {
            dto.kind = "dpi".into();
            dto.dpi_code = Some(raw[2]);
        }
        11 | 12 | 255 => dto.kind = "wheel".into(),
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
        // Medientasten: 16-Bit-Code big-endian ab Byte 2 (offizieller Treiber).
        KeyAction::Media { code } => [4, 0, (code >> 8) as u8, (code & 0xFF) as u8],
        KeyAction::Disable => [7, 0, 0, 0],
        KeyAction::Clear => [0xFF, 0xFF, 0xFF, 0xFF],
        KeyAction::Raw(b) => *b,
    }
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
    pub rf_connected: bool,
    pub rf_rssi: u8,
    pub polling_code: u8,
    pub active_profile: u8,
    pub sensor_mode: u8,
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
}

pub struct RapooDevice {
    pub(crate) out: HidDevice,
    pub(crate) feat: HidDevice,
    pub(crate) status: Option<HidDevice>,
    info: DeviceInfo,
}

// SAFETY: Access is serialized through a Mutex in Tauri state.
unsafe impl Send for RapooDevice {}
unsafe impl Sync for RapooDevice {}

impl RapooDevice {
    pub fn open() -> Result<Self, String> {
        let api = HidApi::new().map_err(|e| format!("HID init failed: {}", e))?;

        let devices: Vec<DeviceInfo> = api
            .device_list()
            .filter(|d| d.vendor_id() == VID && d.product_id() == PID)
            .cloned()
            .collect();

        if devices.is_empty() {
            return Err("Kein Rapoo VT3 Gen-2 gefunden (24AE:1412).".into());
        }

        let out_info = devices
            .iter()
            .find(|d| d.usage_page() == 0xFF00 && d.usage() == USAGE_OUT)
            .or_else(|| devices.iter().find(|d| d.usage_page() == 0xFF00))
            .ok_or("Kein Output-Collection gefunden")?;

        let feat_info = devices
            .iter()
            .find(|d| d.usage_page() == 0xFF00 && d.usage() == USAGE_FEAT)
            .or_else(|| devices.iter().find(|d| d.usage_page() == 0xFF00))
            .ok_or("Kein Feature-Collection gefunden")?;

        let out = out_info
            .open_device(&api)
            .map_err(|e| format!("Output-Handle failed: {}", e))?;
        let feat = feat_info
            .open_device(&api)
            .map_err(|e| format!("Feature-Handle failed: {}", e))?;

        let status_info = devices
            .iter()
            .find(|d| d.usage_page() == 0xFF00 && d.usage() == STATUS_USAGE);
        let status = match status_info {
            Some(si) => Some(
                si.open_device(&api)
                    .map_err(|e| format!("Status-Handle failed: {}", e))?,
            ),
            None => None,
        };

        Ok(Self {
            out,
            feat,
            status,
            info: out_info.clone(),
        })
    }

    pub fn info_dto(&self) -> DeviceInfoDto {
        DeviceInfoDto {
            vid: format!("0x{:04X}", self.info.vendor_id()),
            pid: format!("0x{:04X}", self.info.product_id()),
            firmware: format!("0x{:04X}", self.info.release_number()),
            serial: self.info.serial_number().unwrap_or("unbekannt").to_string(),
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
        }
    }

    fn send_command(&self, cmd: u8, addr: u32, data: &[u8]) -> Result<Vec<u8>, String> {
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

        Err("Gerät antwortete nicht (ACK timeout)".into())
    }

    pub fn read_eeprom(&self, addr: u32, len: usize) -> Result<Vec<u8>, String> {
        self.send_command(CMD_READ, addr, &vec![0u8; len])
    }

    pub fn write_eeprom(&self, addr: u32, data: &[u8]) -> Result<(), String> {
        self.send_command(CMD_WRITE, addr, data)?;
        let verify = self.read_eeprom(addr, data.len())?;
        if verify != data {
            return Err(format!(
                "Verify fehlgeschlagen bei 0x{:04X}: {:?} != {:?}",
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
            return Err(format!("Backup-Größe falsch: {} (erwartet {})", dump.len(), expected));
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
                return Err("Tasten-Eintrag zu kurz".into());
            }
            out.push(decode_key(i as u8, [raw[0], raw[1], raw[2], raw[3]]));
        }
        Ok(out)
    }

    pub fn write_key(&self, profile: u8, slot: u8, action: &KeyAction) -> Result<KeyDto, String> {
        if slot as usize >= KEY_SLOTS.len() {
            return Err("Slot außerhalb des Bereichs (0-14)".into());
        }
        let addr = profile_base(profile) + KEY_SLOTS[slot as usize];
        let data = encode_key(action);
        self.write_eeprom(addr, &data)?;
        let raw = self.read_eeprom(addr, 4)?;
        if raw.len() < 4 {
            return Err("Verifizierungs-Lese zu kurz".into());
        }
        Ok(decode_key(slot, [raw[0], raw[1], raw[2], raw[3]]))
    }

    pub fn get_profile_names(&self) -> Result<Vec<String>, String> {
        (0..8)
            .map(|i| {
                let raw = self.read_eeprom(profile_base(i as u8) + NAME_OFFSET, 16)?;
                Ok::<String, String>(decode_name(&raw))
            })
            .collect()
    }

    pub fn set_profile_name(&self, index: u8, name: &str) -> Result<String, String> {
        if index > 7 {
            return Err("Profil-Index muss 0-7 sein".into());
        }
        let mut bytes: Vec<u8> = name.as_bytes().to_vec();
        if bytes.len() > 16 {
            return Err("Name zu lang (max. 16 Bytes)".into());
        }
        bytes.resize(16, 0);
        let addr = profile_base(index) + NAME_OFFSET;
        self.write_eeprom(addr, &bytes)?;
        let raw = self.read_eeprom(addr, 16)?;
        Ok(decode_name(&raw))
    }

    pub fn get_current_profile(&self) -> Result<u8, String> {
        let raw = self.read_eeprom(CURRENT_PROFILE_ADDR, 1)?;
        if raw.is_empty() {
            return Err("Aktives-Profil-Register konnte nicht gelesen werden".into());
        }
        Ok(raw[0])
    }

    pub fn set_current_profile(&self, index: u8) -> Result<u8, String> {
        if index > 7 {
            return Err("Profil-Index muss 0-7 sein".into());
        }
        // Pointer-Register 0x010C (Bank 0x01, Addr 0x0C): 1-Byte-Write schaltet
        // die aktive Profil-Gruppe sofort um (live verifiziert 09.12.2026 an
        // Firmware 0x0105: Write 1 -> Status prof=1, DPI/Polling wechseln mit).
        // Frühere Writes auf "Adresse 12" (0x000C = Bank 0x00/COMM) wurden
        // ge-ACKt, aber ignoriert — daher der alte Fehl-Effekt.
        self.send_command(CMD_WRITE, CURRENT_PROFILE_ADDR, &[index])
            .map_err(|e| format!("Profil-Schreiben fehlgeschlagen: {}", e))?;
        for _ in 0..15 {
            if let Some(s) = self.read_status() {
                if s.active_profile == index {
                    return Ok(index);
                }
            }
        }
        Err("Profil-Wechsel nicht bestätigt (Gerät evtl. im Schlafmodus oder \
             getrennt – Maustaste bewegen und erneut versuchen).".into())
    }

    /// Write ohne Read-Back-Verifikation (für Experimente / Register, die
    /// nicht zuverlässig zurücklesen – z. B. das aktive-Profil-Register).
    #[allow(dead_code)] // nur in Probes/Tests genutzt
    pub fn write_no_verify(&self, addr: u32, data: &[u8]) -> Result<(), String> {
        self.send_command(CMD_WRITE, addr, data).map(|_| ())
    }

    /// Waits (up to ~800 ms) for the next status report (ID 7).
    pub fn read_status(&self) -> Option<StatusInfo> {
        self.read_status_raw_timeout(800)
            .map(|raw| {
                let b = &raw[1..];
                StatusInfo {
                    connection: b[0] & 0x0F,
                    dpi_stage: b[1],
                    dpi_x: u16::from_le_bytes([b[2], b[3]]),
                    dpi_y: u16::from_le_bytes([b[4], b[5]]),
                    battery_percent: b[7],
                    rf_connected: b[17] & 0x80 != 0,
                    rf_rssi: b[17] & 0x7F,
                    polling_code: b[10],
                    active_profile: b[11],
                    sensor_mode: b[16],
                }
            })
    }

    /// Wie read_status, aber mit längerer Wartezeit – gibt die rohen
    /// Bytes (inkl. 0x07-Header) zurück, z. B. für Probes.
    pub fn read_status_raw_timeout(&self, timeout_ms: i32) -> Option<Vec<u8>> {
        let status = self.status.as_ref()?;
        let mut buf = [0u8; 32];
        let n = status.read_timeout(&mut buf, timeout_ms).ok()?;
        if n < 19 || buf[0] != 0x07 {
            return None;
        }
        Some(buf[..n].to_vec())
    }
}

/// Ist die Maus (VID/PID) aktuell in Windows enumeriert?
/// Unterscheidet Schlafmodus (Gerät noch da — Verbindung halten) von
/// echter Trennung (Receiver entfernt / Maus aus).
pub fn device_enumerated() -> bool {
    hidapi::HidApi::new()
        .map(|api| {
            api.device_list()
                .any(|d| d.vendor_id() == VID && d.product_id() == PID)
        })
        .unwrap_or(false)
}

pub fn profile_base(index: u8) -> u32 {
    PROFILE_BASE + index as u32 * PROFILE_STEP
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

pub fn lod_index_to_mm(index: u8) -> f32 {
    if index == 0 {
        return 0.0;
    }
    0.6 + index as f32 * 0.1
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
    fn key_action_serde_shapes() {
        // UI-Form: {kind:"keyboard", data:{code:…}} (internally tagged, lowercase).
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
        // Alt-Form (flach, wie alte UI) muss klar fehlschlagen — nicht stillschweigend.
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
    }
}
