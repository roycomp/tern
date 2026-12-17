// SPDX-License-Identifier: MIT
// Copyright (C) 2026-present Tern (https://github.com/roycomp/tern)

//! Keyboards over evdev, the device part: opening `/dev/input/event*` non-blocking, keeping
//! those `keymap` takes for keyboards, grabbing them (`EVIOCGRAB`, so keys don't also reach
//! the console on tty1, where Alt+F-keys or Ctrl+Alt+Del would act) and reading their
//! events. The kernel's autorepeat is used as it comes (value 2).

use std::collections::VecDeque;
use std::fs::File;
use std::io::{self, Read};
use std::os::fd::{AsFd, BorrowedFd};
use std::path::{Path, PathBuf};

use tern_core::event::Event;

use crate::keymap::{self, Decoder};
use crate::sys;
use crate::{log, push_event};

/// At most this many records are read per wake-up and device.
const BATCH_RECORDS: usize = 64;
/// At most this many reads per wake-up and device, so one device can't starve the others.
const MAX_READS: usize = 8;

/// Why a device wasn't taken.
#[derive(Debug)]
pub enum Skip {
    /// It isn't a keyboard or remote (by its keys).
    NotAKeyboard(String),
    /// Someone else has grabbed it (eventlircd takes IR remotes, for one).
    Busy(String),
    Failed(io::Error),
}

pub struct Keyboard {
    pub path: PathBuf,
    pub name: String,
    file: File,
    decoder: Decoder,
}

/// Whether the device is still there after reading.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Status {
    Open,
    Gone,
}

impl Keyboard {
    /// Opens `path` and keeps it if it is a keyboard or remote, grabbed when `grab`.
    pub fn open(path: &Path, grab: bool) -> Result<Keyboard, Skip> {
        let file = sys::open_device(path, false).map_err(Skip::Failed)?;
        let fd = file.as_fd();
        let mut types = [0u8; sys::KEY_BITS_LEN];
        sys::evdev_bits(fd, 0, &mut types).map_err(Skip::Failed)?;
        let name = sys::evdev_name(fd).unwrap_or_else(|_| String::from("?"));
        if !keymap::has_key_events(&types) {
            return Err(Skip::NotAKeyboard(name));
        }
        let mut keys = [0u8; sys::KEY_BITS_LEN];
        sys::evdev_bits(fd, keymap::EV_KEY as u8, &mut keys).map_err(Skip::Failed)?;
        if !keymap::is_wanted_device(&keys) {
            return Err(Skip::NotAKeyboard(name));
        }
        if grab && let Err(err) = sys::evdev_grab(fd, true) {
            if err.raw_os_error() == Some(libc::EBUSY) {
                return Err(Skip::Busy(name));
            }
            return Err(Skip::Failed(err));
        }
        Ok(Keyboard {
            path: path.to_path_buf(),
            name,
            file,
            decoder: Decoder::default(),
        })
    }

    pub fn fd(&self) -> BorrowedFd<'_> {
        self.file.as_fd()
    }

    /// Reads what the device has and queues the key events (logged with the keys' names
    /// only with `key_names`, [`crate::InputConfig::key_names`]).
    pub fn read(&mut self, events: &mut VecDeque<Event>, key_names: bool) -> Status {
        let mut buf = [0u8; keymap::INPUT_EVENT_SIZE * BATCH_RECORDS];
        let source = self.source();
        for _ in 0..MAX_READS {
            match self.file.read(&mut buf) {
                Ok(0) => return Status::Gone,
                Ok(n) => {
                    let was_dropping = self.decoder.is_dropping();
                    for raw in keymap::parse_events(&buf[..n]) {
                        if let Some(ev) = self.decoder.feed(raw) {
                            push_event(events, ev, &source, key_names);
                        }
                    }
                    if self.decoder.is_dropping() && !was_dropping {
                        log!("keyboard {source}: the kernel dropped events (SYN_DROPPED)");
                    }
                    if n < buf.len() {
                        break;
                    }
                }
                Err(err) if err.kind() == io::ErrorKind::WouldBlock => break,
                Err(err) if err.kind() == io::ErrorKind::Interrupted => continue,
                Err(err) => {
                    if err.raw_os_error() != Some(libc::ENODEV) {
                        log!("keyboard {source}: read failed: {err}");
                    }
                    return Status::Gone;
                }
            }
        }
        Status::Open
    }

    /// `event3 "Name"`, for the logs.
    pub fn source(&self) -> String {
        let node = self
            .path
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default();
        format!("{node} \"{}\"", self.name)
    }
}

/// `eventN`, the evdev device nodes.
pub fn is_event_node(name: &str) -> bool {
    name.strip_prefix("event")
        .is_some_and(|n| !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn event_nodes() {
        assert!(is_event_node("event0"));
        assert!(is_event_node("event17"));
        assert!(!is_event_node("event"));
        assert!(!is_event_node("mice"));
        assert!(!is_event_node("js0"));
        assert!(!is_event_node("by-id"));
    }

    #[test]
    fn a_file_that_is_not_a_device_is_skipped() {
        let path = std::env::temp_dir().join(format!("tern-input-evdev-{}", std::process::id()));
        std::fs::write(&path, b"not a device").expect("scratch file");
        let result = Keyboard::open(&path, false);
        let _ = std::fs::remove_file(&path);
        assert!(matches!(result, Err(Skip::Failed(_))));
    }
}
