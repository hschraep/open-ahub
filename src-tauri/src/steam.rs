//! Steam game detection (v1: Steam only).
//!
//! Steam root: Registry (`InstallPath`) → fallback to common paths (on some
//! machines the registry key is empty!). Libraries: Steam root +
//! `steamapps/libraryfolders.vdf` (paths there are `\\`-escaped). Games:
//! `steamapps/appmanifest_<appid>.acf` (name/appid/installdir). Per game,
//! *.exe files are collected (depth ≤ 6, junk folders filtered), sorted by
//! size descending — the largest .exe is almost always the game executable
//! (e.g. TslGame.exe).

use serde::Serialize;
use std::path::{Path, PathBuf};

#[derive(Clone, Serialize)]
pub struct SteamExe {
    pub name: String,
    pub path: String,
    pub size_mb: u64,
}

#[derive(Clone, Serialize)]
pub struct SteamGame {
    pub name: String,
    pub appid: u32,
    pub library: String,
    pub install_dir: String,
    pub exes: Vec<SteamExe>,
}

/// Max. search depth for .exe (PUBG: TslGame/Binaries/Win64 = depth 3).
const MAX_DEPTH: u8 = 6;
/// Max. .exe files per game (sorted by size descending).
const MAX_EXES: usize = 25;
/// Skip these folders when scanning (substring match, lowercase).
const JUNK_DIRS: [&str; 6] = [
    "redist",
    "directx",
    "vcredist",
    "shadercache",
    "crashreport",
    "logs",
];
/// Skip these .exe names (substring match, lowercase).
const JUNK_EXES: [&str; 7] = [
    "crashhandler",
    "crashreport",
    "dxtracker",
    "unins",
    "vcredist",
    "cef",
    "winmtr",
];

#[cfg(windows)]
fn reg_install_path(reg_key: &str) -> Option<PathBuf> {
    let out = std::process::Command::new("reg")
        .args(["query", reg_key, "/v", "InstallPath"])
        .output()
        .ok()?;
    if !out.status.success() {
        return None;
    }
    let text = String::from_utf8_lossy(&out.stdout);
    for line in text.lines() {
        let Some(pos) = line.find("InstallPath") else {
            continue;
        };
        let rest = line[pos + "InstallPath".len()..].trim();
        let rest = rest.trim_start_matches("REG_SZ").trim();
        if !rest.is_empty() {
            return Some(PathBuf::from(rest));
        }
    }
    None
}

fn push_root(p: PathBuf, roots: &mut Vec<PathBuf>) {
    if p.join("steamapps").is_dir() && !roots.contains(&p) {
        roots.push(p);
    }
}

/// All Steam installations (registry + common paths on Windows; home-dir
/// installs on Linux), deduplicated.
pub fn steam_roots() -> Vec<PathBuf> {
    let mut roots: Vec<PathBuf> = Vec::new();
    #[cfg(windows)]
    {
        for key in [
            r"HKLM\SOFTWARE\WOW6432Node\Valve\Steam",
            r"HKLM\SOFTWARE\Valve\Steam",
            r"HKCU\SOFTWARE\Valve\Steam",
        ] {
            if let Some(p) = reg_install_path(key) {
                push_root(p, &mut roots);
            }
        }
        // Fallback: on this machine the registry key is empty — hence the paths.
        for p in [
            r"C:\Program Files (x86)\Steam",
            r"C:\Program Files\Steam",
            r"D:\Steam",
            r"E:\Steam",
            r"D:\SteamLibrary",
            r"E:\SteamLibrary",
        ] {
            push_root(PathBuf::from(p), &mut roots);
        }
    }
    #[cfg(not(windows))]
    {
        // Linux / SteamOS: native installs in the home directory, plus the
        // Flatpak sandbox path. (Game executables are ELF binaries, not
        // .exe — scan_exes yields empty lists; auto-switch has no Linux
        // foreground detection yet anyway, see live.rs fg module.)
        if let Ok(home) = std::env::var("HOME") {
            for p in [
                format!("{home}/.steam/steam"),
                format!("{home}/.local/share/Steam"),
                format!("{home}/.var/app/com.valvesoftware.Steam/data/Steam"),
            ] {
                push_root(PathBuf::from(p), &mut roots);
            }
        }
    }
    roots
}

/// Library roots: the Steam root itself + entries from `libraryfolders.vdf`
/// (e.g. `D:\Spiele\SteamBibo` — that's where PUBG lives on this machine).
pub fn library_roots(steam: &Path) -> Vec<PathBuf> {
    let mut libs = vec![steam.to_path_buf()];
    let vdf = steam.join("steamapps").join("libraryfolders.vdf");
    if let Ok(text) = std::fs::read_to_string(&vdf) {
        for line in text.lines() {
            // Example line:  "path"\t\t"C:\\Spiele\\SteamBibo"
            if !line.contains("\"path\"") {
                continue;
            }
            let segs: Vec<&str> = line.split('"').collect();
            if segs.len() < 4 {
                continue;
            }
            let p = PathBuf::from(segs[3].replace("\\\\", "\\"));
            if p.join("steamapps").is_dir() && !libs.contains(&p) {
                libs.push(p);
            }
        }
    }
    libs
}

fn acf_field(text: &str, key: &str) -> Option<String> {
    let prefix = format!("\"{}\"", key);
    for line in text.lines() {
        let t = line.trim_start();
        if let Some(rest) = t.strip_prefix(prefix.as_str()) {
            // rest: `\t\t"value"` → first quoted segment after the key.
            if let Some(v) = rest.split('"').nth(1) {
                return Some(v.to_string());
            }
        }
    }
    None
}

fn is_junk_dir(name: &str) -> bool {
    let n = name.to_lowercase();
    JUNK_DIRS.iter().any(|j| n.contains(j))
}

fn is_junk_exe(name: &str) -> bool {
    let n = name.to_lowercase();
    JUNK_EXES.iter().any(|j| n.contains(j))
}

/// Collect *.exe in a game directory (recursive, depth-limited),
/// sorted by size descending.
fn scan_exes(root: &Path) -> Vec<SteamExe> {
    let mut out: Vec<SteamExe> = Vec::new();
    let mut stack = vec![(root.to_path_buf(), 0u8)];
    while let Some((dir, depth)) = stack.pop() {
        let Ok(rd) = std::fs::read_dir(&dir) else {
            continue;
        };
        for entry in rd.flatten() {
            let path = entry.path();
            let Ok(ft) = entry.file_type() else {
                continue;
            };
            if ft.is_dir() {
                if depth >= MAX_DEPTH {
                    continue;
                }
                let name = path
                    .file_name()
                    .map(|s| s.to_string_lossy().into_owned())
                    .unwrap_or_default();
                if is_junk_dir(&name) {
                    continue;
                }
                stack.push((path, depth + 1));
            } else if ft.is_file() {
                let name = path
                    .file_name()
                    .map(|s| s.to_string_lossy().into_owned())
                    .unwrap_or_default();
                let is_exe = path
                    .extension()
                    .map(|e| e.eq_ignore_ascii_case("exe"))
                    .unwrap_or(false);
                if !is_exe || is_junk_exe(&name) {
                    continue;
                }
                let size = path.metadata().map(|m| m.len()).unwrap_or(0);
                out.push(SteamExe {
                    name,
                    path: path.to_string_lossy().into_owned(),
                    size_mb: size / (1024 * 1024),
                });
            }
        }
    }
    out.sort_by(|a, b| b.size_mb.cmp(&a.size_mb).then(a.name.cmp(&b.name)));
    out.truncate(MAX_EXES);
    out
}

/// All installed Steam games (all libraries) incl. .exe candidates.
pub fn scan_steam() -> Result<Vec<SteamGame>, String> {
    let roots = steam_roots();
    if roots.is_empty() {
        return Err("No Steam installation found (registry and standard paths empty)".into());
    }
    let mut games: Vec<SteamGame> = Vec::new();
    let mut seen_appids = std::collections::HashSet::new();
    for root in &roots {
        for lib in library_roots(root) {
            let apps = lib.join("steamapps");
            let Ok(rd) = std::fs::read_dir(&apps) else {
                continue;
            };
            for entry in rd.flatten() {
                let fname = entry.file_name().to_string_lossy().into_owned();
                if !(fname.starts_with("appmanifest_") && fname.ends_with(".acf")) {
                    continue;
                }
                let Ok(text) = std::fs::read_to_string(entry.path()) else {
                    continue;
                };
                let Some(appid) =
                    acf_field(&text, "appid").and_then(|s| s.trim().parse::<u32>().ok())
                else {
                    continue;
                };
                let name = acf_field(&text, "name").unwrap_or_else(|| format!("App {}", appid));
                let installdir = acf_field(&text, "installdir").unwrap_or_default();
                if installdir.is_empty() {
                    continue;
                }
                // Runtime/redist packages are not games.
                let nl = name.to_lowercase();
                if nl.contains("redistributable") || nl.contains("steamworks shared") {
                    continue;
                }
                if !seen_appids.insert(appid) {
                    continue;
                }
                let install = lib.join("steamapps").join("common").join(&installdir);
                if !install.is_dir() {
                    continue; // Manifest present, but not installed in this library
                }
                let exes = scan_exes(&install);
                games.push(SteamGame {
                    name,
                    appid,
                    library: lib.to_string_lossy().into_owned(),
                    install_dir: install.to_string_lossy().into_owned(),
                    exes,
                });
            }
        }
    }
    games.sort_by(|a, b| a.name.to_lowercase().cmp(&b.name.to_lowercase()));
    Ok(games)
}