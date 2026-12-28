// ---------------------------------------------------------------------------
// Theme configuration: which visual theme the app uses, optionally per device
// profile. Persisted to %APPDATA%\VT3Gen2Hub\theme.json (same directory as
// autoswitch.json). The theme registry itself lives in the frontend
// (src/themes.js); the backend stores and resolves ids only, so adding a
// theme never requires a Rust change.
// ---------------------------------------------------------------------------

use serde::{Deserialize, Serialize};

/// Maximum length of a theme id (defense against junk in the config file).
const THEME_ID_MAX: usize = 32;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ThemeConfig {
    /// Theme used when a profile has no own assignment.
    #[serde(default = "default_theme_id")]
    pub default_theme: String,
    /// One entry per profile (0..=7); empty string = follow default theme.
    #[serde(default)]
    pub profiles: Vec<String>,
}

fn default_theme_id() -> String {
    "default".into()
}

impl Default for ThemeConfig {
    fn default() -> Self {
        Self {
            default_theme: default_theme_id(),
            profiles: vec![String::new(); 8],
        }
    }
}

pub fn config_path() -> std::path::PathBuf {
    crate::live::data_dir().join("theme.json")
}

pub fn load_config() -> ThemeConfig {
    std::fs::read_to_string(config_path())
        .ok()
        .and_then(|s| serde_json::from_str(&s).ok())
        .map(normalize)
        .unwrap_or_default()
}

pub fn save_config(cfg: &ThemeConfig) -> Result<(), String> {
    let path = config_path();
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir).map_err(|e| format!("Directory missing: {}", e))?;
    }
    let json = serde_json::to_string_pretty(cfg).map_err(|e| e.to_string())?;
    std::fs::write(&path, json).map_err(|e| format!("Config write failed: {}", e))
}

/// Trim/sanitize theme ids and force the profiles vector to exactly 8 entries.
pub fn normalize(mut cfg: ThemeConfig) -> ThemeConfig {
    cfg.default_theme = sanitize_id(&cfg.default_theme);
    if cfg.default_theme.is_empty() {
        cfg.default_theme = default_theme_id();
    }
    cfg.profiles.truncate(8);
    cfg.profiles = cfg.profiles.into_iter().map(|p| sanitize_id(&p)).collect();
    while cfg.profiles.len() < 8 {
        cfg.profiles.push(String::new());
    }
    cfg
}

fn sanitize_id(s: &str) -> String {
    s.trim()
        .chars()
        .filter(|c| !c.is_control())
        .take(THEME_ID_MAX)
        .collect()
}

/// Theme id active for a profile: its own assignment, else the default.
pub fn resolve(cfg: &ThemeConfig, profile: u8) -> String {
    let idx = (profile as usize).min(7);
    match cfg.profiles.get(idx) {
        Some(t) if !t.is_empty() => t.clone(),
        _ => cfg.default_theme.clone(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_config_has_eight_empty_slots() {
        let cfg = ThemeConfig::default();
        assert_eq!(cfg.default_theme, "default");
        assert_eq!(cfg.profiles.len(), 8);
        assert!(cfg.profiles.iter().all(|p| p.is_empty()));
    }

    #[test]
    fn normalize_pads_truncates_and_sanitizes() {
        let cfg = ThemeConfig {
            default_theme: "  pubg ".into(),
            profiles: vec!["synthwave".into(), String::new(), "x".repeat(50)],
        };
        let n = normalize(cfg);
        assert_eq!(n.default_theme, "pubg");
        assert_eq!(n.profiles.len(), 8);
        assert_eq!(n.profiles[0], "synthwave");
        assert_eq!(n.profiles[1], "");
        assert_eq!(n.profiles[2].len(), THEME_ID_MAX);
        assert!(n.profiles.iter().all(|p| p.len() <= THEME_ID_MAX));
    }

    #[test]
    fn normalize_empty_default_falls_back() {
        let cfg = ThemeConfig {
            default_theme: "   ".into(),
            profiles: vec![],
        };
        let n = normalize(cfg);
        assert_eq!(n.default_theme, "default");
        assert_eq!(n.profiles.len(), 8);
    }

    #[test]
    fn resolve_prefers_profile_then_default() {
        let cfg = ThemeConfig {
            default_theme: "default".into(),
            profiles: {
                let mut v = vec![String::new(); 8];
                v[3] = "pubg".into();
                v
            },
        };
        assert_eq!(resolve(&cfg, 3), "pubg");
        assert_eq!(resolve(&cfg, 0), "default");
        // Out-of-range profile clamps instead of panicking.
        assert_eq!(resolve(&cfg, 200), "default");
    }

    #[test]
    fn serde_missing_fields_use_defaults() {
        let cfg: ThemeConfig = serde_json::from_str("{}").unwrap();
        assert_eq!(cfg.default_theme, "default");
        assert_eq!(cfg.profiles.len(), 0);
        let n = normalize(cfg);
        assert_eq!(n.profiles.len(), 8);

        let cfg2: ThemeConfig = serde_json::from_str(r#"{"profiles":["pubg"]}"#).unwrap();
        let n2 = normalize(cfg2);
        assert_eq!(n2.profiles[0], "pubg");
        assert_eq!(n2.default_theme, "default");
    }
}