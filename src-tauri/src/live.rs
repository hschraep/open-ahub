use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use serde::{Deserialize, Serialize};
use tauri::{AppHandle, Emitter};

use crate::battery::BatteryTracker;
use crate::hid::{RapooDevice, StatusInfo};

// ---------------------------------------------------------------------------
// Shared state between UI commands, status thread and auto-switch thread.
// ---------------------------------------------------------------------------

#[derive(Clone)]
pub struct Shared {
    pub device: Arc<Mutex<Option<RapooDevice>>>,
    /// Last received status report (written by the status thread).
    pub last_status: Arc<Mutex<Option<StatusInfo>>>,
    /// Auto-switch configuration (read by the auto-switch thread).
    pub auto_config: Arc<Mutex<AutoSwitchConfig>>,
    pub running: Arc<AtomicBool>,
    /// Incremented on every spawn_live. Threads with an old generation
    /// shut down cleanly as a result, even if running is immediately set
    /// back to true (connect -> disconnect -> connect).
    pub generation: Arc<AtomicU64>,
    /// Battery runtime tracking (battery.rs); fed by the status loop.
    pub battery: Arc<Mutex<BatteryTracker>>,
}

// ---------------------------------------------------------------------------
// Auto-switch configuration (persisted to %APPDATA%\VT3Gen2Hub\autoswitch.json)
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AutoSwitchMapping {
    /// Process name without extension, e.g. "pubg" or "chrome.exe" (case-insensitive).
    pub process: String,
    pub profile: u8,
}

/// Default: only switch for mapped programs (other programs do not trigger
/// a switch to the default profile).
fn default_only_on_match() -> bool {
    true
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AutoSwitchConfig {
    #[serde(default)]
    pub enabled: bool,
    #[serde(default)]
    pub default_profile: u8,
    /// true: only switch when a mapped process is in the foreground.
    #[serde(default = "default_only_on_match")]
    pub only_on_match: bool,
    /// true: return to the default profile when the mapped program is no
    /// longer in the foreground (game exited) and the auto-switch profile
    /// is still active.
    #[serde(default)]
    pub restore_on_exit: bool,
    #[serde(default)]
    pub mappings: Vec<AutoSwitchMapping>,
}

impl Default for AutoSwitchConfig {
    fn default() -> Self {
        Self {
            enabled: false,
            default_profile: 0,
            only_on_match: default_only_on_match(),
            restore_on_exit: false,
            mappings: vec![],
        }
    }
}

/// App data directory — %APPDATA%\VT3Gen2Hub on Windows,
/// $XDG_CONFIG_HOME/VT3Gen2Hub (fallback ~/.config/VT3Gen2Hub) elsewhere.
/// Shared by autoswitch.json, battery_history.json and theme.json.
pub fn data_dir() -> std::path::PathBuf {
    #[cfg(windows)]
    let base = std::env::var("APPDATA").unwrap_or_else(|_| ".".to_string());
    #[cfg(not(windows))]
    let base = std::env::var("XDG_CONFIG_HOME").unwrap_or_else(|_| {
        std::env::var("HOME")
            .map(|h| format!("{h}/.config"))
            .unwrap_or_else(|_| ".".to_string())
    });
    std::path::Path::new(&base).join("VT3Gen2Hub")
}

pub fn config_path() -> std::path::PathBuf {
    data_dir().join("autoswitch.json")
}

pub fn load_config() -> AutoSwitchConfig {
    std::fs::read_to_string(config_path())
        .ok()
        .and_then(|s| serde_json::from_str(&s).ok())
        .unwrap_or_default()
}

pub fn save_config(cfg: &AutoSwitchConfig) -> Result<(), String> {
    let path = config_path();
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir).map_err(|e| format!("Directory missing: {}", e))?;
    }
    let json = serde_json::to_string_pretty(cfg).map_err(|e| e.to_string())?;
    std::fs::write(&path, json).map_err(|e| format!("Config write failed: {}", e))
}

pub fn validate_config(cfg: &AutoSwitchConfig) -> Result<(), String> {
    if cfg.default_profile > 7 {
        return Err("Default profile must be 0-7".into());
    }
    for m in &cfg.mappings {
        if m.profile > 7 {
            return Err("Profile must be 0-7".into());
        }
        if m.process.trim().is_empty() {
            return Err("Process name must not be empty".into());
        }
    }
    Ok(())
}

// ---------------------------------------------------------------------------
// Foreground process detection (Windows)
// ---------------------------------------------------------------------------

#[cfg(windows)]
mod fg {
    use std::ffi::c_void;

    const PROCESS_QUERY_LIMITED_INFORMATION: u32 = 0x1000;

    extern "system" {
        fn GetForegroundWindow() -> *mut c_void;
        fn GetWindowThreadProcessId(hwnd: *mut c_void, pid: *mut u32) -> u32;
        fn OpenProcess(access: u32, inherit: i32, pid: u32) -> *mut c_void;
        fn QueryFullProcessImageNameW(
            h: *mut c_void,
            flags: u32,
            buf: *mut u16,
            len: *mut u32,
        ) -> i32;
        fn CloseHandle(h: *mut c_void) -> *mut c_void;
    }

    pub fn foreground_exe() -> Option<String> {
        unsafe {
            let hwnd = GetForegroundWindow();
            if hwnd.is_null() {
                return None;
            }
            let mut pid = 0u32;
            GetWindowThreadProcessId(hwnd, &mut pid);
            if pid == 0 {
                return None;
            }
            let h = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid);
            if h.is_null() {
                return None;
            }
            let mut buf = [0u16; 1024];
            let mut len = buf.len() as u32;
            let ok = QueryFullProcessImageNameW(h, 0, buf.as_mut_ptr(), &mut len) != 0;
            CloseHandle(h);
            if !ok {
                return None;
            }
            Some(String::from_utf16_lossy(&buf[..len as usize]))
        }
    }
}

#[cfg(not(windows))]
mod fg {
    pub fn foreground_exe() -> Option<String> {
        None
    }
}

fn base_exe_name(full_path: &str) -> String {
    let lower = full_path.to_lowercase();
    lower
        .rsplit(['\\', '/'])
        .next()
        .map(|s| s.to_string())
        .unwrap_or(lower)
}

// ---------------------------------------------------------------------------
// Threads
// ---------------------------------------------------------------------------

pub fn spawn_live(app: AppHandle, shared: Shared) {
    let gen = shared.generation.fetch_add(1, Ordering::SeqCst) + 1;
    shared.running.store(true, Ordering::SeqCst);
    let s1 = shared.clone();
    let a1 = app.clone();
    std::thread::spawn(move || status_loop(a1, s1, gen));
    let s2 = shared.clone();
    let a2 = app.clone();
    std::thread::spawn(move || autoswitch_loop(a2, s2, gen));
}

pub fn stop_live(shared: &Shared) {
    shared.running.store(false, Ordering::SeqCst);
}

/// Reads the ~3 s status heartbeat and emits "device-status" on change.
fn status_loop(app: AppHandle, shared: Shared, gen: u64) {
    let mut last: Option<StatusInfo> = None;
    let mut misses = 0u32;
    let mut lost_sent = false;
    // Last battery level drawn into the tray icon (tray_icon.rs) — only
    // re-render when the level actually changes.
    let mut last_tray_pct: Option<u8> = None;
    // Last charging state: the tray icon re-renders on change; the charging
    // OSD fires on real transitions only (first report = baseline, no OSD).
    let mut last_charging: Option<bool> = None;
    // Last active profile (osd.rs trigger): the first report after
    // connect/reconnect only establishes the baseline — no OSD for it.
    let mut last_profile: Option<u8> = None;
    // Low-battery warning state (<= 20 % while not charging): OSD hint +
    // red tray badge blink. Fires once per discharge cycle; re-arms when
    // charging starts or the level recovers above 25 % (hysteresis).
    let mut lowbat_fired = false;
    // "Charged — you can unplug" reminder (>= 90 % while charging): once
    // per charge cycle. Re-arms when charging stops or the level drops
    // below 85 % (hysteresis). The VT3 has no software charge control —
    // charging is pure hardware — so this reminder is the closest thing
    // to battery-care charge limiting the device supports.
    let mut fullbat_notified = false;

    while shared.running.load(Ordering::SeqCst) && shared.generation.load(Ordering::SeqCst) == gen {
        let st = {
            let guard = shared.device.lock().unwrap();
            guard.as_ref().and_then(|dev| dev.read_status())
        };

        match st {
            Some(s) => {
                misses = 0;
                // Feed the battery runtime tracker (throttles itself:
                // samples on level change + every 5 min, saves on change).
                shared
                    .battery
                    .lock()
                    .unwrap()
                    .on_report(s.battery_percent, crate::battery::now_secs());
                // Tray icon battery strip + charging bolt: re-render when
                // the level or the charging state changes.
                if last_tray_pct != Some(s.battery_percent)
                    || last_charging != Some(s.charging)
                {
                    last_tray_pct = Some(s.battery_percent);
                    crate::tray_icon::update(&app, s.battery_percent, s.charging);
                }
                // Charging OSD (⚡): fires on real dock on/off transitions —
                // the first report only establishes the baseline (no OSD).
                if let Some(prev) = last_charging {
                    if prev != s.charging {
                        let theme =
                            crate::theme::resolve(&crate::theme::load_config(), s.active_profile);
                        crate::osd::show_charge(&app, s.charging, s.battery_percent, &theme);
                    }
                }
                last_charging = Some(s.charging);
                // Battery reminders, once per cycle each:
                // - Low battery (<= 20 %, not charging): OSD prompt
                //   ("charge the mouse") + red tray badge blink; re-arms
                //   when charging starts or the level recovers above 25 %
                //   (hysteresis against flapping).
                // - Charge complete (>= 90 %, charging): "you can unplug"
                //   OSD; re-arms when charging stops or drops below 85 %.
                //   The VT3 has no software charge control (charging is
                //   pure hardware), so this reminder is the closest thing
                //   to battery-care charge limiting the device supports.
                if s.charging {
                    if lowbat_fired {
                        lowbat_fired = false;
                        crate::tray_icon::set_lowbat_blink(&app, false);
                    }
                    if s.battery_percent >= 90 {
                        if !fullbat_notified {
                            fullbat_notified = true;
                            let theme =
                                crate::theme::resolve(&crate::theme::load_config(), s.active_profile);
                            crate::osd::show_charge_done(&app, s.battery_percent, &theme);
                        }
                    } else if s.battery_percent < 85 {
                        fullbat_notified = false;
                    }
                } else {
                    fullbat_notified = false;
                    if s.battery_percent <= 20 {
                        if !lowbat_fired {
                            lowbat_fired = true;
                            crate::tray_icon::set_lowbat_blink(&app, true);
                            let theme =
                                crate::theme::resolve(&crate::theme::load_config(), s.active_profile);
                            crate::osd::show_low_battery(&app, s.battery_percent, &theme);
                        }
                    } else if s.battery_percent > 25 {
                        lowbat_fired = false;
                    }
                }
                if lost_sent {
                    lost_sent = false;
                    let _ = app.emit("device-found", ());
                }
                // Profile OSD (G HUB style, top-right): fire on a real
                // profile change from ANY source (device button, auto-switch,
                // app command). Name from the device, numbered fallback.
                // The theme active for the new profile rides along so the
                // overlay can restyle itself (themes.json, frontend registry).
                if let Some(prev) = last_profile {
                    if prev != s.active_profile && s.active_profile <= 7 {
                        let name = {
                            let guard = shared.device.lock().unwrap();
                            guard
                                .as_ref()
                                .and_then(|dev| dev.get_profile_name(s.active_profile).ok())
                                .filter(|n| !n.trim().is_empty())
                                .unwrap_or_else(|| {
                                    format!("Profile {}", s.active_profile.saturating_add(1))
                                })
                        };
                        let theme =
                            crate::theme::resolve(&crate::theme::load_config(), s.active_profile);
                        crate::osd::show(&app, s.active_profile, &name, &theme);
                    }
                }
                last_profile = Some(s.active_profile);
                let changed = last.as_ref() != Some(&s);
                if changed {
                    last = Some(s.clone());
                    *shared.last_status.lock().unwrap() = Some(s.clone());
                    let _ = app.emit("device-status", &s);
                }
            }
            None => {
                misses += 1;
                // After ~13 s without reports: distinguish sleep mode
                // (device still enumerated — keep the connection!)
                // from a real disconnect (receiver removed / mouse off).
                if misses >= 12 {
                    // Mouse stopped reporting: close the awake interval.
                    shared
                        .battery
                        .lock()
                        .unwrap()
                        .on_sleep(crate::battery::now_secs());
                    let enumerated = crate::hid::device_enumerated();
                    if !lost_sent && !enumerated {
                        lost_sent = true;
                        *shared.last_status.lock().unwrap() = None;
                        let _ = app.emit("device-lost", ());
                    }
                    // Auto-heal: device enumerated, but no reports for a
                    // while (e.g. stale handle dead after re-plug) → reopen.
                    // Promptly after device-lost (~every 5 s), throttled in
                    // sleep (~every 60 s).
                    let every = if lost_sent { 5 } else { 60 };
                    if enumerated && misses % every == 0 {
                        if let Ok(dev) = RapooDevice::open() {
                            *shared.device.lock().unwrap() = Some(dev);
                            misses = 0;
                        }
                    }
                }
                // ALWAYS pause: if read_status returns an error immediately
                // (device asleep, receiver removed, invalid handle), the loop
                // would saturate a core at 100 % without a pause.
                // Throttles down (1 s) after "device-lost".
                let pause_ms = if lost_sent { 1000 } else { 250 };
                std::thread::sleep(Duration::from_millis(pause_ms));
            }
        }
    }
    // Close the awake interval so a running total never leaks into later
    // snapshots — but only while this loop still owns the generation (a
    // reconnect has handed over to a fresh loop with its own interval).
    if shared.generation.load(Ordering::SeqCst) == gen {
        shared
            .battery
            .lock()
            .unwrap()
            .on_sleep(crate::battery::now_secs());
    }
}

/// Polls the foreground process every 2 s and switches the active profile
/// when a mapping (or the default profile) demands it. A target must be
/// stable for two consecutive polls before switching (avoids alt-tab storms).
fn autoswitch_loop(app: AppHandle, shared: Shared, gen: u64) {
    let mut pending: Option<u8> = None;
    let mut pending_count = 0u32;
    // Failure counter: emit "autoswitch-failed" after 3 consecutive failed
    // switches to the same target (once per target).
    let mut fails: u32 = 0;
    let mut fail_target: Option<u8> = None;
    let mut fail_reported = false;
    // Last profile activated via auto-switch (for restore_on_exit).
    let mut last_auto: Option<u8> = None;

    while shared.running.load(Ordering::SeqCst) && shared.generation.load(Ordering::SeqCst) == gen {
        std::thread::sleep(Duration::from_secs(2));
        if !shared.running.load(Ordering::SeqCst) || shared.generation.load(Ordering::SeqCst) != gen {
            break;
        }

        let cfg = shared.auto_config.lock().unwrap().clone();
        if !cfg.enabled {
            pending = None;
            pending_count = 0;
            fails = 0;
            fail_reported = false;
            last_auto = None;
            continue;
        }

        let Some(full) = fg::foreground_exe() else {
            continue;
        };
        let exe = base_exe_name(&full);

        let cur = shared.last_status.lock().unwrap().as_ref().map(|s| s.active_profile);
        let Some(current) = cur else {
            continue;
        };

        let mapped = cfg
            .mappings
            .iter()
            .find(|m| m.process.to_lowercase() == exe || m.process.to_lowercase() == exe.trim_end_matches(".exe"))
            .map(|m| m.profile);

        // Target resolution:
        // - Mapped program in the foreground -> its profile.
        // - Otherwise (no match): only switch to the default if
        //   only_on_match is OFF, or (restore_on_exit) the last auto-switch
        //   is still active — game exited -> back to the default profile.
        //   Only-on-match mode: do nothing.
        let target = match mapped {
            Some(p) => Some(p),
            None if cfg.restore_on_exit && last_auto == Some(current) => Some(cfg.default_profile),
            None if !cfg.only_on_match => Some(cfg.default_profile),
            None => None,
        };
        let Some(target) = target else {
            pending = None;
            pending_count = 0;
            continue;
        };

        if current == target {
            pending = None;
            pending_count = 0;
            fails = 0;
            fail_reported = false;
            continue;
        }

        match pending {
            Some(p) if p == target => pending_count += 1,
            _ => {
                pending = Some(target);
                pending_count = 1;
            }
        }
        if pending_count < 2 {
            continue;
        }

        let switched = {
            let guard = shared.device.lock().unwrap();
            guard
                .as_ref()
                .and_then(|dev| dev.set_current_profile(target).ok())
        };
        if switched == Some(target) {
            let _ = app.emit(
                "active-profile",
                serde_json::json!({ "profile": target, "source": "auto" }),
            );
            // Refresh status cache so the UI reacts.
            let guard = shared.device.lock().unwrap();
            if let Some(dev) = guard.as_ref() {
                if let Some(s) = dev.read_status() {
                    *shared.last_status.lock().unwrap() = Some(s);
                }
            }
            pending = None;
            pending_count = 0;
            fails = 0;
            fail_reported = false;
            // Remember the mapped profile; restore switches (mapped=None) clear it.
            last_auto = mapped;
        } else {
            pending = None;
            pending_count = 0;
            if fail_target == Some(target) {
                fails += 1;
                if fails >= 3 && !fail_reported {
                    fail_reported = true;
                    let _ = app.emit(
                        "autoswitch-failed",
                        serde_json::json!({
                            "profile": target,
                            "reason": "Profile switch not confirmed (device may be in sleep mode)",
                        }),
                    );
                }
            } else {
                fail_target = Some(target);
                fails = 1;
                fail_reported = false;
            }
        }
    }
}