// SPDX-License-Identifier: MIT
// Copyright (C) 2026-present Tern (https://github.com/roycomp/tern)

//! USB keyboards (evdev) and the TV remote (kernel CEC on HDMI0) as one event stream.
//! See docs/tern-shell/architecture.md for the crate's owner and its contracts.
//!
//! [`Input`] is one pollable source: [`Input::as_fd`] is an epoll descriptor that becomes
//! readable when a keyboard, the CEC adapter, a device node appearing or going, or a timer
//! (a remote key's release) has something; [`Input::next_event`] never blocks. One thread,
//! no queue to another: the main loop polls the descriptor with its others and drains the
//! events.
//!
//! Modules: `sys` is the binding module (the only one with `unsafe`); `keymap`, `hotplug`
//! and `cec::{msg, keys, follower}` are pure and tested on the build machine; `evdev` and
//! `cec::adapter` drive the devices through `sys`.
//!
//! Logging goes to stderr (the journal): the adapter found, the addresses claimed, every CEC
//! message received and sent in hex with its meaning, every keyboard taken or skipped, and
//! every event reported.

pub mod cec;
pub mod evdev;
pub mod hotplug;
pub mod keymap;
mod sys;

use std::collections::{BTreeMap, HashSet, VecDeque};
use std::io;
use std::os::fd::{AsFd, BorrowedFd};
use std::path::{Path, PathBuf};
use std::time::Duration;

use tern_core::event::Event;
use tern_core::status::PlayerState;

pub use cec::follower::{FollowerState as CecState, TvPower};
pub use cec::{CecConfig, CecVersion, DeviceType};
pub use sys::{monotonic_now, wait_readable};

use cec::adapter::{self, CecPort, Readiness};
use evdev::{Keyboard, Skip};

/// Writes one line to stderr, prefixed with the crate's name.
macro_rules! log {
    ($($arg:tt)*) => {
        eprintln!("tern-input: {}", format_args!($($arg)*))
    };
}
pub(crate) use log;

/// At most this many events wait in the queue; more are dropped (and logged), so a stuck
/// main loop can't make the input grow without bound.
const MAX_QUEUED: usize = 256;
/// At most this many rounds of reading per `next_event` call.
const MAX_PUMPS: usize = 32;

const TOKEN_INOTIFY: u64 = 1;
const TOKEN_TIMER: u64 = 2;
const TOKEN_CEC: u64 = 3;
const FIRST_KEYBOARD_TOKEN: u64 = 16;

/// Queues an event (and logs it with where it came from).
pub(crate) fn push_event(queue: &mut VecDeque<Event>, event: Event, source: &str) {
    if queue.len() >= MAX_QUEUED {
        log!("event queue full; dropped: {event} ({source})");
        return;
    }
    log!("event: {event} ({source})");
    queue.push_back(event);
}

/// What `Input` opens.
#[derive(Clone, Debug)]
pub struct InputConfig {
    /// Read keyboards and USB remotes.
    pub keyboards: bool,
    /// Grab them (`EVIOCGRAB`), so their keys reach only Tern. Off only for trying the
    /// input on a desktop machine, where a grab would take the keyboard from the desktop.
    pub grab: bool,
    /// Use CEC on this adapter; None for no CEC.
    pub cec: Option<CecConfig>,
    /// Where the device nodes are: `/dev` (with `input/` below it).
    pub dev_dir: PathBuf,
}

impl Default for InputConfig {
    fn default() -> Self {
        InputConfig {
            keyboards: true,
            grab: true,
            cec: Some(CecConfig::default()),
            dev_dir: PathBuf::from("/dev"),
        }
    }
}

/// Keyboards and CEC as one non-blocking event source.
pub struct Input {
    config: InputConfig,
    epoll: sys::Epoll,
    inotify: sys::Inotify,
    timer: sys::TimerFd,
    armed: Option<Duration>,
    dev_wd: Option<i32>,
    input_wd: Option<i32>,
    keyboards: BTreeMap<u64, Keyboard>,
    skipped: HashSet<PathBuf>,
    next_token: u64,
    cec: Option<CecPort>,
    queue: VecDeque<Event>,
    ready: Vec<(u64, u32)>,
}

impl Input {
    /// Opens what is there and watches for more. Fails only when the kernel refuses an
    /// epoll, inotify or timer descriptor; missing keyboards or a missing CEC adapter are
    /// logged and waited for.
    pub fn open(config: InputConfig) -> io::Result<Input> {
        let epoll = sys::Epoll::new()?;
        let inotify = sys::Inotify::new()?;
        let timer = sys::TimerFd::new()?;
        epoll.add(inotify.as_fd(), TOKEN_INOTIFY, sys::EPOLLIN)?;
        epoll.add(timer.as_fd(), TOKEN_TIMER, sys::EPOLLIN)?;
        let cec = config.cec.clone().map(CecPort::new);
        let mut input = Input {
            config,
            epoll,
            inotify,
            timer,
            armed: None,
            dev_wd: None,
            input_wd: None,
            keyboards: BTreeMap::new(),
            skipped: HashSet::new(),
            next_token: FIRST_KEYBOARD_TOKEN,
            cec,
            queue: VecDeque::new(),
            ready: Vec::new(),
        };
        let dev_dir = input.config.dev_dir.clone();
        match input.inotify.add_watch(
            &dev_dir,
            hotplug::IN_CREATE | hotplug::IN_DELETE | hotplug::IN_MOVED_TO,
        ) {
            Ok(wd) => input.dev_wd = Some(wd),
            Err(err) => log!("can't watch {} for devices: {err}", dev_dir.display()),
        }
        if input.config.keyboards {
            input.watch_input_dir();
            input.scan_keyboards();
        }
        let now = monotonic_now();
        input.open_cec(now);
        input.arm_timer();
        Ok(input)
    }

    /// The next event, or None when nothing is pending. Never blocks.
    pub fn next_event(&mut self) -> Option<Event> {
        for _ in 0..MAX_PUMPS {
            if let Some(ev) = self.queue.pop_front() {
                return Some(ev);
            }
            if !self.pump() {
                break;
            }
        }
        self.queue.pop_front()
    }

    /// The player's state, for the TV's Give Deck Status.
    pub fn set_player_state(&mut self, state: &PlayerState) {
        let info = cec::follower::deck_info(state);
        if let Some(port) = self.cec.as_mut() {
            port.set_deck(info, &mut self.queue);
        }
    }

    /// What CEC knows: addresses, whether the box is the TV's source, the TV's power. None
    /// when CEC is off or its adapter isn't there.
    pub fn cec_state(&self) -> Option<CecState> {
        let port = self.cec.as_ref()?;
        port.path()?;
        Some(port.state())
    }

    /// The keyboards in use, as `event3 "Name"`.
    pub fn keyboards(&self) -> Vec<String> {
        self.keyboards.values().map(|k| k.source()).collect()
    }

    /// One round: waits for nothing, handles what is ready. True if anything was.
    fn pump(&mut self) -> bool {
        let mut ready = std::mem::take(&mut self.ready);
        if let Err(err) = self.epoll.wait(&mut ready, 0) {
            log!("epoll_wait failed: {err}");
            self.ready = ready;
            return false;
        }
        let any = !ready.is_empty();
        let now = monotonic_now();
        for &(token, bits) in &ready {
            match token {
                TOKEN_INOTIFY => self.handle_inotify(now),
                TOKEN_TIMER => self.timer.clear(),
                TOKEN_CEC => self.handle_cec(bits, now),
                _ => self.handle_keyboard(token),
            }
        }
        self.ready = ready;
        if let Some(port) = self.cec.as_mut()
            && port.deadline().is_some_and(|t| t <= now)
        {
            port.on_timer(now, &mut self.queue);
        }
        self.arm_timer();
        any
    }

    fn arm_timer(&mut self) {
        let deadline = self.cec.as_ref().and_then(|p| p.deadline());
        if deadline != self.armed {
            if let Err(err) = self.timer.set(deadline) {
                log!("arming the timer failed: {err}");
            }
            self.armed = deadline;
        }
    }

    // --- keyboards ---

    fn input_dir(&self) -> PathBuf {
        self.config.dev_dir.join("input")
    }

    fn watch_input_dir(&mut self) {
        if self.input_wd.is_some() {
            return;
        }
        let dir = self.input_dir();
        if !dir.is_dir() {
            log!("no {} yet; waiting for it", dir.display());
            return;
        }
        let mask =
            hotplug::IN_CREATE | hotplug::IN_DELETE | hotplug::IN_ATTRIB | hotplug::IN_MOVED_TO;
        match self.inotify.add_watch(&dir, mask) {
            Ok(wd) => self.input_wd = Some(wd),
            Err(err) => log!("can't watch {} for keyboards: {err}", dir.display()),
        }
    }

    fn scan_keyboards(&mut self) {
        let dir = self.input_dir();
        let mut nodes: Vec<PathBuf> = match std::fs::read_dir(&dir) {
            Ok(entries) => entries
                .filter_map(|e| e.ok())
                .filter(|e| evdev::is_event_node(&e.file_name().to_string_lossy()))
                .map(|e| e.path())
                .collect(),
            Err(err) => {
                log!("can't list {}: {err}", dir.display());
                return;
            }
        };
        // numerically, so event10 comes after event9
        nodes.sort_by_key(|p| {
            let name = p
                .file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_default();
            name.trim_start_matches("event")
                .parse::<u32>()
                .unwrap_or(u32::MAX)
        });
        let count = self.keyboards.len();
        for path in nodes {
            self.add_keyboard(&path);
        }
        if self.keyboards.is_empty() && count == 0 {
            log!("no keyboard yet; waiting for one");
        }
    }

    fn add_keyboard(&mut self, path: &Path) {
        if self.keyboards.values().any(|k| k.path == path) || self.skipped.contains(path) {
            return;
        }
        match Keyboard::open(path, self.config.grab) {
            Ok(kb) => {
                let token = self.next_token;
                self.next_token += 1;
                if let Err(err) = self.epoll.add(kb.fd(), token, sys::EPOLLIN) {
                    log!("keyboard {}: can't watch it: {err}", kb.source());
                    return;
                }
                let grab = if self.config.grab {
                    "grabbed"
                } else {
                    "not grabbed"
                };
                log!("keyboard {}: taken ({grab})", kb.source());
                self.keyboards.insert(token, kb);
            }
            Err(Skip::NotAKeyboard(name)) => {
                log!(
                    "{} \"{name}\": not a keyboard or remote; skipped",
                    path.display()
                );
                self.skipped.insert(path.to_path_buf());
            }
            Err(Skip::Busy(name)) => {
                log!(
                    "{} \"{name}\": grabbed by another program; skipped",
                    path.display()
                );
                self.skipped.insert(path.to_path_buf());
            }
            Err(Skip::Failed(err)) => {
                log!("{}: can't use it: {err}", path.display());
                self.skipped.insert(path.to_path_buf());
            }
        }
    }

    fn remove_keyboard(&mut self, token: u64, why: &str) {
        if let Some(kb) = self.keyboards.remove(&token) {
            let _ = self.epoll.delete(kb.fd());
            log!("keyboard {}: removed ({why})", kb.source());
        }
    }

    fn handle_keyboard(&mut self, token: u64) {
        let Some(kb) = self.keyboards.get_mut(&token) else {
            return;
        };
        if kb.read(&mut self.queue) == evdev::Status::Gone {
            self.remove_keyboard(token, "unplugged");
        }
    }

    // --- CEC ---

    fn open_cec(&mut self, now: Duration) {
        let dev_dir = self.config.dev_dir.clone();
        let Some(port) = self.cec.as_mut() else {
            return;
        };
        if port.fd().is_some() {
            return;
        }
        if port.open(&dev_dir, now) {
            self.register_cec();
        }
    }

    fn register_cec(&mut self) {
        let Some(port) = self.cec.as_ref() else {
            return;
        };
        let Some(fd) = port.fd() else { return };
        if let Err(err) = self.epoll.add(fd, TOKEN_CEC, sys::EPOLLIN | sys::EPOLLPRI) {
            log!("cec: can't watch the adapter: {err}");
        }
    }

    fn handle_cec(&mut self, bits: u32, now: Duration) {
        let Some(port) = self.cec.as_mut() else {
            return;
        };
        if port.handle(bits, now, &mut self.queue) == Readiness::Gone {
            if let Some(fd) = port.fd() {
                let _ = self.epoll.delete(fd);
            }
            port.close("the adapter went away", &mut self.queue);
        }
    }

    // --- hot plug ---

    fn handle_inotify(&mut self, now: Duration) {
        let mut buf = [0u8; 4096];
        loop {
            let n = match self.inotify.read(&mut buf) {
                Ok(0) => break,
                Ok(n) => n,
                Err(err) => {
                    log!("reading device changes failed: {err}");
                    break;
                }
            };
            for change in hotplug::parse(&buf[..n]) {
                self.apply_change(&change, now);
            }
        }
    }

    fn apply_change(&mut self, change: &hotplug::Change, now: Duration) {
        if change.mask & hotplug::IN_Q_OVERFLOW != 0 {
            log!("device changes overflowed; looking again");
            self.skipped.clear();
            if self.config.keyboards {
                self.watch_input_dir();
                self.scan_keyboards();
            }
            self.open_cec(now);
            return;
        }
        if Some(change.wd) == self.input_wd {
            if change.mask & hotplug::IN_IGNORED != 0 {
                self.input_wd = None;
                return;
            }
            if !evdev::is_event_node(&change.name) {
                return;
            }
            let path = self.input_dir().join(&change.name);
            if change.removed() {
                self.skipped.remove(&path);
                let gone: Vec<u64> = self
                    .keyboards
                    .iter()
                    .filter(|(_, k)| k.path == path)
                    .map(|(t, _)| *t)
                    .collect();
                for token in gone {
                    self.remove_keyboard(token, "its node was removed");
                }
            } else if change.appeared() && self.config.keyboards {
                if change.mask & hotplug::IN_ATTRIB != 0 {
                    // permissions changed after creation: try again what was refused
                    if !self.keyboards.values().any(|k| k.path == path) {
                        self.skipped.remove(&path);
                    }
                }
                self.add_keyboard(&path);
            }
        } else if Some(change.wd) == self.dev_wd {
            if change.name == "input" && change.appeared() && self.config.keyboards {
                self.watch_input_dir();
                self.scan_keyboards();
            } else if adapter::is_cec_node(&change.name) {
                let path = self.config.dev_dir.join(&change.name);
                let ours = self
                    .cec
                    .as_ref()
                    .and_then(|p| p.path())
                    .is_some_and(|p| p == path);
                if change.removed() && ours {
                    if let Some(port) = self.cec.as_mut() {
                        if let Some(fd) = port.fd() {
                            let _ = self.epoll.delete(fd);
                        }
                        port.close("its node was removed", &mut self.queue);
                    }
                } else if change.appeared() {
                    self.open_cec(now);
                }
            }
        }
    }
}

impl AsFd for Input {
    /// The descriptor to poll: readable when `next_event` has something.
    fn as_fd(&self) -> BorrowedFd<'_> {
        self.epoll.as_fd()
    }
}

impl Drop for Input {
    /// The descriptors close after this: a keyboard's grab goes with its descriptor, and
    /// the CEC adapter keeps its logical address (tern-sleep's wake reads it).
    fn drop(&mut self) {
        if !self.keyboards.is_empty() {
            log!(
                "closing: {} keyboard(s) released: {}",
                self.keyboards.len(),
                self.keyboards().join(", ")
            );
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicU32, Ordering};

    struct ScratchDir(PathBuf);

    impl ScratchDir {
        fn new() -> ScratchDir {
            static N: AtomicU32 = AtomicU32::new(0);
            let n = N.fetch_add(1, Ordering::Relaxed);
            let dir =
                std::env::temp_dir().join(format!("tern-input-test-{}-{n}", std::process::id()));
            let _ = std::fs::remove_dir_all(&dir);
            std::fs::create_dir_all(&dir).expect("scratch dir");
            ScratchDir(dir)
        }
    }

    impl Drop for ScratchDir {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    fn config(dir: &Path) -> InputConfig {
        InputConfig {
            keyboards: true,
            grab: false,
            cec: Some(CecConfig::default()),
            dev_dir: dir.to_path_buf(),
        }
    }

    #[test]
    fn nothing_there_is_no_error() {
        let dev = ScratchDir::new();
        let mut input = Input::open(config(&dev.0)).expect("input");
        assert_eq!(input.next_event(), None);
        assert!(input.keyboards().is_empty());
        assert_eq!(input.cec_state(), None);
        let ready = wait_readable(&[input.as_fd()], Some(Duration::ZERO)).expect("poll");
        assert_eq!(ready, vec![false]);
    }

    /// Nodes appearing are looked at (and skipped, as they're not devices): the inotify path
    /// works without hardware. `/dev/input` appearing late is picked up too.
    #[test]
    fn nodes_appearing_are_tried() {
        let dev = ScratchDir::new();
        let mut input = Input::open(config(&dev.0)).expect("input");
        std::fs::create_dir(dev.0.join("input")).expect("input dir");
        let ready = wait_readable(&[input.as_fd()], Some(Duration::from_secs(2))).expect("poll");
        assert_eq!(ready, vec![true]);
        assert_eq!(input.next_event(), None);
        assert!(input.input_wd.is_some(), "watching input/ once it appeared");
        std::fs::write(dev.0.join("input").join("event0"), b"x").expect("node");
        std::fs::write(dev.0.join("cec0"), b"x").expect("node");
        let ready = wait_readable(&[input.as_fd()], Some(Duration::from_secs(2))).expect("poll");
        assert_eq!(ready, vec![true]);
        assert_eq!(input.next_event(), None);
        assert!(input.skipped.contains(&dev.0.join("input").join("event0")));
        assert!(input.keyboards().is_empty());
        assert_eq!(input.cec_state(), None);
        let ready = wait_readable(&[input.as_fd()], Some(Duration::ZERO)).expect("poll");
        assert_eq!(ready, vec![false], "everything read");
    }
}
