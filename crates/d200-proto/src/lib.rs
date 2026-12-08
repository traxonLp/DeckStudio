//! Ulanzi D200 USB-HID protocol (VID 0x2207 / PID 0x0019, HID interface 0).
//!
//! Wire format (reverse engineered, cf. github.com/redphx/strmdck + Ulanzi Studio's TempData zips):
//! every report is 1024 bytes (+ report-id 0x00 on Windows -> 1025)
//! - first packet: `7C 7C | cmd (u16 BE) | length (u32 LE) | 1016 bytes payload`
//! - continuation: raw 1024 bytes of the remaining payload (no header), used for zip uploads

mod pagezip;

pub use pagezip::{KeyView, PageZipError, build_page_zip, default_font};

pub const VID: u16 = 0x2207;
pub const PID: u16 = 0x0019;
pub const REPORT: usize = 1024;
pub const MAGIC: [u8; 2] = [0x7C, 0x7C];
pub const HEAD: usize = 8;

// host -> device
pub const CMD_SET_BUTTONS: u16 = 0x0001;
pub const CMD_SMALL_WINDOW: u16 = 0x0006;
pub const CMD_BRIGHTNESS: u16 = 0x000A;
pub const CMD_LABEL_STYLE: u16 = 0x000B;
pub const CMD_UPDATE_BUTTONS: u16 = 0x000D;
// device -> host
pub const IN_BUTTON: u16 = 0x0101;
pub const IN_DEVICE_INFO: u16 = 0x0303;

pub const COLS: u8 = 5;
pub const ROWS: u8 = 3;
pub const ICON: u32 = 196;
/// col,row of the wide 2x1 key (covers 3_2 + 4_2)
pub const SMALL_WINDOW: (u8, u8) = (3, 2);

pub const SMALL_STATS: i64 = 0;
pub const SMALL_CLOCK: i64 = 1;
pub const SMALL_BACKGROUND: i64 = 2;

/// 13 keys + small window = 14 cells, row-major, (4,2) is covered by the wide key.
pub const KEYS: [(u8, u8); 14] =
    [(0, 0), (1, 0), (2, 0), (3, 0), (4, 0), (0, 1), (1, 1), (2, 1), (3, 1), (4, 1), (0, 2), (1, 2), (2, 2), (3, 2)];

/// "c_r"
pub fn kname(c: u8, r: u8) -> String {
    format!("{c}_{r}")
}

/// "c_r" -> (c, r)
pub fn parse_kname(k: &str) -> Option<(u8, u8)> {
    let (c, r) = k.split_once('_')?;
    Some((c.parse().ok()?, r.parse().ok()?))
}

/// One header packet. payload is truncated/padded to 1016 bytes.
pub fn packet(cmd: u16, payload: &[u8], total_len: Option<u32>) -> Vec<u8> {
    let n = total_len.unwrap_or(payload.len() as u32);
    let mut out = Vec::with_capacity(REPORT);
    out.extend_from_slice(&MAGIC);
    out.extend_from_slice(&cmd.to_be_bytes());
    out.extend_from_slice(&n.to_le_bytes());
    out.extend_from_slice(&payload[..payload.len().min(REPORT - HEAD)]);
    out.resize(REPORT, 0);
    out
}

/// Header packet + raw 1024-byte continuation blocks for large payloads.
pub fn packets(cmd: u16, payload: &[u8]) -> Vec<Vec<u8>> {
    let mut out = vec![packet(cmd, payload, None)];
    let mut i = REPORT - HEAD;
    while i < payload.len() {
        let mut b = payload[i..payload.len().min(i + REPORT)].to_vec();
        b.resize(REPORT, 0);
        out.push(b);
        i += REPORT;
    }
    out
}

/// Firmware bug: a continuation block must not start with 0x00 or 0x7C (it gets mistaken for
/// padding / a new header). Block k starts at offset 1016 + 1024*k.
pub fn zip_is_safe(data: &[u8]) -> bool {
    (REPORT - HEAD..data.len()).step_by(REPORT).all(|o| !matches!(data[o], 0x00 | 0x7C))
}

/// -> (cmd, payload) or None.
pub fn parse(report: &[u8]) -> Option<(u16, Vec<u8>)> {
    if report.len() < HEAD || report[..2] != MAGIC {
        return None;
    }
    let cmd = u16::from_be_bytes([report[2], report[3]]);
    let n = u32::from_le_bytes([report[4], report[5], report[6], report[7]]) as usize;
    let end = report.len().min(HEAD + n.min(REPORT - HEAD));
    Some((cmd, report[HEAD..end].to_vec()))
}

/// Button press as the device reports it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Button {
    pub index: u8,
    pub pressed: bool,
    pub state: u8,
}

/// IN_BUTTON payload: state, index, 0x01, pressed.
pub fn parse_button(payload: &[u8]) -> Option<Button> {
    if payload.len() < 4 {
        return None;
    }
    Some(Button { index: payload[1], pressed: payload[3] == 1, state: payload[0] })
}

/// Button index from the device -> (col,row). Device counts row-major 0..12, the wide key is 13.
pub fn key_of(index: u8) -> (u8, u8) {
    if index >= 13 { SMALL_WINDOW } else { KEYS[index as usize] }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn header_layout() {
        let p = packet(CMD_BRIGHTNESS, b"80", None);
        assert_eq!(p.len(), REPORT);
        assert_eq!(&p[..10], &[0x7C, 0x7C, 0x00, 0x0A, 2, 0, 0, 0, b'8', b'0']);
        assert!(p[10..].iter().all(|&b| b == 0));
    }

    #[test]
    fn continuation_blocks() {
        let payload: Vec<u8> = (0..3000u32).map(|i| (i % 251) as u8).collect();
        let ps = packets(CMD_SET_BUTTONS, &payload);
        assert_eq!(ps.len(), 3);
        assert_eq!(&ps[0][8..], &payload[..1016]);
        assert_eq!(&ps[1][..], &payload[1016..2040]);
        assert_eq!(&ps[2][..960], &payload[2040..]);
        assert_eq!(u32::from_le_bytes(ps[0][4..8].try_into().unwrap()), 3000);
    }

    #[test]
    fn parse_roundtrip() {
        let p = packet(IN_BUTTON, &[0, 5, 1, 1], None);
        let (cmd, pl) = parse(&p).unwrap();
        assert_eq!(cmd, IN_BUTTON);
        let b = parse_button(&pl).unwrap();
        assert_eq!((b.index, b.pressed), (5, true));
        assert_eq!(key_of(b.index), (0, 1));
        assert_eq!(key_of(13), SMALL_WINDOW);
        assert!(parse(&[1, 2, 3]).is_none());
    }
}
