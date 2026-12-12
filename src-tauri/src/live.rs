use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use serde::{Deserialize, Serialize};
use tauri::{AppHandle, Emitter};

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
    /// Wird bei jedem spawn_live erhöht. Threads mit alter Generation
    /// beenden sich dadurch sauber, auch wenn running sofort wieder auf
    /// true gesetzt wird (Verbinden -> Trennen -> Verbinden).
    pub generation: Arc<AtomicU64>,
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

/// Standard: nur bei gemappten Programmen wechseln (andere Programme lösen
/// keinen Wechsel auf das Standard-Profil aus).
fn default_only_on_match() -> bool {
    true
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AutoSwitchConfig {
    #[serde(default)]
    pub enabled: bool,
    #[serde(default)]
    pub default_profile: u8,
    /// true: nur wechseln, wenn ein gemappter Prozess im Vordergrund ist.
    #[serde(default = "default_only_on_match")]
    pub only_on_match: bool,
    /// true: zurück zum Standard-Profil, wenn das gemappte Programm nicht
    /// mehr im Vordergrund ist (Spiel beendet) und das Auto-Switch-Profil
    /// noch aktiv ist.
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

pub fn config_path() -> std::path::PathBuf {
    let base = std::env::var("APPDATA").unwrap_or_else(|_| ".".to_string());
    std::path::Path::new(&base).join("VT3Gen2Hub").join("autoswitch.json")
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
        std::fs::create_dir_all(dir).map_err(|e| format!("Verzeichnis fehlt: {}", e))?;
    }
    let json = serde_json::to_string_pretty(cfg).map_err(|e| e.to_string())?;
    std::fs::write(&path, json).map_err(|e| format!("Config-Schreiben fehlgeschlagen: {}", e))
}

pub fn validate_config(cfg: &AutoSwitchConfig) -> Result<(), String> {
    if cfg.default_profile > 7 {
        return Err("Standard-Profil muss 0-7 sein".into());
    }
    for m in &cfg.mappings {
        if m.profile > 7 {
            return Err("Profil muss 0-7 sein".into());
        }
        if m.process.trim().is_empty() {
            return Err("Prozessname darf nicht leer sein".into());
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
        fn CloseHandle(h: *mut c_void) -> i32;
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

    while shared.running.load(Ordering::SeqCst) && shared.generation.load(Ordering::SeqCst) == gen {
        let st = {
            let guard = shared.device.lock().unwrap();
            guard.as_ref().and_then(|dev| dev.read_status())
        };

        match st {
            Some(s) => {
                misses = 0;
                if lost_sent {
                    lost_sent = false;
                    let _ = app.emit("device-found", ());
                }
                let changed = last.as_ref() != Some(&s);
                if changed {
                    last = Some(s.clone());
                    *shared.last_status.lock().unwrap() = Some(s.clone());
                    let _ = app.emit("device-status", &s);
                }
            }
            None => {
                misses += 1;
                // Nach ~13 s ohne Reports: Schlafmodus (Gerät in Windows
                // noch enumeriert — Verbindung halten!) von echter Trennung
                // (Receiver entfernt / Maus aus) unterscheiden.
                if misses >= 12 {
                    let enumerated = crate::hid::device_enumerated();
                    if !lost_sent && !enumerated {
                        lost_sent = true;
                        *shared.last_status.lock().unwrap() = None;
                        let _ = app.emit("device-lost", ());
                    }
                    // Auto-Heilung: Gerät enumeriert, aber Reports kommen
                    // seit geraumer Zeit nicht (z. B. alter Handle tot nach
                    // Re-Plug) → neu öffnen. Nach device-lost zügig
                    // (~alle 5 s), im Schlaf gedrosselt (~alle 60 s).
                    let every = if lost_sent { 5 } else { 60 };
                    if enumerated && misses % every == 0 {
                        if let Ok(dev) = RapooDevice::open() {
                            *shared.device.lock().unwrap() = Some(dev);
                            misses = 0;
                        }
                    }
                }
                // IMMER pausieren: Liefert read_status sofort einen Fehler
                // (Gerät schläft, Receiver entfernt, Handle ungültig), würde
                // die Schleife ohne Pause einen Kern zu 100 % auslasten.
                // Nach "device-lost" wird langsamer abgetaktet (1 s).
                let pause_ms = if lost_sent { 1000 } else { 250 };
                std::thread::sleep(Duration::from_millis(pause_ms));
            }
        }
    }
}

/// Polls the foreground process every 2 s and switches the active profile
/// when a mapping (or the default profile) demands it. A target must be
/// stable for two consecutive polls before switching (avoids alt-tab storms).
fn autoswitch_loop(app: AppHandle, shared: Shared, gen: u64) {
    let mut pending: Option<u8> = None;
    let mut pending_count = 0u32;
    // Fehlversuchs-Zählung: emit "autoswitch-failed" nach 3 hintereinander
    // fehlgeschlagenen Switches an dasselbe Ziel (einmalig pro Ziel).
    let mut fails: u32 = 0;
    let mut fail_target: Option<u8> = None;
    let mut fail_reported = false;
    // Zuletzt per Auto-Switch aktiviertes Profil (für restore_on_exit).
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

        // Ziel-Auflösung:
        // - Gemapptes Programm im Vordergrund -> dessen Profil.
        // - Sonst (kein Treffer): nur zu Standard wechseln, wenn
        //   only_on_match AUS ist, oder (restore_on_exit) der letzte
        //   Auto-Switch noch aktiv ist — Spiel beendet -> zurück zum
        //   Standard-Profil. Nur-bei-Treffer-Modus: nichts tun.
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
            // Gemapptes Profil merken; Restore-Switches (mapped=None) leeren es.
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
                            "reason": "Profil-Wechsel nicht bestätigt (Gerät evtl. im Schlafmodus)",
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
