// RGB-Ladedock (Rapoo P5 PLUS / P6 PLUS) — Telink_Base-Protokoll.
//
// Quelle: offizieller A-HUB-Webtreiber (hid.rapoo.cn, Bundle-Analyse 12.12.2026).
// Das Dock ist ein eigenständiges HID-Gerät (VID 0x24AE, PID 0x4827 = P5 PLUS /
// 0x4825 = P6 PLUS), Command-Interface usagePage 0xFF00 / usage 0x0E.
//
// Wire-Format:
//   Output-Report 0xBA: [opcode, args...] — exakte Länge, kein Padding.
//   Antwort = Feature-Report 0x08. Windows (hidapi) liefert [0]=Report-ID,
//   [1]=ACK, [2..]=Payload; WebHID liefert [0]=ACK, [1..]=Payload.
//   ACK 1 = OK, ACK 2 = Busy (pollen).
//
// WICHTIG (Hardware-Status): Die Implementierung.followt das offizielle
// Protokoll, wurde aber NICHt an einem echten P5 PLUS/P6 PLUS verifiziert
// (kein Gerät verfügbar, Stand 12.12.2026). Das normale P5 hat KEINE
// USB-RGB-Steuerung (nur Button) und wird hier nicht unterstützt.
use hidapi::{HidApi, HidDevice};
use serde::Serialize;

pub const DOCK_VID: u16 = 0x24AE;
pub const P5_PLUS_PID: u16 = 0x4827;
pub const P6_PLUS_PID: u16 = 0x4825;

const REPORT_OUT: u8 = 0xBA;
const REPORT_FEAT: u8 = 0x08;
const USAGE_PAGE_CMD: u16 = 0xFF00;
const USAGE_CMD: u16 = 0x000E;

const OK_ACK: u8 = 0x01;
const BUSY_ACK: u8 = 0x02;

// Telink_Base-Op-Codes (offizielle Command-Map „jM" im Web-Treiber):
const OP_GET_FIRMWARE: u8 = 0xA1;
const OP_SET_LIGHT_EFFECT: u8 = 0xC0; // [mode, brightness, speed, r, g, b]
const OP_GET_LIGHT_EFFECT: u8 = 0xC1; // [mode] → [mode, brightness, speed, r, g, b]
const OP_SET_CURRENT_EFFECT: u8 = 0xC2; // [mode]
const OP_GET_CURRENT_EFFECT: u8 = 0xC3; // → [modeId, chargeState, isOn]
const OP_SET_GRADIENT: u8 = 0xC4; // [mode, ledIndex 0-15, r, g, b, brightness]
const OP_GET_GRADIENT: u8 = 0xC5; // [mode, ledIndex] → [r, g, b, brightness]
const OP_SWITCH_LIGHT: u8 = 0xD0; // [on?1:0]

/// Lichtband-Effekte 1-6 (P5 PLUS & P6 PLUS, Manifest-Liste „CI"):
/// 1 Spektrum-Zyklus, 2 Zauberfarbe, 3 Sternchen, 4 Einfarbig-Atmen,
/// 5 Einfarbig-Konstant, 6 Links-Rechts-Verlauf (Gradient über LED 0/15).
pub const MAX_MODE: u8 = 6;
pub const GRADIENT_MODE: u8 = 6;

#[derive(Debug, Clone, Serialize)]
pub struct DockStatus {
    pub connected: bool,
    pub pid: String,
    pub model: String,
    pub firmware: String,
    pub light_on: bool,
    pub mode: u8,
    pub brightness: u8,
    pub speed: u8,
    pub r: u8,
    pub g: u8,
    pub b: u8,
    /// Endfarbe des Verlaufs (Modus 6); bei anderen Modi = Startfarbe.
    pub r2: u8,
    pub g2: u8,
    pub b2: u8,
}

pub struct DockDevice {
    dev: HidDevice,
    pid: u16,
    /// Größe des Feature-Reports (vom ersten erfolgreichen Read gelernt);
    /// wird als Sicherheits-BufferSize für Output-Writes verwendet.
    feat_size: usize,
}

impl DockDevice {
    pub fn open() -> Result<Self, String> {
        let api = HidApi::new().map_err(|e| format!("HID-Init fehlgeschlagen: {e}"))?;
        let devices: Vec<_> = api
            .device_list()
            .filter(|d| {
                d.vendor_id() == DOCK_VID
                    && (d.product_id() == P5_PLUS_PID || d.product_id() == P6_PLUS_PID)
            })
            .cloned()
            .collect();
        if devices.is_empty() {
            return Err(
                "Kein Rapoo RGB-Ladedock gefunden (P5 PLUS 24AE:4827 / P6 PLUS 24AE:4825). \
                 Das normale P5 hat keine USB-RGB-Steuerung."
                    .into(),
            );
        }
        // Manifest-Filter: usagePage 0xFF00 / usage 0x0E = Command-Interface.
        let info = devices
            .iter()
            .find(|d| d.usage_page() == USAGE_PAGE_CMD && d.usage() == USAGE_CMD)
            .or_else(|| devices.iter().find(|d| d.usage_page() == USAGE_PAGE_CMD))
            .ok_or("Kein Command-Interface (0xFF00:000E) am Dock gefunden")?;
        let dev = info
            .open_device(&api)
            .map_err(|e| format!("Dock öffnen fehlgeschlagen: {e}"))?;
        Ok(Self {
            dev,
            pid: info.product_id(),
            feat_size: 0,
        })
    }

    pub fn model(&self) -> &'static str {
        if self.pid == P5_PLUS_PID {
            "P5 PLUS"
        } else {
            "P6 PLUS"
        }
    }

    /// Sendet [REPORT_OUT, op, args...] und pollt den Feature-Report, bis
    /// ACK != Busy. Gibt das Payload NACH dem ACK zurück (hidapi-Layout:
    /// buf[0]=Report-ID, buf[1]=ACK, buf[2..]=Payload).
    fn command(&mut self, op: u8, args: &[u8]) -> Result<Vec<u8>, String> {
        let mut payload = vec![REPORT_OUT, op];
        payload.extend_from_slice(args);
        self.write_report(&payload)?;

        let mut last_err = String::from("Dock antwortet nicht");
        for _ in 0..30 {
            let mut buf = [0u8; 128];
            buf[0] = REPORT_FEAT;
            let n = match self.dev.get_feature_report(&mut buf) {
                Ok(n) => n,
                Err(e) => {
                    last_err = format!("Feature-Report-Lesen fehlgeschlagen: {e}");
                    std::thread::sleep(std::time::Duration::from_millis(10));
                    continue;
                }
            };
            if self.feat_size == 0 && n > 0 {
                self.feat_size = n;
            }
            if n < 2 {
                std::thread::sleep(std::time::Duration::from_millis(10));
                continue;
            }
            match buf[1] {
                OK_ACK => return Ok(buf[2..n].to_vec()),
                BUSY_ACK => std::thread::sleep(std::time::Duration::from_millis(15)),
                other => {
                    last_err = format!("Unerwartetes ACK 0x{other:02X} vom Dock");
                    std::thread::sleep(std::time::Duration::from_millis(5));
                }
            }
        }
        Err(format!("{last_err} (ACK-Timeout)"))
    }

    /// Output-Report schreiben. Windows erwartet einen Puffer von mindestens
    /// der Report-Größe — daher Fallback-Kette: exakte Länge → gelernte
    /// Feature-Report-Größe → 65 → 129 Bytes (nullgepolstert).
    fn write_report(&self, payload: &[u8]) -> Result<(), String> {
        let mut sizes = vec![payload.len()];
        if self.feat_size > payload.len() {
            sizes.push(self.feat_size);
        }
        sizes.push(65);
        if payload.len() < 129 {
            sizes.push(129);
        }
        let mut last = String::from("unbekannt");
        for &sz in &sizes {
            let mut buf = vec![0u8; sz];
            buf[..payload.len()].copy_from_slice(payload);
            match self.dev.write(&buf) {
                Ok(_) => return Ok(()),
                Err(e) => last = e.to_string(),
            }
        }
        Err(format!("HID-Write fehlgeschlagen: {last}"))
    }

    /// 0xA1 — Firmware-Version. Antwort-Payload: Bytes 1-4 = Version
    /// (JS-Layout t[4].t[3].t[2].t[1] → hier buf[5].buf[4].buf[3].buf[2]).
    fn firmware(&mut self) -> Result<String, String> {
        let resp = self.command(OP_GET_FIRMWARE, &[])?;
        Ok(parse_firmware(&resp))
    }

    /// 0xC3 — aktueller Effekt: (modeId, light_on). Payload: [mode, chargeState, isOn].
    fn current_effect(&mut self) -> Result<(u8, bool), String> {
        let resp = self.command(OP_GET_CURRENT_EFFECT, &[])?;
        parse_current_effect(&resp).ok_or("0xC3-Antwort zu kurz".into())
    }

    /// 0xC1 — Effekt-Parameter: (brightness, speed, r, g, b).
    /// Payload: [mode, brightness, speed, r, g, b].
    fn effect_params(&mut self, mode: u8) -> Result<(u8, u8, u8, u8, u8), String> {
        let resp = self.command(OP_GET_LIGHT_EFFECT, &[mode])?;
        parse_effect_params(&resp).ok_or("0xC1-Antwort zu kurz".into())
    }

    /// 0xC5 — Gradient-LED: (r, g, b, brightness). Payload: [r, g, b, brightness].
    fn gradient_led(&mut self, mode: u8, led: u8) -> Result<(u8, u8, u8, u8), String> {
        let resp = self.command(OP_GET_GRADIENT, &[mode, led])?;
        parse_gradient_led(&resp).ok_or("0xC5-Antwort zu kurz".into())
    }
}

// ---------------------------------------------------------------------------
// Reine Parse-Funktionen (Input = Payload NACH dem ACK, d. h. Index 0 =
// erstes Payload-Byte; Unit-Tests ohne Hardware möglich).
// ---------------------------------------------------------------------------

fn parse_firmware(payload: &[u8]) -> String {
    // Treiber liest version = t[4].t[3].t[2].t[1] (t[0]=ACK); hier ist
    // payload = t[1..] → version = payload[3].payload[2].payload[1].payload[0].
    if payload.len() >= 4 {
        let v = u32::from_le_bytes([payload[0], payload[1], payload[2], payload[3]]);
        return format!(
            "{}.{}.{}.{}",
            (v >> 24) & 0xFF,
            (v >> 16) & 0xFF,
            (v >> 8) & 0xFF,
            v & 0xFF
        );
    }
    payload
        .iter()
        .map(|b| format!("{b:02X}"))
        .collect::<Vec<_>>()
        .join(" ")
}

/// 0xC3-Payload: [modeId, chargeState, isOn] → (mode, on).
fn parse_current_effect(payload: &[u8]) -> Option<(u8, bool)> {
    if payload.len() < 3 {
        return None;
    }
    Some((payload[0], payload[2] == 1))
}

/// 0xC1-Payload: [mode, brightness, speed, r, g, b].
fn parse_effect_params(payload: &[u8]) -> Option<(u8, u8, u8, u8, u8)> {
    if payload.len() < 6 {
        return None;
    }
    Some((payload[1], payload[2], payload[3], payload[4], payload[5]))
}

/// 0xC5-Payload: [r, g, b, brightness].
fn parse_gradient_led(payload: &[u8]) -> Option<(u8, u8, u8, u8)> {
    if payload.len() < 4 {
        return None;
    }
    Some((payload[0], payload[1], payload[2], payload[3]))
}

// ---------------------------------------------------------------------------
// Öffentliche API (von den Tauri-Commands in main.rs aufgerufen)
// ---------------------------------------------------------------------------

pub fn get_status() -> Result<DockStatus, String> {
    let mut dock = DockDevice::open()?;
    let firmware = dock.firmware()?;
    let (mode, on) = dock.current_effect()?;
    let (brightness, speed, r, g, b, r2, g2, b2) = if mode == GRADIENT_MODE {
        let (br, cr, cg, cb) = dock.gradient_led(mode, 0)?;
        let (_, cr2, cg2, cb2) = dock.gradient_led(mode, 15)?;
        (br, 0, cr, cg, cb, cr2, cg2, cb2)
    } else {
        let (br, sp, cr, cg, cb) = dock.effect_params(mode)?;
        (br, sp, cr, cg, cb, cr, cg, cb)
    };
    Ok(DockStatus {
        connected: true,
        pid: format!("0x{:04X}", dock.pid),
        model: dock.model().to_string(),
        firmware,
        light_on: on,
        mode,
        brightness,
        speed,
        r,
        g,
        b,
        r2,
        g2,
        b2,
    })
}

/// Effekt setzen: 0xC0 (Parameter) + 0xC2 (aktivieren), wie der offizielle
/// Treiber (setLightEffect + setCurrentEffect).
pub fn apply_effect(mode: u8, brightness: u8, speed: u8, r: u8, g: u8, b: u8) -> Result<(), String> {
    if mode == 0 || mode > MAX_MODE {
        return Err(format!("Ungültiger Effekt-Modus {mode} (erlaubt 1-{MAX_MODE})"));
    }
    let mut dock = DockDevice::open()?;
    dock.command(OP_SET_LIGHT_EFFECT, &[mode, brightness, speed, r, g, b])?;
    dock.command(OP_SET_CURRENT_EFFECT, &[mode])?;
    Ok(())
}

/// Licht an/aus (0xD0).
pub fn set_power(on: bool) -> Result<(), String> {
    let mut dock = DockDevice::open()?;
    dock.command(OP_SWITCH_LIGHT, &[if on { 1 } else { 0 }])?;
    Ok(())
}

/// Verlauf setzen (Modus 6): zwei 0xC4-Writes (LED 0 + LED 15) + 0xC2 —
/// exakt die Treiber-Logik für Gradient-Effekte.
pub fn set_gradient(
    mode: u8,
    brightness: u8,
    c1: (u8, u8, u8),
    c2: (u8, u8, u8),
) -> Result<(), String> {
    if mode == 0 || mode > MAX_MODE {
        return Err(format!("Ungültiger Effekt-Modus {mode} (erlaubt 1-{MAX_MODE})"));
    }
    let mut dock = DockDevice::open()?;
    dock.command(
        OP_SET_GRADIENT,
        &[mode, 0, c1.0, c1.1, c1.2, brightness],
    )?;
    dock.command(
        OP_SET_GRADIENT,
        &[mode, 15, c2.0, c2.1, c2.2, brightness],
    )?;
    dock.command(OP_SET_CURRENT_EFFECT, &[mode])?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_firmware_driver_layout() {
        // Treiber-Layout: version = t[4].t[3].t[2].t[1] (t[0]=ACK).
        // hidapi-Payload hier = t[1..] → Payload = [t1, t2, t3, t4].
        // Beispiel: t = [ACK, 0x05, 0x01, 0x00, 0x01] → "1.0.1.5"
        let payload = [0x05, 0x01, 0x00, 0x01];
        assert_eq!(parse_firmware(&payload), "1.0.1.5");
        // Zu kurze Antwort → Hex-Fallback statt Panic.
        assert_eq!(parse_firmware(&[0x01, 0x02]), "01 02");
    }

    #[test]
    fn parse_current_effect_layout() {
        // 0xC3-Payload: [modeId, chargeState, isOn]
        assert_eq!(parse_current_effect(&[3, 0, 1]), Some((3, true)));
        assert_eq!(parse_current_effect(&[1, 1, 0]), Some((1, false)));
        assert_eq!(parse_current_effect(&[2]), None);
    }

    #[test]
    fn parse_effect_params_layout() {
        // 0xC1-Payload: [mode, brightness, speed, r, g, b]
        assert_eq!(
            parse_effect_params(&[5, 80, 40, 255, 0, 128]),
            Some((80, 40, 255, 0, 128))
        );
        assert_eq!(parse_effect_params(&[5, 80]), None);
    }

    #[test]
    fn parse_gradient_led_layout() {
        // 0xC5-Payload: [r, g, b, brightness]
        assert_eq!(parse_gradient_led(&[10, 20, 30, 90]), Some((10, 20, 30, 90)));
        assert_eq!(parse_gradient_led(&[1, 2]), None);
    }

    #[test]
    fn status_serializes_snake_case() {
        let s = DockStatus {
            connected: true,
            pid: "0x4827".into(),
            model: "P5 PLUS".into(),
            firmware: "1.0.1.5".into(),
            light_on: true,
            mode: 3,
            brightness: 80,
            speed: 40,
            r: 1,
            g: 2,
            b: 3,
            r2: 1,
            g2: 2,
            b2: 3,
        };
        let json = serde_json::to_value(&s).unwrap();
        assert_eq!(json["light_on"], true);
        assert_eq!(json["mode"], 3);
        assert_eq!(json["r2"], 1);
        assert!(json.get("lightOn").is_none(), "Feld muss snake_case sein");
    }
}
