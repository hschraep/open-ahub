// Windows pointer speed — host-side setting, same family as wheel.rs:
// SystemParametersInfoW(SPI_GET/SETMOUSESPEED). Range 1 (slowest) ..= 20
// (fastest), default 10. Windows persists it in
// HKCU\Control Panel\Mouse\MouseSensitivity (REG_SZ) and applies it
// system-wide (all pointing devices). The official AHUB exposes the same
// slider ("Windows Pointer Speed"); the value never touches the mouse.
//
// Wire semantics (probe-verified 2026-12-23 — NOTE: the opposite of wheel
// speed, whose value goes into uiParam):
//   GET: pvParam points to an integer that receives the value.
//   SET: the integer goes INTO the pvParam slot itself (scalar cast,
//        uiParam = 0); passing a pointer to it fails (returns 0).

#[cfg(windows)]
const SPI_GETMOUSESPEED: u32 = 112; // 0x0070
#[cfg(windows)]
const SPI_SETMOUSESPEED: u32 = 113; // 0x0071
#[cfg(windows)]
const SPIF_UPDATEINIFILE: u32 = 0x01;
#[cfg(windows)]
const SPIF_SENDCHANGE: u32 = 0x02;

#[cfg(windows)]
extern "system" {
    fn SystemParametersInfoW(
        uiAction: u32,
        uiParam: u32,
        pvParam: *mut std::ffi::c_void,
        fWinIni: u32,
    ) -> i32;
}

/// Current system pointer speed (1..=20, default 10).
#[cfg(windows)]
pub fn get_pointer_speed() -> Result<i32, String> {
    let mut value: i32 = 0;
    let ok = unsafe {
        SystemParametersInfoW(
            SPI_GETMOUSESPEED,
            0,
            &mut value as *mut i32 as *mut std::ffi::c_void,
            0,
        )
    };
    if ok == 0 {
        return Err("SPI_GETMOUSESPEED failed".into());
    }
    Ok(value)
}

/// Set the system pointer speed, clamped to the Windows range 1..=20.
/// Returns the value actually applied.
#[cfg(windows)]
pub fn set_pointer_speed(speed: i32) -> Result<i32, String> {
    let value = speed.clamp(1, 20);
    // Scalar in the pvParam slot — NOT a pointer to it (probe-verified).
    let ok = unsafe {
        SystemParametersInfoW(
            SPI_SETMOUSESPEED,
            0,
            value as *mut std::ffi::c_void,
            SPIF_UPDATEINIFILE | SPIF_SENDCHANGE,
        )
    };
    if ok == 0 {
        return Err("SPI_SETMOUSESPEED failed".into());
    }
    Ok(value)
}

// Non-Windows: the pointer speed is a Windows system parameter (the desktop
// environment owns it); there is no portable equivalent — same pattern as
// wheel.rs. The frontend hides the panel on non-Windows hosts.
#[cfg(not(windows))]
pub fn get_pointer_speed() -> Result<i32, String> {
    Err("Pointer speed is a Windows system setting".into())
}

#[cfg(not(windows))]
pub fn set_pointer_speed(_speed: i32) -> Result<i32, String> {
    Err("Pointer speed is a Windows system setting".into())
}

#[cfg(all(test, windows))]
mod tests {
    use super::*;

    /// Poll until the system setting reads back as `target` (Windows may
    /// apply SPI_SET* asynchronously; the probe saw it immediately, but
    /// stay robust like the wheel-speed test).
    fn wait_for(target: i32) -> bool {
        for _ in 0..10 {
            std::thread::sleep(std::time::Duration::from_millis(20));
            if get_pointer_speed().expect("read pointer speed") == target {
                return true;
            }
        }
        false
    }

    #[test]
    fn pointer_speed_roundtrip_and_clamp() {
        // One test on purpose: these mutate a shared system setting and
        // cargo runs the tests of one file concurrently by default.
        let original = get_pointer_speed().expect("read current pointer speed");
        assert!(
            (1..=20).contains(&original),
            "host pointer speed {} out of range",
            original
        );

        // Round trip: write, read back.
        assert_eq!(set_pointer_speed(17).expect("set pointer speed"), 17);
        assert!(wait_for(17), "pointer speed 17 did not apply");

        // Clamping mirrors the Windows slider range (1..=20).
        assert_eq!(set_pointer_speed(999).expect("set high"), 20);
        assert!(wait_for(20), "pointer speed 20 did not apply");
        assert_eq!(set_pointer_speed(-5).expect("set low"), 1);
        assert!(wait_for(1), "pointer speed 1 did not apply");

        // Always leave the host setting as found.
        assert_eq!(set_pointer_speed(original).expect("restore"), original);
        assert!(wait_for(original), "pointer speed restore failed");
    }
}