#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod dock;
mod hid;
mod live;
mod settings;
mod steam;

use hid::{DeviceInfoDto, KeyAction, KeyDto, RapooDevice};
use live::{spawn_live, stop_live, validate_config, AutoSwitchConfig, Shared, load_config, save_config};
use settings::{apply_setting, read_settings, SettingValue, Settings};
use std::sync::atomic::{AtomicBool, AtomicU64};
use std::sync::{Arc, Mutex};
use tauri::{AppHandle, Emitter, Manager, State};

pub struct AppState {
    shared: Shared,
}

#[tauri::command]
fn connect_device(state: State<'_, AppState>, app: AppHandle) -> Result<DeviceInfoDto, String> {
    let dev = RapooDevice::open()?;
    let info = dev.info_dto();
    *state.shared.device.lock().unwrap() = Some(dev);
    stop_live(&state.shared);
    spawn_live(app, state.shared.clone());
    Ok(info)
}

#[tauri::command]
fn read_all_settings(state: State<'_, AppState>, profile: u8) -> Result<Settings, String> {
    let guard = state.shared.device.lock().unwrap();
    let dev = guard.as_ref().ok_or("Kein Gerät verbunden")?;
    read_settings(dev, profile)
}

#[tauri::command]
fn set_setting(
    state: State<'_, AppState>,
    profile: u8,
    value: SettingValue,
) -> Result<Settings, String> {
    let guard = state.shared.device.lock().unwrap();
    let dev = guard.as_ref().ok_or("Kein Gerät verbunden")?;

    let current = read_settings(dev, profile)?;
    apply_setting(dev, profile, &current, &value)?;
    read_settings(dev, profile)
}

#[tauri::command]
fn backup_eeprom(state: State<'_, AppState>) -> Result<Vec<u8>, String> {
    let guard = state.shared.device.lock().unwrap();
    let dev = guard.as_ref().ok_or("Kein Gerät verbunden")?;
    dev.backup()
}

#[tauri::command]
fn restore_eeprom(state: State<'_, AppState>, data: Vec<u8>) -> Result<(), String> {
    let guard = state.shared.device.lock().unwrap();
    let dev = guard.as_ref().ok_or("Kein Gerät verbunden")?;
    dev.restore(&data)
}

#[tauri::command]
fn read_raw(state: State<'_, AppState>, address: u32, length: usize) -> Result<Vec<u8>, String> {
    let guard = state.shared.device.lock().unwrap();
    let dev = guard.as_ref().ok_or("Kein Gerät verbunden")?;
    dev.read_eeprom(address, length.min(24))
}

#[tauri::command]
fn write_raw(
    state: State<'_, AppState>,
    address: u32,
    data: Vec<u8>,
) -> Result<Vec<u8>, String> {
    let guard = state.shared.device.lock().unwrap();
    let dev = guard.as_ref().ok_or("Kein Gerät verbunden")?;
    dev.write_eeprom(address, &data)?;
    dev.read_eeprom(address, data.len())
}

#[tauri::command]
fn disconnect_device(state: State<'_, AppState>) {
    stop_live(&state.shared);
    *state.shared.device.lock().unwrap() = None;
    *state.shared.last_status.lock().unwrap() = None;
}

#[tauri::command]
fn get_device_info(state: State<'_, AppState>) -> Result<DeviceInfoDto, String> {
    let guard = state.shared.device.lock().unwrap();
    let dev = guard.as_ref().ok_or("Kein Gerät verbunden")?;
    Ok(dev.info_dto())
}

// ---------------------------------------------------------------------------
// Button mapping
// ---------------------------------------------------------------------------

#[tauri::command]
fn read_buttons(state: State<'_, AppState>, profile: u8) -> Result<Vec<KeyDto>, String> {
    let guard = state.shared.device.lock().unwrap();
    let dev = guard.as_ref().ok_or("Kein Gerät verbunden")?;
    dev.read_key_map(profile)
}

#[tauri::command]
fn write_button(
    state: State<'_, AppState>,
    profile: u8,
    slot: u8,
    action: KeyAction,
) -> Result<KeyDto, String> {
    let guard = state.shared.device.lock().unwrap();
    let dev = guard.as_ref().ok_or("Kein Gerät verbunden")?;
    dev.write_key(profile, slot, &action)
}

// ---------------------------------------------------------------------------
// Profile names & active profile
// ---------------------------------------------------------------------------

#[tauri::command]
fn get_profile_names(state: State<'_, AppState>) -> Result<Vec<String>, String> {
    let guard = state.shared.device.lock().unwrap();
    let dev = guard.as_ref().ok_or("Kein Gerät verbunden")?;
    dev.get_profile_names()
}

#[tauri::command]
fn set_profile_name(state: State<'_, AppState>, index: u8, name: String) -> Result<String, String> {
    if name.chars().count() > 12 {
        return Err("Name zu lang (max. 12 Zeichen)".into());
    }
    let guard = state.shared.device.lock().unwrap();
    let dev = guard.as_ref().ok_or("Kein Gerät verbunden")?;
    dev.set_profile_name(index, &name)
}

#[tauri::command]
fn get_current_profile(state: State<'_, AppState>) -> Result<u8, String> {
    let guard = state.shared.device.lock().unwrap();
    let dev = guard.as_ref().ok_or("Kein Gerät verbunden")?;
    dev.get_current_profile()
}

#[tauri::command]
fn set_current_profile(state: State<'_, AppState>, profile: u8) -> Result<u8, String> {
    let guard = state.shared.device.lock().unwrap();
    let dev = guard.as_ref().ok_or("Kein Gerät verbunden")?;
    dev.set_current_profile(profile)
}

// ---------------------------------------------------------------------------
// Auto profile switch (foreground process → profile)
// ---------------------------------------------------------------------------

#[tauri::command]
fn autoswitch_get_config(state: State<'_, AppState>) -> Result<AutoSwitchConfig, String> {
    Ok(state.shared.auto_config.lock().unwrap().clone())
}

#[tauri::command]
fn autoswitch_set_config(state: State<'_, AppState>, config: AutoSwitchConfig) -> Result<AutoSwitchConfig, String> {
    validate_config(&config)?;
    save_config(&config)?;
    *state.shared.auto_config.lock().unwrap() = config.clone();
    Ok(config)
}

// ---------------------------------------------------------------------------
// Steam-Spielerkennung (für die Auto-Switch-Mapping-Auswahl)
// ---------------------------------------------------------------------------

#[tauri::command]
async fn steam_scan() -> Result<Vec<steam::SteamGame>, String> {
    tauri::async_runtime::spawn_blocking(steam::scan_steam)
        .await
        .map_err(|e| format!("Steam-Scan fehlgeschlagen: {}", e))?
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn probe_unknown_regions() {
        let dev = RapooDevice::open().expect("Gerät nicht gefunden");

        println!("=== BUTTON MAP (profile 0, 0x600-0x63F) ===");
        for off in (0x0600..0x0640).step_by(16) {
            let b = dev.read_eeprom(off, 16).expect("buttons");
            println!("  {:#06X}: {}", off, b.iter().map(|x| format!("{:02X}", x)).collect::<Vec<_>>().join(" "));
        }

        println!("=== PROFILE NAME AREA (0x9C0-0xA00) ===");
        for off in (0x09C0..0x0A00).step_by(16) {
            let b = dev.read_eeprom(off, 16).expect("name");
            let asc: String = b.iter().map(|&x| if (0x20..0x7F).contains(&x) { x as char } else { '.' }).collect();
            println!("  {:#06X}: {}  |{}|", off, b.iter().map(|x| format!("{:02X}", x)).collect::<Vec<_>>().join(" "), asc);
        }

        println!("=== GLOBAL 0x00-0x80 (active profile search) ===");
        for off in (0x0000..0x0080).step_by(16) {
            let b = dev.read_eeprom(off, 16).expect("global");
            let asc: String = b.iter().map(|&x| if (0x20..0x7F).contains(&x) { x as char } else { '.' }).collect();
            println!("  {:#06X}: {}  |{}|", off, b.iter().map(|x| format!("{:02X}", x)).collect::<Vec<_>>().join(" "), asc);
        }
    }

    #[test]
    fn probe_all_collections() {
        let api = hidapi::HidApi::new().unwrap();
        let devices: Vec<_> = api.device_list()
            .filter(|d| d.vendor_id() == 0x24AE && d.product_id() == 0x1412)
            .cloned().collect();

        for info in &devices {
            println!("--- {} | page={:04X} usage={:04X} iface={}",
                info.path().to_string_lossy(), info.usage_page(), info.usage(),
                info.interface_number());
        }

        for info in devices.iter().filter(|d| d.usage_page() == 0xFF00) {
            let h = match info.open_device(&api) {
                Ok(h) => h,
                Err(e) => { println!("  open err: {}", e); continue; }
            };
            let mut buf = [0u8; 64];
            match h.read_timeout(&mut buf, 3500) {
                Ok(n) => {
                    println!("  usage={:04X} READ len={} data={}", info.usage(), n,
                        buf[..n.min(64)].iter().map(|x| format!("{:02X}", x)).collect::<Vec<_>>().join(" "));
                }
                Err(e) => println!("  usage={:04X} read err: {}", info.usage(), e),
            }
        }
    }

    #[test]
    fn probe_status_report() {
        let dev = RapooDevice::open().expect("Gerät nicht gefunden");

        println!("=== get_input_report auf out ===");
        let mut b = [0u8; 33];
        b[0] = 0x07;
        match dev.out.get_input_report(&mut b) {
            Ok(n) => println!("  ok len={} data={}", n, b[..n.min(33)].iter().map(|x| format!("{:02X}", x)).collect::<Vec<_>>().join(" ")),
            Err(e) => println!("  err: {}", e),
        }

        println!("=== get_input_report auf feat ===");
        let mut b2 = [0u8; 33];
        b2[0] = 0x07;
        match dev.feat.get_input_report(&mut b2) {
            Ok(n) => println!("  ok len={} data={}", n, b2[..n.min(33)].iter().map(|x| format!("{:02X}", x)).collect::<Vec<_>>().join(" ")),
            Err(e) => println!("  err: {}", e),
        }

        println!("=== read_timeout 100ms auf out ===");
        let mut b3 = [0u8; 33];
        match dev.out.read_timeout(&mut b3, 100) {
            Ok(n) => println!("  ok len={} data={}", n, b3[..n.min(33)].iter().map(|x| format!("{:02X}", x)).collect::<Vec<_>>().join(" ")),
            Err(e) => println!("  err: {}", e),
        }

        println!("=== read_timeout 100ms auf feat ===");
        let mut b4 = [0u8; 33];
        match dev.feat.read_timeout(&mut b4, 100) {
            Ok(n) => println!("  ok len={} data={}", n, b4[..n.min(33)].iter().map(|x| format!("{:02X}", x)).collect::<Vec<_>>().join(" ")),
            Err(e) => println!("  err: {}", e),
        }
    }

    #[test]
    fn probe_ack_debug() {
        let dev = RapooDevice::open().expect("Gerät nicht gefunden");
        println!("OPEN ok");

        // Read-Request: profile 0 polling (0x0880, 4 bytes)
        let mut packet = vec![0u8; 33];
        packet[0] = 0x06;
        packet[1] = 0xA5;
        packet[2] = 0xA4;
        packet[3] = 4;
        packet[4] = 0x80;
        packet[5] = 0x08;
        match dev.out.write(&packet) {
            Ok(_) => println!("CMD gesendet"),
            Err(e) => { println!("write err: {}", e); return; }
        }

        for i in 0..40 {
            let mut buf32 = [0u8; 32];
            buf32[0] = 0x08;
            match dev.feat.get_feature_report(&mut buf32) {
                Ok(n) => println!(
                    "[32B] {:>2}: len={} data={}",
                    i,
                    n,
                    buf32[..n.min(32)].iter().map(|x| format!("{:02X}", x)).collect::<Vec<_>>().join(" ")
                ),
                Err(e) => println!("[32B] {:>2}: err {}", i, e),
            }
            std::thread::sleep(std::time::Duration::from_millis(50));
        }

        let mut buf33 = [0u8; 33];
        buf33[0] = 0x08;
        match dev.feat.get_feature_report(&mut buf33) {
            Ok(n) => println!(
                "[33B] len={} data={}",
                n,
                buf33[..n.min(33)].iter().map(|x| format!("{:02X}", x)).collect::<Vec<_>>().join(" ")
            ),
            Err(e) => println!("[33B] err {}", e),
        }

        // 5s auf Input-Reports vom feat-Handle lauschen (Report 7?)
        let mut ib = [0u8; 64];
        let t0 = std::time::Instant::now();
        while t0.elapsed().as_secs() < 5 {
            match dev.feat.read_timeout(&mut ib, 500) {
                Ok(n) if n > 0 => println!(
                    "FEAT-IN len={} data={}",
                    n,
                    ib[..n].iter().map(|x| format!("{:02X}", x)).collect::<Vec<_>>().join(" ")
                ),
                Ok(_) => {}
                Err(e) => { println!("FEAT-IN err {}", e); break; }
            }
        }
    }

    #[test]
    fn probe_live_device() {
        let dev = RapooDevice::open().expect("Gerät nicht gefunden");
        println!("INFO: {:?}", dev.info_dto());
        let s = read_settings(&dev, 0).expect("Settings lesen fehlgeschlagen");
        println!("POLLING: {} Hz (code {})", s.polling_hz, s.polling_code);
        println!("SCAN: {}", s.scan_hz);
        println!("LOD: {} (idx {})", s.lod_mm, s.lod_index);
        println!("DPI: {:?} (count {})", s.dpi_x, s.dpi_count);
        println!("ACTIVE STAGE: {}", s.active_stage);
        println!("MOTION SYNC: {}", s.motion_sync);
        println!("DEBOUNCE: {}/{} ms", s.debounce_press, s.debounce_release);
        println!("SLEEP: {} min", s.sleep_minutes);
        println!("ANGLE: {}°", s.sensor_angle);
        println!("RF PROTOCOL: {}", s.rf_protocol);
        println!("SENSOR MODE: {:?}", s.sensor_mode);
    }

    #[test]
    fn probe_profile_switch() {
        use super::hid::{profile_base, OFF_DPI_X};

        let dev = RapooDevice::open().expect("Gerät nicht gefunden");

        // DPI-Referenzen aus den Profilen (DPI_X, 7 u16 LE).
        let dpi = |prof: u8| -> Vec<u16> {
            let raw = dev.read_eeprom(profile_base(prof) + OFF_DPI_X, 14).expect("dpi");
            (0..7).map(|i| u16::from_le_bytes([raw[i * 2], raw[i * 2 + 1]])).collect()
        };
        println!("DPI P0: {:?} | P1: {:?} | P2: {:?}", dpi(0), dpi(1), dpi(2));

        // Sammelt bis `n` Reports (jeder Versuch 1,5 s Timeout, max ~15 s).
        let collect = |dev: &RapooDevice, n: usize, label: &str| {
            let mut got = 0;
            let start = std::time::Instant::now();
            while got < n && start.elapsed().as_secs() < 15 {
                if let Some(raw) = dev.read_status_raw_timeout(1500) {
                    let b = &raw[1..];
                    println!(
                        "  [{}] raw: {:02x?} | prof={} stage={} dpiX={} batt={}%",
                        label,
                        raw,
                        b[11],
                        b[1],
                        u16::from_le_bytes([b[2], b[3]]),
                        b[7]
                    );
                    got += 1;
                }
            }
            if got == 0 {
                println!("  [{}] <keine Reports>", label);
            }
        };

        println!("BASELINE");
        collect(&dev, 2, "pre");

        println!("A) write [1,1] @12");
        dev.write_no_verify(12, &[1, 1]).expect("write 12");
        collect(&dev, 3, "A");

        println!("B) write [2,2] @12 (1-basiert?)");
        dev.write_no_verify(12, &[2, 2]).expect("write 12");
        collect(&dev, 3, "B");

        println!("C) write [1,0,0,0] @32 (RECEIVER_RF)");
        let orig32 = dev.read_eeprom(32, 4).unwrap_or(vec![0; 4]);
        println!("  Reg32 vor: {:?}", orig32);
        dev.write_no_verify(32, &[1, 0, 0, 0]).expect("write 32");
        collect(&dev, 3, "C");

        // Zurücksetzen.
        let _ = dev.write_no_verify(12, &[0, 0]);
        let _ = dev.write_no_verify(32, &orig32);
        println!("RESET");
        collect(&dev, 2, "post");
    }

    /// Community-Protokoll (Thirt927/rapoo-vt3s-autoswitch, docs/PROTOCOL.md):
    /// Der aktive-Profile-Zeiger liegt bei Bank 0x01, Addr 0x0C. In unserem
    /// Frame-Layout (addr32 = bank<<8 | addr) ist das Adresse 0x010C. Bisherige
    /// Versuche (Addr 12/32/44) schrieben alle nach Bank 0x00 (COMM) — daher
    /// "ge-ACKt aber ignoriert".
    #[test]
    fn probe_bank_pointer() {
        let dev = RapooDevice::open().expect("Gerät nicht gefunden");

        let show = |dev: &RapooDevice, label: &str| {
            // Reports kommen ~alle 3 s — mit 3,5 s Timeout sicher einen einsammeln.
            match dev.read_status_raw_timeout(3500) {
                Some(raw) => {
                    let b = &raw[1..];
                    println!(
                        "  [{}] prof={} dpiX={} stage={} poll={}",
                        label,
                        b[11],
                        u16::from_le_bytes([b[2], b[3]]),
                        b[1],
                        b[10]
                    );
                }
                None => println!("  [{}] (kein Report)", label),
            }
        };

        println!("BASELINE");
        show(&dev, "pre1");
        show(&dev, "pre2");

        // Bank 0x01 = PROFILE-INFO-Bank (Zeiger-Register). Region lesen.
        let region = dev.read_eeprom(0x0100, 16).expect("read 0x0100");
        println!("Bank 0x01 (0x0100..0x010F): {:02x?}", region);
        let ptr = dev.read_eeprom(0x010C, 1).expect("read 0x010C");
        println!("Pointer 0x010C = {:02x?}", ptr);
        let orig = ptr[0];

        // Zum Vergleich: was liegt bei der alten "Adresse 12" (Bank 0x00)?
        let comm = dev.read_eeprom(0x000C, 4).unwrap_or_default();
        println!("Bank 0x00 @0x0C: {:02x?}", comm);

        println!("WRITE 1 -> 0x010C (1 Byte)");
        dev.write_no_verify(0x010C, &[1]).expect("write 0x010C");
        for i in 0..4 {
            show(&dev, &format!("w1-{}", i));
        }

        println!("WRITE [1,1] -> 0x010C (2 Bytes, falls 1 Byte nicht reicht)");
        dev.write_no_verify(0x010C, &[1, 1]).expect("write 0x010C 2B");
        for i in 0..3 {
            show(&dev, &format!("w2-{}", i));
        }

        // RESET: ursprünglichen Wert zurückschreiben.
        println!("RESET -> 0x010C = {:02x?}", orig);
        dev.write_no_verify(0x010C, &[orig]).expect("restore");
        show(&dev, "post1");
        show(&dev, "post2");

        // Sanity: EEPROM-Lesen funktioniert weiterhin?
        let dpi = dev.read_eeprom(0x0600 + 648, 4).expect("dpi sanity");
        println!("Sanity DPI_X P0 (4B): {:02x?}", dpi);
    }

    /// E2E über die echten API-Funktionen: set/get_current_profile über das
    /// Pointer-Register 0x010C (Switch + Restore).
    #[test]
    fn test_profile_switch_e2e() {
        let dev = RapooDevice::open().expect("Gerät nicht gefunden");
        let orig = dev.get_current_profile().expect("get current");
        println!("aktives Profil: {}", orig);

        let target = (orig + 1) % 8;
        let back = dev.set_current_profile(target).expect("switch");
        assert_eq!(back, target, "set_current_profile bestätigt falsches Profil");
        let now = dev.get_current_profile().expect("get after switch");
        println!("nach Switch: {}", now);
        assert_eq!(now, target, "Pointer-Register spiegelt das neue Profil nicht");

        dev.set_current_profile(orig).expect("restore");
        let restored = dev.get_current_profile().expect("get after restore");
        println!("nach Restore: {}", restored);
        assert_eq!(restored, orig);
    }

    /// Tastaturtasten-Sonde (Typ 0/2): Speichert die Firmware einzelne
    /// Tastaturtasten (HID-Usage, z. B. F5 = 0x3E) und Modifikator-Kombis?
    /// Format aus dem offiziellen AHUB-Webdriver (VTNrf54LKeys.disposeSend):
    ///   Typ 0: [00 00 <code> 00]   — einzelne Taste (HID-Usage)
    ///   Typ 2: [02 <code1> <modBits> <code2>] — Kombi (Bit i = Mod 0xE0+i)
    /// Slot 7 = in der VT3-Layout ungenutzt (physische Tasten: 0-6, 9, 10, 13)
    /// → sicherer Sonden-Slot. Wird am Ende auf den Originalwert zurückgesetzt.
    #[test]
    fn probe_keyboard_key() {
        let dev = RapooDevice::open().expect("Gerät nicht gefunden");
        let profile = dev.get_current_profile().expect("current profile");
        println!("Aktives Profil: {}", profile);

        let keys = dev.read_key_map(profile).expect("keymap lesen");
        let orig = keys[7].raw;
        println!("Slot 7 original: {:02x?} (kind={})", orig, keys[7].kind);

        // F5 als Einzeltaste (Typ 0).
        let dto = dev
            .write_key(profile, 7, &KeyAction::Raw([0, 0, 0x3E, 0]))
            .expect("write F5");
        println!("Readback F5:       {:02x?} kind={}", dto.raw, dto.kind);
        assert_eq!(
            dto.raw,
            [0, 0, 0x3E, 0],
            "Firmware speichert Typ 0 (Einzel-Taste) nicht!"
        );

        // Ctrl+F5 (Typ 2): Modifikator-Bit 0 = Ctrl_L (HID 0xE0).
        let dto2 = dev
            .write_key(profile, 7, &KeyAction::Raw([2, 0x3E, 0x01, 0x00]))
            .expect("write Ctrl+F5");
        println!("Readback Ctrl+F5:  {:02x?} kind={}", dto2.raw, dto2.kind);
        assert_eq!(
            dto2.raw,
            [2, 0x3E, 0x01, 0x00],
            "Firmware speichert Typ 2 (Kombination) nicht!"
        );

        // RESET: ursprünglichen Wert zurückschreiben und prüfen.
        dev.write_key(profile, 7, &KeyAction::Raw(orig)).expect("restore");
        let check = dev.read_key_map(profile).expect("reread");
        assert_eq!(check[7].raw, orig, "Restore fehlgeschlagen");
        println!(
            "OK — Typ 0/Typ 2 werden gespeichert (Slot 7 wiederhergestellt: {:02x?})",
            check[7].raw
        );
    }

    /// Steam-Scanner live: Bibliotheken, Appmanifests, .exe-Kandidaten (PUBG).
    #[test]
    fn test_steam_scan() {
        let games = steam::scan_steam().expect("Steam-Scan");
        println!("{} Steam-Spiele gefunden:", games.len());
        for g in &games {
            println!("  [{}] {} — {}", g.appid, g.name, g.library);
            for e in g.exes.iter().take(6) {
                println!("       {:>5} MB  {}", e.size_mb, e.name);
            }
        }
        assert!(!games.is_empty(), "keine Steam-Spiele gefunden");
        if let Some(pubg) = games.iter().find(|g| g.appid == 578080) {
            let exe = pubg
                .exes
                .iter()
                .find(|e| e.name.eq_ignore_ascii_case("TslGame.exe"))
                .expect("TslGame.exe fehlt in der PUBG-.exe-Liste");
            println!("PUBG-Game-Exe: {}", exe.path);
            assert!(std::path::Path::new(&exe.path).is_file());
        } else {
            println!("(PUBG auf dieser Maschine nicht installiert)");
        }
    }

    #[test]
    fn probe_new_features() {
        let dev = RapooDevice::open().expect("Gerät nicht gefunden");

        println!("=== PROFILE NAMES ===");
        let names = dev.get_profile_names().expect("names");
        for (i, n) in names.iter().enumerate() {
            println!("  {}: |{}|", i, n);
        }

        println!("=== KEY MAP profile 0 ===");
        let keys = dev.read_key_map(0).expect("keymap");
        for k in &keys {
            println!(
                "  slot {:>2} {:?} kind={} mask={:?} double={:?} dpi={:?}",
                k.index, k.raw, k.kind, k.mouse_mask, k.double, k.dpi_code
            );
        }

        println!("=== CURRENT PROFILE ===");
        let cur = dev.get_current_profile().expect("current profile");
        println!("  current = {}", cur);

        println!("=== NAME ROUNDTRIP (profile 1) ===");
        let original = names[1].clone();
        let written = dev.set_profile_name(1, "TEST").expect("write name");
        println!("  written: |{}|", written);
        let restored = dev
            .set_profile_name(1, &original)
            .unwrap_or_else(|e| format!("restore failed: {}", e));
        println!("  restored: |{}|", restored);

        println!("=== KEY WRITE ROUNDTRIP (slot 5, same value) ===");
        let k5 = &keys[5];
        let action = KeyAction::Mouse {
            mask: k5.mouse_mask.unwrap_or(16),
            double: k5.double,
        };
        let back = dev.write_key(0, 5, &action).expect("write key");
        println!(
            "  slot 5 now {:?} kind={}",
            back.raw, back.kind
        );

        println!("=== STATUS REPORTS (10s) ===");
        for _ in 0..10 {
            match dev.read_status() {
                Some(s) => println!(
                    "  conn={} stage={} dpi={}x{} batt={} rf={} rssi={} poll={} prof={} sensor={}",
                    s.connection, s.dpi_stage, s.dpi_x, s.dpi_y,
                    s.battery_percent, s.rf_connected, s.rf_rssi,
                    s.polling_code, s.active_profile, s.sensor_mode
                ),
                None => println!("  (no report)"),
            }
        }
    }

    /// Rein lesende Sonde: Live-Statusreports (roh + geparst), KEINE Writes.
    /// Läuft parallel zur laufenden App (HID-Shared-Open auf Windows).
    #[test]
    fn probe_status_readonly() {
        let dev = RapooDevice::open().expect("Gerät nicht gefunden");
        println!("Status-Handle vorhanden: {}", dev.status.is_some());
        for i in 0..8 {
            match dev.read_status_raw_timeout(3500) {
                Some(raw) => {
                    println!(
                        "report {}: len={} id={:02x} batterie(b[7]={}) bytes={:02x?}",
                        i,
                        raw.len(),
                        raw[0],
                        raw.get(8).copied().unwrap_or(0xFF),
                        raw
                    );
                }
                None => println!("report {}: (keiner innerhalb 3.5s)", i),
            }
        }
    }
}

// ---------------------------------------------------------------------------
// Autostart (beim Windows-Start) — wird vom Tray-Menü und der UI gesetzt
// ---------------------------------------------------------------------------

/// Baut das Tray-Menü mit aktuellem Autostart-Checkbox-Zustand.
fn build_tray_menu(app: &AppHandle) -> tauri::Result<tauri::menu::Menu<tauri::Wry>> {
    use tauri::menu::{CheckMenuItem, Menu, MenuItem};
    use tauri_plugin_autostart::ManagerExt;

    let show_item = MenuItem::with_id(app, "show", "Fenster öffnen", true, None::<&str>)?;
    let autostart_on = app.autolaunch().is_enabled().unwrap_or(false);
    let autostart_item = CheckMenuItem::with_id(
        app,
        "autostart",
        "Bei Windows-Start starten",
        true,
        autostart_on,
        None::<&str>,
    )?;
    let quit_item = MenuItem::with_id(app, "quit", "Beenden", true, None::<&str>)?;
    Menu::with_items(app, &[&show_item, &autostart_item, &quit_item])
}

/// Tray-Menü nach einer Autostart-Änderung neu aufbauen, damit die
/// Checkbox den aktuellen Zustand zeigt (egal ob aus UI oder Tray ausgelöst).
fn refresh_tray_menu(app: &AppHandle) {
    if let (Ok(menu), Some(tray)) = (
        build_tray_menu(app),
        app.try_state::<tauri::tray::TrayIcon<tauri::Wry>>(),
    ) {
        let _ = tray.set_menu(Some(menu));
    }
}

#[tauri::command]
fn autostart_get(app: AppHandle) -> Result<bool, String> {
    use tauri_plugin_autostart::ManagerExt;
    app.autolaunch().is_enabled().map_err(|e| e.to_string())
}

#[tauri::command]
fn autostart_set(app: AppHandle, enabled: bool) -> Result<bool, String> {
    use tauri_plugin_autostart::ManagerExt;
    let m = app.autolaunch();
    if enabled {
        m.enable().map_err(|e| format!("Autostart aktivieren fehlgeschlagen: {e}"))?;
    } else {
        m.disable().map_err(|e| format!("Autostart deaktivieren fehlgeschlagen: {e}"))?;
    }
    refresh_tray_menu(&app);
    let _ = app.emit("autostart-changed", enabled);
    Ok(enabled)
}

// ---------------------------------------------------------------------------
// RGB-Ladedock (P5 PLUS / P6 PLUS) — Telink_Base-Protokoll, siehe dock.rs.
// Commands sind bewusst schlank (nur Writes); das Frontend ruft nach jeder
// Aktion dock_status auf, um den echten Gerätezustand zu zeigen.
// ---------------------------------------------------------------------------

#[tauri::command]
fn dock_status() -> Result<dock::DockStatus, String> {
    dock::get_status()
}

#[tauri::command]
fn dock_apply_effect(mode: u8, brightness: u8, speed: u8, r: u8, g: u8, b: u8) -> Result<(), String> {
    dock::apply_effect(mode, brightness, speed, r, g, b)
}

#[tauri::command]
fn dock_set_power(on: bool) -> Result<(), String> {
    dock::set_power(on)
}

#[tauri::command]
fn dock_set_gradient(
    mode: u8,
    brightness: u8,
    r1: u8,
    g1: u8,
    b1: u8,
    r2: u8,
    g2: u8,
    b2: u8,
) -> Result<(), String> {
    dock::set_gradient(mode, brightness, (r1, g1, b1), (r2, g2, b2))
}

/// Fenster zeigen und fokussieren (Tray-Klick, Tray-Menü, Single-Instance).
fn show_main_window(app: &AppHandle) {
    if let Some(win) = app.get_webview_window("main") {
        let _ = win.show();
        let _ = win.unminimize();
        let _ = win.set_focus();
    }
}

fn main() {
    let shared = Shared {
        device: Arc::new(Mutex::new(None)),
        last_status: Arc::new(Mutex::new(None)),
        auto_config: Arc::new(Mutex::new(load_config())),
        running: Arc::new(AtomicBool::new(false)),
        generation: Arc::new(AtomicU64::new(0)),
    };

    tauri::Builder::default()
        // Zweiter Start-Versuch (z. B. Verknüpfung-Doppelklick bei laufender
        // App): altes Fenster zeigen statt einer zweiten Instanz mit
        // konkurrierenden HID-Threads.
        .plugin(tauri_plugin_single_instance::init(|app, _args, _cwd| {
            show_main_window(app);
        }))
        .plugin(tauri_plugin_autostart::init(
            tauri_plugin_autostart::MacosLauncher::LaunchAgent,
            None,
        ))
        .manage(AppState {
            shared,
        })
        .setup(|app| {
            use tauri::tray::{MouseButton, MouseButtonState, TrayIconBuilder, TrayIconEvent};

            let menu = build_tray_menu(app.handle())?;

            let mut tray = TrayIconBuilder::new()
                .tooltip("VT3 Gen2 Hub")
                .menu(&menu)
                .show_menu_on_left_click(false)
                .show_menu_on_right_click(true)
                .on_menu_event(|app, event| match event.id().0.as_str() {
                    "show" => show_main_window(app),
                    "quit" => app.exit(0),
                    "autostart" => {
                        use tauri_plugin_autostart::ManagerExt;
                        let current = app.autolaunch().is_enabled().unwrap_or(false);
                        let result = if current {
                            app.autolaunch().disable()
                        } else {
                            app.autolaunch().enable()
                        };
                        match result {
                            Ok(_) => {
                                refresh_tray_menu(app);
                                let _ = app.emit("autostart-changed", !current);
                            }
                            Err(e) => eprintln!("Autostart umschalten fehlgeschlagen: {e}"),
                        }
                    }
                    _ => {}
                })
                .on_tray_icon_event(|tray, event| {
                    if let TrayIconEvent::Click {
                        button: MouseButton::Left,
                        button_state: MouseButtonState::Up,
                        ..
                    } = event
                    {
                        show_main_window(tray.app_handle());
                    }
                });

            // Tray-Icon: eigene Maus-Grafik (icons/tray.png), nicht das
            // generische Fenster-Icon.
            if let Ok(icon) = tauri::image::Image::from_bytes(include_bytes!("../icons/tray.png"))
            {
                tray = tray.icon(icon);
            }
            let tray = tray.build(app)?;
            app.manage(tray);

            // Fenster-Schließen blendet nur aus: Auto-Switch und
            // Statusüberwachung laufen im Tray weiter. Beenden gibt es
            // über das Tray-Menü.
            if let Some(win) = app.get_webview_window("main") {
                let win2 = win.clone();
                win.on_window_event(move |event| {
                    if let tauri::WindowEvent::CloseRequested { api, .. } = event {
                        api.prevent_close();
                        let _ = win2.hide();
                    }
                });
            }
            Ok(())
        })
        .invoke_handler(tauri::generate_handler![
            connect_device,
            get_device_info,
            read_all_settings,
            set_setting,
            backup_eeprom,
            restore_eeprom,
            read_raw,
            write_raw,
            read_buttons,
            write_button,
            get_profile_names,
            set_profile_name,
            get_current_profile,
            set_current_profile,
            autoswitch_get_config,
            autoswitch_set_config,
            disconnect_device,
            steam_scan,
            autostart_get,
            autostart_set,
            dock_status,
            dock_apply_effect,
            dock_set_power,
            dock_set_gradient,
        ])
        .run(tauri::generate_context!())
        .expect("error while running tauri application");
}
