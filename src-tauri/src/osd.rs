// ---------------------------------------------------------------------------
// Profile & charging OSD (G HUB style): a small always-on-top overlay in the
// top-right corner of the screen that briefly shows the newly active profile
// whenever it changes (device button, auto-switch or app command) — and the
// charging state when the mouse goes on / off the dock. Created hidden in
// setup; the status loop (live.rs) triggers show(). The window never steals
// focus (WS_EX_NOACTIVATE via focusable(false)) and never intercepts clicks
// (WS_EX_TRANSPARENT via set_ignore_cursor_events) — safe during gaming.
// ---------------------------------------------------------------------------

use std::sync::atomic::{AtomicU32, Ordering};
use std::time::Duration;

use tauri::{AppHandle, Emitter, Manager, PhysicalPosition, WebviewWindow};

/// Logical card size in px (the window scales with the monitor's DPI).
const OSD_W: f64 = 360.0;
const OSD_H: f64 = 96.0;
/// Distance from the screen edge (logical px, scaled by the monitor DPI).
const OSD_MARGIN: f64 = 24.0;
/// How long the OSD stays visible; the CSS fade-out completes just before.
const OSD_VISIBLE_MS: u64 = 2800;

/// Monotonic show counter: the hide thread only hides the window if no
/// newer OSD appeared in the meantime (rapid consecutive switches).
static SHOW_ID: AtomicU32 = AtomicU32::new(0);

/// Creates the hidden, click-through OSD window. Call once during setup.
pub fn create(app: &AppHandle) -> tauri::Result<()> {
    tauri::WebviewWindowBuilder::new(
        app,
        "osd",
        tauri::WebviewUrl::App("osd.html".into()),
    )
    .decorations(false)
    .always_on_top(true)
    .transparent(true)
    .shadow(false)
    .skip_taskbar(true)
    .resizable(false)
    // WS_EX_NOACTIVATE: never steals focus — the user might be gaming.
    .focusable(false)
    .focused(false)
    .visible(false)
    .inner_size(OSD_W, OSD_H)
    .build()?;
    // NOTE: click-through (set_ignore_cursor_events) is applied in show(),
    // not here: on Linux the tao backend only has a realized (mapped) GDK
    // window at that point — setting it on a never-shown window panics.
    Ok(())
}

/// Positions the window at the top-right of the monitor the cursor is on
/// (fallback: primary monitor), emits `event` with `payload`, shows it, and
/// hides it again after OSD_VISIBLE_MS — unless a newer OSD superseded it
/// in the meantime (rapid consecutive events).
fn present(app: &AppHandle, event: &str, payload: serde_json::Value) {
    let Some(win) = app.get_webview_window("osd") else {
        return;
    };
    place(&win);
    let _ = win.emit(event, payload);
    let _ = win.show();
    // Click-through: the overlay must never intercept mouse input. Applied
    // after show() so the window is realized on all platforms (see create()).
    let _ = win.set_ignore_cursor_events(true);

    let id = SHOW_ID.fetch_add(1, Ordering::SeqCst) + 1;
    let win2 = win.clone();
    std::thread::spawn(move || {
        std::thread::sleep(Duration::from_millis(OSD_VISIBLE_MS));
        if SHOW_ID.load(Ordering::SeqCst) == id {
            let _ = win2.hide();
        }
    });
}

/// Profile OSD: emits "profile-osd" with the profile index, name and the
/// theme id active for that profile.
pub fn show(app: &AppHandle, profile: u8, name: &str, theme: &str) {
    present(
        app,
        "profile-osd",
        serde_json::json!({ "profile": profile, "name": name, "theme": theme }),
    );
}

/// Charging OSD (⚡): emits "charge-osd" when the mouse goes on / off the
/// charging dock (dock on/off transition detected by the status loop,
/// live.rs). Same window, placement and auto-hide as the profile OSD.
pub fn show_charge(app: &AppHandle, charging: bool, pct: u8, theme: &str) {
    present(
        app,
        "charge-osd",
        serde_json::json!({ "charging": charging, "pct": pct, "theme": theme }),
    );
}

/// Low-battery OSD: emits "battery-osd" with the current level when the
/// battery drops to <= 20 % while not charging (status loop, live.rs —
/// once per discharge cycle). Prompts the user to charge the mouse.
pub fn show_low_battery(app: &AppHandle, pct: u8, theme: &str) {
    present(
        app,
        "battery-osd",
        serde_json::json!({ "pct": pct, "theme": theme }),
    );
}

/// Charge-complete OSD: emits "battery-osd" with `full: true` when the
/// level reaches >= 90 % while charging (status loop, live.rs — once per
/// charge cycle). The VT3 has no software charge control, so this is the
/// "you can unplug now" reminder standing in for charge limiting.
pub fn show_charge_done(app: &AppHandle, pct: u8, theme: &str) {
    present(
        app,
        "battery-osd",
        serde_json::json!({ "pct": pct, "theme": theme, "full": true }),
    );
}

/// Moves the window to the top-right corner of the monitor to use.
fn place(win: &WebviewWindow) {
    let place_on = |m: &tauri::Monitor| {
        let scale = m.scale_factor();
        let win_w = (OSD_W * scale) as i32;
        let margin = (OSD_MARGIN * scale) as i32;
        let x = m.position().x + m.size().width as i32 - win_w - margin;
        let y = m.position().y + margin;
        let _ = win.set_position(PhysicalPosition::new(x, y));
    };

    let monitors = win.available_monitors().unwrap_or_default();
    // Prefer the monitor under the cursor — that is where the user looks.
    if let Ok(cur) = win.cursor_position() {
        let (cx, cy) = (cur.x as i32, cur.y as i32);
        if let Some(m) = monitors.iter().find(|m| {
            let p = m.position();
            let s = m.size();
            cx >= p.x && cx < p.x + s.width as i32 && cy >= p.y && cy < p.y + s.height as i32
        }) {
            place_on(m);
            return;
        }
    }
    if let Ok(Some(m)) = win.primary_monitor() {
        place_on(&m);
    }
}