// ---------------------------------------------------------------------------
// Battery runtime tracking ("how long has the mouse been running?").
//
// The mouse itself does NOT report when it was last charged — while awake
// it only sends its current level in the ~3 s status report. So this module
// starts a forward-looking log the first time a report is observed and
// persists it to %APPDATA%\VT3Gen2Hub\battery_history.json:
//   - first_seen / last_change_ts: when tracking started and when the level
//     last changed (never changed => the level held since tracking began).
//   - awake_seconds: accumulated time the mouse was sending status reports
//     (awake / in use) — idle & sleep time does NOT count.
//   - samples: level history (on change + every 5 min, capped).
// ---------------------------------------------------------------------------

use std::time::{SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};

use crate::live::data_dir;

/// One observed (timestamp, battery %) pair.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct BatterySample {
    pub ts: u64,
    pub pct: u8,
}

/// Persisted history. All fields have defaults so partial/old files load.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct BatteryHistory {
    /// Unix seconds of the first observed report (0 = not tracking yet).
    #[serde(default)]
    pub first_seen: u64,
    /// Last observed battery level.
    #[serde(default)]
    pub last_pct: u8,
    /// Unix seconds when the level last changed (== first_seen if never).
    #[serde(default)]
    pub last_change_ts: u64,
    /// Accumulated awake time in seconds (while status reports arrived).
    #[serde(default)]
    pub awake_seconds: u64,
    #[serde(default)]
    pub samples: Vec<BatterySample>,
}

/// UI payload: summary plus the currently running awake interval.
#[derive(Debug, Clone, Serialize)]
pub struct BatterySnapshot {
    pub first_seen: u64,
    pub last_pct: u8,
    pub last_change_ts: u64,
    pub awake_seconds: u64,
}

pub fn history_path() -> std::path::PathBuf {
    data_dir().join("battery_history.json")
}

/// Periodic sample interval (seconds). Keeps the file small even over weeks
/// of tracking; the hard cap drops the oldest half when exceeded.
const SAMPLE_INTERVAL_SECS: u64 = 300;
const MAX_SAMPLES: usize = 2000;

pub fn now_secs() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

pub struct BatteryTracker {
    hist: BatteryHistory,
    /// Start of the current awake interval (None = mouse not reporting).
    awake_since: Option<u64>,
    /// Timestamp of the last stored sample (throttles periodic samples).
    last_sample_ts: u64,
    /// Persistence target (injectable for tests).
    path: std::path::PathBuf,
}

impl BatteryTracker {
    pub fn load() -> Self {
        let path = history_path();
        let hist: BatteryHistory = std::fs::read_to_string(&path)
            .ok()
            .and_then(|s| serde_json::from_str(&s).ok())
            .unwrap_or_default();
        let last_sample_ts = hist.samples.last().map(|s| s.ts).unwrap_or(0);
        Self {
            hist,
            awake_since: None,
            last_sample_ts,
            path,
        }
    }

    /// Called from the status loop for EVERY received status report.
    /// Cheap: only records + saves on level change or the 5-min cadence.
    pub fn on_report(&mut self, pct: u8, now: u64) {
        if self.awake_since.is_none() {
            self.awake_since = Some(now);
        }
        let mut dirty = false;
        if self.hist.first_seen == 0 {
            // First report ever: start tracking.
            self.hist.first_seen = now;
            self.hist.last_pct = pct;
            self.hist.last_change_ts = now;
            self.hist.samples.push(BatterySample { ts: now, pct });
            self.last_sample_ts = now;
            dirty = true;
        } else if pct != self.hist.last_pct {
            self.hist.last_pct = pct;
            self.hist.last_change_ts = now;
            self.hist.samples.push(BatterySample { ts: now, pct });
            self.last_sample_ts = now;
            dirty = true;
        } else if now.saturating_sub(self.last_sample_ts) >= SAMPLE_INTERVAL_SECS {
            self.hist.samples.push(BatterySample { ts: now, pct });
            self.last_sample_ts = now;
            dirty = true;
        }
        if dirty {
            self.trim_samples();
            self.save();
        }
    }

    /// Called when the mouse stopped reporting (sleep / disconnect / app
    /// shutdown): closes the current awake interval. Idempotent.
    pub fn on_sleep(&mut self, now: u64) {
        if let Some(start) = self.awake_since.take() {
            self.hist.awake_seconds += now.saturating_sub(start);
            self.save();
        }
    }

    /// Summary for the UI, including the currently running awake interval.
    pub fn snapshot(&self, now: u64) -> BatterySnapshot {
        let mut awake = self.hist.awake_seconds;
        if let Some(start) = self.awake_since {
            awake += now.saturating_sub(start);
        }
        BatterySnapshot {
            first_seen: self.hist.first_seen,
            last_pct: self.hist.last_pct,
            last_change_ts: self.hist.last_change_ts,
            awake_seconds: awake,
        }
    }

    fn trim_samples(&mut self) {
        if self.hist.samples.len() > MAX_SAMPLES {
            let drop = self.hist.samples.len() - MAX_SAMPLES / 2;
            self.hist.samples.drain(..drop);
        }
    }

    fn save(&self) {
        if let Some(dir) = self.path.parent() {
            let _ = std::fs::create_dir_all(dir);
        }
        if let Ok(json) = serde_json::to_string_pretty(&self.hist) {
            let _ = std::fs::write(&self.path, json);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tracker_at(path: std::path::PathBuf) -> BatteryTracker {
        let _ = std::fs::remove_file(&path);
        BatteryTracker {
            hist: BatteryHistory::default(),
            awake_since: None,
            last_sample_ts: 0,
            path,
        }
    }

    /// The state machine: first report starts tracking, level changes are
    /// recorded, sleep closes the awake interval, snapshot includes the
    /// running interval. Uses a temp file — never touches the real history.
    #[test]
    fn battery_tracker_state_machine() {
        let path = std::env::temp_dir().join("open_ahub_battery_test.json");
        let mut t = tracker_at(path.clone());

        // First report at t=1000: tracking starts at 100 %.
        t.on_report(100, 1000);
        assert_eq!(t.hist.first_seen, 1000);
        assert_eq!(t.hist.last_pct, 100);
        assert_eq!(t.hist.last_change_ts, 1000);
        assert_eq!(t.hist.samples.len(), 1);

        // Same level shortly after: no new sample (5-min cadence).
        t.on_report(100, 1010);
        assert_eq!(t.hist.samples.len(), 1);

        // Sleep after 1000 s awake: interval closed, persisted.
        t.on_sleep(2000);
        assert_eq!(t.hist.awake_seconds, 1000);
        assert!(path.is_file(), "sleep should persist the history");

        // Level drops at t=3000: recorded as a change.
        t.on_report(99, 3000);
        assert_eq!(t.hist.last_pct, 99);
        assert_eq!(t.hist.last_change_ts, 3000);
        assert_eq!(t.hist.samples.len(), 2);

        // Snapshot at t=3500 includes the still-running interval (500 s).
        let snap = t.snapshot(3500);
        assert_eq!(snap.awake_seconds, 1500);
        assert_eq!(snap.last_pct, 99);

        // Reload roundtrip: everything survives persistence.
        let reloaded = std::fs::read_to_string(&path).expect("history file");
        let hist: BatteryHistory = serde_json::from_str(&reloaded).expect("valid json");
        assert_eq!(hist.first_seen, 1000);
        assert_eq!(hist.awake_seconds, 1000);
        assert_eq!(hist.samples.len(), 2);

        std::fs::remove_file(&path).ok();
    }
}