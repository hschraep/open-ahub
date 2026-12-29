// ---------------------------------------------------------------------------
// Windows scroll speed — host-side setting, NOT a device register.
//
// The VT3 firmware has no scroll-speed setting (verified against the
// official AHUB 2.0 driver bundle: its "Wheel Speed" slider is titled
// "Windows Scroll Speed" and is written through the desktop app's native
// API, never over HID). On Windows the wheel speed is the system
// parameter SPI_GET/SETWHEELSCROLLLINES (persisted as
// HKCU\Control Panel\Desktop\WheelScrollLines).
//
// Wire semantics (MSDN + live probe on this host, 23.12.2026):
//   SET: the value comes from uiParam, pvParam is unused/NULL.
//   GET: pvParam points to a u32 that receives the value.
//   Page mode = WHEEL_PAGESCROLL = u32::MAX (0xFFFFFFFF), which we map
//   to -1 in this module's API (same convention as the AHUB driver).
//   0 would mean "scroll nothing" — never write it (clamped 1..=100).
//
// Raw FFI to user32 — no new crate dependency (same pattern as the `fg`
// module in live.rs).
// ---------------------------------------------------------------------------

#[cfg(windows)]
use std::ffi::c_void;

#[cfg(windows)]
const SPI_GETWHEELSCROLLLINES: u32 = 104;
#[cfg(windows)]
const SPI_SETWHEELSCROLLLINES: u32 = 105;
#[cfg(windows)]
const SPIF_UPDATEINIFILE: u32 = 0x01;
#[cfg(windows)]
const SPIF_SENDCHANGE: u32 = 0x02;
#[cfg(windows)]
const WHEEL_PAGESCROLL: u32 = u32::MAX;

#[cfg(windows)]
extern "system" {
    fn SystemParametersInfoW(action: u32, param: u32, pv: *mut c_void, flags: u32) -> i32;
}

/// Read the current wheel-scroll setting: positive = lines per notch,
/// -1 = one page per notch (WHEEL_PAGESCROLL).
#[cfg(windows)]
pub fn get_wheel_lines() -> Result<i32, String> {
    let mut value: u32 = 0;
    let ok = unsafe {
        SystemParametersInfoW(
            SPI_GETWHEELSCROLLLINES,
            0,
            &mut value as *mut u32 as *mut c_void,
            0,
        )
    };
    if ok == 0 {
        return Err("SystemParametersInfo(SPI_GETWHEELSCROLLLINES) failed".into());
    }
    Ok(if value == WHEEL_PAGESCROLL { -1 } else { value as i32 })
}

/// Set the wheel-scroll setting and return the applied value.
/// `lines < 0` selects page mode (WHEEL_PAGESCROLL); otherwise the value
/// is clamped to 1..=100 (same bounds as the official AHUB slider).
/// Persists to the user profile and notifies running apps
/// (SPIF_UPDATEINIFILE|SPIF_SENDCHANGE).
#[cfg(windows)]
pub fn set_wheel_lines(lines: i32) -> Result<i32, String> {
    let param = if lines < 0 {
        WHEEL_PAGESCROLL
    } else {
        (lines as u32).clamp(1, 100)
    };
    // The value travels in uiParam — pvParam must stay NULL (MSDN).
    let ok = unsafe {
        SystemParametersInfoW(
            SPI_SETWHEELSCROLLLINES,
            param,
            std::ptr::null_mut(),
            SPIF_UPDATEINIFILE | SPIF_SENDCHANGE,
        )
    };
    if ok == 0 {
        return Err("SystemParametersInfo(SPI_SETWHEELSCROLLLINES) failed".into());
    }
    Ok(if param == WHEEL_PAGESCROLL { -1 } else { param as i32 })
}

#[cfg(not(windows))]
pub fn get_wheel_lines() -> Result<i32, String> {
    Err("Scroll speed is a Windows system setting".into())
}

#[cfg(not(windows))]
pub fn set_wheel_lines(_lines: i32) -> Result<i32, String> {
    Err("Scroll speed is a Windows system setting".into())
}

#[cfg(all(test, windows))]
mod tests {
    use super::*;

    /// Live round-trip against this machine: read the current value,
    /// write test values (including page mode), verify, then restore the
    /// original setting BEFORE asserting, so a failure never leaves the
    /// user's scroll speed clobbered.
    #[test]
    fn wheel_speed_roundtrip() {
        let original = get_wheel_lines().expect("get current");
        let applied = set_wheel_lines(42).expect("set 42");
        let readback = get_wheel_lines().expect("get after set");
        let page = set_wheel_lines(-1).expect("set page mode");
        let page_readback = get_wheel_lines().expect("get after page");
        let restored = set_wheel_lines(original).expect("restore original");
        let final_readback = get_wheel_lines().expect("get after restore");
        assert_eq!(applied, 42, "set should apply unclamped in-range value");
        assert_eq!(readback, 42, "get must return the value that was set");
        assert_eq!(page, -1, "page mode applies as -1");
        assert_eq!(page_readback, -1, "page mode must survive the round-trip");
        assert_eq!(restored, original, "restore must report the original");
        assert_eq!(final_readback, original, "original value must be back");
        println!("original wheel lines: {original}");
    }

    #[test]
    fn clamping() {
        // Pure logic check without touching the system setting.
        let map = |lines: i32| -> u32 {
            if lines < 0 {
                WHEEL_PAGESCROLL
            } else {
                (lines as u32).clamp(1, 100)
            }
        };
        assert_eq!(map(-1), WHEEL_PAGESCROLL);
        assert_eq!(map(-7), WHEEL_PAGESCROLL);
        assert_eq!(map(0), 1);
        assert_eq!(map(1), 1);
        assert_eq!(map(100), 100);
        assert_eq!(map(1000), 100);
    }
}