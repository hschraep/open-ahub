// ---------------------------------------------------------------------------
// Dynamic tray icon with battery strip.
//
// Recolors the top strip of icons/tray.png by battery level: at 100 % only
// a thin (~2 px) green border remains; the strip grows downwards as the
// battery drains until at 0 % the whole background is colored. Colors and
// thresholds mirror the in-app battery display (battClass() in src/main.js
// and --green/--orange/--red in src/style.css). The cyan mouse glyph and
// the transparent corners are left untouched.
//
// While the mouse charges (on the P5 dock or cable — status report byte 7
// bit 1, see hid::parse_status), a yellow lightning bolt is drawn into the
// bottom-right corner (draw_bolt).
// ---------------------------------------------------------------------------

use std::sync::atomic::{AtomicBool, AtomicU8, Ordering};
use std::sync::{Mutex, OnceLock};
use std::time::Duration;
use tauri::image::Image;
use tauri::{AppHandle, Manager};

/// App colors (src/style.css): green > 50 %, orange 20–50 %, red < 20 %.
const GREEN: [u8; 3] = [0x22, 0xC5, 0x5E];
const ORANGE: [u8; 3] = [0xF5, 0x9E, 0x0B];
const RED: [u8; 3] = [0xEF, 0x44, 0x44];

/// Smallest strip height in px, so a full battery still shows a thin
/// green border at the top.
const MIN_STRIP_PX: u32 = 2;

/// Current battery level — the icon's source of truth. `update()` keeps it
/// current so the blink thread can always re-render with the live level.
static CURRENT_PCT: AtomicU8 = AtomicU8::new(100);
/// Current charging state (mouse on dock / cable) — same source-of-truth
/// role as CURRENT_PCT for the blink thread.
static CURRENT_CHARGING: AtomicBool = AtomicBool::new(false);
/// True while the "update available" blink is active (orange badge).
static BLINK_UPDATE: AtomicBool = AtomicBool::new(false);
/// True while the "low battery" blink is active (red badge, fired by the
/// status loop in live.rs at <= 20 %). Takes precedence over the update
/// badge while both are somehow active.
static BLINK_LOWBAT: AtomicBool = AtomicBool::new(false);
/// Guard ensuring exactly one blink thread runs at a time.
static BLINK_THREAD_RUNNING: Mutex<bool> = Mutex::new(false);
/// Pause between blink toggles (ms).
const BLINK_INTERVAL_MS: u64 = 1200;

/// True while any blink variant is active.
fn any_blink_active() -> bool {
    BLINK_UPDATE.load(Ordering::SeqCst) || BLINK_LOWBAT.load(Ordering::SeqCst)
}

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

/// Charging bolt: yellow fill (#facc15) + dark outline (icon background
/// color) for contrast against any battery-strip color.
const BOLT_FILL: [u8; 3] = [0xFA, 0xCC, 0x15];
const BOLT_OUTLINE: [u8; 3] = [0x0B, 0x0E, 0x14];

/// Classic lightning bolt polygon, normalized 0..1 coordinates (y down).
const BOLT_PTS: [(f32, f32); 6] = [
    (0.62, 0.00),
    (0.18, 0.58),
    (0.44, 0.58),
    (0.30, 1.00),
    (0.82, 0.38),
    (0.52, 0.38),
];

/// Point-in-polygon test (ray casting) — sufficient for the small bolt.
fn point_inside(x: f32, y: f32, pts: &[(f32, f32)]) -> bool {
    let mut inside = false;
    let mut j = pts.len() - 1;
    for i in 0..pts.len() {
        let (xi, yi) = pts[i];
        let (xj, yj) = pts[j];
        if (yi > y) != (yj > y) && x < (xj - xi) * (y - yi) / (yj - yi) + xi {
            inside = !inside;
        }
        j = i;
    }
    inside
}

/// Fills a polygon (ray casting per pixel center) with a flat color — no
/// graphics dependencies needed for the bolt.
fn fill_poly(rgba: &mut [u8], w: usize, h: usize, pts: &[(f32, f32)], color: [u8; 3]) {
    for y in 0..h {
        for x in 0..w {
            if point_inside(x as f32 + 0.5, y as f32 + 0.5, pts) {
                let i = (y * w + x) * 4;
                rgba[i] = color[0];
                rgba[i + 1] = color[1];
                rgba[i + 2] = color[2];
                rgba[i + 3] = 255;
            }
        }
    }
}

/// Draws the charging bolt (dark outline, then yellow fill) into the
/// bottom-right corner of the icon.
fn draw_bolt(rgba: &mut [u8], w: usize, h: usize) {
    let side = (((w.min(h)) as f32) * 0.46).round() as usize;
    if side < 6 || w < side + 4 || h < side + 4 {
        return; // icon too small for a legible bolt
    }
    let x0 = (w - side - 2) as f32;
    let y0 = (h - side - 2) as f32;
    let cx = x0 + side as f32 / 2.0;
    let cy = y0 + side as f32 / 2.0;
    let to_px = |(px, py): (f32, f32)| (x0 + px * side as f32, y0 + py * side as f32);
    // Outline: the bolt scaled 1.35× around its own center.
    let outline: Vec<(f32, f32)> = BOLT_PTS
        .iter()
        .map(|&p| {
            let (x, y) = to_px(p);
            (cx + (x - cx) * 1.35, cy + (y - cy) * 1.35)
        })
        .collect();
    let fill: Vec<(f32, f32)> = BOLT_PTS.iter().map(|&p| to_px(p)).collect();
    fill_poly(rgba, w, h, &outline, BOLT_OUTLINE);
    fill_poly(rgba, w, h, &fill, BOLT_FILL);
}

/// Render the tray icon for a battery level (None only if the embedded
/// base PNG cannot be decoded — then callers keep the plain icon).
/// `charging` adds the bolt badge in the bottom-right corner.
pub fn render(pct: u8, charging: bool) -> Option<Image<'static>> {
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
    if charging {
        draw_bolt(&mut rgba, *w as usize, *h as usize);
    }
    Some(Image::new_owned(rgba, *w, *h))
}

/// Normal icon plus a notification badge (top-right, white ring) — the
/// blink variant toggled to. `badge` is orange for "update available"
/// and red for the low-battery warning.
pub fn render_alert(pct: u8, charging: bool, badge: [u8; 3]) -> Option<Image<'static>> {
    let img = render(pct, charging)?;
    let w = img.width() as usize;
    let h = img.height() as usize;
    let mut rgba = img.rgba().to_vec();
    let radius = ((w.min(h) as f32) * 0.26).round() as isize;
    let cx = w as isize - radius - 1;
    let cy = radius + 1;
    let inner_r2 = radius * radius;
    let outer_r2 = (radius + 1) * (radius + 1);
    for y in 0..h {
        for x in 0..w {
            let dx = x as isize - cx;
            let dy = y as isize - cy;
            let d2 = dx * dx + dy * dy;
            if d2 > outer_r2 {
                continue;
            }
            let i = (y * w + x) * 4;
            if d2 <= inner_r2 {
                rgba[i] = badge[0];
                rgba[i + 1] = badge[1];
                rgba[i + 2] = badge[2];
            } else {
                rgba[i] = 255;
                rgba[i + 1] = 255;
                rgba[i + 2] = 255;
            }
            rgba[i + 3] = 255;
        }
    }
    Some(Image::new_owned(rgba, w as u32, h as u32))
}

/// Push a battery-level icon to the managed tray (no-op without tray or
/// base icon). Safe from background threads: TrayIcon::set_icon dispatches
/// to the main thread internally. While any blink is active the
/// blink thread owns the icon; this only records the new state.
pub fn update(app: &AppHandle, pct: u8, charging: bool) {
    CURRENT_PCT.store(pct, Ordering::SeqCst);
    CURRENT_CHARGING.store(charging, Ordering::SeqCst);
    if any_blink_active() {
        return;
    }
    let Some(img) = render(pct, charging) else { return };
    if let Some(tray) = app.try_state::<tauri::tray::TrayIcon<tauri::Wry>>() {
        let _ = tray.set_icon(Some(img));
    }
}

/// Start or stop the "update available" tray blink (orange badge).
/// The frontend calls this after it detects a mouse-firmware or app
/// update (and with `false` once none is pending anymore).
pub fn set_blink(app: &AppHandle, active: bool) {
    BLINK_UPDATE.store(active, Ordering::SeqCst);
    ensure_blink_thread(app);
}

/// Start or stop the "low battery" tray blink (red badge). Driven by the
/// status loop in live.rs: on when the level drops to <= 20 % while not
/// charging, off again once charging starts or the level recovers.
pub fn set_lowbat_blink(app: &AppHandle, active: bool) {
    BLINK_LOWBAT.store(active, Ordering::SeqCst);
    ensure_blink_thread(app);
}

/// Starts the blink thread if one is not already running. The thread
/// toggles the tray icon between the normal battery icon and the alert
/// variant (badge color: red while the low-battery blink is active,
/// orange for the update blink) every BLINK_INTERVAL_MS; when no blink
/// is active anymore it restores the normal icon and exits.
fn ensure_blink_thread(app: &AppHandle) {
    if !any_blink_active() {
        return; // nothing to blink — do not spawn a thread
    }
    let mut running = BLINK_THREAD_RUNNING.lock().unwrap();
    if *running {
        return; // already blinking
    }
    *running = true;
    drop(running);

    let app = app.clone();
    std::thread::spawn(move || {
        let mut alert = false;
        while any_blink_active() {
            alert = !alert;
            let pct = CURRENT_PCT.load(Ordering::SeqCst);
            let charging = CURRENT_CHARGING.load(Ordering::SeqCst);
            let lowbat = BLINK_LOWBAT.load(Ordering::SeqCst);
            let img = if alert {
                render_alert(pct, charging, if lowbat { RED } else { ORANGE })
            } else {
                render(pct, charging)
            };
            if let (Some(img), Some(tray)) =
                (img, app.try_state::<tauri::tray::TrayIcon<tauri::Wry>>())
            {
                let _ = tray.set_icon(Some(img));
            }
            std::thread::sleep(Duration::from_millis(BLINK_INTERVAL_MS));
        }
        // Blinking stopped — restore the normal icon.
        let pct = CURRENT_PCT.load(Ordering::SeqCst);
        let charging = CURRENT_CHARGING.load(Ordering::SeqCst);
        if let (Some(img), Some(tray)) =
            (render(pct, charging), app.try_state::<tauri::tray::TrayIcon<tauri::Wry>>())
        {
            let _ = tray.set_icon(Some(img));
        }
        // Release the guard, then re-check: a blink may have been enabled
        // in the window between the loop exit and here — restart in that
        // case instead of silently dropping it.
        let restart = any_blink_active();
        *BLINK_THREAD_RUNNING.lock().unwrap() = false;
        if restart {
            ensure_blink_thread(&app);
        }
    });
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
        let img = render(100, false).expect("embedded tray.png");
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
        let img = render(50, false).expect("embedded tray.png");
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

    #[test]
    fn alert_badge_marks_top_right() {
        let img = render_alert(100, false, ORANGE).expect("render_alert");
        let normal = render(100, false).expect("render");
        // Same dimensions as the normal icon.
        assert_eq!((img.width(), img.height()), (normal.width(), normal.height()));
        let w = img.width() as usize;
        let h = img.height() as usize;
        let px = img.rgba();
        // Badge centre (top-right) is the orange fill.
        let radius = ((w.min(h) as f32) * 0.26).round() as isize;
        let cx = (w as isize - radius - 1) as usize;
        let cy = (radius + 1) as usize;
        let i = (cy * w + cx) * 4;
        assert_eq!(&px[i..i + 3], &ORANGE[..]);
        assert_eq!(px[i + 3], 255);
    }

    /// The low-battery blink uses the same badge geometry but a red fill.
    #[test]
    fn alert_badge_color_is_parameterized() {
        let img = render_alert(15, false, RED).expect("render_alert");
        let w = img.width() as usize;
        let px = img.rgba();
        let radius = ((w.min(img.height() as usize) as f32) * 0.26).round() as isize;
        let cx = (w as isize - radius - 1) as usize;
        let cy = (radius + 1) as usize;
        let i = (cy * w + cx) * 4;
        assert_eq!(&px[i..i + 3], &RED[..]);
        assert_eq!(px[i + 3], 255);
    }

    /// The charging variant adds a yellow bolt in the bottom-right corner;
    /// the normal icon has no bolt-yellow pixels anywhere (the orange strip
    /// at 50 % is excluded by the green channel: 158 < 180).
    #[test]
    fn charging_bolt_appears_bottom_right_only() {
        let normal = render(50, false).expect("render");
        let charging = render(50, true).expect("render");
        let w = charging.width() as usize;
        let h = charging.height() as usize;
        let is_bolt = |p: &[u8]| p[0] > 230 && p[1] > 180 && p[2] < 90;
        let px = charging.rgba();
        let mut bolt_px = 0;
        for y in 0..h {
            for x in 0..w {
                let i = (y * w + x) * 4;
                if is_bolt(&px[i..i + 4]) {
                    bolt_px += 1;
                    // The bolt must stay inside the bottom-right quadrant.
                    assert!((x as i32 + 1) * 2 >= w as i32);
                    assert!((y as i32 + 1) * 2 >= h as i32);
                }
            }
        }
        assert!(bolt_px > 20, "charging icon should contain a visible bolt");
        let npx = normal.rgba();
        for i in (0..npx.len()).step_by(4) {
            assert!(!is_bolt(&npx[i..i + 4]), "normal icon must not contain the bolt");
        }
    }
}
