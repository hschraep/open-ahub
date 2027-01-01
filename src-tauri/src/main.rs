#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod battery;
mod dock;
mod hid;
mod hidtopo;
mod kbdlayout;
mod live;
mod models;
mod osd;
mod pointer;
mod settings;
mod steam;
mod theme;
mod tray_icon;
mod wheel;

use hid::{format_version, version_newer, DeviceInfoDto, KeyAction, KeyDto, MacroStepDto, RapooDevice};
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
    let dev = guard.as_ref().ok_or("No device connected")?;
    read_settings(dev, profile)
}

#[tauri::command]
fn set_setting(
    state: State<'_, AppState>,
    profile: u8,
    value: SettingValue,
) -> Result<Settings, String> {
    let guard = state.shared.device.lock().unwrap();
    let dev = guard.as_ref().ok_or("No device connected")?;

    let current = read_settings(dev, profile)?;
    apply_setting(dev, profile, &current, &value)?;
    read_settings(dev, profile)
}

#[tauri::command]
fn backup_eeprom(state: State<'_, AppState>) -> Result<Vec<u8>, String> {
    let guard = state.shared.device.lock().unwrap();
    let dev = guard.as_ref().ok_or("No device connected")?;
    dev.backup()
}

#[tauri::command]
fn restore_eeprom(state: State<'_, AppState>, data: Vec<u8>) -> Result<(), String> {
    // Full-profile EEPROM restore overwrites every profile at once: require
    // expert mode (same gate as raw writes) so a compromised frontend
    // context cannot brick the device configuration unprompted.
    if !models::expert_writes() {
        return Err("Expert mode required for EEPROM restore".into());
    }
    let guard = state.shared.device.lock().unwrap();
    let dev = guard.as_ref().ok_or("No device connected")?;
    dev.restore(&data)
}

#[tauri::command]
fn read_raw(state: State<'_, AppState>, address: u32, length: usize) -> Result<Vec<u8>, String> {
    let guard = state.shared.device.lock().unwrap();
    let dev = guard.as_ref().ok_or("No device connected")?;
    dev.read_eeprom(address, length.min(24))
}

#[tauri::command]
fn write_raw(
    state: State<'_, AppState>,
    address: u32,
    data: Vec<u8>,
) -> Result<Vec<u8>, String> {
    // Raw EEPROM writes are diagnostic-only: require expert mode so a
    // compromised frontend context cannot write arbitrary addresses.
    if !models::expert_writes() {
        return Err("Expert mode required for raw EEPROM writes".into());
    }
    let guard = state.shared.device.lock().unwrap();
    let dev = guard.as_ref().ok_or("No device connected")?;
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
    let dev = guard.as_ref().ok_or("No device connected")?;
    Ok(dev.info_dto())
}

// ---------------------------------------------------------------------------
// Device model registry (multi-model support — device-models.json at the
// repo root, embedded via include_str! in models.rs)
// ---------------------------------------------------------------------------

#[tauri::command]
fn models_list() -> Vec<models::DeviceModel> {
    models::all().to_vec()
}

/// Expert mode (session-only): allows writes to models whose protocol
/// layout is not verified on real hardware. The UI confirms before
/// enabling; the flag resets when the app closes.
#[tauri::command]
fn set_expert_writes(enabled: bool) -> bool {
    models::set_expert_writes(enabled);
    models::expert_writes()
}

// ---------------------------------------------------------------------------
// Battery runtime history (forward tracking since the first report, see
// battery.rs — the mouse does not report its last-charge time)
// ---------------------------------------------------------------------------

#[tauri::command]
fn battery_history(state: State<'_, AppState>) -> Result<battery::BatterySnapshot, String> {
    Ok(state
        .shared
        .battery
        .lock()
        .unwrap()
        .snapshot(battery::now_secs()))
}

// ---------------------------------------------------------------------------
// Button mapping
// ---------------------------------------------------------------------------

#[tauri::command]
fn read_buttons(state: State<'_, AppState>, profile: u8) -> Result<Vec<KeyDto>, String> {
    let guard = state.shared.device.lock().unwrap();
    let dev = guard.as_ref().ok_or("No device connected")?;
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
    let dev = guard.as_ref().ok_or("No device connected")?;
    dev.write_key(profile, slot, &action)
}

/// Layout-aware key labels: for every layout-dependent catalog usage (letters,
/// digits, symbols), the character and VK it produces under the user's CURRENT
/// keyboard layout. The US-based catalog alone misleads on e.g. German QWERTZ:
/// usage 0x1D (labeled "Z") is the US bottom-left position = the Y key there,
/// so a button mapped to it types Y (diagnosed 27.12.2026, PUBG profile).
/// The UI labels keys by their effective character and stores the matching
/// usage — see kbdlayout.rs.
#[tauri::command]
fn keyboard_layout_map() -> Result<Vec<kbdlayout::LayoutKeyDto>, String> {
    kbdlayout::layout_key_map()
}

// ---------------------------------------------------------------------------
// Macros (12 global slots; buttons reference them as keyAttr type 5)
// ---------------------------------------------------------------------------

#[tauri::command]
fn read_macro_list(state: State<'_, AppState>) -> Result<Vec<Option<String>>, String> {
    let guard = state.shared.device.lock().unwrap();
    let dev = guard.as_ref().ok_or("No device connected")?;
    dev.read_macro_names()
}

#[tauri::command]
fn read_macro(state: State<'_, AppState>, index: u8) -> Result<hid::MacroDto, String> {
    let guard = state.shared.device.lock().unwrap();
    let dev = guard.as_ref().ok_or("No device connected")?;
    dev.read_macro(index)
}

#[tauri::command]
fn write_macro(
    state: State<'_, AppState>,
    index: u8,
    name: Option<String>,
    loop_count: u16,
    steps: Vec<MacroStepDto>,
) -> Result<hid::MacroDto, String> {
    let guard = state.shared.device.lock().unwrap();
    let dev = guard.as_ref().ok_or("No device connected")?;
    dev.write_macro(index, name.as_deref(), loop_count, &steps)
}

// ---------------------------------------------------------------------------
// Profile names & active profile
// ---------------------------------------------------------------------------

#[tauri::command]
fn get_profile_names(state: State<'_, AppState>) -> Result<Vec<String>, String> {
    let guard = state.shared.device.lock().unwrap();
    let dev = guard.as_ref().ok_or("No device connected")?;
    dev.get_profile_names()
}

#[tauri::command]
fn set_profile_name(state: State<'_, AppState>, index: u8, name: String) -> Result<String, String> {
    if name.chars().count() > 12 {
        return Err("Name too long (max. 12 characters)".into());
    }
    let guard = state.shared.device.lock().unwrap();
    let dev = guard.as_ref().ok_or("No device connected")?;
    dev.set_profile_name(index, &name)
}

#[tauri::command]
fn get_current_profile(state: State<'_, AppState>) -> Result<u8, String> {
    let guard = state.shared.device.lock().unwrap();
    let dev = guard.as_ref().ok_or("No device connected")?;
    dev.get_current_profile()
}

#[tauri::command]
fn set_current_profile(state: State<'_, AppState>, profile: u8) -> Result<u8, String> {
    let guard = state.shared.device.lock().unwrap();
    let dev = guard.as_ref().ok_or("No device connected")?;
    dev.set_current_profile(profile)
}

/// Diagnostic hook: shows the profile OSD immediately (current profile with
/// its device name, or a numbered fallback) — lets the user check position
/// and appearance without switching profiles on the device.
#[tauri::command]
fn osd_test(app: tauri::AppHandle, state: State<'_, AppState>) -> Result<(), String> {
    let profile = state
        .shared
        .last_status
        .lock()
        .unwrap()
        .as_ref()
        .map(|s| s.active_profile.min(7))
        .unwrap_or(0);
    let name = {
        let guard = state.shared.device.lock().unwrap();
        guard
            .as_ref()
            .and_then(|dev| dev.get_profile_name(profile).ok())
            .filter(|n| !n.trim().is_empty())
            .unwrap_or_else(|| format!("Profile {}", profile.saturating_add(1)))
    };
    let theme = theme::resolve(&theme::load_config(), profile);
    crate::osd::show(&app, profile, &name, &theme);
    Ok(())
}

// ---------------------------------------------------------------------------
// Themes (visual theme per profile; registry lives in the frontend)
// ---------------------------------------------------------------------------

#[tauri::command]
fn theme_get_config() -> Result<theme::ThemeConfig, String> {
    Ok(theme::load_config())
}

#[tauri::command]
fn theme_set_config(config: theme::ThemeConfig) -> Result<theme::ThemeConfig, String> {
    let cfg = theme::normalize(config);
    theme::save_config(&cfg)?;
    Ok(cfg)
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
// Steam game detection (for the auto-switch mapping picker)
// ---------------------------------------------------------------------------

#[tauri::command]
async fn steam_scan() -> Result<Vec<steam::SteamGame>, String> {
    tauri::async_runtime::spawn_blocking(steam::scan_steam)
        .await
        .map_err(|e| format!("Steam scan failed: {}", e))?
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Open the live device for a probe test, or SKIP the test when no
    /// device is available (not plugged in, or the hidraw node cannot be
    /// opened — e.g. missing udev rule on Linux). The probes are live-device
    /// tools; `cargo test` should stay green on machines without the mouse.
    /// All probe tests are #[ignore]'d: a mouse that is present but asleep or
    /// sitting on the charging dock ACK-timeouts and would fail the suite, so
    /// they run explicitly via `cargo test -- --ignored`.
    fn open_live_device() -> Option<RapooDevice> {
        match RapooDevice::open() {
            Ok(dev) => Some(dev),
            Err(e) => {
                println!("SKIP: no live device ({e})");
                None
            }
        }
    }

    /// End-to-end macro write on the live device: exercises the fixed
    /// write_macro (kick read -> packets without per-packet verify ->
    /// activate -> settle -> full verify with retries) incl. name, then
    /// deletes the slot again. Measured fw 0x0105 quirks: first write after
    /// open can be swallowed; payload only readable after activation.
    #[test]
    #[ignore = "live-device probe; run with: cargo test -- --ignored"]
    fn probe_macro_e2e() {
        use crate::hid::{MacroStepDto, MACRO_COUNT};
        let Some(dev) = open_live_device() else { return };
        let hex = |b: &[u8]| b.iter().map(|x| format!("{:02X}", x)).collect::<Vec<_>>().join(" ");
        assert!(MACRO_COUNT == 12);

        let steps = vec![
            MacroStepDto { delay: 50, press: true, key: 0x3A, ..Default::default() },
            MacroStepDto { delay: 50, press: false, key: 0x3A, ..Default::default() },
        ];
        let m = dev
            .write_macro(0, Some("ProbeTest"), 1, &steps)
            .expect("write_macro failed");
        println!("written: name={:?} loop={} steps={}", m.name, m.loop_count, m.steps.len());
        assert_eq!(m.name.as_deref(), Some("ProbeTest"));
        assert_eq!(m.loop_count, 1);
        assert_eq!(m.steps.len(), 2);
        assert_eq!(m.steps[0].key, 0x3A);
        assert!(m.steps[0].press);
        assert!(!m.steps[1].press);
        assert_eq!(m.steps[0].delay, 50);

        // Raw bytes at the payload base must match the encoder output.
        let want = crate::hid::encode_macro_payload(1, &steps);
        let raw = dev.read_eeprom(65536, 24).expect("raw read");
        println!("raw payload: {}", hex(&raw));
        assert_eq!(&raw[..want.len()], &want[..]);

        // Names list must show the macro.
        let names = dev.read_macro_names().expect("names");
        println!("names: {:?}", names);
        assert_eq!(names[0].as_deref(), Some("ProbeTest"));

        // Cleanup: delete the slot (empty payload + empty name).
        let m2 = dev.write_macro(0, None, 0, &[]).expect("delete failed");
        println!("after delete: name={:?} steps={}", m2.name, m2.steps.len());
        assert_eq!(m2.name, None);
        assert!(m2.steps.is_empty());
        let names2 = dev.read_macro_names().expect("names2");
        assert_eq!(names2[0], None);
        println!("macro e2e OK");
    }

    #[test]
    #[ignore = "live-device probe; run with: cargo test -- --ignored"]
    fn probe_unknown_regions() {
        let Some(dev) = open_live_device() else { return };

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
    #[ignore = "live-device probe; run with: cargo test -- --ignored"]
    fn probe_all_collections() {
        let api = hidapi::HidApi::new().unwrap();
        let devices: Vec<_> = api.device_list()
            .filter(|d| d.vendor_id() == 0x24AE && d.product_id() == 0x1412)
            .cloned().collect();

        // Platform-aware collection lookup (hidtopo.rs): Windows reads
        // hidapi's usage fields, Linux parses the sysfs report descriptor.
        for info in &devices {
            let cols = crate::hidtopo::device_collections(info);
            println!("--- {} | collections={:04X}:{:04X} iface={}",
                info.path().to_string_lossy(),
                cols.first().map(|c| c.0).unwrap_or(0),
                cols.first().map(|c| c.1).unwrap_or(0),
                info.interface_number());
            for (p, u) in &cols {
                println!("      {:04X}:{:04X}", p, u);
            }
        }

        for info in devices.iter().filter(|d| {
            crate::hidtopo::device_collections(d)
                .iter()
                .any(|&(p, _)| p == 0xFF00)
        }) {
            let h = match info.open_device(&api) {
                Ok(h) => h,
                Err(e) => { println!("  open err: {}", e); continue; }
            };
            let mut buf = [0u8; 64];
            match h.read_timeout(&mut buf, 3500) {
                Ok(n) => {
                    println!("  READ len={} data={}", n,
                        buf[..n.min(64)].iter().map(|x| format!("{:02X}", x)).collect::<Vec<_>>().join(" "));
                }
                Err(e) => println!("  read err: {}", e),
            }
        }
    }

    #[test]
    #[ignore = "live-device probe; run with: cargo test -- --ignored"]
    fn probe_status_report() {
        let Some(dev) = open_live_device() else { return };

        println!("=== get_input_report on out ===");
        let mut b = [0u8; 33];
        b[0] = 0x07;
        match dev.out.get_input_report(&mut b) {
            Ok(n) => println!("  ok len={} data={}", n, b[..n.min(33)].iter().map(|x| format!("{:02X}", x)).collect::<Vec<_>>().join(" ")),
            Err(e) => println!("  err: {}", e),
        }

        println!("=== get_input_report on feat ===");
        let mut b2 = [0u8; 33];
        b2[0] = 0x07;
        match dev.feat.get_input_report(&mut b2) {
            Ok(n) => println!("  ok len={} data={}", n, b2[..n.min(33)].iter().map(|x| format!("{:02X}", x)).collect::<Vec<_>>().join(" ")),
            Err(e) => println!("  err: {}", e),
        }

        println!("=== read_timeout 100ms on out ===");
        let mut b3 = [0u8; 33];
        match dev.out.read_timeout(&mut b3, 100) {
            Ok(n) => println!("  ok len={} data={}", n, b3[..n.min(33)].iter().map(|x| format!("{:02X}", x)).collect::<Vec<_>>().join(" ")),
            Err(e) => println!("  err: {}", e),
        }

        println!("=== read_timeout 100ms on feat ===");
        let mut b4 = [0u8; 33];
        match dev.feat.read_timeout(&mut b4, 100) {
            Ok(n) => println!("  ok len={} data={}", n, b4[..n.min(33)].iter().map(|x| format!("{:02X}", x)).collect::<Vec<_>>().join(" ")),
            Err(e) => println!("  err: {}", e),
        }
    }

    #[test]
    #[ignore = "live-device probe; run with: cargo test -- --ignored"]
    fn probe_ack_debug() {
        let Some(dev) = open_live_device() else { return };
        println!("OPEN ok");

        // Read request: profile 0 polling (0x0880, 4 bytes)
        let mut packet = vec![0u8; 33];
        packet[0] = 0x06;
        packet[1] = 0xA5;
        packet[2] = 0xA4;
        packet[3] = 4;
        packet[4] = 0x80;
        packet[5] = 0x08;
        match dev.out.write(&packet) {
            Ok(_) => println!("CMD sent"),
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

        // Listen for input reports on the feat handle for 5 s (report 7?)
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
    #[ignore = "live-device probe; run with: cargo test -- --ignored"]
    fn probe_live_device() {
        let Some(dev) = open_live_device() else { return };
        println!("INFO: {:?}", dev.info_dto());
        let s = read_settings(&dev, 0).expect("Failed to read settings");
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
    #[ignore = "live-device probe; run with: cargo test -- --ignored"]
    fn probe_profile_switch() {
        use super::hid::{profile_base, OFF_DPI_X};

        let Some(dev) = open_live_device() else { return };

        // DPI references from the profiles (DPI_X, 7 u16 LE).
        let dpi = |prof: u8| -> Vec<u16> {
            let raw = dev.read_eeprom(profile_base(prof) + OFF_DPI_X, 14).expect("dpi");
            (0..7).map(|i| u16::from_le_bytes([raw[i * 2], raw[i * 2 + 1]])).collect()
        };
        println!("DPI P0: {:?} | P1: {:?} | P2: {:?}", dpi(0), dpi(1), dpi(2));

        // Collects up to `n` reports (each attempt 1.5 s timeout, max ~15 s).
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
                println!("  [{}] <no reports>", label);
            }
        };

        println!("BASELINE");
        collect(&dev, 2, "pre");

        println!("A) write [1,1] @12");
        dev.write_no_verify(12, &[1, 1]).expect("write 12");
        collect(&dev, 3, "A");

        println!("B) write [2,2] @12 (1-based?)");
        dev.write_no_verify(12, &[2, 2]).expect("write 12");
        collect(&dev, 3, "B");

        println!("C) write [1,0,0,0] @32 (RECEIVER_RF)");
        let orig32 = dev.read_eeprom(32, 4).unwrap_or(vec![0; 4]);
        println!("  Reg32 before: {:?}", orig32);
        dev.write_no_verify(32, &[1, 0, 0, 0]).expect("write 32");
        collect(&dev, 3, "C");

        // Reset.
        let _ = dev.write_no_verify(12, &[0, 0]);
        let _ = dev.write_no_verify(32, &orig32);
        println!("RESET");
        collect(&dev, 2, "post");
    }

    /// Community protocol (Thirt927/rapoo-vt3s-autoswitch, docs/PROTOCOL.md):
    /// The active-profile pointer lives in bank 0x01, address 0x0C. In our
    /// frame layout (addr32 = bank<<8 | addr) that is address 0x010C. Earlier
    /// attempts (addr 12/32/44) all wrote to bank 0x00 (COMM) — hence
    /// "ACKed but ignored".
    #[test]
    #[ignore = "live-device probe; run with: cargo test -- --ignored"]
    fn probe_bank_pointer() {
        let Some(dev) = open_live_device() else { return };

        let show = |dev: &RapooDevice, label: &str| {
            // Reports arrive ~every 3 s — with a 3.5 s timeout we surely catch one.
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
                None => println!("  [{}] (no report)", label),
            }
        };

        println!("BASELINE");
        show(&dev, "pre1");
        show(&dev, "pre2");

        // Bank 0x01 = PROFILE-INFO bank (pointer register). Read the region.
        let region = dev.read_eeprom(0x0100, 16).expect("read 0x0100");
        println!("Bank 0x01 (0x0100..0x010F): {:02x?}", region);
        let ptr = dev.read_eeprom(0x010C, 1).expect("read 0x010C");
        println!("Pointer 0x010C = {:02x?}", ptr);
        let orig = ptr[0];

        // For comparison: what sits at the old "address 12" (bank 0x00)?
        let comm = dev.read_eeprom(0x000C, 4).unwrap_or_default();
        println!("Bank 0x00 @0x0C: {:02x?}", comm);

        println!("WRITE 1 -> 0x010C (1 byte)");
        dev.write_no_verify(0x010C, &[1]).expect("write 0x010C");
        for i in 0..4 {
            show(&dev, &format!("w1-{}", i));
        }

        println!("WRITE [1,1] -> 0x010C (2 bytes, in case 1 byte is not enough)");
        dev.write_no_verify(0x010C, &[1, 1]).expect("write 0x010C 2B");
        for i in 0..3 {
            show(&dev, &format!("w2-{}", i));
        }

        // RESET: write the original value back.
        println!("RESET -> 0x010C = {:02x?}", orig);
        dev.write_no_verify(0x010C, &[orig]).expect("restore");
        show(&dev, "post1");
        show(&dev, "post2");

        // Sanity: does EEPROM reading still work?
        let dpi = dev.read_eeprom(0x0600 + 648, 4).expect("dpi sanity");
        println!("Sanity DPI_X P0 (4B): {:02x?}", dpi);
    }

    /// E2E via the real API functions: set/get_current_profile through the
    /// pointer register 0x010C (switch + restore).
    #[test]
    #[ignore = "live-device probe; run with: cargo test -- --ignored"]
    fn test_profile_switch_e2e() {
        let Some(dev) = open_live_device() else { return };
        let orig = dev.get_current_profile().expect("get current");
        println!("Active profile: {}", orig);

        let target = (orig + 1) % 8;
        let back = dev.set_current_profile(target).expect("switch");
        assert_eq!(back, target, "set_current_profile confirmed the wrong profile");
        let now = dev.get_current_profile().expect("get after switch");
        println!("After switch: {}", now);
        assert_eq!(now, target, "Pointer register does not reflect the new profile");

        dev.set_current_profile(orig).expect("restore");
        let restored = dev.get_current_profile().expect("get after restore");
        println!("After restore: {}", restored);
        assert_eq!(restored, orig);
    }

    /// Keyboard-key probe (type 0/2): does the firmware store individual
    /// keyboard keys (HID usage, e.g. F5 = 0x3E) and modifier combos?
    /// Format from the official AHUB web driver (VTNrf54LKeys.disposeSend):
    ///   Type 0: [00 00 <code> 00]   — single key (HID usage)
    ///   Type 2: [02 <code1> <modBits> <code2>] — combo (bit i = mod 0xE0+i)
    /// Slot 7 = unused in the VT3 layout (physical keys: 0-6, 9, 10, 13)
    /// → safe probe slot. Restored to the original value at the end.
    #[test]
    #[ignore = "live-device probe; run with: cargo test -- --ignored"]
    fn probe_keyboard_key() {
        let Some(dev) = open_live_device() else { return };
        let profile = dev.get_current_profile().expect("current profile");
        println!("Active profile: {}", profile);

        let keys = dev.read_key_map(profile).expect("read keymap");
        let orig = keys[7].raw;
        println!("Slot 7 original: {:02x?} (kind={})", orig, keys[7].kind);

        // F5 as a single key (type 0).
        let dto = dev
            .write_key(profile, 7, &KeyAction::Raw([0, 0, 0x3E, 0]))
            .expect("write F5");
        println!("Readback F5:       {:02x?} kind={}", dto.raw, dto.kind);
        assert_eq!(
            dto.raw,
            [0, 0, 0x3E, 0],
            "Firmware does not store type 0 (single key)!"
        );

        // Ctrl+F5 (type 2): modifier bit 0 = Ctrl_L (HID 0xE0).
        let dto2 = dev
            .write_key(profile, 7, &KeyAction::Raw([2, 0x3E, 0x01, 0x00]))
            .expect("write Ctrl+F5");
        println!("Readback Ctrl+F5:  {:02x?} kind={}", dto2.raw, dto2.kind);
        assert_eq!(
            dto2.raw,
            [2, 0x3E, 0x01, 0x00],
            "Firmware does not store type 2 (combination)!"
        );

        // RESET: write the original value back and verify.
        dev.write_key(profile, 7, &KeyAction::Raw(orig)).expect("restore");
        let check = dev.read_key_map(profile).expect("reread");
        assert_eq!(check[7].raw, orig, "Restore failed");
        println!(
            "OK — type 0/type 2 are stored (slot 7 restored: {:02x?})",
            check[7].raw
        );
    }

    /// Live probe: does the firmware emit MULTIPLE mouse buttons at once
    /// (type 3, mask with >1 bit set)? Writes an R+M combo (mask 0x06) to
    /// slot 6 (Back) of the active profile and LEAVES it active — the
    /// physical press is observed by a host-side mouse-hook logger. The
    /// original value is saved for probe_combo_restore (run that after the
    /// physical test!).
    #[test]
    #[ignore = "live-device probe; run with: cargo test -- --ignored"]
    fn probe_combo_write() {
        let Some(dev) = open_live_device() else { return };
        let profile = dev.get_current_profile().expect("current profile");
        println!("Active profile: {}", profile);

        let keys = dev.read_key_map(profile).expect("read keymap");
        let orig = keys[6].raw;
        println!("Slot 6 (Back) original: {:02x?} (kind={})", orig, keys[6].kind);

        let path = std::env::temp_dir().join("combo_restore.txt");
        std::fs::write(
            &path,
            format!(
                "{} {}",
                profile,
                orig.iter().map(|b| format!("{:02x}", b)).collect::<Vec<_>>().join(" ")
            ),
        )
        .expect("write restore file");
        println!("Restore info saved to {}", path.display());

        // Right (bit1) + Middle (bit2) = 0x06, no double click.
        let dto = dev
            .write_key(profile, 6, &KeyAction::Mouse { mask: 6, double: None })
            .expect("write R+M combo");
        println!(
            "Readback: {:02x?} kind={} mask={:?} double={:?}",
            dto.raw, dto.kind, dto.mouse_mask, dto.double
        );
        assert_eq!(dto.raw, [3, 0, 6, 0], "Firmware did not store the R+M combo!");
        println!("COMBO ACTIVE on slot 6 — press the Back button physically now.");
    }

    /// Restore slot 6 (Back) after probe_combo_write.
    #[test]
    #[ignore = "live-device probe; run with: cargo test -- --ignored"]
    fn probe_combo_restore() {
        let Some(dev) = open_live_device() else { return };
        let path = std::env::temp_dir().join("combo_restore.txt");
        let content = std::fs::read_to_string(&path).expect("restore file missing");
        let mut parts = content.split_whitespace();
        let profile: u8 = parts.next().expect("profile").parse().expect("profile u8");
        let bytes: Vec<u8> = parts
            .map(|s| u8::from_str_radix(s, 16).expect("hex byte"))
            .collect();
        let orig: [u8; 4] = bytes.try_into().expect("4 bytes");

        dev.write_key(profile, 6, &KeyAction::Raw(orig)).expect("restore");
        let check = dev.read_key_map(profile).expect("reread");
        assert_eq!(check[6].raw, orig, "Restore failed");
        println!("Slot 6 restored: {:02x?} (kind={})", check[6].raw, check[6].kind);
    }

    /// Steam scanner live: libraries, app manifests, .exe candidates (PUBG).
    /// Skipped when no Steam installation / games exist on this machine.
    #[test]
    fn test_steam_scan() {
        let games = match steam::scan_steam() {
            Ok(g) => g,
            Err(e) => {
                println!("SKIP: {e}");
                return;
            }
        };
        if games.is_empty() {
            println!("SKIP: Steam installed but no games found");
            return;
        }
        println!("Found {} Steam games:", games.len());
        for g in &games {
            println!("  [{}] {} — {}", g.appid, g.name, g.library);
            for e in g.exes.iter().take(6) {
                println!("       {:>5} MB  {}", e.size_mb, e.name);
            }
        }
        if let Some(pubg) = games.iter().find(|g| g.appid == 578080) {
            let exe = pubg
                .exes
                .iter()
                .find(|e| e.name.eq_ignore_ascii_case("TslGame.exe"))
                .expect("TslGame.exe missing from the PUBG .exe list");
            println!("PUBG game exe: {}", exe.path);
            assert!(std::path::Path::new(&exe.path).is_file());
        } else {
            println!("(PUBG not installed on this machine)");
        }
    }

    #[test]
    #[ignore = "live-device probe; run with: cargo test -- --ignored"]
    fn probe_new_features() {
        let Some(dev) = open_live_device() else { return };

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

    /// Read-only probe: live status reports (raw + parsed), NO writes.
    /// Runs alongside the running app (HID shared open on Windows).
    #[test]
    #[ignore = "live-device probe; run with: cargo test -- --ignored"]
    fn probe_status_readonly() {
        let Some(dev) = open_live_device() else { return };
        println!("Status handle present: {}", dev.status.is_some());
        for i in 0..8 {
            match dev.read_status_raw_timeout(3500) {
                Some(raw) => {
                    println!(
                        "report {}: len={} id={:02x} battery(b[7]={}) bytes={:02x?}",
                        i,
                        raw.len(),
                        raw[0],
                        raw.get(8).copied().unwrap_or(0xFF),
                        raw
                    );
                }
                None => println!("report {}: (none within 3.5s)", i),
            }
        }
    }

    /// Read-only: dump the raw 4-byte keymap entries of all 8 profiles
    /// (button-mapping diagnostics — what is ACTUALLY stored, no writes).
    #[test]
    #[ignore = "live-device probe; run with: cargo test -- --ignored"]
    fn probe_keymap_dump() {
        let Some(dev) = open_live_device() else { return };
        println!("Current profile: {:?}", dev.get_current_profile());
        for p in 0..8u8 {
            let keys = dev.read_key_map(p).expect("read keymap");
            let row: Vec<String> = keys
                .iter()
                .map(|k| {
                    format!(
                        "{}:{:02x}{:02x}{:02x}{:02x}",
                        k.index, k.raw[0], k.raw[1], k.raw[2], k.raw[3]
                    )
                })
                .collect();
            println!("profile {}: {}", p, row.join(" "));
        }
    }

    /// Global key-event observer: polls GetAsyncKeyState for ALL virtual keys
    /// (keyboard AND mouse buttons) every ~4 ms and logs down/up transitions
    /// with timestamps for N seconds (env OPENAHUB_KEYEVENT_SECS, default 90).
    /// Shows exactly what Windows receives when the mapped button is pressed —
    /// including stuck modifiers, double events, or simultaneous mouse buttons.
    /// (Reading the device's keyboard collections directly yields NOTHING on
    /// Windows — the system keyboard driver consumes those input reports,
    /// verified 27.12.2026 with probe_keyboard_sniff: 0 reports captured.)
    /// Read-only. Windows-only (Win32 GetAsyncKeyState).
    #[cfg(windows)]
    #[test]
    #[ignore = "live-device probe; run with: cargo test -- --ignored"]
    fn probe_key_events() {
        use std::time::{Duration, Instant};

        extern "system" {
            fn GetAsyncKeyState(vKey: i32) -> i16;
        }

        fn vk_name(vk: u8) -> String {
            match vk {
                0x01 => "LBUTTON".into(),
                0x02 => "RBUTTON".into(),
                0x04 => "MBUTTON".into(),
                0x05 => "XBUTTON1(back)".into(),
                0x06 => "XBUTTON2(fwd)".into(),
                0x08 => "BACKSPACE".into(),
                0x09 => "TAB".into(),
                0x0D => "ENTER".into(),
                0x1B => "ESC".into(),
                0x20 => "SPACE".into(),
                0x5B | 0x5C => "WIN".into(),
                0xA0 => "LSHIFT".into(),
                0xA1 => "RSHIFT".into(),
                0xA2 => "LCTRL".into(),
                0xA3 => "RCTRL".into(),
                0xA4 => "LALT".into(),
                0xA5 => "RALT".into(),
                0x70..=0x7B => format!("F{}", vk - 0x70 + 1),
                0x41..=0x5A => (vk as char).to_string(),
                0x30..=0x39 => (vk as char).to_string(),
                _ => format!("VK{:02X}", vk),
            }
        }

        let secs: u64 = std::env::var("OPENAHUB_KEYEVENT_SECS")
            .ok()
            .and_then(|s| s.parse().ok())
            .unwrap_or(90);
        println!("OBSERVING all keys for {}s — press the buttons as instructed!", secs);
        let start = Instant::now();
        let deadline = start + Duration::from_secs(secs);
        let mut prev = vec![false; 256];
        let mut events = 0usize;
        while Instant::now() < deadline {
            for vk in 1..=254u8 {
                let down = unsafe { GetAsyncKeyState(vk as i32) } < 0;
                if down != prev[vk as usize] {
                    prev[vk as usize] = down;
                    events += 1;
                    println!(
                        "t={:>6}ms {} {}",
                        start.elapsed().as_millis(),
                        if down { "DOWN" } else { "UP  " },
                        vk_name(vk)
                    );
                }
            }
            std::thread::sleep(Duration::from_millis(4));
        }
        println!("Done — {} transitions observed.", events);
    }

    /// Generic write probe: writes 4 raw bytes to a keymap slot of a profile.
    /// Env-driven on purpose — it MUTATES the device, run only deliberately.
    /// Env: OPENAHUB_WRITE_PROFILE (0-7), OPENAHUB_WRITE_SLOT (0-14),
    ///      OPENAHUB_WRITE_BYTES (exactly 8 hex chars).
    /// Example — PUBG forward button (profile 1, slot 5) → usage 0x1C, which
    /// types Z on German QWERTZ (0x1D would type Y there):
    ///   OPENAHUB_WRITE_PROFILE=1 OPENAHUB_WRITE_SLOT=5 \
    ///   OPENAHUB_WRITE_BYTES=00001c00 cargo test probe_write_key_slot -- --nocapture
    #[test]
    #[ignore = "live-device probe; run with: cargo test -- --ignored"]
    fn probe_write_key_slot() {
        // Env-driven on purpose: without all three variables the probe is
        // skipped — it mutates the device, so it runs only when configured.
        let (profile, slot, bytes) = match (
            std::env::var("OPENAHUB_WRITE_PROFILE"),
            std::env::var("OPENAHUB_WRITE_SLOT"),
            std::env::var("OPENAHUB_WRITE_BYTES"),
        ) {
            (Ok(p), Ok(s), Ok(hex)) => {
                let profile: u8 = p.parse().expect("profile must be a number 0-7");
                let slot: u8 = s.parse().expect("slot must be a number 0-14");
                let bytes: Vec<u8> = hex
                    .as_bytes()
                    .chunks(2)
                    .map(|pair| {
                        u8::from_str_radix(std::str::from_utf8(pair).unwrap(), 16).unwrap()
                    })
                    .collect();
                assert_eq!(bytes.len(), 4, "OPENAHUB_WRITE_BYTES must be exactly 8 hex chars");
                (profile, slot, bytes)
            }
            _ => {
                println!("SKIP: set OPENAHUB_WRITE_PROFILE / _SLOT / _BYTES to run this probe");
                return;
            }
        };
        let Some(dev) = open_live_device() else { return };
        let dto = dev
            .write_key(
                profile,
                slot,
                &KeyAction::Raw([bytes[0], bytes[1], bytes[2], bytes[3]]),
            )
            .expect("write failed");
        println!(
            "profile {} slot {} now: {:02x?} (kind {:?})",
            profile, slot, dto.raw, dto.kind
        );
        assert_eq!(dto.raw, [bytes[0], bytes[1], bytes[2], bytes[3]]);
    }
}

// ---------------------------------------------------------------------------
// Autostart (at desktop login) — set from the tray menu and the UI
// ---------------------------------------------------------------------------

/// Argument the autostart entry passes to the exe. When present, the app
/// starts in the background (tray only, no window) instead of popping up.
const HIDDEN_ARG: &str = "--hidden";

/// True when this process was started via the autostart entry.
fn launched_in_background() -> bool {
    std::env::args().any(|a| a == HIDDEN_ARG)
}

/// Builds the tray menu with the current autostart checkbox state.
fn build_tray_menu(app: &AppHandle) -> tauri::Result<tauri::menu::Menu<tauri::Wry>> {
    use tauri::menu::{CheckMenuItem, Menu, MenuItem};
    use tauri_plugin_autostart::ManagerExt;

    let show_item = MenuItem::with_id(app, "show", "Open window", true, None::<&str>)?;
    let autostart_on = app.autolaunch().is_enabled().unwrap_or(false);
    let autostart_item = CheckMenuItem::with_id(
        app,
        "autostart",
        "Start at login",
        true,
        autostart_on,
        None::<&str>,
    )?;
    let quit_item = MenuItem::with_id(app, "quit", "Quit", true, None::<&str>)?;
    Menu::with_items(app, &[&show_item, &autostart_item, &quit_item])
}

/// Rebuild the tray menu after an autostart change so the checkbox shows
/// the current state (whether triggered from the UI or the tray).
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
        m.enable().map_err(|e| format!("Failed to enable autostart: {e}"))?;
    } else {
        m.disable().map_err(|e| format!("Failed to disable autostart: {e}"))?;
    }
    refresh_tray_menu(&app);
    let _ = app.emit("autostart-changed", enabled);
    Ok(enabled)
}

/// App version (sidebar label + update panel).
#[tauri::command]
fn app_version(app: AppHandle) -> String {
    app.package_info().version.to_string()
}

/// Result of the mouse firmware update check (drives the dashboard
/// notification and the tray blink).
#[derive(serde::Serialize)]
struct FirmwareUpdateStatus {
    /// Version currently on the mouse, e.g. "1.45".
    device_version: String,
    /// Latest version from the vendor manifest, e.g. "1.46".
    server_version: String,
    /// True when server_version is newer than device_version.
    update_available: bool,
}

/// Base URL of the vendor firmware manifest — the same server the official
/// driver polls for VT3 firmware.
const FW_BASE_URL: &str = "https://soft.rapoo.com/RapooDriver/Firmware/VT3";

/// Fetch the vendor firmware manifest (version.json) and return the latest
/// VT3 mouse firmware version + download URL. Blocking HTTP (ureq) — call
/// it without holding the device lock.
fn fetch_firmware_manifest() -> Result<(String, String), String> {
    let ts = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    let url = format!("{FW_BASE_URL}/version.json?t={ts}");
    let body = ureq::get(&url)
        .call()
        .map_err(|e| format!("Firmware manifest download failed: {e}"))?
        .into_string()
        .map_err(|e| format!("Firmware manifest not readable: {e}"))?;
    let json: serde_json::Value =
        serde_json::from_str(&body).map_err(|e| format!("Manifest JSON invalid: {e}"))?;
    let dev = &json["Device"][0];
    let version = dev["TransparentVersion"]
        .as_str()
        .ok_or("Manifest has no TransparentVersion")?
        .to_string();
    let file = dev["TransparentURL"]
        .as_str()
        .ok_or("Manifest has no TransparentURL")?;
    Ok((version, format!("{FW_BASE_URL}/{file}")))
}

/// Check whether a newer mouse firmware exists: reads the device MCU version
/// (command 0xA3) and compares it against the vendor manifest. The frontend
/// drives the dashboard notification and tray blink from this result.
#[tauri::command]
fn check_firmware_update(state: State<'_, AppState>) -> Result<FirmwareUpdateStatus, String> {
    let device_raw = {
        let guard = state.shared.device.lock().unwrap();
        let dev = guard.as_ref().ok_or("No device connected")?;
        dev.read_firmware_version()
            .map(|(v, _)| v)
            .ok_or("Could not read device firmware version")?
    };
    // Device lock is released here: the manifest fetch is a blocking HTTP
    // call and must not hold the device lock while it runs.
    let (server_version, _url) = fetch_firmware_manifest()?;
    Ok(FirmwareUpdateStatus {
        device_version: format_version(device_raw),
        server_version: server_version.clone(),
        update_available: version_newer(&server_version, device_raw),
    })
}

/// Start/stop the tray "update available" blink. The frontend calls this
/// after it detects a mouse-firmware or app update (and with `false` once
/// none is pending anymore).
#[tauri::command]
fn set_update_blink(app: AppHandle, active: bool) {
    tray_icon::set_blink(&app, active);
}

// ---------------------------------------------------------------------------
// Scroll speed (Windows host setting — see wheel.rs). Not a device
// register: the mouse firmware has no scroll-speed capability, the same
// way the official AHUB 2.0 drives "Windows Scroll Speed" through the OS.
// ---------------------------------------------------------------------------

#[tauri::command]
fn wheel_speed_get() -> Result<i32, String> {
    wheel::get_wheel_lines()
}

#[tauri::command]
fn wheel_speed_set(lines: i32) -> Result<i32, String> {
    wheel::set_wheel_lines(lines)
}

// ---------------------------------------------------------------------------
// Pointer speed (Windows host setting — see pointer.rs). Same family as the
// scroll speed: a system parameter (SPI_SETMOUSESPEED, 1..=20, default 10),
// not a device register. The official AHUB 2.0 exposes the same slider as
// "Windows Pointer Speed".
// ---------------------------------------------------------------------------

#[tauri::command]
fn pointer_speed_get() -> Result<i32, String> {
    pointer::get_pointer_speed()
}

#[tauri::command]
fn pointer_speed_set(speed: i32) -> Result<i32, String> {
    pointer::set_pointer_speed(speed)
}

// ---------------------------------------------------------------------------
// RGB charging dock (P5 PLUS / P6 PLUS) — Telink_Base protocol, see dock.rs.
// Commands are deliberately thin (writes only); the frontend calls
// dock_status after every action to show the real device state.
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

/// Show and focus the window (tray click, tray menu, single instance).
fn show_main_window(app: &AppHandle) {
    if let Some(win) = app.get_webview_window("main") {
        let _ = win.show();
        let _ = win.unminimize();
        let _ = win.set_focus();
    }
}

fn main() {
    // Wayland: the compositor owns toplevel placement — GTK move requests
    // (the profile OSD's top-right corner) are ignored there, and
    // always-on-top has no effect. Route the app through XWayland so window
    // positioning behaves like on Windows. An explicitly set GDK_BACKEND
    // wins (GDK_BACKEND=wayland keeps native Wayland; the OSD then lands
    // centered). No-op on Windows and plain X11 sessions.
    #[cfg(not(windows))]
    if std::env::var_os("WAYLAND_DISPLAY").is_some() && std::env::var_os("GDK_BACKEND").is_none() {
        std::env::set_var("GDK_BACKEND", "x11");
    }

    let shared = Shared {
        device: Arc::new(Mutex::new(None)),
        last_status: Arc::new(Mutex::new(None)),
        auto_config: Arc::new(Mutex::new(load_config())),
        running: Arc::new(AtomicBool::new(false)),
        generation: Arc::new(AtomicU64::new(0)),
        battery: Arc::new(Mutex::new(battery::BatteryTracker::load())),
    };

    tauri::Builder::default()
        // Second launch attempt (e.g. double-clicking the shortcut while
        // the app is running): show the old window instead of a second
        // instance with competing HID threads.
        .plugin(tauri_plugin_single_instance::init(|app, _args, _cwd| {
            show_main_window(app);
        }))
        .plugin(tauri_plugin_autostart::init(
            tauri_plugin_autostart::MacosLauncher::LaunchAgent,
            // The autostart entry launches with --hidden so the app starts
            // in the background (tray only) instead of showing its window.
            Some(vec![HIDDEN_ARG]),
        ))
        // In-app updates from GitHub Releases (signed, see scripts/release.mjs).
        .plugin(tauri_plugin_updater::Builder::new().build())
        .manage(AppState {
            shared,
        })
        .setup(|app| {
            use tauri::tray::{MouseButton, MouseButtonState, TrayIconBuilder, TrayIconEvent};

            // Self-heal stale autostart entries: versions before 0.2.0
            // registered the Run key without the --hidden argument, so
            // after an update the app still started visibly. Re-enabling
            // rewrites the command line with the args; enable() is
            // idempotent and does not touch the Task-Manager
            // startup-approved state, so a user-disabled entry stays off.
            {
                use tauri_plugin_autostart::ManagerExt;
                let m = app.autolaunch();
                if m.is_enabled().unwrap_or(false) {
                    let _ = m.enable();
                }
            }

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
                            Err(e) => eprintln!("Failed to toggle autostart: {e}"),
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

            // Tray icon: dedicated mouse graphic (icons/tray.png), not the
            // generic window icon — with a battery strip overlay (tray_icon):
            // at 100 % only a thin green border shows, the strip grows and
            // turns orange/red as the battery drains.
            if let Ok(icon) = tauri::image::Image::from_bytes(include_bytes!("../icons/tray.png"))
            {
                tray = tray.icon(icon);
            }
            let tray = tray.build(app)?;
            app.manage(tray);
            // Seed the strip from the last persisted battery level so the
            // tray is correct right at start (before the first report).
            {
                let state = app.state::<AppState>();
                let snap = state.shared.battery.lock().unwrap().snapshot(battery::now_secs());
                if snap.first_seen != 0 {
                    // Charging state is unknown at startup — the first status
                    // report (~3 s) corrects the tray icon.
                    tray_icon::update(app.handle(), snap.last_pct, false);
                }
            }

            // Profile OSD (G HUB style): small top-right overlay shown
            // briefly on every profile change. Created hidden and
            // click-through; the status loop (live.rs) triggers osd::show().
            osd::create(app.handle())?;

            // Closing the window only hides it: auto-switch and status
            // monitoring keep running in the tray. Quitting is available
            // via the tray menu.
            if let Some(win) = app.get_webview_window("main") {
                // Normal start: show the window. Autostart start (--hidden):
                // stay in the background, tray only.
                if !launched_in_background() {
                    let _ = win.show();
                    let _ = win.set_focus();
                }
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
            models_list,
            set_expert_writes,
            read_all_settings,
            set_setting,
            backup_eeprom,
            restore_eeprom,
            read_raw,
            write_raw,
            read_buttons,
            write_button,
            keyboard_layout_map,
            read_macro_list,
            read_macro,
            write_macro,
            get_profile_names,
            set_profile_name,
            get_current_profile,
            set_current_profile,
            osd_test,
            autoswitch_get_config,
            autoswitch_set_config,
            theme_get_config,
            theme_set_config,
            disconnect_device,
            battery_history,
            steam_scan,
            autostart_get,
            autostart_set,
            app_version,
            check_firmware_update,
            set_update_blink,
            wheel_speed_get,
            wheel_speed_set,
            pointer_speed_get,
            pointer_speed_set,
            dock_status,
            dock_apply_effect,
            dock_set_power,
            dock_set_gradient,
        ])
        .run(tauri::generate_context!())
        .expect("error while running tauri application");
}