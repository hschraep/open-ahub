//! Layout-aware keyboard key mapping (host side).
//!
//! The mouse firmware sends raw HID keyboard USAGES (usage page 0x07). A usage
//! names a PHYSICAL key position (US-layout based): usage 0x1D is the
//! bottom-left letter position — the "Z" key on a US keyboard. Windows then
//! maps that position through the ACTIVE keyboard layout: on German QWERTZ the
//! bottom-left position is the Y key, so a button stored as usage 0x1D types Y
//! there (diagnosed 27.12.2026: the PUBG profile's "Z" button produced VK_Y,
//! verified live with a GetAsyncKeyState observer; system layout = 0x0407).
//!
//! This module computes, for every layout-dependent catalog usage, the character
//! and virtual key it ACTUALLY produces under the user's current layout, so the
//! UI can label keys by their effective character and store the usage that
//! produces the character the user picked (on QWERTZ that is 0x1C for "Z").

use serde::Serialize;

/// (HID usage, PC scan code) pairs for all layout-dependent catalog keys.
///
/// Usages are US-layout character names (0x04='a' … 0x1D='z'); scan codes are
/// the US-POSITIONAL set-1 codes of those positions — Windows maps scan code →
/// VK/character via the active layout (MapVirtualKeyEx + ToUnicodeEx).
///
/// Layout-INDEPENDENT keys (F1–F12, arrows, Esc, Tab, Enter, Space, numpad,
/// …) are intentionally NOT listed: they produce the same character on every
/// common layout and keep their static US labels in the UI.
///
/// Compiled on Windows and in test builds (the table sanity test runs
/// everywhere); the layout mapping itself is Windows-only.
#[cfg(any(windows, test))]
const LAYOUT_KEYS: &[(u8, u8)] = &[
    // Letters — usage = US character name, scan = position of that character
    // on a US keyboard (top row q..p, home row a..l, bottom row z..m).
    (0x04, 0x1E), // a  home-1
    (0x05, 0x30), // b  bottom-5
    (0x06, 0x2E), // c  bottom-3
    (0x07, 0x20), // d  home-3
    (0x08, 0x12), // e  top-3
    (0x09, 0x21), // f  home-4
    (0x0A, 0x22), // g  home-5
    (0x0B, 0x23), // h  home-6
    (0x0C, 0x17), // i  top-7
    (0x0D, 0x24), // j  home-7
    (0x0E, 0x25), // k  home-8
    (0x0F, 0x26), // l  home-9
    (0x10, 0x32), // m  bottom-7
    (0x11, 0x31), // n  bottom-6
    (0x12, 0x18), // o  top-9
    (0x13, 0x19), // p  top-10
    (0x14, 0x10), // q  top-1
    (0x15, 0x13), // r  top-4
    (0x16, 0x1F), // s  home-2
    (0x17, 0x14), // t  top-5
    (0x18, 0x16), // u  top-8
    (0x19, 0x2F), // v  bottom-4
    (0x1A, 0x11), // w  top-2
    (0x1B, 0x2D), // x  bottom-2
    (0x1C, 0x15), // y  top-6   (QWERTZ: this position is Z)
    (0x1D, 0x2C), // z  bottom-1 (QWERTZ: this position is Y)
    // Digits 1…0 (top row) — same positions on US and QWERTZ, listed for
    // completeness so every layout gets a consistent label.
    (0x1E, 0x02),
    (0x1F, 0x03),
    (0x20, 0x04),
    (0x21, 0x05),
    (0x22, 0x06),
    (0x23, 0x07),
    (0x24, 0x08),
    (0x25, 0x09),
    (0x26, 0x0A),
    (0x27, 0x0B),
    // Symbols (US positions — layouts differ heavily here).
    (0x2D, 0x0C), // -   (QWERTZ: ß)
    (0x2E, 0x0D), // =   (QWERTZ: ü)
    (0x2F, 0x1A), // [   (QWERTZ: ü/ö position)
    (0x30, 0x1B), // ]
    (0x31, 0x2B), // backslash (ISO: # lives left of L-Shift instead)
    (0x33, 0x27), // ;   (QWERTZ: ö)
    (0x34, 0x28), // '   (QWERTZ: ä)
    (0x35, 0x29), // `   (QWERTZ: ^ secure)
    (0x36, 0x33), // ,
    (0x37, 0x34), // .
    (0x38, 0x35), // /
];

#[cfg(windows)]
const MAPVK_VSC_TO_VK_EX: u32 = 3;

/// One catalog usage as it behaves on the user's CURRENT keyboard layout.
#[derive(Debug, Clone, Serialize)]
pub struct LayoutKeyDto {
    /// HID keyboard usage (usage page 0x07) as stored in the device keymap.
    pub usage: u8,
    /// Virtual key the usage produces under the current layout (0 = none).
    pub vk: u16,
    /// Character the usage produces under the current layout (base character,
    /// no shift/AltGr). None when the layout yields no printable character
    /// (e.g. dead-key positions) — the UI then falls back to its US label.
    pub ch: Option<char>,
}

#[cfg(windows)]
extern "system" {
    fn GetForegroundWindow() -> *mut std::ffi::c_void;
    fn GetWindowThreadProcessId(hwnd: *mut std::ffi::c_void, lpdwProcessId: *mut u32) -> u32;
    // NB: GetKeyboardLayout and ToUnicodeEx have NO A/W suffix in user32
    // (HKL / LPWSTR are inherently non-string-typed) — verified against the
    // MinGW import library; the *W names do not exist as exports.
    fn GetKeyboardLayout(idThread: u32) -> *mut std::ffi::c_void;
    fn GetKeyboardLayoutNameW(ppwszName: *mut u16) -> i32;
    fn MapVirtualKeyExW(uCode: u32, uMapType: u32, dwhkl: *mut std::ffi::c_void) -> u32;
    fn ToUnicodeEx(
        wVirtKey: u32,
        wScanCode: u32,
        lpKeyState: *mut u8,
        pwsBuff: *mut u16,
        cchBuff: i32,
        dwFlags: u32,
        dwhkl: *mut std::ffi::c_void,
    ) -> i32;
    fn GetKeyboardState(lpKeyState: *mut u8) -> i32;
}

/// Compute usage → (VK, character) for the user's CURRENT keyboard layout.
/// Prefers the foreground window's input language (what games see), falls
/// back to this process's layout.
///
/// Windows only: the mapping comes from Win32 (MapVirtualKeyExW +
/// ToUnicodeEx). On other platforms an empty list is returned — the UI
/// then falls back to its static US labels (same as a failed lookup there).
#[cfg(windows)]
pub fn layout_key_map() -> Result<Vec<LayoutKeyDto>, String> {
    let hkl = unsafe {
        let mut pid = 0u32;
        let hwnd = GetForegroundWindow();
        let tid = if hwnd.is_null() {
            0
        } else {
            GetWindowThreadProcessId(hwnd, &mut pid)
        };
        let mut hkl = if tid != 0 {
            GetKeyboardLayout(tid)
        } else {
            std::ptr::null_mut()
        };
        if hkl.is_null() {
            hkl = GetKeyboardLayout(0);
        }
        hkl
    };
    if hkl.is_null() {
        return Err("GetKeyboardLayout failed".into());
    }

    let mut out = Vec::with_capacity(LAYOUT_KEYS.len());
    for &(usage, scan) in LAYOUT_KEYS {
        let (vk, ch) = unsafe {
            let vk = MapVirtualKeyExW(scan as u32, MAPVK_VSC_TO_VK_EX, hkl);
            // Fresh state copy per call — some layouts use dead keys and the
            // state must not leak between entries.
            let mut state = [0u8; 256];
            GetKeyboardState(state.as_mut_ptr());
            let mut buf = [0u16; 4];
            let n = ToUnicodeEx(vk, scan as u32, state.as_mut_ptr(), buf.as_mut_ptr(), 4, 0, hkl);
            let ch = if n > 0 {
                char::from_u32(buf[0] as u32).filter(|c| !c.is_control())
            } else {
                None
            };
            (vk as u16, ch)
        };
        out.push(LayoutKeyDto { usage, vk, ch });
    }
    Ok(out)
}

#[cfg(not(windows))]
pub fn layout_key_map() -> Result<Vec<LayoutKeyDto>, String> {
    Ok(Vec::new())
}

/// Locale name of the active layout (e.g. "00000407" = German), for logs.
/// Note: the observed return value was unreliable (n=1 although 8 characters
/// were written — 27.12.2026), so the NUL-terminated buffer contents are the
/// source of truth; an all-zero buffer means the call failed.
#[cfg(windows)]
#[allow(dead_code)]
pub fn layout_name() -> String {
    let mut buf = [0u16; 16];
    unsafe {
        GetKeyboardLayoutNameW(buf.as_mut_ptr());
    }
    let s: String = buf
        .iter()
        .take_while(|&&c| c != 0)
        .map(|&c| c as u32)
        .filter_map(char::from_u32)
        .collect();
    if s.is_empty() {
        "?".into()
    } else {
        s
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Table sanity: unique usages/scan codes, full coverage of the
    /// layout-dependent catalog (26 letters + 10 digits + 11 symbols).
    #[test]
    fn layout_key_table_sane() {
        assert_eq!(LAYOUT_KEYS.len(), 47);
        let mut usages: Vec<u8> = LAYOUT_KEYS.iter().map(|p| p.0).collect();
        usages.sort_unstable();
        let n = usages.len();
        usages.dedup();
        assert_eq!(usages.len(), n, "duplicate usage in LAYOUT_KEYS");
        let mut scans: Vec<u8> = LAYOUT_KEYS.iter().map(|p| p.1).collect();
        scans.sort_unstable();
        scans.dedup();
        assert_eq!(scans.len(), n, "duplicate scan code in LAYOUT_KEYS");
        // Spot checks: US-Z position (bottom-left) and US-Y position (top-6).
        assert!(LAYOUT_KEYS.contains(&(0x1D, 0x2C)), "z usage -> scan 0x2C");
        assert!(LAYOUT_KEYS.contains(&(0x1C, 0x15)), "y usage -> scan 0x15");
    }

    /// Live probe: print the computed map for the current layout. No device
    /// needed — pure Win32 API. On a German system expect usage 0x1C -> 'z'
    /// and 0x1D -> 'y' (the diagnosed QWERTZ swap).
    #[cfg(windows)]
    #[test]
    fn probe_keyboard_layout() {
        println!("layout: {}", layout_name());
        let map = layout_key_map().expect("layout map");
        assert_eq!(map.len(), LAYOUT_KEYS.len());
        for e in &map {
            assert_ne!(e.vk, 0, "usage 0x{:02x} produced no VK", e.usage);
            println!(
                "usage 0x{:02x} -> vk 0x{:04x} char {:?}",
                e.usage, e.vk, e.ch
            );
        }
        let y = map.iter().find(|e| e.usage == 0x1D).unwrap();
        let z = map.iter().find(|e| e.usage == 0x1C).unwrap();
        println!(
            "QWERTZ check: usage 0x1D (US-Z pos) -> {:?}, usage 0x1C (US-Y pos) -> {:?}",
            y.ch, z.ch
        );
    }
}