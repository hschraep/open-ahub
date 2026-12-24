// Firmware update for the VT3 Gen-2 (nRF54L15) — Nordic SMP over HID.
//
// Protocol byte-exactly ported from the official Rapoo AHUB driver bundle
// (hid.rapoo.cn/AHUB_WEB, driver "VT_nrf54L" / MCU "N54L15"; classes
// fy = SMP client, lu = SMP sender, dk = response parser, updateN54 = flow).
//
// Flow (updateN54):
//  1. enterUpdateMode: output report 6 with [0xB1, 0x01] (the official app
//     treats PID 0x1412 as "wireless mode" — productId[1] — and sends this
//     variant; the wired variant is [0xFF, 0xA8, 0x01]). Then poll feature
//     report 8: byte 0 == 2 means busy (5 attempts x 100 ms inside a 3 s
//     window); any other value = accepted. No USB re-enumeration — the
//     device switches to SMP mode internally.
//  2. start_image_get: SMP packet [0x08, 0x00, 0x00, 0x01, 0x00, 0x01,
//     seq, 0x00] + CBOR 0xA0 (empty map). The response (input report 11)
//     carries {"images": [{slot, active, ...}, ...]}. The official app
//     then uploads the package file for the OTHER slot (Fk:
//     `slot${cur.slot === 0 ? 1 : 0}`).
//  3. fileUpload (lockstep): per chunk the device replies {"off": next};
//     off == -1 means "resend the current chunk". First chunk CBOR carries
//     {len, sha, off, data} where sha = SHA-256 of the WHOLE image
//     (driver dy() = crypto.subtle.digest("SHA-256")); continuations carry
//     {off, data}. Chunk data size = max_message_data_size(256) - 8 (SMP
//     header) - cbor_meta_len - 13, max_message_data_size(256) = 179.
//     When off >= len the official flow calls start_reset directly
//     (deviceSetImage is NOT used for N54L15): SMP packet [0x0A, 0x00,
//     len_hi, len_lo, 0x00, 0x00, seq, 0x05] + CBOR {force: true}.
//     The device reboots into the new firmware.
//
// SMP transport (lu.send + _sendChunkWithIndex + sendSmpAndRetry):
//  - Packet framing: records of max 93 payload bytes. First record payload
//    = [len_hi, len_lo (packet len + 2), packet chunk..., crc_hi, crc_lo];
//    continuation records = [chunk..., crc if it fits]; a leftover CRC
//    becomes a tiny record on its own (so records can reach 95 bytes).
//    CRC = CRC-16/XMODEM (init 0, poly 0x1021, MSB-first) — verified
//    byte-identical to the driver's Il() over exhaustive 1/2-byte inputs
//    and 2000 random inputs (check value "123456789" = 0x31C3).
//  - Wire format per record: marker + base64(record payload) + 0x0A.
//    Markers: first = [0x06, 0x09], continuation = [0x04, 0x14].
//  - Each wire chunk rides feature report 9 as
//    [9, chunk_len + 1, seq % 255, <=30 data bytes, 0x00 padding] (34
//    bytes with the report ID; the driver's JS buffer holds the same
//    layout without the report ID: g[0] = len+1, g[1] = seq, data at 2).
//    seq resets to 0 for EVERY chunk while in image-info mode (driver
//    N3) and increments (mod 255) after every ACKed chunk otherwise.
//  - Every chunk is ACKed (sendSmpAndRetry): set feature report 9, wait
//    3 ms, then read feature report 9 — the driver checks its byte 3
//    (== hidapi byte 4 with the report ID) and requires 1. Up to 4 reads
//    inside a 3 s window per attempt; the outer task retries the whole
//    send up to 4 times (with one extra attempt inside its catch branch).
//  - Responses arrive as input report 11: [11, count, bytes...] via
//    hidapi (the driver's native bridge strips the report ID; byte 0 of
//    the payload is the count of valid bytes). Bytes are accumulated
//    across reports until a 0x0A newline completes a record (driver
//    handleInputReport + dk). Records are parsed like the sender frames
//    them (marker, base64, length prefix, CRC check); complete SMP
//    message bodies (8-byte header + CBOR) are emitted.
//
// Firmware package (Rapoo server soft.rapoo.com / hwsoft.rapoo.com):
// ZIP with slot0/slot1 MCUboot images. Each image: MCUboot header
// (magic 0x96F3B83D/0x96F3B83C LE on disk) + TLV section (magic
// [0x07, 0x69]) at t+e+s (t = u16@8, e = u16@10, s = u32@12) whose
// type-16/17/18 entries hold 32/48/64-byte hashes. The TLV hash is a
// completeness gate (driver getFwHash); the wire `sha` field is the
// SHA-256 of the image.
//
// Firmware versions (driver getVersion, command 0xA3):
// Output report 6 = [conn, 0xA3, arg] with conn = 0xA5 (this device is
// detected as "wireless mode" by the official app because its PID is
// productId[1] = 0x1412); arg 0 = USB/WCH firmware version, arg 1 =
// Nordic/MasterControl version. Feature report 8 response: byte 0 = ack
// (2 = busy, retry), version u32 LE at hidapi bytes 2..6, chip ID at
// byte 8. Formatting (driver Uo): floor(v/100).(v%100) — 145 -> "1.45".

use hidapi::HidDevice;
use serde::Serialize;
use sha2::{Digest, Sha256};
use std::time::{Duration, Instant};

use crate::hid::RapooDevice;

const REPORT_OUT: u8 = 0x06;
const REPORT_FEAT: u8 = 0x08;
const SMP_FEAT: u8 = 0x09;
const SMP_IN: u8 = 0x0B;

const MARK_FIRST: [u8; 2] = [0x06, 0x09];
const MARK_CONT: [u8; 2] = [0x04, 0x14];

/// Max SMP record payload (driver: 93 — marker excluded; the CRC may push
/// a full record to 95 bytes before it is sent).
const RECORD_MAX: usize = 93;
/// Data bytes per feature-report chunk (driver: Lc - 2 = 30).
const CHUNK_DATA: usize = 30;
/// Feature report 9 buffer size incl. report ID. The driver's SMP write
/// payload is j3 = 32 bytes ([len+1, seq, data(30)]), so the full report on
/// the wire is j3 + 1 = 33 bytes. HidD_SetFeature rejects a buffer that does
/// not match the descriptor's feature size — 34 caused ERROR_INVALID_FUNCTION.
/// DEFINITIVELY CONFIRMED (14.12.2026) via HidP_GetCaps (`probe_smp_report_size`
/// in main.rs): both feature interfaces report FeatureReportByteLength = 33 —
/// usage 0x000F (normal feature collection) AND usage 0x0010 (SMP write). The
/// earlier "65 B" GET-probe result was a cached-response/sleep artifact, not
/// the descriptor size. SMP_REPORT_SIZE = 33 is correct.
const SMP_REPORT_SIZE: usize = 33;

const FW_VERSION_CMD: u8 = 0xA3;
/// Connection byte used by the existing app for every command frame.
const CONN: u8 = 0xA5;
/// max_message_data_size input used by the driver for uploads (Mk = 256).
const MMDS_INPUT: i64 = 256;
/// Cap for repeated off == -1 ("resend") responses (driver has no cap;
/// we bail out to avoid an endless loop on a faulty device).
const MAX_RESENDS: u32 = 10;

// ---------------------------------------------------------------------------
// CRC-16/XMODEM — byte-identical to the driver's Il(data, 0x1021, 0, msb)
// ---------------------------------------------------------------------------

pub fn crc16_xmodec(data: &[u8]) -> u16 {
    let mut crc: u16 = 0;
    for &b in data {
        crc ^= (b as u16) << 8;
        for _ in 0..8 {
            crc = if crc & 0x8000 != 0 {
                (crc << 1) ^ 0x1021
            } else {
                crc << 1
            } & 0xFFFF;
        }
    }
    crc
}

// ---------------------------------------------------------------------------
// Base64 (standard alphabet with padding — driver uses btoa/atob)
// ---------------------------------------------------------------------------

const B64_ALPHABET: &[u8; 64] =
    b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";

pub fn b64_encode(data: &[u8]) -> String {
    let mut out = String::with_capacity((data.len() + 2) / 3 * 4);
    for chunk in data.chunks(3) {
        let b0 = chunk[0] as u32;
        let b1 = chunk.get(1).copied().unwrap_or(0) as u32;
        let b2 = chunk.get(2).copied().unwrap_or(0) as u32;
        let n = (b0 << 16) | (b1 << 8) | b2;
        out.push(B64_ALPHABET[(n >> 18) as usize & 63] as char);
        out.push(B64_ALPHABET[(n >> 12) as usize & 63] as char);
        out.push(if chunk.len() > 1 {
            B64_ALPHABET[(n >> 6) as usize & 63] as char
        } else {
            '='
        });
        out.push(if chunk.len() > 2 {
            B64_ALPHABET[n as usize & 63] as char
        } else {
            '='
        });
    }
    out
}

fn b64_val(c: u8) -> Option<u32> {
    match c {
        b'A'..=b'Z' => Some((c - b'A') as u32),
        b'a'..=b'z' => Some((c - b'a' + 26) as u32),
        b'0'..=b'9' => Some((c - b'0' + 52) as u32),
        b'+' => Some(62),
        b'/' => Some(63),
        _ => None,
    }
}

pub fn b64_decode(data: &[u8]) -> Option<Vec<u8>> {
    let mut out = Vec::with_capacity(data.len() / 4 * 3 + 3);
    let mut buf: u32 = 0;
    let mut bits = 0u32;
    for &c in data {
        if c == b'=' || c == b'\n' || c == b'\r' || c == b' ' {
            continue;
        }
        let v = b64_val(c)?;
        buf = (buf << 6) | v;
        bits += 6;
        if bits >= 8 {
            bits -= 8;
            out.push((buf >> bits) as u8);
        }
    }
    Some(out)
}

fn find_seq(hay: &[u8], needle: &[u8]) -> Option<usize> {
    if needle.is_empty() || needle.len() > hay.len() {
        return None;
    }
    hay.windows(needle.len()).position(|w| w == needle)
}

// ---------------------------------------------------------------------------
// Minimal CBOR (encode for requests, decode for responses)
// ---------------------------------------------------------------------------

fn cbor_put_uint(out: &mut Vec<u8>, v: u64) {
    if v < 24 {
        out.push(v as u8);
    } else if v < 0x100 {
        out.push(0x18);
        out.push(v as u8);
    } else if v < 0x10000 {
        out.push(0x19);
        out.extend_from_slice(&(v as u16).to_be_bytes());
    } else if v < 0x1_0000_0000 {
        out.push(0x1A);
        out.extend_from_slice(&(v as u32).to_be_bytes());
    } else {
        out.push(0x1B);
        out.extend_from_slice(&v.to_be_bytes());
    }
}

fn cbor_put_bytes(out: &mut Vec<u8>, data: &[u8]) {
    let n = data.len() as u64;
    if n < 24 {
        out.push(0x40 | n as u8);
    } else if n < 0x100 {
        out.push(0x58);
        out.push(n as u8);
    } else if n < 0x10000 {
        out.push(0x59);
        out.extend_from_slice(&(n as u16).to_be_bytes());
    } else {
        out.push(0x5A);
        out.extend_from_slice(&(n as u32).to_be_bytes());
    }
    out.extend_from_slice(data);
}

fn cbor_put_text(out: &mut Vec<u8>, s: &str) {
    let b = s.as_bytes();
    let n = b.len() as u64;
    if n < 24 {
        out.push(0x60 | n as u8);
    } else if n < 0x100 {
        out.push(0x78);
        out.push(n as u8);
    } else {
        out.push(0x79);
        out.extend_from_slice(&(n as u16).to_be_bytes());
    }
    out.extend_from_slice(b);
}

/// CBOR body of an upload chunk. First chunk: map {len, sha, off, data}
/// (key order = driver insertion order); continuations: {off, data}.
pub fn encode_upload_msg(first: bool, off: u32, len: u32, sha: &[u8], data: &[u8]) -> Vec<u8> {
    let mut out = Vec::new();
    if first {
        out.push(0xA4); // map(4)
        cbor_put_text(&mut out, "len");
        cbor_put_uint(&mut out, len as u64);
        cbor_put_text(&mut out, "sha");
        cbor_put_bytes(&mut out, sha);
        cbor_put_text(&mut out, "off");
        cbor_put_uint(&mut out, off as u64);
        cbor_put_text(&mut out, "data");
        cbor_put_bytes(&mut out, data);
    } else {
        out.push(0xA2); // map(2)
        cbor_put_text(&mut out, "off");
        cbor_put_uint(&mut out, off as u64);
        cbor_put_text(&mut out, "data");
        cbor_put_bytes(&mut out, data);
    }
    out
}

/// CBOR length of the upload meta WITHOUT data (driver: r = Ii(s).length
/// with s = {len, sha, off} for the first chunk / {off} for continuations;
/// the `image`/`upgrade` keys stay absent for VT3).
pub fn encode_upload_meta_len(first: bool, len: u32, sha: &[u8]) -> usize {
    let mut out = Vec::new();
    if first {
        out.push(0xA3); // map(3)
        cbor_put_text(&mut out, "len");
        cbor_put_uint(&mut out, len as u64);
        cbor_put_text(&mut out, "sha");
        cbor_put_bytes(&mut out, sha);
        cbor_put_text(&mut out, "off");
        cbor_put_uint(&mut out, 0);
    } else {
        out.push(0xA1); // map(1)
        cbor_put_text(&mut out, "off");
        cbor_put_uint(&mut out, 0);
    }
    out.len()
}

/// CBOR body of the reset request: {force: true}.
pub fn encode_reset_msg() -> Vec<u8> {
    let mut out = Vec::new();
    out.push(0xA1); // map(1)
    cbor_put_text(&mut out, "force");
    out.push(0xF5); // true
    out
}

#[derive(Debug, Clone, PartialEq)]
pub enum Cbor {
    Uint(u64),
    Int(i64),
    Bytes(Vec<u8>),
    Text(String),
    Array(Vec<Cbor>),
    Map(Vec<(Cbor, Cbor)>),
    Bool(bool),
    Null,
    Other,
}

impl Cbor {
    pub fn as_u64(&self) -> Option<u64> {
        match self {
            Cbor::Uint(v) => Some(*v),
            _ => None,
        }
    }
    pub fn as_i64(&self) -> Option<i64> {
        match self {
            Cbor::Uint(v) => Some(*v as i64),
            Cbor::Int(v) => Some(*v),
            _ => None,
        }
    }
    pub fn as_bool(&self) -> Option<bool> {
        match self {
            Cbor::Bool(b) => Some(*b),
            Cbor::Uint(v) => Some(*v != 0),
            _ => None,
        }
    }
    pub fn get<'a>(&'a self, key: &str) -> Option<&'a Cbor> {
        match self {
            Cbor::Map(entries) => entries.iter().find_map(|(k, v)| match k {
                Cbor::Text(s) if s == key => Some(v),
                _ => None,
            }),
            _ => None,
        }
    }
}

/// Minimal recursive-descent CBOR decoder (definite AND indefinite
/// lengths; tags skipped; unsupported constructs degrade to `Cbor::Other`).
/// The Nordic SMP firmware encodes ALL its CBOR with indefinite lengths
/// (0x5F/0x7F/0x9F/0xBF + 0xFF break) — verified live 24.12.2026 on the
/// image-info response, which the definite-length-only decoder rejected.
pub fn cbor_decode(data: &[u8]) -> Option<Cbor> {
    fn rd(data: &[u8], pos: &mut usize) -> Option<Cbor> {
        if *pos >= data.len() {
            return None;
        }
        let ib = data[*pos];
        *pos += 1;
        let major = ib >> 5;
        let low = ib & 0x1F;
        // Indefinite-length constructs (additional info 31): byte/text
        // strings (0x5F/0x7F) accumulate chunks, arrays/maps (0x9F/0xBF)
        // collect items — each runs until a 0xFF break byte.
        if low == 31 {
            return match major {
                2 | 3 => {
                    let mut acc: Vec<u8> = Vec::new();
                    loop {
                        if *pos >= data.len() {
                            return None;
                        }
                        if data[*pos] == 0xFF {
                            *pos += 1;
                            break;
                        }
                        match rd(data, pos)? {
                            Cbor::Bytes(b) => acc.extend_from_slice(&b),
                            Cbor::Text(t) => acc.extend_from_slice(t.as_bytes()),
                            _ => return None,
                        }
                    }
                    Some(if major == 2 {
                        Cbor::Bytes(acc)
                    } else {
                        Cbor::Text(String::from_utf8_lossy(&acc).into_owned())
                    })
                }
                4 => {
                    let mut items = Vec::new();
                    loop {
                        if *pos >= data.len() {
                            return None;
                        }
                        if data[*pos] == 0xFF {
                            *pos += 1;
                            break;
                        }
                        items.push(rd(data, pos)?);
                    }
                    Some(Cbor::Array(items))
                }
                5 => {
                    let mut entries = Vec::new();
                    loop {
                        if *pos >= data.len() {
                            return None;
                        }
                        if data[*pos] == 0xFF {
                            *pos += 1;
                            break;
                        }
                        let k = rd(data, pos)?;
                        let v = rd(data, pos)?;
                        entries.push((k, v));
                    }
                    Some(Cbor::Map(entries))
                }
                // 0xFF outside a container (major 7, low 31) or other
                // major-7/6 indefinite forms: malformed for our purposes.
                _ => None,
            };
        }
        let arg = if low < 24 {
            Some(low as u64)
        } else if low == 24 {
            if *pos >= data.len() {
                return None;
            }
            let v = data[*pos] as u64;
            *pos += 1;
            Some(v)
        } else if low == 25 {
            if *pos + 2 > data.len() {
                return None;
            }
            let v = u16::from_be_bytes([data[*pos], data[*pos + 1]]) as u64;
            *pos += 2;
            Some(v)
        } else if low == 26 {
            if *pos + 4 > data.len() {
                return None;
            }
            let v =
                u32::from_be_bytes([data[*pos], data[*pos + 1], data[*pos + 2], data[*pos + 3]])
                    as u64;
            *pos += 4;
            Some(v)
        } else if low == 27 {
            if *pos + 8 > data.len() {
                return None;
            }
            let v = u64::from_be_bytes([
                data[*pos],
                data[*pos + 1],
                data[*pos + 2],
                data[*pos + 3],
                data[*pos + 4],
                data[*pos + 5],
                data[*pos + 6],
                data[*pos + 7],
            ]);
            *pos += 8;
            Some(v)
        } else {
            None
        };
        match major {
            0 => arg.map(Cbor::Uint),
            1 => arg.map(|v| Cbor::Int(!((v as i64) + 1))), // negative int
            2 => {
                let n = arg? as usize;
                if *pos + n > data.len() {
                    return None;
                }
                let v = data[*pos..*pos + n].to_vec();
                *pos += n;
                Some(Cbor::Bytes(v))
            }
            3 => {
                let n = arg? as usize;
                if *pos + n > data.len() {
                    return None;
                }
                let v = String::from_utf8_lossy(&data[*pos..*pos + n]).into_owned();
                *pos += n;
                Some(Cbor::Text(v))
            }
            4 => {
                let n = arg? as usize;
                let mut items = Vec::new();
                for _ in 0..n {
                    items.push(rd(data, pos)?);
                }
                Some(Cbor::Array(items))
            }
            5 => {
                let n = arg? as usize;
                let mut entries = Vec::new();
                for _ in 0..n {
                    let k = rd(data, pos)?;
                    let v = rd(data, pos)?;
                    entries.push((k, v));
                }
                Some(Cbor::Map(entries))
            }
            6 => {
                // Tag: skip the tag number, decode the wrapped value.
                let _ = arg?;
                rd(data, pos)
            }
            7 => match low {
                20 => Some(Cbor::Bool(false)),
                21 => Some(Cbor::Bool(true)),
                22 => Some(Cbor::Null),
                _ => Some(Cbor::Other),
            },
            _ => Some(Cbor::Other),
        }
    }
    let mut pos = 0usize;
    rd(data, &mut pos)
}

// ---------------------------------------------------------------------------
// SMP packet framing (port of lu.send) + record receiver (port of dk)
// ---------------------------------------------------------------------------

/// Split an SMP packet into transport records (payload only — markers are
/// added at wire time). First record carries the 2-byte length prefix
/// (= packet length + 2 for the CRC); the CRC-16/XMODEM closes the last
/// record (possibly as a tiny record of its own). Mirrors the driver's
/// send() loop byte-for-byte.
pub fn build_records(packet: &[u8]) -> Vec<Vec<u8>> {
    let mut out: Vec<Vec<u8>> = Vec::new();
    let len = packet.len();
    let crc = crc16_xmodec(packet);
    let total = (len + 2) as u16;
    let mut o: Vec<u8> = vec![(total >> 8) as u8, (total & 0xFF) as u8];
    let mut c = 0usize;
    while c < len + 1 {
        let mut u = RECORD_MAX.saturating_sub(o.len());
        if u + c > len {
            u = len - c;
            if u == 0 {
                // Packet exhausted: close the current record with the CRC.
                o.push((crc >> 8) as u8);
                o.push((crc & 0xFF) as u8);
                out.push(std::mem::take(&mut o));
                break;
            }
        }
        o.extend_from_slice(&packet[c..c + u]);
        c += u;
        if c == len && RECORD_MAX.saturating_sub(o.len()) >= 2 {
            // Packet complete and the CRC still fits: close this record.
            o.push((crc >> 8) as u8);
            o.push((crc & 0xFF) as u8);
            c += 2;
        }
        out.push(std::mem::take(&mut o));
    }
    out
}

/// Receiver state machine — port of the driver's dk() record parser.
/// Feed raw input-report payload bytes; complete SMP message bodies
/// (8-byte header + CBOR) come out via `feed`. CRC mismatches drop the
/// message (the driver reports an error and the caller times out — the
/// safe behaviour).
pub struct SmpReceiver {
    buf: Vec<u8>,
    /// Fragmented-message accumulator + declared total (driver: fn / kc).
    pending: Vec<u8>,
    pending_total: usize,
    has_pending: bool,
}

impl Default for SmpReceiver {
    fn default() -> Self {
        Self::new()
    }
}

impl SmpReceiver {
    pub fn new() -> Self {
        Self {
            buf: Vec::new(),
            pending: Vec::new(),
            pending_total: 0,
            has_pending: false,
        }
    }

    pub fn feed(&mut self, bytes: &[u8]) -> Vec<Vec<u8>> {
        self.buf.extend_from_slice(bytes);
        let mut msgs = Vec::new();
        loop {
            let r_first = find_seq(&self.buf, &MARK_FIRST);
            let r_cont = find_seq(&self.buf, &MARK_CONT);
            // Earliest marker wins (driver: s < r → first branch).
            let (at, is_first) = match (r_first, r_cont) {
                (Some(a), Some(b)) if a <= b => (a, true),
                (Some(a), None) => (a, true),
                (None, Some(b)) => (b, false),
                (None, None) => break,
                (Some(_), Some(b)) => (b, false),
            };
            let start = at + 2;
            let nl = match self.buf[start..].iter().position(|&x| x == 0x0A) {
                Some(p) => start + p,
                None => break, // record not terminated yet — wait for more
            };
            let decoded = b64_decode(&self.buf[start..nl]).unwrap_or_default();
            self.buf.drain(..nl + 1);

            if is_first {
                if decoded.len() <= 2 {
                    continue; // empty/short record — ignore (driver)
                }
                let total = ((decoded[0] as usize) << 8) | (decoded[1] as usize);
                let body = &decoded[2..];
                if body.len() >= total {
                    if let Some(payload) = strip_crc(body) {
                        msgs.push(payload.to_vec());
                    }
                } else {
                    self.has_pending = true;
                    self.pending_total = total;
                    self.pending.clear();
                    self.pending.extend_from_slice(body);
                }
            } else if self.has_pending {
                self.pending.extend_from_slice(&decoded);
                if self.pending.len() >= self.pending_total {
                    if let Some(payload) = strip_crc(&self.pending) {
                        msgs.push(payload.to_vec());
                    }
                    self.has_pending = false;
                    self.pending.clear();
                }
            }
        }
        // Garbage cleanup (driver: clear the buffer when no marker in
        // sight and more than 10 bytes accumulated).
        if self.buf.len() > 10
            && find_seq(&self.buf, &MARK_FIRST).is_none()
            && find_seq(&self.buf, &MARK_CONT).is_none()
        {
            self.buf.clear();
        }
        msgs
    }
}

/// Last two bytes = CRC-16/XMODEM of the preceding payload (driver dk).
fn strip_crc(body: &[u8]) -> Option<&[u8]> {
    if body.len() < 2 {
        return None;
    }
    let payload = &body[..body.len() - 2];
    let crc = ((body[body.len() - 2] as u16) << 8) | body[body.len() - 1] as u16;
    if crc16_xmodec(payload) == crc {
        Some(payload)
    } else {
        None
    }
}

// ---------------------------------------------------------------------------
// Firmware package (ZIP with slot0/slot1 MCUboot images) + TLV hashes
// ---------------------------------------------------------------------------

#[derive(Debug, Clone)]
pub struct FirmwareImage {
    pub slot: u8,
    pub name: String,
    pub data: Vec<u8>,
    /// Hash from the image TLV section (type 16/17/18 → 32/48/64 bytes);
    /// completeness gate in the driver (getFwHash) — the wire `sha` field
    /// is the SHA-256 of `data`.
    pub tlv_hash: Vec<u8>,
}

/// MCUboot image magic (little-endian on disk): 0x96F3B83D / 0x96F3B83C.
const MCUBOOT_MAGIC: [u8; 4] = [0x3D, 0xB8, 0xF3, 0x96];
const MCUBOOT_MAGIC_ALT: [u8; 4] = [0x3C, 0xB8, 0xF3, 0x96];
const TLV_MAGIC: [u8; 2] = [0x07, 0x69];

fn slot_from_name(name: &str) -> Option<u8> {
    let lower = name.to_lowercase();
    if lower.contains("slot0") {
        Some(0)
    } else if lower.contains("slot1") {
        Some(1)
    } else {
        None
    }
}

/// Parse one MCUboot DFU image: magic check + TLV hash extraction.
pub fn parse_image(name: &str, data: &[u8]) -> Result<FirmwareImage, String> {
    if data.len() < 16 {
        return Err(format!("{name}: image too small ({} bytes)", data.len()));
    }
    if data[..4] != MCUBOOT_MAGIC && data[..4] != MCUBOOT_MAGIC_ALT {
        return Err(format!(
            "{name}: not an MCUboot image (magic {:02X?})",
            &data[..4]
        ));
    }
    let slot = slot_from_name(name).ok_or_else(|| {
        format!("{name}: filename contains no slot0/slot1 marker — cannot pick a target slot")
    })?;
    let tlv_hash = extract_tlv_hash(data)
        .ok_or_else(|| format!("{name}: no usable TLV hash entry found"))?;
    Ok(FirmwareImage {
        slot,
        name: name.to_string(),
        data: data.to_vec(),
        tlv_hash,
    })
}

/// TLV section layout (verified against the real v1.45 package): the scan
/// starts at `t + e + s` where t = u16 LE @8, e = u16 LE @10, s = u32 LE
/// @12; then magic [0x07, 0x69], u16 LE section length, and entries
/// [type u8, ? u8, len u16 LE, value...]. Type 16 → 32-byte, 17 → 48-byte,
/// 18 → 64-byte hash (driver getFwHash: du/fu/vk + wk/_k/bk). The last
/// matching entry wins (driver behaviour).
pub fn extract_tlv_hash(data: &[u8]) -> Option<Vec<u8>> {
    if data.len() < 16 {
        return None;
    }
    let t = u16::from_le_bytes([data[8], data[9]]) as usize;
    let e = u16::from_le_bytes([data[10], data[11]]) as usize;
    let s = u32::from_le_bytes([data[12], data[13], data[14], data[15]]) as usize;
    let start = t + e + s;
    if start + 4 > data.len() {
        return None;
    }
    let magic_at = find_seq(&data[start..], &TLV_MAGIC)? + start;
    if magic_at + 4 > data.len() {
        return None;
    }
    let section_len = u16::from_le_bytes([data[magic_at + 2], data[magic_at + 3]]) as usize;
    let mut a = magic_at + 4;
    let end = (magic_at + section_len).min(data.len());
    let mut hash: Option<Vec<u8>> = None;
    while a + 4 <= end {
        let typ = data[a];
        let vlen = u16::from_le_bytes([data[a + 2], data[a + 3]]) as usize;
        let expected = match typ {
            16 => Some(32),
            17 => Some(48),
            18 => Some(64),
            _ => None,
        };
        if let Some(exp) = expected {
            if vlen == exp && a + 4 + vlen <= data.len() {
                hash = Some(data[a + 4..a + 4 + vlen].to_vec());
            }
        }
        a += vlen + 4;
    }
    hash
}

/// Read a Rapoo firmware ZIP (slot0/slot1 images). Entries without a
/// slot0/slot1 marker (e.g. .hex helpers for other models) are ignored.
pub fn parse_package(zip_bytes: &[u8]) -> Result<Vec<FirmwareImage>, String> {
    use std::io::Read as _;
    let reader = std::io::Cursor::new(zip_bytes);
    let mut archive = zip::ZipArchive::new(reader).map_err(|e| format!("ZIP open failed: {e}"))?;
    let mut images = Vec::new();
    for i in 0..archive.len() {
        let mut file = archive
            .by_index(i)
            .map_err(|e| format!("ZIP read failed: {e}"))?;
        let name = file.name().to_string();
        if file.is_dir() || !name.to_lowercase().ends_with(".bin") {
            continue;
        }
        let mut data = Vec::new();
        file.read_to_end(&mut data)
            .map_err(|e| format!("ZIP extract failed ({name}): {e}"))?;
        if slot_from_name(&name).is_none() {
            continue;
        }
        images.push(parse_image(&name, &data)?);
    }
    if images.is_empty() {
        return Err("package contains no slot0/slot1 MCUboot images".into());
    }
    Ok(images)
}

/// The official app uploads the image for the INACTIVE slot
/// (Fk: `slot${cur.slot === 0 ? 1 : 0}`).
pub fn select_target_image<'a>(
    images: &'a [FirmwareImage],
    active_slot: u8,
) -> Result<&'a FirmwareImage, String> {
    let target = active_slot ^ 1;
    images
        .iter()
        .find(|img| img.slot == target)
        .ok_or_else(|| format!("package has no image for slot {target}"))
}

// ---------------------------------------------------------------------------
// Version handling (driver Uo / Xr + command 0xA3)
// ---------------------------------------------------------------------------

/// Driver's `Uo(v)`: floor(v/100).(v%100) — e.g. 41 → "0.41", 145 → "1.45".
pub fn format_version(v: u32) -> String {
    format!("{}.{}", v / 100, v % 100)
}

/// Driver's `Xr(server, device) > 0` — component-wise compare of dotted
/// version strings (missing components count as 0, leading v/V stripped).
pub fn version_newer(server: &str, device_raw: u32) -> bool {
    let dev_parts: Vec<u32> = format_version(device_raw)
        .split('.')
        .map(|p| p.parse().unwrap_or(0))
        .collect();
    let srv_parts: Vec<u32> = server
        .trim()
        .trim_start_matches(['v', 'V'])
        .split('.')
        .map(|p| p.parse().unwrap_or(0))
        .collect();
    let n = dev_parts.len().max(srv_parts.len());
    for i in 0..n {
        let d = dev_parts.get(i).copied().unwrap_or(0);
        let s = srv_parts.get(i).copied().unwrap_or(0);
        if s != d {
            return s > d;
        }
    }
    false
}

#[derive(Debug, Clone, Serialize)]
pub struct FirmwareVersionInfo {
    /// USB descriptor release number, e.g. "0x0105".
    pub hid_release: String,
    /// USB/WCH controller firmware via command 0xA3 arg 0 (None if
    /// unreadable).
    pub wch_version: Option<String>,
    pub wch_version_raw: Option<u32>,
    /// Nordic MCU (MCUboot) firmware via command 0xA3 arg 1.
    pub nordic_version: Option<String>,
    pub nordic_version_raw: Option<u32>,
    /// Chip ID byte from the 0xA3 response.
    pub chip_id: Option<u8>,
    /// 0 = 2.4G wireless, 2 = USB wired.
    pub connection: u8,
}

/// Read the current firmware versions from a connected device.
///
/// VERIFIED LIVE (13.12.2026): on this firmware the 0xA3 query answers
/// BOTH arg=0 and arg=1 with the MasterControl (nRF54L) version — the WCH
/// controller version is not exposed over the wireless relay. We therefore
/// do a single arg=1 read (the documented MasterControl query, and the
/// version the SMP update targets) and report it as nordic_version;
/// wch_version stays None.
/// Frame: output report 6 = [conn, 0xA3, arg]; feature 8 response:
/// byte 0 = ack (2 = busy, retry), version u32 LE at bytes 1..5,
/// chip ID at byte 7 (payload WITHOUT report-ID prefix — verified).
pub fn read_version_info(dev: &RapooDevice) -> FirmwareVersionInfo {
    let info = dev.info_dto();
    let connection = dev.read_status().map(|s| s.connection).unwrap_or(0);
    let (nordic, chip_id) = read_version_raw(dev, 1).unzip();
    FirmwareVersionInfo {
        hid_release: info.firmware,
        wch_version: None,
        wch_version_raw: None,
        nordic_version: nordic.map(format_version),
        nordic_version_raw: nordic,
        chip_id,
        connection,
    }
}

/// 0xA3 version read — VERIFIED LIVE (13.12.2026, VT3 Gen 2, awake mouse):
///   - command: output report 6 = [0x06, CONN(0xA5), 0xA3, arg] padded to
///     33 B. Only the 0xA5 relay marker gets a reply on this firmware —
///     the driver's connType bytes (0x0A/0x00) are answered with nothing.
///   - reply: feature report 8, payload WITHOUT report-ID prefix:
///     byte 0 = ack (0x02 = busy → keep polling, 0x01 = ok),
///     bytes 1-4 = version u32 LE (145 → "1.45"), byte 7 = chip id (0x0f).
///   - arg 0/1 both answer the MasterControl (nRF54L) version on this
///     firmware; arg=1 is the documented MasterControl query.
/// The device CACHES the last reply in feature report 8, so we baseline the
/// current content first and only accept a CHANGED ack=01 reply — otherwise
/// a stale response (e.g. left by an EEPROM read) would be returned as the
/// version.
fn read_version_raw(dev: &RapooDevice, arg: u8) -> Option<(u32, u8)> {
    // Baseline: current feature report content (likely stale from a
    // previous command).
    let mut baseline = [0u8; 40];
    let baseline_len = {
        baseline[0] = REPORT_FEAT;
        match dev.feat.get_feature_report(&mut baseline) {
            Ok(n) => n.min(40),
            Err(_) => 0,
        }
    };

    // Full 33-byte frame like RapooDevice::send_command — the HID output
    // report expects the fixed size (a short write gets rejected by the
    // Windows HID driver). Layout: [id, conn, cmd=0xA3, arg, zeros...].
    let mut packet = [0u8; 33];
    packet[0] = REPORT_OUT;
    packet[1] = CONN;
    packet[2] = FW_VERSION_CMD;
    packet[3] = arg;
    dev.out.write(&packet).ok()?;
    std::thread::sleep(Duration::from_millis(10));

    let mut buf = [0u8; 40];
    for _ in 0..100 {
        buf[0] = REPORT_FEAT;
        let read = dev.feat.get_feature_report(&mut buf).ok()?;
        let len = read.min(40);
        if len >= 9 && buf[0] == 0x01 && buf[..len] != baseline[..baseline_len] {
            let version = u32::from_le_bytes([buf[1], buf[2], buf[3], buf[4]]);
            return Some((version, buf[7]));
        }
        std::thread::sleep(Duration::from_millis(15));
    }
    None
}

// ---------------------------------------------------------------------------
// SMP transport over the existing HID handles
// ---------------------------------------------------------------------------

/// Driver's max_message_data_size(Mk=256) = 179 (verified formula).
pub fn max_message_data_size(t: i64) -> i64 {
    let s = (t + 123) / 124; // ceil(t / 124)
    let mut e = t * 3 / 4;
    e -= 4;
    e -= s * 3;
    if e % 93 >= 91 {
        e -= 3;
    } else if e % 93 >= 88 {
        e -= 1;
    }
    e
}

/// ACK handling policy (driver sendSmpAndRetry + sendSmpOrRetryTask).
#[derive(Clone, Copy)]
struct AckPolicy {
    /// Per-attempt read window (driver: 3000 ms).
    timeout: Duration,
    /// Outer retry count (driver: 4, with one extra attempt in catch).
    attempts: u32,
}

impl AckPolicy {
    /// Upload/reset phase: full driver tolerances.
    fn full() -> Self {
        Self {
            timeout: Duration::from_millis(3000),
            attempts: 4,
        }
    }
    /// Probe phase: fail fast on wrong handles.
    fn probing() -> Self {
        Self {
            timeout: Duration::from_millis(300),
            attempts: 2,
        }
    }
    /// Fire-and-forget: write without waiting for the feature ACK. The
    /// wireless-SMP hypothesis says the device answers on input report 11
    /// instead of ACKing via GetFeature(9), so a blocking ACK wait would
    /// never observe the response.
    fn no_ack() -> Self {
        Self {
            timeout: Duration::ZERO,
            attempts: 1,
        }
    }
}

/// SMP transport on top of the device's existing handles (the official
/// driver keeps the same connection — no re-open, no re-enumeration).
/// `handles` = the device's output/feature/status handles; the SMP
/// interface is found by probing with the image-info request.
pub struct SmpTransport<'a> {
    handles: Vec<&'a HidDevice>,
    /// Index into `handles` used for feature report 9 (send + ACK).
    smp: usize,
    /// Chunk sequence (driver sendIndex; mod 255 on the wire).
    send_index: u32,
    /// Image-info mode resets the sequence before EVERY chunk (driver:
    /// `this.mode === N3 && (this.sendIndex = 0)` inside
    /// _sendChunkWithIndex).
    force_seq_zero: bool,
    policy: AckPolicy,
}

impl<'a> SmpTransport<'a> {
    pub fn new(handles: Vec<&'a HidDevice>) -> Self {
        Self {
            handles,
            smp: 0,
            send_index: 0,
            force_seq_zero: false,
            policy: AckPolicy::full(),
        }
    }

    /// Probe every handle with the image-info request until one answers on
    /// input report 11. Returns the active slot of the device.
    pub fn probe_and_get_active_slot(
        &mut self,
        receiver: &mut SmpReceiver,
    ) -> Result<u8, String> {
        let packet: [u8; 9] = [0x08, 0x00, 0x00, 0x01, 0x00, 0x01, 0x00, 0x00, 0xA0];
        self.force_seq_zero = true;
        self.policy = AckPolicy::probing();
        // Per-handle results: tracking only the LAST error hid which
        // interface actually accepted the SMP write — the 24.12.2026 live
        // run reported an error from the final handle (a read-only
        // interface that declares no feature reports at all), masking what
        // the real SMP interface (0x0010) did.
        let mut results: Vec<String> = Vec::new();
        for hi in 0..self.handles.len() {
            self.smp = hi;
            self.send_index = 0;
            if let Err(e) = self.send_packet(&packet) {
                results.push(format!("h{hi}:send-err[{e}]"));
                continue;
            }
            results.push(format!("h{hi}:sent-ok"));
            // Listen for the image-info response on all handles.
            let deadline = Instant::now() + Duration::from_secs(3);
            while Instant::now() < deadline {
                for body in self.poll_raw(receiver, Duration::from_millis(300)) {
                    if let Some(slot) = parse_image_info(&body) {
                        // Back to normal policy for the upload phase.
                        self.force_seq_zero = false;
                        self.policy = AckPolicy::full();
                        return Ok(slot);
                    }
                }
            }
            results.push(format!("h{hi}:no-image-info"));
        }
        Err(format!(
            "Device did not answer the SMP image-info request ({}). \
             It may not be in bootloader mode.",
            results.join(" | ")
        ))
    }

    /// Send one SMP packet with full ACK handling (upload/reset phase).
    pub fn send_packet(&mut self, packet: &[u8]) -> Result<(), String> {
        let records = build_records(packet);
        for (i, rec) in records.iter().enumerate() {
            // First record of a packet: MARK_FIRST; continuations: MARK_CONT.
            let marker = if i == 0 { MARK_FIRST } else { MARK_CONT };
            self.send_record_with_policy(marker, rec, self.policy)?;
        }
        Ok(())
    }

    /// Fire-and-forget send: write all wire chunks via SetFeature(9)
    /// WITHOUT waiting for the feature ACK (AckPolicy::no_ack). Keeps the
    /// current force_seq_zero/send_index semantics. For the wireless-SMP
    /// hypothesis the device answers on input report 11 instead of
    /// feature-ACKing, so a blocking ACK wait would never see the answer.
    pub fn send_packet_no_ack(&mut self, packet: &[u8]) -> Result<(), String> {
        let saved = self.policy;
        self.policy = AckPolicy::no_ack();
        let r = self.send_packet(packet);
        self.policy = saved;
        r
    }

    /// Wire one record: marker + base64(payload) + 0x0A, chunked into
    /// feature report 9 with per-chunk ACK (driver _sendChunkWithIndex +
    /// sendSmpOrRetryTask + sendSmpAndRetry).
    ///
    /// IMPORTANT — wire format (driver sendSerialChunk / _sendChunkWithIndex):
    /// the ENTIRE record (including its 2-byte length prefix and CRC) is
    /// base64-encoded between the marker and the 0x0A terminator:
    /// `marker + b64(record) + "\n"`. The receiver base64-decodes everything
    /// after the marker and reads the length prefix from decoded[0..2], so a
    /// raw (non-base64) length prefix here would be rejected as invalid
    /// base64 and the record dropped.
    fn send_record_with_policy(
        &mut self,
        marker: [u8; 2],
        rec: &[u8],
        policy: AckPolicy,
    ) -> Result<(), String> {
        let mut wire = Vec::with_capacity(2 + rec.len() * 4 / 3 + 1);
        wire.extend_from_slice(&marker);
        wire.extend_from_slice(b64_encode(rec).as_bytes());
        wire.push(0x0A);

        let full = wire.len() / CHUNK_DATA;
        let rem = wire.len() % CHUNK_DATA;
        for i in 0..full {
            let f = &wire[i * CHUNK_DATA..(i + 1) * CHUNK_DATA];
            self.send_chunk(f, policy)?;
        }
        if rem > 0 {
            let f = &wire[wire.len() - rem..];
            self.send_chunk(f, policy)?;
        }
        Ok(())
    }

    fn send_chunk(&mut self, data: &[u8], policy: AckPolicy) -> Result<(), String> {
        // Feature report 9 buffer (driver g, plus the hidapi report ID):
        // [9, data_len + 1, seq % 255, data..., 0x00 padding].
        let mut report = vec![0u8; SMP_REPORT_SIZE];
        report[0] = SMP_FEAT;
        report[1] = (data.len() + 1) as u8;
        report[2] = if self.force_seq_zero { 0 } else { (self.send_index % 255) as u8 };
        report[3..3 + data.len()].copy_from_slice(data);

        // sendSmpOrRetryTask: up to `attempts` outer iterations; a failed
        // send_smp_and_retry triggers one extra attempt inside the catch
        // branch (driver structure).
        let mut ok = false;
        let mut last_err = String::from("chunk not ACKed");
        let mut o = 0u32;
        while o < policy.attempts {
            match self.send_smp_and_retry(&report, policy) {
                Ok(()) => {
                    ok = true;
                    break;
                }
                Err(e) => {
                    last_err = e;
                    o += 1;
                    if self.send_smp_and_retry(&report, policy).is_ok() {
                        ok = true;
                        break;
                    }
                }
            }
        }
        if !ok {
            return Err(format!("SMP chunk not ACKed after retries: {last_err}"));
        }
        if !self.force_seq_zero {
            self.send_index = self.send_index.wrapping_add(1);
        }
        std::thread::sleep(Duration::from_millis(2));
        Ok(())
    }

    /// One send + ACK-poll cycle (driver sendSmpAndRetry): set feature
    /// report 9, wait 3 ms, then read it until the ACK byte (driver
    /// getUint8(3) on the ID-less JS buffer == hidapi byte 4) is 1 —
    /// up to 4 reads inside the policy window.
    fn send_smp_and_retry(&self, report: &[u8], policy: AckPolicy) -> Result<(), String> {
        self.handles[self.smp]
            .send_feature_report(report)
            .map_err(|e| format!("send_feature_report(9): {e}"))?;
        if policy.timeout.is_zero() {
            // Fire-and-forget (AckPolicy::no_ack): the write IS the message.
            return Ok(());
        }
        std::thread::sleep(Duration::from_millis(3));
        let deadline = Instant::now() + policy.timeout;
        let mut r = 0u32;
        while r < 4 {
            if Instant::now() > deadline {
                return Err("ACK timeout".into());
            }
            let mut buf = [0u8; 65];
            buf[0] = SMP_FEAT;
            match self.handles[self.smp].get_feature_report(&mut buf) {
                Ok(n) if n >= 5 => {
                    // Faithful port of the driver's ACK-index logic:
                    //   l = (byteLength === j3+1 (=33) && reportId === Xc (=9))
                    //   c = l ? 3 : 2;   ACK = i.getUint8(c) === 1
                    // In hidapi, n = bytes_returned (report size incl. report
                    // ID) and buf[0] = report ID, so n mirrors i.byteLength.
                    let c = if n == 33 && buf[0] == SMP_FEAT { 3 } else { 2 };
                    let status = buf[c];
                    if status == 1 {
                        return Ok(());
                    }
                    std::thread::sleep(Duration::from_millis(3));
                    r += 1;
                }
                Ok(n) => {
                    // Short read: show what came back instead of swallowing
                    // it — the byte pattern identifies the responder.
                    return Err(format!(
                        "short feature read (n={n}: {:02X?})",
                        &buf[..n.min(8)]
                    ));
                }
                Err(e) => {
                    // Include the underlying hidapi error: timeout (device
                    // busy in SMP / not relaying) vs other failures matters
                    // for diagnosis — the bare "feature read failed" hid it.
                    return Err(format!("feature read failed: {e}"));
                }
            }
        }
        Err("device busy (no ACK=1)".into())
    }

    /// Poll input report 11 on all handles; returns complete SMP message
    /// bodies (8-byte header + CBOR). hidapi layout: buf[0] = report ID,
    /// buf[1] = count of valid payload bytes, buf[2..] = data.
    pub fn poll_raw(&self, receiver: &mut SmpReceiver, timeout: Duration) -> Vec<Vec<u8>> {
        let deadline = Instant::now() + timeout;
        let mut msgs = Vec::new();
        let mut buf = [0u8; 512];
        while Instant::now() < deadline {
            for h in &self.handles {
                match h.read_timeout(&mut buf, 20) {
                    Ok(n) if n >= 2 && buf[0] == SMP_IN => {
                        let count = buf[1] as usize;
                        let avail = n.saturating_sub(2).min(count);
                        if avail > 0 {
                            let fed = receiver.feed(&buf[2..2 + avail]);
                            msgs.extend(fed);
                        }
                    }
                    _ => {}
                }
            }
            if !msgs.is_empty() {
                break;
            }
        }
        msgs
    }

    /// Reset the transport to a clean state pointing at the SMP write
    /// interface (handle 0). Used before a best-effort recovery send, after
    /// a probe may have left `smp`/`policy` pointing elsewhere.
    fn prepare_recovery(&mut self) {
        self.smp = 0;
        self.send_index = 0;
        self.force_seq_zero = false;
        self.policy = AckPolicy::full();
    }

    /// Best-effort start_reset (SMP op 0x05, force): reboot the device into
    /// its active firmware. Called when the update was entered (the
    /// bootloader confirmed enterUpdateMode) but a later step failed —
    /// without this the device would hang in SMP mode until power-cycled.
    /// Errors are swallowed: this is a recovery attempt, not the main flow.
    pub fn try_exit_bootloader(&mut self) {
        self.prepare_recovery();
        let body = encode_reset_msg();
        let n = body.len() as u16;
        let mut pkt = vec![0x0A, 0x00, (n >> 8) as u8, (n & 0xFF) as u8, 0x00, 0x00, 0x00, 0x05];
        pkt.extend_from_slice(&body);
        let _ = self.send_packet(&pkt);
    }
}

/// Parse an image-info response body (8-byte SMP header + CBOR map with
/// "images": [{slot, active, ...}]) → the ACTIVE slot number.
pub(crate) fn parse_image_info(body: &[u8]) -> Option<u8> {
    if body.len() <= 8 {
        return None;
    }
    let value = cbor_decode(&body[8..])?;
    let images = value.get("images")?;
    let Cbor::Array(list) = images else {
        return None;
    };
    for item in list {
        if let Some(slot) = item.get("slot").and_then(|v| v.as_u64()) {
            if item
                .get("active")
                .and_then(|v| v.as_bool())
                .unwrap_or(false)
            {
                return Some(slot as u8);
            }
        }
    }
    None
}

/// Upload response: Some(Advance(off)) / Some(Keep) for off == -1 /
/// None for messages without an "off" key.
enum UploadResponse {
    Advance(u32),
    Keep,
}

fn parse_upload_response(body: &[u8]) -> Option<UploadResponse> {
    if body.len() <= 8 {
        return None;
    }
    let value = cbor_decode(&body[8..])?;
    let off = value.get("off")?.as_i64()?;
    if off < 0 {
        Some(UploadResponse::Keep) // driver: off == -1 → resend current chunk
    } else {
        Some(UploadResponse::Advance(off as u32))
    }
}

// ---------------------------------------------------------------------------
// The update flow
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Serialize)]
pub struct FirmwareUpdateResult {
    pub target_slot: u8,
    pub active_slot: u8,
    pub image_name: String,
    pub image_size: usize,
    pub image_sha256: String,
    pub tlv_hash_len: usize,
    pub chunks: u32,
    pub duration_ms: u64,
}

#[derive(Debug, Clone, Serialize)]
pub struct FirmwareProgress {
    pub stage: String,
    pub percent: f64,
}

/// Enter bootloader / SMP mode on a normal-mode device (port of the
/// driver's enterUpdateMode + sendAndGetFeatureData busy polling):
/// output report 6 = payload, then poll feature 8 while byte 0 == 2
/// (busy); 5 attempts x 100 ms inside a 3 s window. Any non-busy ack =
/// accepted; timeout = error (the driver aborts the update too).
pub(crate) fn enter_bootloader(dev: &RapooDevice, payload: &[u8]) -> Result<(), String> {
    // Report 6 is a fixed 33-byte report (ID + 32 data). All other report-6
    // commands (0xA3/0xA4, send_command) pad to 33 bytes; a short frame is
    // ignored by the device → no confirmation → busy timeout. This was the
    // root cause of the failed update on 13.12.2026.
    let mut frame = vec![0u8; 33];
    frame[0] = REPORT_OUT;
    let n = payload.len().min(32);
    frame[1..1 + n].copy_from_slice(&payload[..n]);
    dev.out
        .write(&frame)
        .map_err(|e| format!("enterUpdateMode write: {e}"))?;

    let deadline = Instant::now() + Duration::from_secs(3);
    for _ in 0..5 {
        if Instant::now() > deadline {
            break;
        }
        let mut buf = [0u8; 33];
        buf[0] = REPORT_FEAT;
        match dev.feat.get_feature_report(&mut buf) {
            Ok(read) if read >= 2 => {
                let status = if buf[0] == REPORT_FEAT { buf[1] } else { buf[0] };
                if status != 2 {
                    return Ok(());
                }
            }
            _ => {}
        }
        std::thread::sleep(Duration::from_millis(100));
    }
    Err("enterUpdateMode: device did not confirm (busy timeout)".into())
}

/// Progress-callback driven firmware update (port of updateN54 +
/// updateFwSlot + fileUpload + start_reset).
pub fn run_update<F: FnMut(FirmwareProgress)>(
    dev: &RapooDevice,
    package: &[u8],
    mut progress: F,
) -> Result<FirmwareUpdateResult, String> {
    let started = Instant::now();
    progress(FirmwareProgress {
        stage: "prepare".into(),
        percent: 0.0,
    });

    // 0. Safety gate. The SMP write interface must exist, and the device must
    //    be awake (status heartbeat). Refusing to flash a sleeping or
    //    unresponsive device is exactly what prevents the wedge that left the
    //    mouse dead on 13.12.2026.
    if dev.smp.is_none() {
        return Err(
            "This device exposes no SMP interface (usage 0x0010 / feature report 9) — firmware update is not available."
                .into(),
        );
    }
    let status = dev.read_status();
    if status.is_none() {
        return Err(
            "Device is not responding (no status heartbeat). Wake the mouse up (move/click it) and try again."
                .into(),
        );
    }

    // 1. Parse the package (slot0/slot1 MCUboot images).
    let images = parse_package(package)?;

    // 2. Battery safety check. The official app has no explicit battery gate,
    //    but flashing at low battery risks a bricked device — require 30 %.
    if let Some(s) = &status {
        if s.battery_percent < 30 {
            return Err(format!(
                "Battery too low for a firmware update ({}%). \
                 Charge the mouse or connect it via cable.",
                s.battery_percent
            ));
        }
    }

    progress(FirmwareProgress {
        stage: "bootloader".into(),
        percent: 2.0,
    });

    // 3. enterUpdateMode + SMP probe.
    //    The SMP write channel is the dedicated vendor interface (usage
    //    0x0010, feature report 9) — it must be handle 0 so the transport's
    //    default smp index points at it. The extra vendor collections are
    //    scanned for input-report-11 responses by the receiver.
    let mut handles: Vec<&HidDevice> = Vec::new();
    if let Some(smp) = &dev.smp {
        handles.push(smp);
    }
    handles.push(&dev.out);
    handles.push(&dev.feat);
    if let Some(st) = &dev.status {
        handles.push(st);
    }
    for r in &dev.smp_reads {
        handles.push(r);
    }
    let mut transport = SmpTransport::new(handles);
    let mut receiver = SmpReceiver::new();

    // Pick the enterUpdateMode command by connection type. The official
    // driver never falls back between variants — sending the wired command to
    // a wireless device (or vice versa) can wedge the mouse, so we send
    // exactly one, chosen by the reported connection.
    let wireless = status.as_ref().map(|s| s.connection != 2).unwrap_or(true);
    let variant: &[u8] = if wireless {
        &[0xB1, 0x01]
    } else {
        &[0xFF, 0xA8, 0x01]
    };
    if let Err(e) = enter_bootloader(dev, variant) {
        return Err(format!(
            "Could not enter SMP/bootloader mode: {e}. \
             The update was NOT started — the device is untouched."
        ));
    }
    // The official driver waits enumerationWaitMs (2000 ms) after
    // enterUpdateMode before it opens the SMP channels, then retries
    // opening them up to 16 times (250 ms apart). Give the device the
    // same time to settle into SMP mode — probing at 200 ms was too
    // early and the write channel (feature report 9) rejected it.
    std::thread::sleep(Duration::from_millis(2000));
    // Probe with a couple of retries, mirroring the driver's channel-open
    // retry window. probe_and_get_active_slot resets its send state on
    // every call, so retries are safe.
    let mut active_slot = None;
    let mut last_probe_err = String::from("no probe attempt");
    for attempt in 0..2 {
        match transport.probe_and_get_active_slot(&mut receiver) {
            Ok(slot) => {
                active_slot = Some(slot);
                break;
            }
            Err(e) => {
                last_probe_err = e;
                if attempt == 0 {
                    std::thread::sleep(Duration::from_millis(750));
                }
            }
        }
    }
    let active_slot = match active_slot {
        Some(slot) => slot,
        None => {
            // The device confirmed enterUpdateMode (it is now in SMP mode)
            // but did not answer the image-info request. Best-effort: send
            // start_reset so it reboots into its intact active firmware
            // instead of hanging in bootloader mode.
            transport.try_exit_bootloader();
            return Err(format!(
                "Could not complete the SMP handshake: {last_probe_err}. \
                 A reset was sent — the device reboots into its existing \
                 firmware. If it stays unresponsive, power-cycle the mouse."
            ));
        }
    };

    progress(FirmwareProgress {
        stage: "select".into(),
        percent: 5.0,
    });

    // 4. Pick the image for the INACTIVE slot; SHA-256 over the whole image.
    let image = select_target_image(&images, active_slot)?;
    let fw_len = image.data.len() as u32;
    let sha = {
        let mut h = Sha256::new();
        h.update(&image.data);
        h.finalize().to_vec()
    };
    let sha_hex = sha.iter().map(|b| format!("{b:02x}")).collect::<String>();

    // 5. Upload in lockstep (device replies {"off": next} per chunk).
    let budget = max_message_data_size(MMDS_INPUT);
    let mut off: u32 = 0;
    let mut chunks: u32 = 0;
    let mut resends: u32 = 0;
    loop {
        if off >= fw_len {
            break;
        }
        let first = off == 0;
        // CBOR meta length for THIS chunk (the `off` value grows with the
        // offset, so the length varies — the driver recomputes per chunk).
        let meta_len = encode_upload_meta_len(first, off, &sha);
        let avail = budget - 8 - meta_len as i64 - 13;
        if avail <= 0 {
            return Err("internal error: upload chunk capacity <= 0".into());
        }
        let remaining = (fw_len - off) as i64;
        let take = avail.min(remaining) as usize;
        let data = &image.data[off as usize..off as usize + take];
        let body = encode_upload_msg(first, off, fw_len, &sha, data);

        // SMP header (driver fileUpload packet construction):
        // [type, 0, len_hi, len_lo, fi>>8, fi&255, seq, op] with
        // type = H2|Mc = 0x0A, fi bytes = [0x00, 0x01], seq always 0,
        // op = yk = 0x01 (file upload); lengths big-endian.
        let n = body.len() as u16;
        let mut pkt =
            vec![0x0A, 0x00, (n >> 8) as u8, (n & 0xFF) as u8, 0x00, 0x01, 0x00, 0x01];
        pkt.extend_from_slice(&body);
        transport.send_packet(&pkt)?;
        chunks += 1;

        // Wait for the device's {"off": next} response.
        let resp_deadline = Instant::now() + Duration::from_secs(10);
        let mut next = None;
        while Instant::now() < resp_deadline && next.is_none() {
            for body in transport.poll_raw(&mut receiver, Duration::from_millis(300)) {
                if let Some(resp) = parse_upload_response(&body) {
                    next = Some(resp);
                    break;
                }
            }
        }
        match next {
            Some(UploadResponse::Advance(v)) => {
                off = v;
                resends = 0;
            }
            Some(UploadResponse::Keep) => {
                // off == -1 → resend the same chunk (driver behaviour).
                resends += 1;
                if resends > MAX_RESENDS {
                    // Stuck in SMP mode with a partial image in the inactive
                    // slot. Best-effort reset: reboot into the intact active
                    // firmware instead of hanging in bootloader mode.
                    transport.try_exit_bootloader();
                    return Err(format!(
                        "Device keeps requesting a resend at offset {off} — aborting. \
                         A reset was sent — the device reboots into its existing firmware. \
                         If it stays unresponsive, power-cycle the mouse."
                    ));
                }
            }
            None => {
                transport.try_exit_bootloader();
                return Err(format!(
                    "No response from the device at upload offset {off} (chunk {chunks}). \
                     A reset was sent — the device reboots into its existing firmware \
                     (the active slot was never touched). If it stays unresponsive, \
                     power-cycle the mouse."
                ));
            }
        }
        progress(FirmwareProgress {
            stage: "upload".into(),
            percent: 5.0 + (off as f64 / fw_len as f64) * 90.0,
        });
    }

    // 6. Reset into the new firmware (driver start_reset; deviceSetImage is
    //    not part of the N54L15 flow).
    progress(FirmwareProgress {
        stage: "reset".into(),
        percent: 97.0,
    });
    let body = encode_reset_msg();
    let n = body.len() as u16;
    // [type, 0, len_hi, len_lo, cu>>8, cu&255, seq, op] with cu = 0 and
    // op = Ck = 0x05 (reset).
    let mut pkt = vec![0x0A, 0x00, (n >> 8) as u8, (n & 0xFF) as u8, 0x00, 0x00, 0x00, 0x05];
    pkt.extend_from_slice(&body);
    transport.send_packet(&pkt)?;

    progress(FirmwareProgress {
        stage: "done".into(),
        percent: 100.0,
    });

    Ok(FirmwareUpdateResult {
        target_slot: image.slot,
        active_slot,
        image_name: image.name.clone(),
        image_size: image.data.len(),
        image_sha256: sha_hex,
        tlv_hash_len: image.tlv_hash.len(),
        chunks,
        duration_ms: started.elapsed().as_millis() as u64,
    })
}

// ---------------------------------------------------------------------------
// Tests
// ---------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn crc16_check_values() {
        // CRC-16/XMODEM standard check value.
        assert_eq!(crc16_xmodec(b"123456789"), 0x31C3);
        assert_eq!(crc16_xmodec(b""), 0x0000);
        // Driver-equivalence spot check (verified against the JS port).
        assert_eq!(crc16_xmodec(&[0x01]), 0x1021);
    }

    #[test]
    fn b64_roundtrip() {
        for len in 0..40usize {
            let data: Vec<u8> = (0..len).map(|i| (i * 7 + 13) as u8).collect();
            let enc = b64_encode(&data);
            let dec = b64_decode(enc.as_bytes()).expect("decode");
            assert_eq!(dec, data, "roundtrip failed at len {len}");
        }
        // Known vector.
        assert_eq!(b64_encode(b"hello"), "aGVsbG8=");
        assert_eq!(b64_decode(b"aGVsbG8=").unwrap(), b"hello");
    }

    #[test]
    fn cbor_indefinite_lengths() {
        // The Nordic SMP firmware encodes ALL CBOR with indefinite
        // lengths (0xBF/0x9F/0x5F/0x7F + 0xFF break) — verified live
        // 24.12.2026 on the image-info response, which the old
        // definite-length-only decoder rejected. Synthesized from the
        // captured message structure: {"images":[{"slot":0,"active":true}]}.
        let data: [u8; 27] = [
            0xBF, 0x66, b'i', b'm', b'a', b'g', b'e', b's', // map(inf) "images"
            0x9F,                                           // array(inf)
            0xBF,                                           // map(inf) item
            0x64, b's', b'l', b'o', b't', 0x00,             // "slot": 0
            0x66, b'a', b'c', b't', b'i', b'v', b'e', 0xF5, // "active": true
            0xFF, 0xFF, 0xFF,                               // break item/array/map
        ];
        let v = cbor_decode(&data).expect("indefinite map decodes");
        let images = v.get("images").expect("images key");
        let Cbor::Array(list) = images else {
            panic!("images must be an array");
        };
        assert_eq!(list.len(), 1);
        assert_eq!(list[0].get("slot").and_then(|s| s.as_u64()), Some(0));
        assert_eq!(list[0].get("active").and_then(|a| a.as_bool()), Some(true));

        // Indefinite-length byte and text strings (chunks until break).
        let bytes: [u8; 8] = [0x5F, 0x42, 0x01, 0x02, 0x42, 0x03, 0x04, 0xFF];
        assert_eq!(cbor_decode(&bytes), Some(Cbor::Bytes(vec![1, 2, 3, 4])));
        let text: [u8; 8] = [0x7F, 0x62, b'A', b'B', 0x62, b'C', b'D', 0xFF];
        assert_eq!(cbor_decode(&text), Some(Cbor::Text("ABCD".to_string())));
    }

    #[test]
    fn parse_image_info_indefinite_cbor() {
        // End-to-end: 8-byte SMP header + indefinite-length image-info
        // response — the exact shape captured live 24.12.2026, with two
        // image entries (slot 0 inactive, slot 1 active).
        let mut body = vec![0x09, 0x00, 0x00, 0x19, 0x00, 0x01, 0x00, 0x00];
        body.extend_from_slice(&[
            0xBF, 0x66, b'i', b'm', b'a', b'g', b'e', b's', 0x9F, // map(inf) "images" array(inf)
            0xBF, 0x64, b's', b'l', b'o', b't', 0x00, // item: "slot": 0
            0x66, b'a', b'c', b't', b'i', b'v', b'e', 0xF4, // "active": false
            0xFF,                                       // break item
            0xBF, 0x64, b's', b'l', b'o', b't', 0x01, // item: "slot": 1
            0x66, b'a', b'c', b't', b'i', b'v', b'e', 0xF5, // "active": true
            0xFF, 0xFF, 0xFF, // break item/array/map
        ]);
        assert_eq!(parse_image_info(&body), Some(1));
    }

    #[test]
    fn record_framing_roundtrip() {
        // Small packet: single record, CRC fits.
        let pkt: Vec<u8> = (0..9).collect();
        let recs = build_records(&pkt);
        assert_eq!(recs.len(), 1);
        // First record: [len_hi, len_lo] + packet + CRC.
        let r = &recs[0];
        let total = ((r[0] as usize) << 8) | r[1] as usize;
        assert_eq!(total, pkt.len() + 2);
        assert_eq!(&r[2..2 + pkt.len()], &pkt[..]);
        let crc = ((r[r.len() - 2] as u16) << 8) | r[r.len() - 1] as u16;
        assert_eq!(crc, crc16_xmodec(&pkt));

        // Large packet: multiple records (fragmentation) — the receiver
        // must reassemble the exact message. Records may reach 95 bytes
        // (93 payload + 2-byte CRC overflow, driver behaviour).
        let big: Vec<u8> = (0..500usize).map(|i| (i % 251) as u8).collect();
        let recs = build_records(&big);
        assert!(recs.len() >= 5);
        for r in &recs {
            assert!(r.len() <= RECORD_MAX + 2, "record over 95 bytes");
        }
        // Simulate the wire: marker + base64(payload) + newline.
        let mut wire = Vec::new();
        for (i, r) in recs.iter().enumerate() {
            let marker = if i == 0 { MARK_FIRST } else { MARK_CONT };
            wire.extend_from_slice(&marker);
            wire.extend_from_slice(b64_encode(r).as_bytes());
            wire.push(0x0A);
        }
        let mut rx = SmpReceiver::new();
        let msgs = rx.feed(&wire);
        assert_eq!(msgs.len(), 1);
        assert_eq!(msgs[0], big);
    }

    #[test]
    fn record_framing_fragmented_feed() {
        // Feed the wire bytes one at a time (simulates split input
        // reports); the message must still come out exactly once.
        let pkt: Vec<u8> = (0..300usize).map(|i| (i * 3) as u8).collect();
        let recs = build_records(&pkt);
        let mut wire = Vec::new();
        for (i, r) in recs.iter().enumerate() {
            let marker = if i == 0 { MARK_FIRST } else { MARK_CONT };
            wire.extend_from_slice(&marker);
            wire.extend_from_slice(b64_encode(r).as_bytes());
            wire.push(0x0A);
        }
        let mut rx = SmpReceiver::new();
        let mut got = Vec::new();
        for &b in &wire {
            got.extend(rx.feed(&[b]));
        }
        assert_eq!(got.len(), 1);
        assert_eq!(got[0], pkt);
    }

    #[test]
    fn cbor_upload_msg_roundtrip() {
        let sha = [0xABu8; 32];
        let data = b"firmware chunk data";
        // First chunk.
        let first = encode_upload_msg(true, 0, 361529, &sha, data);
        let v = cbor_decode(&first).expect("decode first");
        assert_eq!(v.get("len").and_then(|x| x.as_u64()), Some(361529));
        assert_eq!(v.get("sha"), Some(&Cbor::Bytes(sha.to_vec())));
        assert_eq!(v.get("off").and_then(|x| x.as_u64()), Some(0));
        assert_eq!(v.get("data"), Some(&Cbor::Bytes(data.to_vec())));
        // Continuation.
        let cont = encode_upload_msg(false, 100, 361529, &sha, data);
        let v2 = cbor_decode(&cont).expect("decode cont");
        assert_eq!(v2.get("off").and_then(|x| x.as_u64()), Some(100));
        assert_eq!(v2.get("data"), Some(&Cbor::Bytes(data.to_vec())));
        // Meta lengths (used for chunk sizing):
        // {len, sha, off} = A3 + (0x63+3) + (0x1A+4) + (0x63+3) + (0x58 0x20+32) + (0x63+3) + 0x00
        //                  = 1 + 4 + 5 + 4 + 34 + 4 + 1 = 53
        assert_eq!(encode_upload_meta_len(true, 361529, &sha), 53);
        // {off} = A1 + 0x63 + 3 + 0x00 = 6
        assert_eq!(encode_upload_meta_len(false, 361529, &sha), 6);
        // Reset message.
        let reset = encode_reset_msg();
        let v3 = cbor_decode(&reset).expect("decode reset");
        assert_eq!(v3.get("force"), Some(&Cbor::Bool(true)));
    }

    #[test]
    fn cbor_image_info_and_off_parsing() {
        // {"images": [{"slot": 0, "active": true, "version": 145},
        //             {"slot": 1, "active": false}]}
        let mut body = vec![0u8; 8]; // SMP header (skipped)
        body.push(0xA1); // map(1)
        cbor_put_text(&mut body, "images");
        body.push(0x82); // array(2)
        body.push(0xA3); // map(3)
        cbor_put_text(&mut body, "slot");
        body.push(0x00);
        cbor_put_text(&mut body, "active");
        body.push(0xF5);
        cbor_put_text(&mut body, "version");
        cbor_put_uint(&mut body, 145);
        body.push(0xA2); // map(2)
        cbor_put_text(&mut body, "slot");
        body.push(0x01);
        cbor_put_text(&mut body, "active");
        body.push(0xF4);
        assert_eq!(parse_image_info(&body), Some(0));

        // active as 0/1 integer (lenient parsing).
        let mut body2 = vec![0u8; 8];
        body2.push(0xA1);
        cbor_put_text(&mut body2, "images");
        body2.push(0x81); // array(1)
        body2.push(0xA2); // map(2)
        cbor_put_text(&mut body2, "slot");
        cbor_put_uint(&mut body2, 1);
        cbor_put_text(&mut body2, "active");
        cbor_put_uint(&mut body2, 1);
        assert_eq!(parse_image_info(&body2), Some(1));

        // off == -1 must be "Keep" (resend current chunk).
        let mut r2 = vec![0u8; 8];
        r2.push(0xA1);
        cbor_put_text(&mut r2, "off");
        r2.push(0x20); // negative int -1 (major 1, value 0)
        assert!(matches!(parse_upload_response(&r2), Some(UploadResponse::Keep)));
        let mut r3 = vec![0u8; 8];
        r3.push(0xA1);
        cbor_put_text(&mut r3, "off");
        cbor_put_uint(&mut r3, 150);
        assert!(matches!(
            parse_upload_response(&r3),
            Some(UploadResponse::Advance(150))
        ));
        // Message without "off" → None (keep polling).
        let mut r4 = vec![0u8; 8];
        r4.push(0xA1);
        cbor_put_text(&mut r4, "other");
        r4.push(0x01);
        assert!(parse_upload_response(&r4).is_none());
    }

    #[test]
    fn max_message_data_size_matches_driver() {
        // Verified formula: 256 → 179.
        assert_eq!(max_message_data_size(256), 179);
        // 124: s = 1; e = 93 - 4 - 3 = 86; 86 % 93 = 86 → no adjustment.
        assert_eq!(max_message_data_size(124), 86);
    }

    #[test]
    fn tlv_hash_extraction() {
        // Synthetic image: magic + t/e/s fields pointing at a TLV section
        // with a type-18 (64-byte) hash entry.
        let mut img = vec![0u8; 16];
        img[..4].copy_from_slice(&MCUBOOT_MAGIC);
        // t = 0 @8, e = 0 @10, s = 16 @12 → TLV scan starts at 16.
        img[8..10].copy_from_slice(&0u16.to_le_bytes());
        img[10..12].copy_from_slice(&0u16.to_le_bytes());
        img[12..16].copy_from_slice(&16u32.to_le_bytes());
        let hash: Vec<u8> = (0..64).map(|i| (i * 5 + 1) as u8).collect();
        let mut tlv = vec![
            0x07, 0x69, // magic
            0x00, 0x00, // section length (set below)
            18, 0x00, 64, 0x00, // type 18, len 64 (LE)
        ];
        tlv.extend_from_slice(&hash);
        // section_len covers magic(2) + len(2) + entries(4+64) = 72.
        let sec_len = tlv.len() as u16;
        tlv[2..4].copy_from_slice(&sec_len.to_le_bytes());
        img.extend_from_slice(&tlv);
        let got = extract_tlv_hash(&img).expect("tlv hash");
        assert_eq!(got, hash);

        // Wrong magic must be rejected by parse_image.
        let mut bad = img.clone();
        bad[..4].copy_from_slice(b"NOPE");
        assert!(parse_image("slot0_test.bin", &bad).is_err());
        // Slot parsing from the filename.
        assert!(parse_image("VTxxx_slot0_DFU_v1.45.bin", &img).is_ok());
        assert!(parse_image("VTxxx_slot1_DFU_v1.45.bin", &img).is_ok());
        assert!(parse_image("random.bin", &img).is_err());
    }

    #[test]
    fn version_helpers() {
        assert_eq!(format_version(41), "0.41");
        assert_eq!(format_version(145), "1.45");
        // Driver Uo() does NOT zero-pad the remainder: 105 → "1.5".
        assert_eq!(format_version(105), "1.5");
        // Xr semantics: server newer than device.
        assert!(version_newer("1.46", 145));
        assert!(!version_newer("1.45", 145));
        assert!(!version_newer("1.44", 145));
        assert!(version_newer("v2.0", 145));
        assert!(version_newer("0.42", 41));
        assert!(!version_newer("0.41", 41));
    }

    #[test]
    fn target_slot_selection() {
        let images = vec![
            FirmwareImage {
                slot: 0,
                name: "slot0.bin".into(),
                data: vec![0; 16],
                tlv_hash: vec![0; 64],
            },
            FirmwareImage {
                slot: 1,
                name: "slot1.bin".into(),
                data: vec![1; 16],
                tlv_hash: vec![0; 64],
            },
        ];
        // Active slot 0 → upload slot 1 (and vice versa) — driver Fk.
        assert_eq!(select_target_image(&images, 0).unwrap().slot, 1);
        assert_eq!(select_target_image(&images, 1).unwrap().slot, 0);
    }

    #[test]
    fn upload_packet_header_layout() {
        // Verify the exact packet the driver builds for the first chunk:
        // [0x0A, 0x00, len_hi, len_lo, 0x00, 0x01, 0x00, 0x01] + CBOR.
        let sha = [0x01u8; 32];
        let body = encode_upload_msg(true, 0, 1000, &sha, &[0xAA; 10]);
        let n = body.len() as u16;
        let mut pkt =
            vec![0x0A, 0x00, (n >> 8) as u8, (n & 0xFF) as u8, 0x00, 0x01, 0x00, 0x01];
        pkt.extend_from_slice(&body);
        assert_eq!(pkt[0], 0x0A); // (H2 | Mc)
        assert_eq!(pkt[1], 0x00);
        assert_eq!(u16::from_be_bytes([pkt[2], pkt[3]]) as usize, body.len());
        assert_eq!(pkt[4], 0x00); // fi >> 8
        assert_eq!(pkt[5], 0x01); // fi & 255
        assert_eq!(pkt[6], 0x00); // seq (driver never increments _seq)
        assert_eq!(pkt[7], 0x01); // op = yk (file upload)
        // Reset packet: [0x0A, 0x00, len_hi, len_lo, 0x00, 0x00, 0x00, 0x05].
        let rb = encode_reset_msg();
        let rn = rb.len() as u16;
        let rpkt = vec![
            0x0A,
            0x00,
            (rn >> 8) as u8,
            (rn & 0xFF) as u8,
            0x00,
            0x00,
            0x00,
            0x05,
        ];
        assert_eq!(rpkt[5], 0x00); // cu bytes
        assert_eq!(rpkt[7], 0x05); // op = Ck (reset)
    }

    #[test]
    fn chunk_sizing_formula() {
        // avail = 179 - 8 - meta - 13 for both chunk shapes.
        let sha = [0x01u8; 32];
        let meta_first = encode_upload_meta_len(true, 361529, &sha);
        let meta_cont = encode_upload_meta_len(false, 361529, &sha);
        let budget = max_message_data_size(256);
        let avail_first = budget - 8 - meta_first as i64 - 13;
        let avail_cont = budget - 8 - meta_cont as i64 - 13;
        assert!(avail_first > 80 && avail_first < 130, "first: {avail_first}");
        assert!(avail_cont > 130 && avail_cont < 170, "cont: {avail_cont}");
    }

    #[test]
    fn image_info_packet_is_single_record() {
        // The start_image_get packet (9 bytes) frames into ONE record:
        // [len_hi=0, len_lo=11, packet..., crc...] = 13 bytes.
        let pkt: [u8; 9] = [0x08, 0x00, 0x00, 0x01, 0x00, 0x01, 0x00, 0x00, 0xA0];
        let recs = build_records(&pkt);
        assert_eq!(recs.len(), 1);
        assert_eq!(recs[0].len(), 13);
        assert_eq!(((recs[0][0] as usize) << 8) | recs[0][1] as usize, 11);
        assert_eq!(&recs[0][2..11], &pkt[..]);
    }
}