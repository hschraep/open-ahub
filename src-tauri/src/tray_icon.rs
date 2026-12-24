// ---------------------------------------------------------------------------
// Dynamic tray icon with battery strip.
//
// Recolors the top strip of icons/tray.png by battery level: at 100 % only
// a thin (~2 px) green border remains; the strip grows downwards as the
// battery drains until at 0 % the whole background is colored. Colors and
// thresholds mirror the in-app battery display (battClass() in src/main.js
// and --green/--orange/--red in src/style.css). The cyan mouse glyph and
// the transparent corners are left untouched.
// ---------------------------------------------------------------------------

use std::sync::OnceLock;
use tauri::image::Image;
use tauri::{AppHandle, Manager};

/// App colors (src/style.css): green > 50 %, orange 20–50 %, red < 20 %.
const GREEN: [u8; 3] = [0x22, 0xC5, 0x5E];
const ORANGE: [u8; 3] = [0xF5, 0x9E, 0x0B];
const RED: [u8; 3] = [0xEF, 0x44, 0x44];

/// Smallest strip height in px, so a full battery still shows a thin
/// green border at the top.
const MIN_STRIP_PX: u32 = 2;

/// Decoded base icon (RGBA, row-major), decoded once.
fn base_icon() -> Option<&'static (Vec<u8>, u32, u32)> {
    static BASE: OnceLock<Option<(Vec<u8>, u32, u32)>> = OnceLock::new();
    BASE.get_or_init(|| {
        Image::from_bytes(include_bytes!("../icons/tray.png"))
            .ok()
            .map(|img| (img.rgba().to_vec(), img.width(), img.height()))
    })
    .as_ref()
}

/// Status color for a battery level — same thresholds as battClass()
/// in the frontend: < 20 % red, 20–50 % orange, > 50 % green.
pub fn status_color(pct: u8) -> [u8; 3] {
    if pct < 20 {
        RED
    } else if pct <= 50 {
        ORANGE
    } else {
        GREEN
    }
}

/// Strip height in px: MIN_STRIP_PX at 100 %, growing to the full icon
/// height at 0 % (rounded up).
fn strip_height(pct: u8, icon_h: u32) -> u32 {
    let depleted = 100u32.saturating_sub(pct as u32);
    let h = (depleted * icon_h + 99) / 100;
    h.clamp(MIN_STRIP_PX, icon_h)
}

/// Render the tray icon for a battery level (None only if the embedded
/// base PNG cannot be decoded — then callers keep the plain icon).
pub fn render(pct: u8) -> Option<Image<'static>> {
    let (base, w, h) = base_icon()?;
    let mut rgba = base.clone();
    let strip = strip_height(pct, *h) as usize;
    let [cr, cg, cb] = status_color(pct);
    for y in 0..strip.min(*h as usize) {
        for x in 0..*w as usize {
            let i = (y * *w as usize + x) * 4;
            let (r, _g, b, a) = (rgba[i], rgba[i + 1], rgba[i + 2], rgba[i + 3]);
            if a < 40 {
                continue; // transparent rounded corner
            }
            // Cyan-dominant pixels belong to the mouse glyph — keep them.
            let glyph = b > r.saturating_add(25) && b > 70;
            if !glyph {
                rgba[i] = cr;
                rgba[i + 1] = cg;
                rgba[i + 2] = cb;
            }
        }
    }
    Some(Image::new_owned(rgba, *w, *h))
}

/// Push a battery-level icon to the managed tray (no-op without tray or
/// base icon). Safe from background threads: TrayIcon::set_icon dispatches
/// to the main thread internally.
pub fn update(app: &AppHandle, pct: u8) {
    let Some(img) = render(pct) else { return };
    if let Some(tray) = app.try_state::<tauri::tray::TrayIcon<tauri::Wry>>() {
        let _ = tray.set_icon(Some(img));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn colors_match_app_thresholds() {
        assert_eq!(status_color(100), GREEN);
        assert_eq!(status_color(51), GREEN);
        assert_eq!(status_color(50), ORANGE);
        assert_eq!(status_color(20), ORANGE);
        assert_eq!(status_color(19), RED);
        assert_eq!(status_color(0), RED);
    }

    #[test]
    fn strip_grows_with_depletion() {
        assert_eq!(strip_height(100, 32), MIN_STRIP_PX);
        assert_eq!(strip_height(0, 32), 32);
        assert!(strip_height(75, 32) < strip_height(50, 32));
        assert!(strip_height(50, 32) < strip_height(25, 32));
    }

    #[test]
    fn full_battery_is_thin_strip_only() {
        let img = render(100).expect("embedded tray.png");
        let w = img.width() as usize;
        let px = img.rgba();
        // Row 1 lies inside the 2 px strip: background is green now.
        let bg = (1 * w + 16) * 4;
        assert_eq!(&px[bg..bg + 3], &GREEN[..]);
        // Row 20 is far below the strip: background stays dark.
        let deep = (20 * w + 2) * 4;
        assert!(px[deep] < 100 && px[deep + 2] < 100);
    }

    #[test]
    fn half_battery_recolors_bg_and_keeps_glyph() {
        let img = render(50).expect("embedded tray.png");
        let w = img.width() as usize;
        let px = img.rgba();
        let at = |x: usize, y: usize| &px[(y * w + x) * 4..(y * w + x) * 4 + 4];
        // Background pixel left of the mouse becomes the status color.
        assert_eq!(at(2, 10)[..3], ORANGE[..]);
        // Cyan glyph pixel stays cyan.
        let glyph = at(12, 10);
        assert!(glyph[2] > glyph[0].saturating_add(25) && glyph[2] > 70);
        // Transparent corner stays transparent.
        assert_eq!(at(0, 0)[3], 0);
    }
}