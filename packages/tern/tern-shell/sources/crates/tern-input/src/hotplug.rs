// SPDX-License-Identifier: MIT
// Copyright (C) 2026-present Tern (https://github.com/roycomp/tern)

//! Devices coming and going, the smallest sound way with no new dependency: inotify on
//! `/dev` (the CEC nodes `cecN`, and `input` itself should it appear late) and on
//! `/dev/input` (the evdev nodes `eventN`). devtmpfs creates and removes the nodes as the
//! kernel adds and removes the devices; Tern runs as root, so a node can be opened as soon
//! as it appears. Pure: parses the records read from the inotify descriptor.

pub const IN_ATTRIB: u32 = 0x0000_0004;
pub const IN_CREATE: u32 = 0x0000_0100;
pub const IN_DELETE: u32 = 0x0000_0200;
pub const IN_MOVED_TO: u32 = 0x0000_0080;
pub const IN_Q_OVERFLOW: u32 = 0x0000_4000;
pub const IN_IGNORED: u32 = 0x0000_8000;

/// One inotify record (`struct inotify_event`: wd, mask, cookie, len, then the name padded
/// with NULs to `len`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Change {
    pub wd: i32,
    pub mask: u32,
    pub name: String,
}

impl Change {
    pub fn appeared(&self) -> bool {
        self.mask & (IN_CREATE | IN_MOVED_TO | IN_ATTRIB) != 0
    }

    pub fn removed(&self) -> bool {
        self.mask & IN_DELETE != 0
    }
}

/// Parses the records in `bytes`; a truncated record at the end (the kernel never writes
/// one) ends the parse.
pub fn parse(bytes: &[u8]) -> Vec<Change> {
    const HEADER: usize = 16;
    let mut out = Vec::new();
    let mut rest = bytes;
    while rest.len() >= HEADER {
        let word = |i: usize| [rest[i], rest[i + 1], rest[i + 2], rest[i + 3]];
        let wd = i32::from_ne_bytes(word(0));
        let mask = u32::from_ne_bytes(word(4));
        let len = u32::from_ne_bytes(word(12)) as usize;
        let Some(name_bytes) = rest.get(HEADER..HEADER + len) else {
            break;
        };
        let end = name_bytes
            .iter()
            .position(|&b| b == 0)
            .unwrap_or(name_bytes.len());
        let name = String::from_utf8_lossy(&name_bytes[..end]).into_owned();
        out.push(Change { wd, mask, name });
        rest = &rest[HEADER + len..];
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn record(wd: i32, mask: u32, name: &str) -> Vec<u8> {
        let mut padded = name.as_bytes().to_vec();
        if !padded.is_empty() {
            padded.push(0);
            while !padded.len().is_multiple_of(16) {
                padded.push(0);
            }
        }
        let mut r = Vec::new();
        r.extend_from_slice(&wd.to_ne_bytes());
        r.extend_from_slice(&mask.to_ne_bytes());
        r.extend_from_slice(&0u32.to_ne_bytes());
        r.extend_from_slice(&(padded.len() as u32).to_ne_bytes());
        r.extend_from_slice(&padded);
        r
    }

    #[test]
    fn records_as_the_kernel_writes_them() {
        let mut bytes = record(2, IN_CREATE, "event7");
        bytes.extend(record(1, IN_DELETE, "cec0"));
        bytes.extend(record(1, IN_Q_OVERFLOW, ""));
        let changes = parse(&bytes);
        assert_eq!(
            changes,
            vec![
                Change {
                    wd: 2,
                    mask: IN_CREATE,
                    name: "event7".into()
                },
                Change {
                    wd: 1,
                    mask: IN_DELETE,
                    name: "cec0".into()
                },
                Change {
                    wd: 1,
                    mask: IN_Q_OVERFLOW,
                    name: String::new()
                },
            ]
        );
        assert!(changes[0].appeared());
        assert!(changes[1].removed());
    }

    #[test]
    fn a_truncated_record_ends_the_parse() {
        let mut bytes = record(2, IN_CREATE, "event7");
        let cut = bytes.len() - 3;
        bytes.truncate(cut);
        assert!(parse(&bytes).is_empty());
        assert!(parse(&[0u8; 5]).is_empty());
    }
}
