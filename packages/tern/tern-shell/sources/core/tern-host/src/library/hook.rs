// SPDX-License-Identifier: MIT
// Copyright (C) 2026-present Tern (https://github.com/roycomp/tern)

//! The box's side of Radarr's and Sonarr's notification entries (docs/decisions/0016-radarr-
//! and-sonarr-tell-tern.md, 3 and 5; `tern_library::arr::hook` makes them on the
//! instances): what the box keeps of them, and the listener their calls come to.
//!
//! **Kept on the box** ([`HOOKS_PATH`], `key=value` text written by `tern_core::store` with
//! mode `0600`; the core's, not a setting): the box's id (random, made once: the marker in
//! each entry's URL), and for each instance its secret (32 random bytes, hex: the entry's
//! HTTP Basic password), the id of Tern's entry there, the address its confirmed `Test` came
//! from, the URL installed, and whether an update's outcome is unknown. The secrets are never shown, said or sent anywhere but in the
//! entry made at the user's word.
//!
//! **The listener** (`library-hook`, its own thread) runs only while an entry is installed
//! or an install is under way, on [`HOOK_PORT`] (every address of the box). One connection
//! at a time (with none, the thread sleeps), [`PER_REQUEST`] for each (a slower sender is
//! dropped unanswered); only from a private address (refused `403` as it connects, nothing
//! read: [`HookConfig::private`]);
//! only with the box's own address and port as `Host` ([`crate::host_header`]); only a
//! `POST` to an entry's marker path (`/tern/<box id>/radarr` or `/sonarr`) with that
//! instance's Basic credentials, from the address its confirmed `Test` came from, with a
//! body of at most [`MAX_BODY`]. Anything else is answered `400`, `401`, `404`, `411` or
//! `413` with no body; a call with the right credentials from another address is refused
//! too, and the entry said to need updating (`HookChange::Sender`). A `Test` counts only
//! while an install waits for it (then its sender is recorded); the events of use
//! (`tern_library::arr::events::from_webhook`) go to the requests' thread
//! ([`super::arr::ArrShared::heard`]), which hands them to the scanner as the catch-up's;
//! everything else is answered `200` and dropped. What it says: how many calls were refused
//! and why, never a credential, a path, a title or an address.

use std::collections::{HashMap, HashSet};
use std::io::{self, Read, Write};
use std::net::{IpAddr, SocketAddr, TcpListener, TcpStream};
use std::os::fd::AsFd;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use tern_core::json;
use tern_core::store::{self, Store};
use tern_library::arr::Service;
use tern_library::arr::events::from_webhook;
use tern_library::arr::hook::{HookBox, USERNAME};

use super::arr::ArrShared;
use crate::wake::{self, Waker};

/// The port the box listens on for its entries' calls: "TERN" on a phone's keypad, not one
/// that common home-server programs take.
pub(crate) const HOOK_PORT: u16 = 8376;
/// What the box keeps of its entries (on its own card).
pub(crate) const HOOKS_PATH: &str = "/storage/.config/tern-shell/arr-hooks.conf";
/// The kept file's mode: the box's alone.
const HOOKS_MODE: u32 = 0o600;
/// A call's body at most.
pub(crate) const MAX_BODY: usize = 1 << 20;
/// A call's head at most.
const MAX_HEAD: usize = 8 * 1024;
/// A call's time at most, from its connection to its last byte.
pub(crate) const PER_REQUEST: Duration = Duration::from_secs(5);
/// How long the listener waits after a connection it couldn't take (no descriptor to be had:
/// it is still there to take), and how often an install looks for the word on its `Test`.
const POLL: Duration = Duration::from_millis(25);
/// The refusals counted are said at most this often.
const REFUSALS_EVERY: Duration = Duration::from_secs(60);
/// How long an install waits for the listener's word on a `Test` the instance said it sent.
const TEST_GRACE: Duration = Duration::from_millis(500);

/// How the box's side is set up.
#[derive(Clone)]
pub(crate) struct HookConfig {
    /// The addresses to listen on, the first that can be had ([`HOOK_PORT`] on every
    /// address of the box; `127.0.0.1:0` in tests).
    pub(crate) listen: Vec<SocketAddr>,
    /// The kept file ([`HOOKS_PATH`]).
    pub(crate) state: PathBuf,
    /// The box's name, for the entry's.
    pub(crate) hostname: Arc<dyn Fn() -> String + Send + Sync>,
    /// Whether an address may be the box's toward an instance, or a caller's (private ones
    /// on the box).
    pub(crate) private: fn(IpAddr) -> bool,
    /// A call's time at most ([`PER_REQUEST`]).
    pub(crate) per_request: Duration,
}

impl HookConfig {
    pub(crate) fn on_the_box() -> HookConfig {
        HookConfig {
            listen: vec![
                SocketAddr::from((std::net::Ipv6Addr::UNSPECIFIED, HOOK_PORT)),
                SocketAddr::from((std::net::Ipv4Addr::UNSPECIFIED, HOOK_PORT)),
            ],
            state: PathBuf::from(HOOKS_PATH),
            hostname: Arc::new(box_hostname),
            private: tern_library::arr::hook::private,
            per_request: PER_REQUEST,
        }
    }

    /// The port the entries' URLs name (the first address's).
    pub(crate) fn port(&self) -> u16 {
        self.listen.first().map_or(HOOK_PORT, SocketAddr::port)
    }
}

/// The kernel's name for the box.
fn box_hostname() -> String {
    std::fs::read_to_string("/proc/sys/kernel/hostname").unwrap_or_default()
}

/// What the box keeps of one instance's entry.
#[derive(Clone, Default, PartialEq, Eq)]
pub(crate) struct AppHook {
    pub(crate) secret: String,
    pub(crate) entry: Option<i64>,
    pub(crate) sender: Option<IpAddr>,
    pub(crate) url: String,
    /// An update the instance may have taken without the box seeing it read back
    /// (`HookFail::UpdateUnconfirmed`): the entry is said to need updating until the next
    /// install.
    pub(crate) unconfirmed: bool,
}

impl std::fmt::Debug for AppHook {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "AppHook(entry {:?})", self.entry)
    }
}

/// An install waiting for its `Test`.
#[derive(Clone)]
struct Pending {
    service: Service,
    secret: String,
    from: Option<IpAddr>,
}

/// What the requests' thread and the listener share.
#[derive(Default)]
pub(crate) struct HookData {
    pub(crate) box_id: Option<String>,
    pub(crate) apps: HashMap<Service, AppHook>,
    pending: Option<Pending>,
    /// Instances whose calls came with their credentials from another address.
    pub(crate) wrong_sender: HashSet<Service>,
}

/// The shared part, behind its lock.
#[derive(Default)]
pub(crate) struct Hooks {
    data: Mutex<HookData>,
}

impl Hooks {
    pub(crate) fn lock(&self) -> std::sync::MutexGuard<'_, HookData> {
        self.data.lock().unwrap_or_else(|p| p.into_inner())
    }

    /// Whether the listener has something to listen for.
    pub(crate) fn wanted(&self) -> bool {
        let d = self.lock();
        d.pending.is_some() || d.apps.values().any(|a| a.entry.is_some())
    }

    /// An install waits for `service`'s `Test`, its entry's password `secret`.
    pub(crate) fn await_test(&self, service: Service, secret: &str) {
        self.lock().pending = Some(Pending {
            service,
            secret: secret.to_string(),
            from: None,
        });
    }

    /// The install is over.
    pub(crate) fn end_test(&self) {
        self.lock().pending_end();
    }
}

impl HookData {
    /// The install is over: no `Test` awaited.
    pub(crate) fn pending_end(&mut self) {
        self.pending = None;
    }

    #[cfg(test)]
    fn wanted_any_pending(&self) -> bool {
        self.pending.is_some()
    }
}

/// [`HookBox`] for an install: the listener's word on the `Test`.
pub(crate) struct BoxSide<'a>(pub(crate) &'a Hooks);

impl HookBox for BoxSide<'_> {
    fn expect_test(&mut self, service: Service) {
        if let Some(p) = self.0.lock().pending.as_mut()
            && p.service == service
        {
            p.from = None;
        }
    }

    fn test_from(&mut self, service: Service) -> Option<IpAddr> {
        let until = Instant::now() + TEST_GRACE;
        loop {
            let from = self
                .0
                .lock()
                .pending
                .as_ref()
                .filter(|p| p.service == service)
                .and_then(|p| p.from);
            if from.is_some() || Instant::now() >= until {
                return from;
            }
            std::thread::sleep(POLL);
        }
    }
}

fn prefix(service: Service) -> &'static str {
    match service {
        Service::Radarr => "radarr",
        Service::Sonarr => "sonarr",
    }
}

/// What the kept file says (nothing when there is none, or it is unreadable: the entries
/// are then made again at the user's word).
pub(crate) fn load(path: &Path) -> HookData {
    let (s, warning) = store::load(path);
    if let Some(w) = warning {
        log!("hooks: the kept file: {w}");
    }
    let hex = |v: Option<&str>, n: usize| {
        v.filter(|v| v.len() == n && v.bytes().all(|b| b.is_ascii_hexdigit()))
            .map(str::to_string)
    };
    let mut data = HookData {
        box_id: hex(s.get("box_id"), 32),
        ..HookData::default()
    };
    for service in [Service::Radarr, Service::Sonarr] {
        let p = prefix(service);
        let Some(secret) = hex(s.get(&format!("{p}.secret")), 64) else {
            continue;
        };
        data.apps.insert(
            service,
            AppHook {
                secret,
                entry: s
                    .get(&format!("{p}.entry"))
                    .and_then(|v| v.parse::<i64>().ok())
                    .filter(|id| *id > 0),
                sender: s
                    .get(&format!("{p}.sender"))
                    .and_then(|v| v.parse::<IpAddr>().ok()),
                url: s.get(&format!("{p}.url")).unwrap_or_default().to_string(),
                unconfirmed: s.get(&format!("{p}.unconfirmed")) == Some("1"),
            },
        );
    }
    data
}

/// The kept file written (the box's id and the instances' entries).
pub(crate) fn save(path: &Path, data: &HookData) -> io::Result<()> {
    let mut s = Store::new();
    if let Some(id) = &data.box_id {
        s.set("box_id", id);
    }
    for service in [Service::Radarr, Service::Sonarr] {
        let Some(a) = data.apps.get(&service) else {
            continue;
        };
        let p = prefix(service);
        s.set(&format!("{p}.secret"), &a.secret);
        if let Some(e) = a.entry {
            s.set(&format!("{p}.entry"), &e.to_string());
        }
        if let Some(ip) = a.sender {
            s.set(&format!("{p}.sender"), &ip.to_string());
        }
        s.set(&format!("{p}.url"), &a.url);
        if a.unconfirmed {
            s.set(&format!("{p}.unconfirmed"), "1");
        }
    }
    store::save_with_mode(path, s.to_text().as_bytes(), HOOKS_MODE)
}

/// `n` random bytes from the kernel, in hex.
pub(crate) fn random_hex(n: usize) -> io::Result<String> {
    let mut bytes = vec![0u8; n];
    std::fs::File::open("/dev/urandom")?.read_exact(&mut bytes)?;
    Ok(bytes.iter().map(|b| format!("{b:02x}")).collect())
}

/// The listener's thread; stopped and joined when dropped.
pub(crate) struct Listener {
    stop: Arc<AtomicBool>,
    /// Wakes the thread to look at `stop`.
    bell: Waker,
    thread: Option<JoinHandle<()>>,
    port: u16,
}

impl Listener {
    /// Listening on the first of `cfg.listen` that can be had.
    pub(crate) fn start(
        cfg: &HookConfig,
        hooks: Arc<Hooks>,
        arr: Arc<ArrShared>,
    ) -> io::Result<Listener> {
        let mut last = io::Error::new(io::ErrorKind::AddrNotAvailable, "no address to listen on");
        let mut bound = None;
        for addr in &cfg.listen {
            match TcpListener::bind(addr) {
                Ok(l) => {
                    bound = Some(l);
                    break;
                }
                Err(e) => last = e,
            }
        }
        let listener = bound.ok_or(last)?;
        listener.set_nonblocking(true)?;
        let port = listener.local_addr()?.port();
        let stop = Arc::new(AtomicBool::new(false));
        let st = stop.clone();
        let (end, bell) = wake::pipe()?;
        let per_request = cfg.per_request;
        let private = cfg.private;
        let thread = crate::threads::spawn("library-hook", move || {
            let mut refused = Refusals::default();
            loop {
                // asleep until a connection, the end, or refusals due to be said
                let woken =
                    tern_input::wait_readable(&[listener.as_fd(), end.as_fd()], refused.due());
                if st.load(Ordering::SeqCst) {
                    break;
                }
                let call = match woken {
                    Ok(ready) => ready.first() == Some(&true),
                    Err(_) => {
                        std::thread::sleep(POLL);
                        false
                    }
                };
                if !call {
                    refused.say();
                    continue;
                }
                match listener.accept() {
                    Ok((mut s, peer)) if !private(peer.ip().to_canonical()) => {
                        // refused as it connects: nothing read
                        let _ = s.set_nonblocking(false);
                        let _ = s.set_write_timeout(Some(per_request));
                        answer(&mut s, "403 Forbidden");
                        refused.count(Served::Outside);
                    }
                    Ok((s, peer)) => {
                        let why = serve(s, peer, &hooks, &arr, per_request);
                        refused.count(why);
                    }
                    // gone again before it was taken
                    Err(e) if e.kind() == io::ErrorKind::WouldBlock => {}
                    Err(_) => std::thread::sleep(POLL),
                }
                refused.say();
            }
        })?;
        Ok(Listener {
            stop,
            bell,
            thread: Some(thread),
            port,
        })
    }

    pub(crate) fn port(&self) -> u16 {
        self.port
    }
}

impl Drop for Listener {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::SeqCst);
        self.bell.wake();
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
    }
}

/// How a call ended.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(crate) enum Served {
    Accepted,
    /// Not a `POST` to a marker's path (404), or no such entry.
    NotFound,
    /// Wrong or no credentials.
    Unauthorised,
    /// The right credentials, from another address than the `Test`'s.
    WrongSender,
    TooLarge,
    /// Unreadable head, no length, or a body that isn't JSON.
    Malformed,
    /// Too slow, or gone.
    Dropped,
    /// From outside the private ranges.
    Outside,
    /// Another host than the box's own address and port in `Host`.
    OtherHost,
}

/// The refusals counted, said at most once a minute ([`REFUSALS_EVERY`]).
#[derive(Default)]
struct Refusals {
    counts: HashMap<Served, u32>,
    said: Option<Instant>,
}

impl Refusals {
    fn count(&mut self, s: Served) {
        if s != Served::Accepted {
            *self.counts.entry(s).or_default() += 1;
        }
    }

    /// How long until what is counted may be said; none: nothing is counted.
    fn due(&self) -> Option<Duration> {
        if self.counts.is_empty() {
            return None;
        }
        Some(self.said.map_or(Duration::ZERO, |t| {
            REFUSALS_EVERY.saturating_sub(t.elapsed())
        }))
    }

    fn say(&mut self) {
        if self.due() != Some(Duration::ZERO) {
            return;
        }
        let mut parts: Vec<String> = self
            .counts
            .drain()
            .map(|(k, n)| format!("{k:?} {n}"))
            .collect();
        parts.sort();
        log!("hooks: calls refused: {}", parts.join(", "));
        self.said = Some(Instant::now());
    }
}

/// The answer's status line, no body.
fn answer(s: &mut TcpStream, status: &str) {
    let _ = s.write_all(
        format!("HTTP/1.1 {status}\r\nContent-Length: 0\r\nConnection: close\r\n\r\n").as_bytes(),
    );
    let _ = s.flush();
}

/// Reads into `buf` until `done` says how much is needed and that much came, by `deadline`.
fn read_until(
    s: &mut TcpStream,
    buf: &mut Vec<u8>,
    deadline: Instant,
    limit: usize,
    mut done: impl FnMut(&[u8]) -> bool,
) -> Result<(), Served> {
    let mut chunk = [0u8; 8192];
    while !done(buf) {
        let left = deadline.saturating_duration_since(Instant::now());
        if left.is_zero() {
            return Err(Served::Dropped);
        }
        s.set_read_timeout(Some(left))
            .map_err(|_| Served::Dropped)?;
        match s.read(&mut chunk) {
            Ok(0) => return Err(Served::Dropped),
            Ok(n) => {
                buf.extend_from_slice(&chunk[..n]);
                if buf.len() > limit {
                    return Err(Served::TooLarge);
                }
            }
            Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
            Err(_) => return Err(Served::Dropped),
        }
    }
    Ok(())
}

/// One call, answered (the module's comment).
fn serve(
    mut s: TcpStream,
    peer: SocketAddr,
    hooks: &Hooks,
    arr: &ArrShared,
    per_request: Duration,
) -> Served {
    let deadline = Instant::now() + per_request;
    let _ = s.set_nonblocking(false);
    let _ = s.set_write_timeout(Some(per_request));
    let why = match s.local_addr() {
        Ok(local) => handle(
            &mut s,
            peer.ip().to_canonical(),
            local,
            hooks,
            arr,
            deadline,
        ),
        Err(_) => Served::Dropped,
    };
    match why {
        Served::Accepted => answer(&mut s, "200 OK"),
        Served::NotFound => answer(&mut s, "404 Not Found"),
        Served::Unauthorised | Served::WrongSender => answer(&mut s, "401 Unauthorized"),
        Served::TooLarge => answer(&mut s, "413 Content Too Large"),
        Served::Malformed | Served::OtherHost => answer(&mut s, "400 Bad Request"),
        Served::Outside => answer(&mut s, "403 Forbidden"),
        Served::Dropped => {}
    }
    why
}

/// Where the head ends (after its blank line).
fn head_end(buf: &[u8]) -> Option<usize> {
    buf.windows(4).position(|w| w == b"\r\n\r\n").map(|i| i + 4)
}

fn handle(
    s: &mut TcpStream,
    peer: IpAddr,
    local: SocketAddr,
    hooks: &Hooks,
    arr: &ArrShared,
    deadline: Instant,
) -> Served {
    let mut buf = Vec::new();
    // the head's own length limited (what came with it of the body doesn't count)
    match read_until(s, &mut buf, deadline, MAX_HEAD + MAX_BODY, |b| {
        head_end(b).is_some() || b.len() > MAX_HEAD
    }) {
        Ok(()) => {}
        Err(Served::TooLarge) => return Served::Malformed,
        Err(e) => return e,
    }
    let Some(end) = head_end(&buf).filter(|&end| end <= MAX_HEAD) else {
        return Served::Malformed;
    };
    let Ok(head) = std::str::from_utf8(&buf[..end]) else {
        return Served::Malformed;
    };
    let mut lines = head.split("\r\n");
    let mut first = lines.next().unwrap_or_default().split(' ');
    let (method, target, version) = (
        first.next().unwrap_or_default(),
        first.next().unwrap_or_default(),
        first.next().unwrap_or_default(),
    );
    let mut length = None;
    let mut auth = None;
    let mut chunked = false;
    let mut host = None;
    let mut hosts = 0;
    for line in lines {
        let Some((k, v)) = line.split_once(':') else {
            continue;
        };
        let v = v.trim();
        match k.trim().to_ascii_lowercase().as_str() {
            "content-length" => length = Some(v.parse::<usize>().map_err(|_| ())),
            "authorization" => auth = Some(v.to_string()),
            "transfer-encoding" => chunked = true,
            "host" => {
                hosts += 1;
                host = Some(v);
            }
            _ => {}
        }
    }
    if hosts > 1 || !crate::host_header::host_ok(host, version == "HTTP/1.0", local) {
        return Served::OtherHost;
    }
    // the path: a marker's, of an entry the box has or awaits
    let (service, secrets) = {
        let d = hooks.lock();
        let Some(box_id) = d.box_id.as_deref() else {
            return Served::NotFound;
        };
        let service = [Service::Radarr, Service::Sonarr]
            .into_iter()
            .find(|sv| target == tern_library::arr::hook::marker(box_id, *sv));
        let Some(service) = service.filter(|_| method == "POST") else {
            return Served::NotFound;
        };
        let kept = d.apps.get(&service).filter(|a| a.entry.is_some());
        let pending = d.pending.as_ref().filter(|p| p.service == service);
        if kept.is_none() && pending.is_none() {
            return Served::NotFound;
        }
        (
            service,
            (
                kept.map(|a| (a.secret.clone(), a.sender)),
                pending.map(|p| p.secret.clone()),
            ),
        )
    };
    // the credentials: the entry's, or the install's awaited
    let given = auth.as_deref().unwrap_or_default();
    let matches = |secret: &str| same_bytes(given.as_bytes(), basic(secret).as_bytes());
    let by_pending = secrets.1.as_deref().is_some_and(matches);
    let by_kept = secrets.0.as_ref().is_some_and(|(sec, _)| matches(sec));
    if !by_pending && !by_kept {
        return Served::Unauthorised;
    }
    if !by_pending {
        let sender = secrets.0.as_ref().and_then(|(_, sender)| *sender);
        if sender != Some(peer) {
            hooks.lock().wrong_sender.insert(service);
            return Served::WrongSender;
        }
    }
    let length = match (length, chunked) {
        (Some(Ok(n)), false) => n,
        _ => return Served::Malformed,
    };
    if length > MAX_BODY {
        return Served::TooLarge;
    }
    let need = end + length;
    if let Err(e) = read_until(s, &mut buf, deadline, end + MAX_BODY, |b| b.len() >= need) {
        return e;
    }
    let Ok(payload) = json::parse(&buf[end..need]) else {
        return Served::Malformed;
    };
    if payload.get("eventType").and_then(json::Value::as_str) == Some("Test") {
        if by_pending
            && let Some(p) = hooks.lock().pending.as_mut()
            && p.service == service
        {
            p.from = Some(peer);
        }
        return Served::Accepted;
    }
    if let Some(e) = from_webhook(service, &payload) {
        arr.heard(service, e);
    }
    Served::Accepted
}

/// `Basic` credentials for the entry's user and `secret`.
pub(crate) fn basic(secret: &str) -> String {
    format!(
        "Basic {}",
        base64(format!("{USERNAME}:{secret}").as_bytes())
    )
}

/// Whether `a` and `b` are the same, in a time that doesn't tell where they differ.
fn same_bytes(a: &[u8], b: &[u8]) -> bool {
    let mut diff = u8::from(a.len() != b.len());
    for (i, y) in b.iter().enumerate() {
        diff |= a.get(i).copied().unwrap_or(!*y) ^ y;
    }
    diff == 0
}

/// Standard base64, padded.
fn base64(bytes: &[u8]) -> String {
    const ABC: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::new();
    for chunk in bytes.chunks(3) {
        let b = [
            chunk[0],
            chunk.get(1).copied().unwrap_or(0),
            chunk.get(2).copied().unwrap_or(0),
        ];
        let n = (u32::from(b[0]) << 16) | (u32::from(b[1]) << 8) | u32::from(b[2]);
        for i in 0..4 {
            if i <= chunk.len() {
                out.push(char::from(ABC[((n >> (18 - 6 * i)) & 63) as usize]));
            } else {
                out.push('=');
            }
        }
    }
    out
}

/// `Basic` credentials for `user` and `password` (a test's caller).
#[cfg(test)]
pub(crate) fn basic_for(user: &str, password: &str) -> String {
    format!("Basic {}", base64(format!("{user}:{password}").as_bytes()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn base64_and_comparison() {
        for (raw, want) in [
            ("", ""),
            ("f", "Zg=="),
            ("fo", "Zm8="),
            ("foo", "Zm9v"),
            ("foob", "Zm9vYg=="),
            ("tern:secret", "dGVybjpzZWNyZXQ="),
        ] {
            assert_eq!(base64(raw.as_bytes()), want, "{raw}");
        }
        assert!(same_bytes(b"abc", b"abc"));
        assert!(!same_bytes(b"abc", b"abd"));
        assert!(!same_bytes(b"ab", b"abc"));
        assert!(!same_bytes(b"abcd", b"abc"));
        assert!(!same_bytes(b"", b"a"));
    }

    /// Nothing counted is never due; the first refusal at once; the next once the minute
    /// since has passed, and then they are said and nothing is left.
    #[test]
    fn refusals_are_due_a_minute_after_the_last_were_said() {
        let mut r = Refusals::default();
        assert_eq!(r.due(), None);
        r.count(Served::Accepted);
        assert_eq!(r.due(), None, "not a refusal");
        r.count(Served::NotFound);
        assert_eq!(r.due(), Some(Duration::ZERO));
        r.say();
        assert_eq!(r.due(), None);
        r.count(Served::NotFound);
        r.say();
        let left = r.due().expect("counted");
        assert!(left > Duration::from_secs(50) && left <= REFUSALS_EVERY);
        r.said = Instant::now().checked_sub(REFUSALS_EVERY);
        assert_eq!(r.due(), Some(Duration::ZERO));
        r.say();
        assert_eq!(r.due(), None);
    }

    /// A `GET` of no entry's path on `port`: refused `404`.
    fn refused_call(port: u16) {
        let mut s = TcpStream::connect(("127.0.0.1", port)).expect("connected");
        s.write_all(format!("GET / HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\n\r\n").as_bytes())
            .expect("asked");
        let mut out = String::new();
        s.read_to_string(&mut out).expect("answered");
        assert!(out.starts_with("HTTP/1.1 404 "), "{out}");
    }

    /// With nobody calling, the listener sleeps until a call comes (it looked every 25 ms
    /// before: 80 times in 2 s), refusals waiting to be said or not; a call is answered at
    /// once, and the end too.
    #[test]
    fn the_listener_sleeps_until_a_call_or_the_end() {
        use crate::threads::probe;
        let cfg = HookConfig {
            listen: vec![SocketAddr::from(([127, 0, 0, 1], 0))],
            state: PathBuf::new(),
            hostname: Arc::new(String::new),
            private: |_| true,
            per_request: Duration::from_secs(2),
        };
        let l = Listener::start(&cfg, Arc::default(), Arc::default()).expect("listening");
        let id = probe::id_of("library-hook");
        for refused in 0..2 {
            // the first refusal is said at once, the second waits its minute
            for _ in 0..2 * refused {
                refused_call(l.port());
            }
            std::thread::sleep(Duration::from_millis(100));
            let before = probe::sleeps(id);
            std::thread::sleep(Duration::from_secs(2));
            let idle = probe::sleeps(id) - before;
            eprintln!(
                "library-hook: {idle} wake-ups in 2 s, {} refused",
                2 * refused
            );
            assert!(idle <= 1, "{idle} wake-ups while idle");
        }
        let t0 = Instant::now();
        refused_call(l.port());
        eprintln!("library-hook: a call answered in {:?}", t0.elapsed());
        assert!(t0.elapsed() < Duration::from_millis(500));
        let t0 = Instant::now();
        drop(l);
        eprintln!("library-hook: stopped in {:?}", t0.elapsed());
        assert!(t0.elapsed() < Duration::from_millis(500));
    }

    #[test]
    fn the_kept_file_is_read_back_and_strange_values_skipped() {
        let dir = std::env::temp_dir().join(format!("tern-hooks-{}", std::process::id()));
        let path = dir.join("arr-hooks.conf");
        let mut d = HookData {
            box_id: Some("00112233445566778899aabbccddeeff".into()),
            ..HookData::default()
        };
        d.apps.insert(
            Service::Sonarr,
            AppHook {
                secret: "ab".repeat(32),
                entry: Some(4),
                sender: "fd00::9".parse().ok(),
                url: "http://[fd00::2]:8376/tern/x/sonarr".into(),
                unconfirmed: true,
            },
        );
        save(&path, &d).expect("saved");
        let back = load(&path);
        assert_eq!(back.box_id, d.box_id);
        assert_eq!(back.apps, d.apps);
        assert!(!back.wanted_any_pending());
        // a short secret, an id not hex: not taken
        std::fs::write(&path, "box_id=xyz\nradarr.secret=abc\nradarr.entry=7\n").expect("written");
        let back = load(&path);
        assert_eq!(back.box_id, None);
        assert!(back.apps.is_empty());
        let _ = std::fs::remove_dir_all(&dir);
    }
}
