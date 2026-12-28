// ---------------------------------------------------------------------------
// Device model registry — multi-model support.
//
// The registry lives in `device-models.json` (repo root, shared with the
// frontend via a Vite JSON import) and is embedded at compile time. It was
// extracted from the official AHUB 2.0 web-driver bundle (see the JSON's
// `source`/`notes` fields and the skill reference
// `rapoo-vt3-ahub/references/ahub-device-catalog.md`).
//
// Policy:
//   * `supported`  — the mouse belongs to a protocol family this app speaks
//                    (nrf54l / lm20rt: VID 0x24AE, config usage 2, report
//                    0x06/0x08, A4/A5 EEPROM). Only supported PIDs are
//                    opened by hid.rs / hid-web.js.
//   * `verified`   — the register layout was verified on REAL hardware
//                    (currently: VT3 only). Unverified models may be read
//                    freely, but writes are blocked by the gate in
//                    RapooDevice::send_command unless expert mode is on
//                    (session flag, the UI confirms before enabling it).
// ---------------------------------------------------------------------------

use std::collections::{HashMap, HashSet};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::OnceLock;

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DeviceModel {
    pub id: String,
    pub name: String,
    /// Protocol family (driver name in the official bundle, slugified).
    pub family: String,
    /// USB PIDs (wireless + wired), decimal.
    pub pids: Vec<u16>,
    #[serde(default)]
    pub mcu: String,
    #[serde(default)]
    pub sensor: String,
    #[serde(default)]
    pub micro_switch: String,
    #[serde(default)]
    pub encoder: String,
    #[serde(default)]
    pub battery: u16,
    #[serde(default)]
    pub dongle: String,
    #[serde(default)]
    pub tier: Option<String>,
    #[serde(default)]
    pub scan_rate_label: Option<String>,
    #[serde(default)]
    pub rf_type: Option<String>,
    /// Protocol family this app can talk to (see module docs).
    #[serde(default)]
    pub supported: bool,
    /// Register layout verified on real hardware -> writes unrestricted.
    #[serde(default)]
    pub verified: bool,
    /// Physical button layout from the manifest (empty = generic 15 slots).
    #[serde(default)]
    pub buttons: Vec<ButtonSlot>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ButtonSlot {
    /// Key-table slot index (0-14).
    pub key: u8,
    /// Official slug, e.g. "mouse left", "dpi+", "roller up".
    pub url: String,
}

#[derive(Deserialize)]
struct RegistryFile {
    models: Vec<DeviceModel>,
}

static REGISTRY: OnceLock<Vec<DeviceModel>> = OnceLock::new();
static SUPPORTED_PIDS: OnceLock<HashSet<u16>> = OnceLock::new();
static PID_INDEX: OnceLock<HashMap<u16, usize>> = OnceLock::new();

/// Session-scoped expert mode: allows writes to unverified models.
/// Set by `set_expert_writes` after the UI confirmed the risk.
static EXPERT_WRITES: AtomicBool = AtomicBool::new(false);

fn registry() -> &'static Vec<DeviceModel> {
    REGISTRY.get_or_init(|| {
        let file: RegistryFile = serde_json::from_str(include_str!("../../device-models.json"))
            .expect("device-models.json is invalid — check JSON syntax");
        file.models
    })
}

/// The full registry (all known models, supported or not).
pub fn all() -> &'static [DeviceModel] {
    registry()
}

/// PIDs this app may open (supported protocol families only).
pub fn supported_pids() -> &'static HashSet<u16> {
    SUPPORTED_PIDS.get_or_init(|| {
        all()
            .iter()
            .filter(|m| m.supported)
            .flat_map(|m| m.pids.iter().copied())
            .collect()
    })
}

/// Look up a model by USB PID. First match wins (models sharing a PID are
/// both listed in the registry; same family in practice).
pub fn detect(pid: u16) -> Option<&'static DeviceModel> {
    let idx = PID_INDEX.get_or_init(|| {
        registry()
            .iter()
            .enumerate()
            .rev() // earlier entries win over later ones
            .fold(HashMap::new(), |mut acc, (i, m)| {
                for p in &m.pids {
                    acc.entry(*p).or_insert(i);
                }
                acc
            })
    });
    idx.get(&pid).map(|&i| &registry()[i])
}

pub fn expert_writes() -> bool {
    EXPERT_WRITES.load(Ordering::Relaxed)
}

pub fn set_expert_writes(on: bool) {
    EXPERT_WRITES.store(on, Ordering::Relaxed);
}

/// The write gate (chokepoint: RapooDevice::send_command, CMD_WRITE only).
/// Verified models and expert mode pass; everything else gets a clear,
/// UI-renderable error whose prefix ("UNVERIFIED_MODEL:") the frontend
/// recognizes to offer the expert-mode confirmation.
pub fn check_write_allowed(model: &DeviceModel) -> Result<(), String> {
    if model.verified || expert_writes() {
        return Ok(());
    }
    let pid = model.pids.first().copied().unwrap_or(0);
    Err(format!(
        "UNVERIFIED_MODEL: {} (PID 0x{:04X}) is not verified against real hardware — \
         its register layout may differ from the VT3 and writing can corrupt device memory. \
         Enable expert mode and retry?",
        model.name, pid
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn vt3_is_detected_and_verified() {
        for pid in [0x1412u16, 0x4612] {
            let m = detect(pid).expect("VT3-PID fehlt in der Registry");
            assert_eq!(m.name, "VT3");
            assert!(m.supported && m.verified);
            assert_eq!(m.family, "nrf54l");
        }
    }

    #[test]
    fn registry_sanity() {
        let all = all();
        assert!(all.len() >= 80, "Registry zu klein: {}", all.len());
        let mut ids = HashSet::new();
        for m in all {
            assert!(ids.insert(m.id.clone()), "doppelte id: {}", m.id);
            assert!(!m.pids.is_empty(), "{} hat keine PIDs", m.name);
            assert!(m.pids.iter().all(|p| *p != 0), "{} hat PID 0", m.name);
            if m.verified {
                assert!(m.supported, "verifiziert ohne supported: {}", m.name);
            }
        }
        // Exactly one hardware-verified model (VT3) until community probes verify more.
        assert_eq!(all.iter().filter(|m| m.verified).count(), 1);
        // Dock PIDs must NOT be in the mouse registry (dock.rs owns them).
        assert!(detect(0x4827).is_none(), "P5-PLUS-Dock-PID in Maus-Registry");
        assert!(detect(0x4825).is_none(), "P6-PLUS-Dock-PID in Maus-Registry");
        // Unsupported families stay in the registry (informational) but
        // must not be openable: VT7 SE (CH584) PID 0x1A00.
        assert!(detect(0x1A00).is_some());
        assert!(!supported_pids().contains(&0x1A00));
        // Supported sanity: every nrf54l/lm20rt model is supported.
        for m in all {
            if m.family == "nrf54l" || m.family == "lm20rt" {
                assert!(m.supported, "{}: Familie ohne supported", m.name);
            }
            if !m.supported {
                assert!(!supported_pids().contains(&m.pids[0]), "{} darf nicht geöffnet werden", m.name);
            }
        }
    }

    #[test]
    fn write_gate_blocks_unverified_until_expert() {
        // Sequential within this test: the expert flag is process-global.
        let vt3 = detect(0x1412).unwrap();
        assert!(check_write_allowed(vt3).is_ok(), "VT3 muss schreibbar sein");

        let vt9 = detect(0x1414).expect("VT9-PID");
        assert!(!vt9.verified);
        set_expert_writes(false);
        let err = check_write_allowed(vt9).unwrap_err();
        assert!(err.starts_with("UNVERIFIED_MODEL:"), "Marker fehlt: {err}");
        assert!(err.contains("VT9"), "Modellname fehlt in: {err}");

        set_expert_writes(true);
        assert!(check_write_allowed(vt9).is_ok(), "Expert-Mode muss Writes erlauben");
        set_expert_writes(false);
        assert!(check_write_allowed(vt9).is_err());
    }
}