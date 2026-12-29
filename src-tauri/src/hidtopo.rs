// ---------------------------------------------------------------------------
// HID device topology: which top-level collections (usage page / usage) a
// HID device exposes — needed to find the vendor command interface of the
// Rapoo mice (0xFF00: 0x0E output / 0x0F feature / 0x02 status) and docks.
//
// Windows: hidapi fills usage_page()/usage() for every enumerated device,
// so finding a collection is a plain field comparison.
//
// Linux: hidapi does NOT provide usage/usage_page — every interface shows
// up as one /dev/hidrawN node with both fields 0. The collection layout is
// read from the interface's report descriptor in sysfs instead
// (/sys/class/hidraw/hidrawN/device/report_descriptor) and parsed for
// top-level Collection items. On the VT3 Gen-2 all three vendor collections
// live on a single node (verified 29.12.2026, hidraw5); the code still
// resolves out/feat/status independently so layouts that split them across
// interfaces keep working.
// ---------------------------------------------------------------------------

use hidapi::DeviceInfo;

/// Parse a USB HID report descriptor and return the (usage page, usage) of
/// all top-level collections, in descriptor order.
///
/// Item encoding (USB HID 1.1 §6.2.2): byte 0 bits 0-1 = size code
/// (0/1/2 → 0/1/2 data bytes; 3 → long item whose byte 1 holds the data
/// length), bits 2-3 = type (0 main, 1 global, 2 local), bits 4-7 = tag.
/// Tracked state: the global Usage Page, the pending local Usage, and the
/// collection nesting depth. A collection opened at depth 0 is top-level.
pub fn top_level_collections(desc: &[u8]) -> Vec<(u16, u16)> {
    let mut out: Vec<(u16, u16)> = Vec::new();
    let mut stack: Vec<(u16, u16)> = Vec::new();
    let mut usage_page: u16 = 0;
    let mut usage: u16 = 0;
    let mut i = 0usize;
    while i < desc.len() {
        let head = desc[i];
        let size_code = head & 0x03;
        let typ = (head >> 2) & 0x03;
        let tag = head >> 4;

        // Data bytes of this item.
        let (data, next) = if size_code == 3 {
            // Long item: byte 1 = data length.
            if i + 1 >= desc.len() {
                break;
            }
            let len = desc[i + 1] as usize;
            let start = (i + 2).min(desc.len());
            let end = start.saturating_add(len).min(desc.len());
            (&desc[start..end], end)
        } else if size_code == 0 {
            (&[] as &[u8], i + 1)
        } else {
            let end = i + 1 + size_code as usize;
            if end > desc.len() {
                break;
            }
            (&desc[i + 1..end], end)
        };
        i = next;

        match typ {
            1 if tag == 0 && !data.is_empty() => {
                // Global: Usage Page (1, 2 or 4 data bytes, little-endian).
                let mut v: u32 = 0;
                for (k, &b) in data.iter().enumerate().take(4) {
                    v |= (b as u32) << (8 * k);
                }
                usage_page = v as u16;
            }
            2 if tag == 0 && !data.is_empty() => {
                // Local: Usage (little-endian, up to 4 bytes).
                let mut v: u32 = 0;
                for (k, &b) in data.iter().enumerate().take(4) {
                    v |= (b as u32) << (8 * k);
                }
                usage = v as u16;
            }
            0 => match tag {
                0xA => {
                    // Collection: consume the pending Usage, remember the
                    // (page, usage) for when it closes.
                    stack.push((usage_page, usage));
                    usage = 0;
                }
                0xC => {
                    // End Collection: closed at depth 0 → top-level.
                    if let Some(coll) = stack.pop() {
                        if stack.is_empty() {
                            out.push(coll);
                        }
                    }
                }
                // Input / Output / Feature consume the pending Usage too —
                // reset it so a later collection without its own Usage does
                // not inherit a stale field usage.
                0x8 | 0x9 | 0xB => usage = 0,
                _ => {}
            },
            _ => {}
        }
    }
    out
}

/// All top-level collections of `d` as (usage page, usage) pairs.
/// Windows: hidapi's per-device usage fields. Linux: parsed from the
/// hidraw node's report descriptor in sysfs (empty when unreadable).
pub fn device_collections(d: &DeviceInfo) -> Vec<(u16, u16)> {
    #[cfg(windows)]
    {
        vec![(d.usage_page(), d.usage())]
    }
    #[cfg(not(windows))]
    {
        // hidapi's path() is a CStr ("/dev/hidrawN") on Linux.
        let path_str = d.path().to_string_lossy().into_owned();
        let path = std::path::Path::new(&path_str);
        let name = match path.file_name().and_then(|s| s.to_str()) {
            Some(n) => n.to_string(),
            None => return Vec::new(),
        };
        let sysfs = format!("/sys/class/hidraw/{name}/device/report_descriptor");
        match std::fs::read(&sysfs) {
            Ok(desc) => top_level_collections(&desc),
            Err(_) => Vec::new(),
        }
    }
}

/// The first device exposing the top-level collection (usage_page, usage).
pub fn find_with_collection<'a>(
    devices: &'a [DeviceInfo],
    usage_page: u16,
    usage: u16,
) -> Option<&'a DeviceInfo> {
    devices.iter().find(|d| {
        device_collections(d)
            .iter()
            .any(|&(p, u)| p == usage_page && u == usage)
    })
}

/// The first device having any collection on `usage_page` (fallback when
/// the exact usage is unknown — mirrors the old Windows-only behavior).
pub fn find_on_page<'a>(devices: &'a [DeviceInfo], usage_page: u16) -> Option<&'a DeviceInfo> {
    devices
        .iter()
        .find(|d| device_collections(d).iter().any(|&(p, _)| p == usage_page))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Synthetic mouse + consumer-control descriptor, structurally like
    /// what the Rapoo devices expose (nested collections, report IDs,
    /// button fields with their own usage page).
    const DESC: &[u8] = &[
        0x05, 0x01, // Usage Page (Generic Desktop)
        0x09, 0x02, // Usage (Mouse)
        0xA1, 0x01, // Collection (Application)
        0x09, 0x01, //   Usage (Pointer)
        0xA1, 0x00, //   Collection (Physical)
        0x85, 0x01, //     Report ID (1)
        0x05, 0x09, //     Usage Page (Button)
        0x19, 0x01, //     Logical Minimum (1)
        0x29, 0x03, //     Logical Maximum (3)
        0x95, 0x03, //     Report Count (3)
        0x75, 0x01, //     Report Size (1)
        0x81, 0x02, //     Input
        0xC0, //   End Collection
        0xC0, // End Collection
        0x05, 0x0C, // Usage Page (Consumer)
        0x09, 0x01, // Usage (Consumer Control)
        0xA1, 0x01, // Collection (Application)
        0x85, 0x02, //   Report ID (2)
        0x75, 0x10, //   Report Size (16)
        0x95, 0x01, //   Report Count (1)
        0x81, 0x00, //   Input
        0xC0, // End Collection
    ];

    #[test]
    fn parses_top_level_collections() {
        assert_eq!(
            top_level_collections(DESC),
            vec![(0x0001, 0x0002), (0x000C, 0x0001)]
        );
    }

    #[test]
    fn stale_usage_does_not_leak_into_next_collection() {
        // A field Usage inside the first collection must not become the
        // Usage of a following collection that declares none of its own.
        let desc: &[u8] = &[
            0x05, 0x01, 0x09, 0x02, 0xA1, 0x01, // Mouse collection (Application)
            0x05, 0x09, 0x09, 0x01, 0x81, 0x02, //   button field (Usage 1)
            0xC0, // End Collection
            0x05, 0x0C, 0xA1, 0x01, 0xC0, // Consumer collection, no Usage of its own
        ];
        assert_eq!(
            top_level_collections(desc),
            vec![(0x0001, 0x0002), (0x000C, 0x0000)]
        );
    }

    #[test]
    fn long_item_does_not_desync_parser() {
        // Long item (size code 3): byte 1 = data length. A String item
        // inside the collection must not shift the parser off alignment.
        let mut desc: Vec<u8> = vec![0x05, 0x01, 0x09, 0x02, 0xA1, 0x01];
        desc.extend_from_slice(&[0x7B, 0x04, b'a', b'b', 0x00, 0x00]); // long String, 4 bytes
        desc.push(0xC0);
        assert_eq!(top_level_collections(&desc), vec![(0x0001, 0x0002)]);
    }

    #[test]
    fn empty_and_truncated_descriptors() {
        assert_eq!(top_level_collections(&[]), Vec::new());
        // Truncated mid-item: no panic, nothing collected.
        assert_eq!(top_level_collections(&[0x05, 0x01]), Vec::new());
        assert_eq!(top_level_collections(&[0xA1]), Vec::new());
    }

    /// Live check: when a Rapoo device (VID 24AE) is plugged in, the union
    /// of its hidraw collections must contain the vendor command interface
    /// (0xFF00 with 0x0E output, 0x0F feature, 0x02 status). Skipped
    /// silently when no device / no sysfs is present (e.g. Windows hosts).
    #[test]
    fn rapoo_device_exposes_vendor_collections() {
        let Ok(dir) = std::fs::read_dir("/sys/class/hidraw") else {
            return; // no hidraw (Windows, or no devices) — skip
        };
        let mut all: Vec<(u16, u16)> = Vec::new();
        for entry in dir.flatten() {
            let uevent =
                std::fs::read_to_string(entry.path().join("device/uevent")).unwrap_or_default();
            if !uevent.contains("0003:000024AE") {
                continue;
            }
            if let Ok(desc) = std::fs::read(entry.path().join("device/report_descriptor")) {
                let cols = top_level_collections(&desc);
                println!("{}: {:?}", entry.file_name().to_string_lossy(), cols);
                all.extend(cols);
            }
        }
        if all.is_empty() {
            return; // no Rapoo device connected — skip
        }
        assert!(all.contains(&(0xFF00, 0x0E)), "vendor output collection missing");
        assert!(all.contains(&(0xFF00, 0x0F)), "vendor feature collection missing");
        assert!(all.contains(&(0xFF00, 0x02)), "vendor status collection missing");
    }
}
