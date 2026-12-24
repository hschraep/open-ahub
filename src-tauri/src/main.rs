#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod battery;
mod dock;
mod firmware;
mod hid;
mod live;
mod pointer;
mod settings;
mod steam;
mod tray_icon;
mod wheel;

use hid::{DeviceInfoDto, KeyAction, KeyDto, MacroStepDto, RapooDevice};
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
    let guard = state.shared.device.lock().unwrap();
    let dev = guard.as_ref().ok_or("No device connected")?;
    dev.write_eeprom(address, &data)?;
    dev.read_eeprom(address, data.len())
}

// ---------------------------------------------------------------------------
// Firmware update (Nordic SMP — official Rapoo packages, see firmware.rs)
// ---------------------------------------------------------------------------

const FW_BASE_URL: &str = "https://soft.rapoo.com/RapooDriver/Firmware/VT3";

/// Guards against two concurrent update attempts (the device must be
/// exclusively ours during the SMP upload).
static FW_UPDATING: AtomicBool = AtomicBool::new(false);

/// Fetches the Rapoo firmware manifest (version.json) and returns the
/// newest Nordic (MCUboot) package: (version, download URL).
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

#[derive(serde::Serialize)]
struct FirmwareCheckResult {
    /// Server package version (e.g. "1.45").
    server_version: String,
    /// Version currently on the device, formatted like the driver (e.g.
    /// "1.45"); None when unreadable.
    local_version: Option<String>,
    local_version_raw: Option<u32>,
    update_available: bool,
    download_url: String,
    connection: u8,
}

/// Compare the device firmware against the Rapoo server manifest.
#[tauri::command]
fn fw_check(state: State<'_, AppState>) -> Result<FirmwareCheckResult, String> {
    let (server_version, url) = fetch_firmware_manifest()?;
    let info = {
        let guard = state.shared.device.lock().unwrap();
        let dev = guard.as_ref().ok_or("No device connected")?;
        firmware::read_version_info(dev)
    };
    let update_available = match info.nordic_version_raw {
        Some(local) => firmware::version_newer(&server_version, local),
        // Unreadable (mouse asleep / no response): never offer a destructive
        // update on a device we cannot read. Offering it here is exactly what
        // let the user flash a sleeping mouse on 13.12.2026. They must wake
        // it and re-check.
        None => false,
    };
    Ok(FirmwareCheckResult {
        server_version,
        local_version: info.nordic_version,
        local_version_raw: info.nordic_version_raw,
        update_available,
        download_url: url,
        connection: info.connection,
    })
}

#[derive(serde::Serialize)]
struct FirmwareVersionsResult {
    hid_release: String,
    wch_version: Option<String>,
    nordic_version: Option<String>,
    nordic_version_raw: Option<u32>,
    chip_id: Option<u8>,
    connection: u8,
}

/// Current firmware versions (USB/WCH + Nordic) straight from the device.
#[tauri::command]
fn fw_versions(state: State<'_, AppState>) -> Result<FirmwareVersionsResult, String> {
    let guard = state.shared.device.lock().unwrap();
    let dev = guard.as_ref().ok_or("No device connected")?;
    let info = firmware::read_version_info(dev);
    Ok(FirmwareVersionsResult {
        hid_release: info.hid_release,
        wch_version: info.wch_version,
        nordic_version: info.nordic_version,
        nordic_version_raw: info.nordic_version_raw,
        chip_id: info.chip_id,
        connection: info.connection,
    })
}

/// Download the newest Rapoo firmware package and flash it (Nordic SMP).
/// Emits "fw-progress" events while running. The live status loop is
/// paused for the duration (exclusive device access); after the reset
/// the device reboots and the auto-reconnect logic picks it up again.
#[tauri::command]
async fn fw_update(app: AppHandle, state: State<'_, AppState>) -> Result<firmware::FirmwareUpdateResult, String> {
    if FW_UPDATING.swap(true, std::sync::atomic::Ordering::SeqCst) {
        return Err("A firmware update is already running".into());
    }
    let shared = state.shared.clone();
    let result = tauri::async_runtime::spawn_blocking(move || {
        // 1. Manifest + package download (device untouched so far).
        let (server_version, url) = fetch_firmware_manifest()?;
        let _ = app.emit(
            "fw-progress",
            firmware::FirmwareProgress {
                stage: "download".into(),
                percent: 1.0,
            },
        );
        let package = {
            use std::io::Read as _;
            let resp = ureq::get(&url)
                .call()
                .map_err(|e| format!("Firmware download failed: {e}"))?;
            let mut buf = Vec::with_capacity(600_000);
            resp.into_reader()
                .read_to_end(&mut buf)
                .map_err(|e| format!("Firmware download incomplete: {e}"))?;
            if buf.len() < 100_000 {
                return Err(format!("Downloaded package too small ({} bytes)", buf.len()));
            }
            buf
        };
        let _ = server_version;

        // 2. Pause the live loops and take exclusive device access.
        stop_live(&shared);
        std::thread::sleep(std::time::Duration::from_millis(300));
        let guard = shared.device.lock().unwrap();
        let dev = guard.as_ref().ok_or("No device connected")?;

        // 3. Flash (progress via "fw-progress" events).
        let app2 = app.clone();
        let outcome = firmware::run_update(dev, &package, move |p| {
            let _ = app2.emit("fw-progress", &p);
        });

        // 4. The device reboots into the new firmware: drop the (now dead)
        //    handles and let the status loop's auto-reconnect pick it up.
        drop(guard);
        *shared.device.lock().unwrap() = None;
        let _ = app.emit("device-lost", ());
        spawn_live(app.clone(), shared.clone());

        match outcome {
            Ok(r) => {
                let _ = app.emit("fw-update-done", &r);
                Ok(r)
            }
            Err(e) => {
                let _ = app.emit("fw-update-failed", &e);
                Err(e)
            }
        }
    })
    .await
    .map_err(|e| format!("Update task failed: {e}"))?;
    FW_UPDATING.store(false, std::sync::atomic::Ordering::SeqCst);
    result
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

    /// Raw FFI to the Windows HID API — no extra crate dependency. Used by
    /// `probe_smp_report_size` to read the descriptor's TRUE feature-report
    /// length (HidP_GetCaps), which the flawed GET-probe could not answer.
    mod hid_caps {
        use std::ffi::c_void;

        /// HIDD_CAPS layout per the Windows SDK (hid.dll). 32 USHORTs = 64 B.
        #[repr(C)]
        #[derive(Default)]
        pub struct HIDD_CAPS {
            pub usage: u16,
            pub usage_page: u16,
            pub input_report_byte_length: u16,
            pub output_report_byte_length: u16,
            pub feature_report_byte_length: u16,
            pub reserved: [u16; 17],
            pub number_link_collection_nodes: u16,
            pub number_input_button_caps: u16,
            pub number_input_value_caps: u16,
            pub number_input_data_indices: u16,
            pub number_output_button_caps: u16,
            pub number_output_value_caps: u16,
            pub number_output_data_indices: u16,
            pub number_feature_button_caps: u16,
            pub number_feature_value_caps: u16,
            pub number_feature_data_indices: u16,
        }

        pub const HIDP_STATUS_SUCCESS: u32 = 0x0011_0000;

        #[link(name = "hid")]
        extern "system" {
            pub fn HidD_GetPreparsedData(
                handle: *mut c_void,
                preparsed: *mut *mut c_void,
            ) -> i32;
            pub fn HidD_FreePreparsedData(preparsed: *mut c_void) -> i32;
            pub fn HidP_GetCaps(preparsed: *mut c_void, caps: *mut HIDD_CAPS) -> u32;
        }

        #[link(name = "kernel32")]
        extern "system" {
            pub fn CreateFileW(
                name: *const u16,
                access: u32,
                share: u32,
                security: *mut c_void,
                creation: u32,
                flags: u32,
                template: *mut c_void,
            ) -> *mut c_void;
            pub fn CloseHandle(handle: *mut c_void) -> i32;
        }
    }

    /// Definitive feature-report size for the SMP channel (report 9).
    /// HidP_GetCaps reads the system's cached parse of the device's report
    /// descriptor — it does NOT talk to the mouse, so it works even while the
    /// mouse is asleep. FeatureReportByteLength is the MAX across all feature
    /// reports; the driver uses 33 B for both report 8 and the SMP report 9,
    /// so a max of 33 confirms SMP_REPORT_SIZE = 33 (not 65). Read-only.
    #[test]
    fn probe_smp_report_size() {
        use hid_caps::*;
        use std::ffi::c_void;
        let api = hidapi::HidApi::new().expect("HID init");
        // The VT3 exposes several HID collections under one VID/PID. The
        // standard mouse collection (page 0x0001) has no feature reports; the
        // vendor collection (page 0xFF00) carries feature 8 + SMP feature 9.
        // Inspect every matching interface and report each one's caps.
        let mut best: Option<(u16, u16, u16, u16)> = None; // (feat, in, out, usage)
        for info in api
            .device_list()
            .filter(|d| d.vendor_id() == 0x24AE && d.product_id() == 0x1412)
        {
            let path = info.path().to_owned();
            let wide: Vec<u16> = path
                .to_str()
                .expect("device path is valid UTF-8")
                .encode_utf16()
                .chain(std::iter::once(0))
                .collect();
            unsafe {
                // System mice/keyboards are held exclusively by Windows: a
                // read/write open is denied, but an access-0 open still allows
                // feature reports (hidapi's own fallback). Try rw first, then 0.
                let mut handle = CreateFileW(
                    wide.as_ptr(),
                    0xC000_0000, // GENERIC_READ | GENERIC_WRITE
                    0x3,         // FILE_SHARE_READ | FILE_SHARE_WRITE
                    std::ptr::null_mut(),
                    3,           // OPEN_EXISTING
                    0,
                    std::ptr::null_mut(),
                );
                if handle.is_null() || handle == usize::MAX as *mut c_void {
                    handle = CreateFileW(
                        wide.as_ptr(),
                        0, // no access — feature reports still work for system mice
                        0x3,
                        std::ptr::null_mut(),
                        3,
                        0,
                        std::ptr::null_mut(),
                    );
                }
                let invalid = handle.is_null() || handle == usize::MAX as *mut c_void;
                if invalid {
                    println!("  iface usage=0x{:04X}: CreateFileW failed ({})", info.usage(), std::io::Error::last_os_error());
                    continue;
                }
                let mut preparsed: *mut c_void = std::ptr::null_mut();
                if HidD_GetPreparsedData(handle, &mut preparsed) == 0 {
                    CloseHandle(handle);
                    println!("  iface usage=0x{:04X}: HidD_GetPreparsedData failed", info.usage());
                    continue;
                }
                let mut caps = HIDD_CAPS::default();
                let status = HidP_GetCaps(preparsed, &mut caps);
                HidD_FreePreparsedData(preparsed);
                CloseHandle(handle);
                if status != HIDP_STATUS_SUCCESS {
                    println!("  iface usage=0x{:04X}: HidP_GetCaps failed 0x{status:08X}", info.usage());
                    continue;
                }
                println!(
                    "  iface usage=0x{:04X} page=0x{:04X}: feat={} in={} out={}",
                    caps.usage, caps.usage_page, caps.feature_report_byte_length,
                    caps.input_report_byte_length, caps.output_report_byte_length
                );
                if caps.feature_report_byte_length > 0 {
                    best = Some((
                        caps.feature_report_byte_length,
                        caps.input_report_byte_length,
                        caps.output_report_byte_length,
                        caps.usage,
                    ));
                }
            }
        }
        let (feat, inp, out, usage) = best.expect("no interface with feature reports found");
        println!("VENDOR INTERFACE (usage 0x{usage:04X}):");
        println!("  FeatureReportByteLength = {feat}");
        println!("  InputReportByteLength   = {inp}");
        println!("  OutputReportByteLength  = {out}");
    }

    /// End-to-end macro write on the live device: exercises the fixed
    /// write_macro (kick read -> packets without per-packet verify ->
    /// activate -> settle -> full verify with retries) incl. name, then
    /// deletes the slot again. Measured fw 0x0105 quirks: first write after
    /// open can be swallowed; payload only readable after activation.
    #[test]
    fn probe_macro_e2e() {
        use crate::hid::{MacroStepDto, MACRO_COUNT};
        let dev = RapooDevice::open().expect("Device not found");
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
    fn probe_unknown_regions() {
        let dev = RapooDevice::open().expect("Device not found");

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
    fn probe_connection_state() {
        let dev = RapooDevice::open().expect("Device not found");
        match dev.read_status() {
            Some(s) => println!(
                "connection={} (0=2.4G, 2=USB) battery={} profile={}",
                s.connection, s.battery_percent, s.active_profile
            ),
            None => println!("no status report within timeout"),
        }
        println!(
            "SMP write interface (usage 0x0010 / feature 9): {} | SMP read candidates: {}",
            if dev.smp.is_some() { "OPEN" } else { "MISSING" },
            dev.smp_reads.len()
        );
    }

    /// Network test: the Rapoo manifest parses and yields the Nordic
    /// (MCUboot) package URL — the same data fw_check/fw_update use.
    #[test]
    fn test_fetch_firmware_manifest() {
        let (version, url) = fetch_firmware_manifest().expect("manifest fetch failed");
        println!("server version={version} url={url}");
        assert!(!version.is_empty());
        assert!(url.starts_with("https://"));
        assert!(url.ends_with(".zip"), "unexpected package URL: {url}");
    }

    /// End-to-end backend test WITHOUT the device: manifest → download →
    /// ZIP extraction → MCUboot image parse (magic, slots, TLV hash).
    /// Verifies everything in fw_update except the SMP flash itself.
    #[test]
    fn test_firmware_package_download_and_parse() {
        let (_version, url) = fetch_firmware_manifest().expect("manifest fetch failed");
        use std::io::Read as _;
        let mut buf = Vec::with_capacity(600_000);
        ureq::get(&url)
            .call()
            .expect("download failed")
            .into_reader()
            .read_to_end(&mut buf)
            .expect("download incomplete");
        println!("downloaded {} bytes", buf.len());
        let images = firmware::parse_package(&buf).expect("package parse failed");
        assert_eq!(images.len(), 2, "expected slot0 + slot1");
        let mut slots: Vec<u8> = images.iter().map(|i| i.slot).collect();
        slots.sort();
        assert_eq!(slots, vec![0, 1]);
        for img in &images {
            println!(
                "slot {} — {} ({} bytes, tlv {} bytes)",
                img.slot,
                img.name,
                img.data.len(),
                img.tlv_hash.len()
            );
            assert!(img.data.len() > 100_000, "image too small");
            assert_eq!(img.tlv_hash.len(), 64, "TLV hash must be 64 bytes");
        }
    }

    /// Enumerate every HID interface of the VT3 (24AE:1412) and find which
    /// one carries the SMP feature report 9 / input report 11. Read-only.
    #[test]
    fn probe_smp_interface() {
        let api = hidapi::HidApi::new().expect("HID init");
        let mut found9: Vec<u16> = Vec::new();
        let found11: Vec<u16> = Vec::new();
        for d in api.device_list() {
            if d.vendor_id() != 0x24AE || d.product_id() != 0x1412 {
                continue;
            }
            println!(
                "iface={:>2} usage=0x{:04X} page=0x{:04X} release=0x{:04X} prod={:?}",
                d.interface_number(),
                d.usage(),
                d.usage_page(),
                d.release_number(),
                d.product_string().unwrap_or("?")
            );
            // Try to open this interface and probe feature 9 + feature 8.
            if let Ok(h) = d.open_device(&api) {
                // Feature 9 (SMP write channel)? Use a generous buffer so the
                // returned length is the TRUE feature-report size (hidapi
                // reports it even when the buffer is larger than the report).
                // This size is critical: HidD_SetFeature rejects a buffer that
                // does not match the descriptor's feature size.
                let mut fb = [0u8; 64];
                fb[0] = 9;
                match h.get_feature_report(&mut fb) {
                    Ok(n) => {
                        println!(
                            "   -> feature 9 OK (report size {n} B): {:02x?}",
                            &fb[..n.min(40)]
                        );
                        found9.push(d.interface_number() as u16);
                    }
                    Err(e) => println!("   -> feature 9: {e}"),
                }
                // Feature 8 (normal ack channel)?
                let mut fb8 = [0u8; 35];
                fb8[0] = 8;
                match h.get_feature_report(&mut fb8) {
                    Ok(n) => println!("   -> feature 8 OK (read {n})"),
                    Err(e) => println!("   -> feature 8: {e}"),
                }
            }
        }
        println!("interfaces with feature 9: {found9:?}");
        println!("(input 11 probed implicitly via SMP transport)");
        let _ = found11;
    }

    /// RECOVERY for a device stuck in SMP/bootloader mode (update aborted):
    /// probe for the SMP interface (confirms bootloader mode + active slot),
    /// then send start_reset (SMP op 0x05, force) — the device reboots into
    /// the intact active image. Dual-slot design: an aborted upload never
    /// touches the active slot, so a reset is always safe here.
    #[test]
    fn recovery_smp_reset() {
        let dev = RapooDevice::open().expect("Device not found");
        // SMP write interface (usage 0x0010) first so the transport's default
        // smp index points at it; the rest are scanned for input-report-11.
        let mut handles: Vec<&hidapi::HidDevice> = Vec::new();
        if let Some(smp) = &dev.smp {
            handles.push(smp);
        }
        handles.push(&dev.out);
        handles.push(&dev.feat);
        if let Some(st) = &dev.status {
            handles.push(st);
        }
        for r in &dev.smp_reads {
            handles.push(r);
        }
        let mut transport = firmware::SmpTransport::new(handles);
        let mut receiver = firmware::SmpReceiver::new();
        match transport.probe_and_get_active_slot(&mut receiver) {
            Ok(slot) => println!("SMP mode confirmed, active slot = {slot}"),
            Err(e) => println!("probe failed (device maybe not in SMP mode): {e}"),
        }
        let body = firmware::encode_reset_msg();
        let n = body.len() as u16;
        let mut pkt = vec![0x0A, 0x00, (n >> 8) as u8, (n & 0xFF) as u8, 0x00, 0x00, 0x00, 0x05];
        pkt.extend_from_slice(&body);
        match transport.send_packet(&pkt) {
            Ok(()) => println!("start_reset sent"),
            Err(e) => println!("start_reset send failed: {e}"),
        }
        // Wait for the reboot, then look for status reports again.
        std::thread::sleep(std::time::Duration::from_secs(6));
        let t0 = std::time::Instant::now();
        while t0.elapsed().as_secs() < 12 {
            if let Some(s) = dev.read_status() {
                println!(
                    "RECOVERED: conn={} batt={}% prof={}",
                    s.connection, s.battery_percent, s.active_profile
                );
                return;
            }
        }
        println!("STILL NO STATUS REPORT after reset — power-cycle the mouse.");
    }

    /// SAFE SMP handshake verification (NO flash): wake the mouse, enter SMP
    /// mode (enterUpdateMode), run the image-info handshake — the part that
    /// was never live-verified — then send start_reset so the device reboots
    /// into its EXISTING firmware. Worst case if the reset does not get
    /// through: power-cycle the mouse (switch off/on).
    #[test]
    fn probe_safe_smp_handshake() {
        let dev = RapooDevice::open().expect("Device not found");

        // 1. Wake check — the mouse must be awake (status heartbeat).
        println!("wake check: move/click the mouse if it is asleep...");
        let t0 = std::time::Instant::now();
        let mut status = None;
        while t0.elapsed().as_secs() < 10 {
            if let Some(s) = dev.read_status() {
                status = Some(s);
                break;
        }
            }
        let status = match status {
            Some(s) => {
                println!(
                    "awake: conn={} batt={}% prof={}",
                    s.connection, s.battery_percent, s.active_profile
                );
                s
            }
            None => {
                println!("ABORT: device not responding (asleep?). Move the mouse and re-run.");
                return;
            }
        };
        if dev.smp.is_none() {
            println!("ABORT: no SMP interface (usage 0x0010).");
            return;
        }

        // 2. Handle list — SMP write interface (0x0010) first.
        let mut handles: Vec<&hidapi::HidDevice> = Vec::new();
        if let Some(smp) = &dev.smp {
            handles.push(smp);
        }
        handles.push(&dev.out);
        handles.push(&dev.feat);
        if let Some(st) = &dev.status {
            handles.push(st);
        }
        for r in &dev.smp_reads {
            handles.push(r);
        }

        // 3. Enter SMP mode (variant by connection type, no fallback).
        let wireless = status.connection != 2;
        let variant: &[u8] = if wireless { &[0xB1, 0x01] } else { &[0xFF, 0xA8, 0x01] };
        println!(
            "entering SMP mode ({} variant {:02X?})...",
            if wireless { "wireless" } else { "wired" },
            variant
        );
        match firmware::enter_bootloader(&dev, variant) {
            Ok(()) => println!("enterUpdateMode: CONFIRMED — device is in SMP mode"),
            Err(e) => {
                println!("enterUpdateMode FAILED: {e} — device untouched (still normal mode).");
                return;
            }
        }
        // The official driver waits enumerationWaitMs (2000 ms) after
        // enterUpdateMode before it touches the SMP channels.
        std::thread::sleep(std::time::Duration::from_millis(2000));

        // 4. SMP handshake: image-info request → active slot. (Never verified
        //    live before; this is the point of the test.)
        let mut transport = firmware::SmpTransport::new(handles);
        let mut receiver = firmware::SmpReceiver::new();
        match transport.probe_and_get_active_slot(&mut receiver) {
            Ok(slot) => println!("SMP handshake OK — active slot = {slot}"),
            Err(e) => println!("SMP handshake FAILED: {e}"),
        }

        // 5. Always exit SMP mode (start_reset) → reboot into existing fw.
        println!("sending start_reset to exit SMP mode...");
        transport.try_exit_bootloader();

        // 6. Verify the device came back on normal firmware.
        std::thread::sleep(std::time::Duration::from_secs(4));
        let t1 = std::time::Instant::now();
        while t1.elapsed().as_secs() < 12 {
            if let Some(s) = dev.read_status() {
                println!(
                    "RECOVERED: conn={} batt={}% prof={} — mouse is back on normal firmware",
                    s.connection, s.battery_percent, s.active_profile
                );
                return;
            }
        }
        println!("WARNING: no status after reset — power-cycle the mouse (switch off/on).");
    }

    /// Diagnostic (read-only, NORMAL mode): map every HID interface and the
    /// feature report IDs it declares. HidD_GetFeature validates the report
    /// ID against the interface's preparsed descriptor BEFORE any USB
    /// traffic, and descriptors do not change with device mode — so
    /// INVALID_FUNCTION here means "this interface does not declare feature
    /// report <id>", safely, without entering SMP mode. Answers: where does
    /// SMP feature 9 actually live, and does the usage-based mapping in
    /// hid.rs (0x000E out / 0x000F feat / 0x0010 smp / 0x0011+0x0012 reads)
    /// match reality? Run with the mouse awake and NOT in SMP mode.
    #[test]
    fn probe_smp_channel_map() {
        let api = hidapi::HidApi::new().expect("HID init");
        let mut count = 0;
        for info in api
            .device_list()
            .filter(|d| d.vendor_id() == 0x24AE && d.product_id() == 0x1412)
        {
            count += 1;
            let usage = info.usage();
            let page = info.usage_page();
            let h = match info.open_device(&api) {
                Ok(h) => h,
                Err(e) => {
                    println!("page=0x{page:04X} usage=0x{usage:04X} OPEN FAILED: {e}");
                    continue;
                }
            };
            let mut declared = Vec::new();
            let mut other = Vec::new();
            for id in 1u8..=12 {
                let mut buf = vec![0u8; 65];
                buf[0] = id;
                match h.get_feature_report(&mut buf) {
                    Ok(n) => declared.push(format!("{id}(n={n},b1={})", buf[1])),
                    Err(e) => {
                        let s = format!("{e}");
                        // 0x00000001 = ERROR_INVALID_FUNCTION: the report ID
                        // is not in this interface's feature descriptor —
                        // host-side rejection, no device traffic. Anything
                        // else means "declared, device responded oddly".
                        if !s.contains("0x00000001") {
                            other.push(format!("{id}:{s}"));
                        }
                    }
                }
            }
            println!(
                "page=0x{page:04X} usage=0x{usage:04X} declared=[{}] other=[{}]",
                declared.join(" "),
                other.join(" "),
            );
        }
        println!("total vendor+std interfaces: {count}");
    }

    /// Diagnostic: wire-level evidence for the SMP handshake failure.
    ///
    /// The per-handle probe showed SetFeature(9) on usage 0x0010 IS
    /// accepted (the write reaches the device) while the ACK read via
    /// GetFeature(9) fails. Two hypotheses remain:
    ///   A) the device never entered SMP mode — enter_bootloader's
    ///      feature-8 confirmation is a stale-cache false positive — and
    ///      ignores SMP writes;
    ///   B) SMP mode IS active but the device answers on input report 11
    ///      (read interfaces) instead of feature-ACKing each chunk, so the
    ///      blocking ACK wait never observes the answer.
    /// This probe enters SMP mode, fires the image-info request WITHOUT
    /// waiting for the ACK, then dumps every input report seen on all
    /// handles plus raw GetFeature(9) results, and compares feature-8
    /// before/after enterUpdateMode (stale-cache check). Ends with
    /// start_reset + recovery check; the SMP bootloader self-heals on
    /// timeout even if the reset is ignored.
    #[test]
    fn probe_smp_wire_evidence() {
        let dev = RapooDevice::open().expect("Device not found");

        // 1. Wake check — the mouse must be awake (status heartbeat).
        println!("wake check: move/click the mouse if it is asleep...");
        let t0 = std::time::Instant::now();
        let mut status = None;
        while t0.elapsed().as_secs() < 10 {
            if let Some(s) = dev.read_status() {
                status = Some(s);
                break;
            }
        }
        let status = match status {
            Some(s) => {
                println!(
                    "awake: conn={} batt={}% prof={}",
                    s.connection, s.battery_percent, s.active_profile
                );
                s
            }
            None => {
                println!("ABORT: device not responding (asleep?). Move the mouse and re-run.");
                return;
            }
        };
        let smp = match &dev.smp {
            Some(s) => s,
            None => {
                println!("ABORT: no SMP interface (usage 0x0010).");
                return;
            }
        };

        // 2. Handles — SMP write interface (0x0010) first.
        let mut handles: Vec<&hidapi::HidDevice> = Vec::new();
        handles.push(smp);
        handles.push(&dev.out);
        handles.push(&dev.feat);
        if let Some(st) = &dev.status {
            handles.push(st);
        }
        for r in &dev.smp_reads {
            handles.push(r);
        }

        // 3. Raw enterUpdateMode write + response capture. Feature reads
        //    only answer while a response is pending (idle reads time out
        //    with 0x79 — verified), and enter_bootloader consumes the
        //    confirmation read internally. Here we print the response BYTES:
        //    they show whether the device really answers the mode switch.
        let wireless = status.connection != 2;
        let variant: &[u8] = if wireless { &[0xB1, 0x01] } else { &[0xFF, 0xA8, 0x01] };
        println!(
            "entering SMP mode ({} variant {:02X?})...",
            if wireless { "wireless" } else { "wired" },
            variant
        );
        let mut frame = vec![0u8; 33];
        frame[0] = 6; // REPORT_OUT — fixed 33-byte command report
        for (i, b) in variant.iter().enumerate() {
            frame[1 + i] = *b;
        }
        if let Err(e) = dev.out.write(&frame) {
            println!("enterUpdateMode write FAILED: {e} — device untouched.");
            return;
        }
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(3);
        let mut confirmed: Option<u8> = None;
        while std::time::Instant::now() < deadline {
            let mut buf = [0u8; 33];
            buf[0] = 8; // REPORT_FEAT
            match dev.feat.get_feature_report(&mut buf) {
                Ok(n) if n >= 2 => {
                    let len = n.min(20);
                    let status_byte = if buf[0] == 8 { buf[1] } else { buf[0] };
                    println!(
                        "enterUpdateMode response (n={n}): {:02X?} — status={status_byte}{}",
                        &buf[..len],
                        if status_byte == 2 { " (BUSY)" } else { "" }
                    );
                    if status_byte != 2 {
                        confirmed = Some(status_byte);
                        break;
                    }
                }
                Ok(n) => println!("short feature read n={n}"),
                Err(e) => println!("GetFeature(8) poll ERR {e}"),
            }
            std::thread::sleep(std::time::Duration::from_millis(100));
        }
        match confirmed {
            Some(s) => println!("enterUpdateMode CONFIRMED (status={s} != 2)"),
            None => {
                println!(
                    "enterUpdateMode NOT confirmed (no response in 3 s) — aborting before SMP writes."
                );
                return;
            }
        }
        // The official driver waits enumerationWaitMs (2000 ms) after
        // enterUpdateMode before it touches the SMP channels.
        std::thread::sleep(std::time::Duration::from_millis(2000));

        // 4. Fire-and-forget image-info request (no ACK wait).
        let packet: [u8; 9] = [0x08, 0x00, 0x00, 0x01, 0x00, 0x01, 0x00, 0x00, 0xA0];
        let mut transport = firmware::SmpTransport::new(handles.clone());
        match transport.send_packet_no_ack(&packet) {
            Ok(()) => println!("image-info request written fire-and-forget (SetFeature(9), no ACK wait)"),
            Err(e) => println!("image-info send FAILED: {e}"),
        }

        // 5. Listen: PURE input-11 reads — no GetFeature(9) polling. The
        //    wireless SMP device never feature-ACKs (GetFeature(9) blocks
        //    ~1-3 s per timeout and starves the input reads — the first
        //    capture got 2 of ~15 response reports). Feed every payload
        //    into the receiver; dump raw + assembled messages.
        println!("listening 12 s for the SMP response on input report 11...");
        let mut receiver = firmware::SmpReceiver::new();
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(12);
        let mut raw = 0usize;
        let mut slot: Option<u8> = None;
        while std::time::Instant::now() < deadline && slot.is_none() {
            for (i, h) in handles.iter().enumerate() {
                let mut buf = [0u8; 512];
                // h0 (0x0010) / h2 (0x000F) have no input endpoint —
                // their ReadFile errors are expected noise; ignore them.
                let Ok(n) = h.read_timeout(&mut buf, 30) else {
                    continue;
                };
                if n >= 2 && buf[0] == 0x0B {
                    raw += 1;
                    let count = buf[1] as usize;
                    let avail = (n - 2).min(count);
                    println!(
                        "  RAW h{i} input-11 ({avail} B): {:02X?}",
                        &buf[2..2 + avail.min(24)]
                    );
                    if avail > 0 {
                        for body in receiver.feed(&buf[2..2 + avail]) {
                            // Full dump — the image-info response is ~324 B
                            // and we need every byte to verify the CBOR fix.
                            println!("  SMP MESSAGE ({} B): {:02X?}", body.len(), &body[..]);
                            if let Some(s) = firmware::parse_image_info(&body) {
                                slot = Some(s);
                            }
                        }
                    }
                }
            }
        }
        println!("raw input-11 reports: {raw}");
        match slot {
            Some(s) => println!("*** IMAGE-INFO PARSED — ACTIVE SLOT = {s} ***"),
            None => println!("no image-info message completed in 12 s"),
        }

        // 6. Recovery: start_reset. The packet is byte-identical to the
        //    driver's (header _seq is ALWAYS 0 — verified in the bundle;
        //    only the wire chunk seq varies, and the driver continues it
        //    across messages, so we keep the session sequence). Fire-and-
        //    forget — no feature ACK exists in wireless SMP mode.
        //    Then wait UP TO 60 s: the receiver's SMP session may linger
        //    for minutes after the mouse reboots (the observed self-heal
        //    took "a long time"), so a short window can miss a working
        //    reset.
        let body = firmware::encode_reset_msg();
        let n = body.len() as u16;
        let mut pkt = vec![0x0A, 0x00, (n >> 8) as u8, (n & 0xFF) as u8, 0x00, 0x00, 0x00, 0x05];
        pkt.extend_from_slice(&body);
        println!("start_reset (session seq, fire-and-forget)...");
        let _ = transport.send_packet_no_ack(&pkt);
        let t0 = std::time::Instant::now();
        loop {
            if t0.elapsed().as_secs() >= 60 {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(500));
            if let Some(s) = dev.read_status() {
                println!(
                    "RECOVERED after {:.1} s: conn={} batt={}% prof={} — mouse is back on normal firmware",
                    t0.elapsed().as_secs_f64(), s.connection, s.battery_percent, s.active_profile
                );
                return;
            }
        }
        println!("no heartbeat within 60 s — bootloader/receiver timeout should self-heal in a few minutes.");
    }

    /// Read-only probe of the firmware versions via command 0xA3
    /// (arg 0 = USB/WCH, arg 1 = Nordic/MCUboot), port of the official
    /// driver's getFirmwareVersion.
    #[test]
    fn probe_fw_versions() {
        let dev = RapooDevice::open().expect("Device not found");
        let info = firmware::read_version_info(&dev);
        println!(
            "hid_release={} wch={:?} nordic={:?} (raw {:?}) chip={:?} conn={}",
            info.hid_release,
            info.wch_version,
            info.nordic_version,
            info.nordic_version_raw,
            info.chip_id,
            info.connection
        );
    }

    /// Compare the 0xA3 responses for arg=0 (USB/WCH) vs arg=1 (Nordic)
    /// — each sent alone with a 1.5 s settle, printing the first non-busy
    /// feature report after each.
    #[test]
    fn probe_fw_versions_debug3() {
        let dev = RapooDevice::open().expect("Device not found");
        let hex = |b: &[u8]| b.iter().map(|x| format!("{:02x}", x)).collect::<Vec<_>>().join(" ");

        // Wake check.
        println!("waiting for status heartbeat...");
        let t0 = std::time::Instant::now();
        let mut awake = false;
        while t0.elapsed().as_secs() < 8 {
            if let Some(s) = dev.read_status() {
                println!("awake: conn={} batt={}% prof={}", s.connection, s.battery_percent, s.active_profile);
                awake = true;
                break;
            }
        }
        if !awake {
            println!("NO heartbeat — mouse asleep.");
            return;
        }

        let mut baseline = Vec::new();
        // Control experiment: first flush the feature report with a 0xA4
        // EEPROM read (different content), THEN send 0xA3 — if the content
        // changes to the version response, the device really processes it.
        for conn in [0xA5u8, 0x0Au8, 0x00u8] {
            for arg in [0u8, 1u8] {
                // Flush feature report with a 0xA4 read (different content).
                {
                    let mut packet = [0u8; 33];
                    packet[0] = 0x06;
                    packet[1] = conn;
                    packet[2] = 0xA4; // CMD_READ
                    packet[3] = 16;
                    packet[4] = 0x00;
                    packet[5] = 0x06;
                    dev.out.write(&packet).expect("write 0xA4");
                    let t1 = std::time::Instant::now();
                    while t1.elapsed().as_secs() < 2 {
                        let mut buf = [0u8; 40];
                        buf[0] = 0x08;
                        if let Ok(n) = dev.feat.get_feature_report(&mut buf) {
                            if buf[0] == 0x01 {
                                baseline = buf[..n.min(40)].to_vec();
                                break;
                            }
                        }
                    }
                }
                std::thread::sleep(std::time::Duration::from_millis(300));
                let mut packet = [0u8; 33];
                packet[0] = 0x06;
                packet[1] = conn;
                packet[2] = 0xA3;
                packet[3] = arg;
                dev.out.write(&packet).expect("write 0xA3");
                let start = std::time::Instant::now();
                let mut result = String::from("(no change / timeout)");
                while start.elapsed().as_secs() < 2 {
                    let mut buf = [0u8; 40];
                    buf[0] = 0x08;
                    if let Ok(n) = dev.feat.get_feature_report(&mut buf) {
                        let len = n.min(40);
                        if buf[0] != 0x02 && buf[..len] != baseline[..] {
                            result = hex(&buf[..len.min(16)]);
                            break;
                        }
                    }
                }
                println!("conn=0x{conn:02x} arg={arg}: {result}");
                std::thread::sleep(std::time::Duration::from_millis(300));
            }
        }
    }

    #[test]
    fn probe_status_report() {
        let dev = RapooDevice::open().expect("Device not found");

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
    fn probe_ack_debug() {
        let dev = RapooDevice::open().expect("Device not found");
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
    fn probe_live_device() {
        let dev = RapooDevice::open().expect("Device not found");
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
    fn probe_profile_switch() {
        use super::hid::{profile_base, OFF_DPI_X};

        let dev = RapooDevice::open().expect("Device not found");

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
    fn probe_bank_pointer() {
        let dev = RapooDevice::open().expect("Device not found");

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
    fn test_profile_switch_e2e() {
        let dev = RapooDevice::open().expect("Device not found");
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
    fn probe_keyboard_key() {
        let dev = RapooDevice::open().expect("Device not found");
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
    fn probe_combo_write() {
        let dev = RapooDevice::open().expect("Device not found");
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
    fn probe_combo_restore() {
        let dev = RapooDevice::open().expect("Device not found");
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
    #[test]
    fn test_steam_scan() {
        let games = steam::scan_steam().expect("Steam scan");
        println!("Found {} Steam games:", games.len());
        for g in &games {
            println!("  [{}] {} — {}", g.appid, g.name, g.library);
            for e in g.exes.iter().take(6) {
                println!("       {:>5} MB  {}", e.size_mb, e.name);
            }
        }
        assert!(!games.is_empty(), "no Steam games found");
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
    fn probe_new_features() {
        let dev = RapooDevice::open().expect("Device not found");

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
    fn probe_status_readonly() {
        let dev = RapooDevice::open().expect("Device not found");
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
}

// ---------------------------------------------------------------------------
// Autostart (at Windows start) — set from the tray menu and the UI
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
        "Start at Windows login",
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
                    tray_icon::update(app.handle(), snap.last_pct);
                }
            }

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
            read_all_settings,
            set_setting,
            backup_eeprom,
            restore_eeprom,
            read_raw,
            write_raw,
            read_buttons,
            write_button,
            read_macro_list,
            read_macro,
            write_macro,
            get_profile_names,
            set_profile_name,
            get_current_profile,
            set_current_profile,
            autoswitch_get_config,
            autoswitch_set_config,
            disconnect_device,
            battery_history,
            steam_scan,
            autostart_get,
            autostart_set,
            app_version,
            wheel_speed_get,
            wheel_speed_set,
            pointer_speed_get,
            pointer_speed_set,
            dock_status,
            dock_apply_effect,
            dock_set_power,
            dock_set_gradient,
            fw_versions,
            fw_check,
            fw_update,
        ])
        .run(tauri::generate_context!())
        .expect("error while running tauri application");
}