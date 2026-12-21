// SPDX-License-Identifier: MIT
// Copyright (C) 2026-present Tern (https://github.com/roycomp/tern)

//! The setup page's server (docs/decisions/0017-phone-setup-first-boot-and-ssh.md, point 1):
//! as small as it can be, and there only during a setup session a UI started
//! (`tern_api::setup::SetupRequest::Start`, the loop's `Shell::setup_request`; nothing else
//! makes a [`Session`]). Apart from Radarr's and Sonarr's listener (ADR-0016, port 8376),
//! which it shares nothing with.
//!
//! **Its life.** A session binds [`SETUP_PORT`] (every address of the box; the first of
//! [`SetupConfig::listen`] that can be had) and starts one thread, `setup-page`; ending it
//! ([`Session::stop`]: a UI's `End`, its time up, [`WRONG_CODES`], a failure) drops the
//! socket at once (the port is closed then) and tells the thread to end, which it does
//! after the request under way (a check takes 20 s at most); the loop joins it once it has
//! (never waiting for it). Nothing of it exists between sessions.
//!
//! **What it answers.** One connection at a time, read within [`PER_REQUEST`], answered
//! HTTP/1.0 style and closed (no keep-alive). Only from a private address ([`private`]: IPv4
//! RFC 1918, IPv6 ULA and link-local; anything else `403`, no body). Only for the box's own
//! address and port as `Host` (none in HTTP/1.0; else `400`: [`crate::host_header`], against
//! DNS rebinding). Only `/setup` (`404`
//! else), `GET` (the page) and `POST` (a section's form, `application/x-www-form-urlencoded`,
//! at most [`MAX_BODY`]: `413` past it, `411` without a length, `415` another type; `405`
//! for another method). Every request carries the code (a `GET`'s query, a `POST`'s
//! field): none gives the code's form; a wrong one counts, and [`WRONG_CODES`] of them end
//! the session. Every answer says `Cache-Control: no-store`, a policy that lets nothing load
//! from anywhere (`default-src 'none'`, its style inline, forms posted to itself only) and
//! `Referrer-Policy: no-referrer` (the code is in the address).
//!
//! **Saving.** A section's form becomes what a UI would ask, carried out by the loop
//! ([`SetupNote::Call`]: the settings' keeper, the sources' keeper, so the store, the files,
//! the library's and the requests' threads follow as for a UI's change), or SSH's helper
//! ([`crate::ssh::SshGate`]); then checked here, off the loop: TMDB's key by TMDB's
//! answer to it, Radarr's and Sonarr's by their status (`tern_library::arr::status`, the
//! call `ArrStatus` makes). The outcome goes to the UI ([`SetupNote::Tell`]:
//! `SetupEvent::Section`, never a value) and onto the page. The thread never waits on the
//! loop for long ([`LOOP_ANSWER`]) and never blocks the loop: its notes are dropped when the
//! loop's queue is full (the page says the box is busy).
//!
//! **Secrets.** No key or password is written into the page, a log line or an event; a
//! request's bytes and its fields are zeroed once used (`crate::ssh::Wiped`, [`page::Form`]).
//! The journal gets the session's start (the port, not the address or the code), its end
//! and why, each section saved and how, and refusals counted by kind.

pub(crate) mod page;

use std::io::{self, Read, Write};
use std::net::{
    IpAddr, Ipv4Addr, Ipv6Addr, Shutdown, SocketAddr, TcpListener, TcpStream, UdpSocket,
};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::mpsc::{self, RecvTimeoutError, SyncSender};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use tern_api::settings::{Refusal, Value};
use tern_api::setup::{
    CODE_DIGITS, CheckFailure, EndReason, QrMatrix, SETUP_PORT, Section, SectionRefusal,
    SectionResult, SetupError, SetupEvent, SetupSession, SshError, WRONG_CODES,
};
use tern_api::sources::{
    SecretText, SourceDraft, SourceInfo, SourceKind, SourceName, SourcesError, SourcesId,
    SourcesRequest,
};
use tern_core::prefs::{ArrInstance, ArrPrefs};
use tern_library::arr::{self, Service, Status};

use crate::library::MakeTransport;
use crate::library::arr::MakeArr;
use crate::ssh::{SshGate, Wiped};
use page::{Form, PageData};

macro_rules! log {
    ($($arg:tt)*) => { eprintln!("tern-shell: {}", format!($($arg)*)) };
}

/// A request's time at most, from its connection to its last byte.
pub(crate) const PER_REQUEST: Duration = Duration::from_secs(10);
/// A form's body at most.
pub(crate) const MAX_BODY: usize = 64 * 1024;
/// A request's head at most.
const MAX_HEAD: usize = 8 * 1024;
/// How often the thread looks for a connection or its end.
const POLL: Duration = Duration::from_millis(50);
/// How long the thread waits for the loop's answer.
const LOOP_ANSWER: Duration = Duration::from_secs(5);
/// Accept failures in a row that end the session.
const ACCEPT_FAILURES: u32 = 20;
/// The settings' and the sources' ids the page asks under: counted down from the top (a UI's
/// count up from 1).
pub(crate) const IDS_FROM: u64 = u64::MAX;

/// How sessions are made.
#[derive(Clone)]
pub(crate) struct SetupConfig {
    /// Where to listen, the first that can be had ([`SETUP_PORT`] on every address of the
    /// box; `127.0.0.1:0` in tests).
    pub(crate) listen: Vec<SocketAddr>,
    /// Whether a sender may use the page ([`private`] on the box).
    pub(crate) private: fn(IpAddr) -> bool,
    /// The box's address on the LAN, for the page's URL ([`box_address`] on the box).
    pub(crate) address: Arc<dyn Fn() -> Option<IpAddr> + Send + Sync>,
    /// Random numbers for the code (the kernel's on the box).
    pub(crate) random: Arc<dyn Fn() -> io::Result<u32> + Send + Sync>,
    /// A session's time ([`tern_api::setup::SESSION_FOR`]).
    pub(crate) session_for: Duration,
    /// A request's time ([`PER_REQUEST`]).
    pub(crate) per_request: Duration,
    /// HTTPS to TMDB, for its key's check (none: not checked).
    pub(crate) tmdb: Option<MakeTransport>,
    /// HTTP to Radarr and Sonarr, for their check (none: not checked).
    pub(crate) arr: Option<MakeArr>,
    /// Sessions made so far (each binds once): the tests count them.
    pub(crate) made: Arc<AtomicUsize>,
}

impl SetupConfig {
    pub(crate) fn on_the_box() -> SetupConfig {
        SetupConfig {
            listen: vec![
                SocketAddr::from((Ipv6Addr::UNSPECIFIED, SETUP_PORT)),
                SocketAddr::from((Ipv4Addr::UNSPECIFIED, SETUP_PORT)),
            ],
            private,
            address: Arc::new(box_address),
            random: Arc::new(kernel_random),
            session_for: tern_api::setup::SESSION_FOR,
            per_request: PER_REQUEST,
            tmdb: Some(Arc::new(|| {
                tern_library::tmdb::box_transport(std::path::Path::new(tern_library::tmdb::CA_FILE))
            })),
            arr: Some(crate::library::arr::box_arr()),
            made: Arc::new(AtomicUsize::new(0)),
        }
    }
}

/// Whether `ip` may use the page: IPv4 RFC 1918, IPv6 unique local (`fc00::/7`) and
/// link-local (`fe80::/10`).
pub(crate) fn private(ip: IpAddr) -> bool {
    match ip.to_canonical() {
        IpAddr::V4(v4) => v4.is_private(),
        IpAddr::V6(v6) => {
            let first = v6.segments()[0];
            (first & 0xfe00) == 0xfc00 || (first & 0xffc0) == 0xfe80
        }
    }
}

/// Four random bytes from the kernel.
fn kernel_random() -> io::Result<u32> {
    let mut b = [0u8; 4];
    std::fs::File::open("/dev/urandom")?.read_exact(&mut b)?;
    Ok(u32::from_ne_bytes(b))
}

/// The box's private address for a phone on the LAN: the one its route out takes (a UDP
/// socket "connected" to a documentation address: nothing is sent), else a private IPv4
/// address the kernel has as local (`/proc/net/fib_trie`), else a unique local IPv6 one
/// (`/proc/net/if_inet6`).
pub(crate) fn box_address() -> Option<IpAddr> {
    let routed = UdpSocket::bind((Ipv4Addr::UNSPECIFIED, 0))
        .and_then(|s| {
            s.connect((Ipv4Addr::new(192, 0, 2, 1), 9))?;
            s.local_addr()
        })
        .ok()
        .map(|a| a.ip())
        .filter(|ip| private(*ip) && !ip.is_unspecified());
    routed
        .or_else(|| {
            let text = std::fs::read_to_string("/proc/net/fib_trie").ok()?;
            fib_locals(&text)
                .into_iter()
                .find(|a| a.is_private())
                .map(IpAddr::V4)
        })
        .or_else(|| {
            let text = std::fs::read_to_string("/proc/net/if_inet6").ok()?;
            inet6_ula(&text).map(IpAddr::V6)
        })
}

/// The local IPv4 addresses in `/proc/net/fib_trie`'s text (a `|-- <address>` line followed
/// by `/32 host LOCAL`).
pub(crate) fn fib_locals(text: &str) -> Vec<Ipv4Addr> {
    let mut out = Vec::new();
    let mut last: Option<Ipv4Addr> = None;
    for line in text.lines() {
        let line = line.trim();
        if let Some(a) = line.strip_prefix("|-- ") {
            last = a.trim().parse().ok();
        } else if line.starts_with("/32 host LOCAL")
            && let Some(a) = last
            && !out.contains(&a)
        {
            out.push(a);
        }
    }
    out
}

/// The first unique local address in `/proc/net/if_inet6`'s text.
pub(crate) fn inet6_ula(text: &str) -> Option<Ipv6Addr> {
    text.lines().find_map(|line| {
        let hex = line.split_whitespace().next()?;
        let n = u128::from_str_radix(hex, 16)
            .ok()
            .filter(|_| hex.len() == 32)?;
        let a = Ipv6Addr::from(n);
        ((a.segments()[0] & 0xfe00) == 0xfc00).then_some(a)
    })
}

/// A new code: [`CODE_DIGITS`] digits, uniform.
fn make_code(random: &dyn Fn() -> io::Result<u32>) -> io::Result<String> {
    const RANGE: u32 = 1_000_000;
    const LIMIT: u32 = u32::MAX - u32::MAX % RANGE;
    for _ in 0..16 {
        let r = random()?;
        if r < LIMIT {
            return Ok(format!("{:0width$}", r % RANGE, width = CODE_DIGITS));
        }
    }
    Err(io::Error::other("no random number in range"))
}

/// The page's URL with the code.
pub(crate) fn url(ip: IpAddr, port: u16, code: &str) -> String {
    let host = match ip.to_canonical() {
        IpAddr::V4(v4) => v4.to_string(),
        IpAddr::V6(v6) => format!("[{v6}]"),
    };
    format!("http://{host}:{port}/setup?code={code}")
}

/// What the server asks of the loop.
pub(crate) enum Call {
    /// The page's data.
    View,
    /// Settings set, in order (the first refusal stops them).
    Settings(Vec<(&'static str, Value)>),
    /// A sources request.
    Sources(SourcesRequest),
}

/// The loop's answer.
pub(crate) enum Reply {
    View(PageData),
    /// The settings done (or the first refusal), and Radarr's and Sonarr's settings now (for
    /// their check).
    Settings {
        done: Result<(), Refusal>,
        arr: Box<ArrPrefs>,
    },
    Sources(Result<Vec<SourceInfo>, SourcesError>),
    /// The session asked for is no longer the loop's.
    Stale,
}

/// News of a session for the loop.
pub(crate) enum SetupNote {
    /// The page needs the loop: answered on `reply`.
    Call {
        serial: u64,
        call: Call,
        reply: SyncSender<Reply>,
    },
    /// For the UI.
    Tell { serial: u64, event: SetupEvent },
    /// The server ended the session.
    End { serial: u64, reason: EndReason },
    /// An SSH request's answer (`crate::ssh::SshWorker`).
    Ssh(SetupEvent),
}

/// How the server gives the loop its notes: false when the loop's queue had no room.
pub(crate) type Post = Arc<dyn Fn(SetupNote) -> bool + Send + Sync>;

struct Shared {
    stop: AtomicBool,
    /// The socket, dropped at the session's end (by the loop's [`Session::stop`], or by the
    /// thread as it ends).
    listener: Mutex<Option<TcpListener>>,
    /// Why the thread ended the session itself, for the loop should its note be dropped
    /// ([`Session::ended_itself`]).
    ended: Mutex<Option<EndReason>>,
}

/// An open session: its server's thread and socket.
pub(crate) struct Session {
    pub(crate) serial: u64,
    /// When it ends (the loop's clock).
    pub(crate) ends_at: Duration,
    pub(crate) port: u16,
    shared: Arc<Shared>,
    thread: Option<JoinHandle<()>>,
}

impl Session {
    /// A new session at `now` (the loop's clock): its socket bound, its code made, its thread
    /// started; what a UI is told of it. Only the loop's `Shell::setup_request` calls this.
    pub(crate) fn start(
        cfg: &SetupConfig,
        serial: u64,
        now: Duration,
        post: Post,
        ssh: Option<Arc<SshGate>>,
    ) -> Result<(Session, SetupSession), SetupError> {
        let ip = (cfg.address)().ok_or(SetupError::NoAddress)?;
        let code = make_code(&*cfg.random).map_err(|e| {
            log!("setup: no random code ({e})");
            SetupError::Failed
        })?;
        let mut bound = None;
        for addr in &cfg.listen {
            match TcpListener::bind(addr) {
                Ok(l) => {
                    bound = Some(l);
                    break;
                }
                Err(e) => log!("setup: can't listen on port {} ({e})", addr.port()),
            }
        }
        let listener = bound.ok_or(SetupError::Unavailable)?;
        let port = listener
            .set_nonblocking(true)
            .and_then(|()| listener.local_addr())
            .map_err(|_| SetupError::Unavailable)?
            .port();
        let url = url(ip, port, &code);
        let qr = tern_core::qr::encode(url.as_bytes()).map_err(|_| SetupError::Failed)?;
        let size = u16::try_from(qr.size()).map_err(|_| SetupError::Failed)?;
        let shared = Arc::new(Shared {
            stop: AtomicBool::new(false),
            listener: Mutex::new(Some(listener)),
            ended: Mutex::new(None),
        });
        let mut server = Server {
            serial,
            code: code.clone(),
            wrong: 0,
            cfg: cfg.clone(),
            post,
            ssh,
            shared: shared.clone(),
            until: Instant::now() + cfg.session_for,
            ids: 0,
        };
        let thread = crate::threads::spawn("setup-page", move || server.run()).map_err(|e| {
            log!("setup: no thread for the page ({e})");
            SetupError::Failed
        })?;
        cfg.made.fetch_add(1, Ordering::SeqCst);
        log!(
            "setup: the page is open on port {port} for {} s",
            cfg.session_for.as_secs()
        );
        let session = SetupSession {
            url,
            code,
            qr: QrMatrix {
                size,
                modules: qr.into_modules(),
            },
            expires_in: cfg.session_for,
        };
        Ok((
            Session {
                serial,
                ends_at: now + cfg.session_for,
                port,
                shared,
                thread: Some(thread),
            },
            session,
        ))
    }

    /// The socket closed at once, the thread told to end (not waited for).
    pub(crate) fn stop(&self) {
        self.shared.stop.store(true, Ordering::SeqCst);
        if let Ok(mut l) = self.shared.listener.lock() {
            drop(l.take());
        }
    }

    /// Why the server ended the session itself (wrong codes, its socket failing), if it did:
    /// the loop ends it then even when the server's own note didn't get through.
    pub(crate) fn ended_itself(&self) -> Option<EndReason> {
        self.shared.ended.lock().ok().and_then(|e| *e)
    }

    /// Whether its thread has ended (joining it then doesn't wait).
    pub(crate) fn finished(&self) -> bool {
        self.thread.as_ref().is_none_or(JoinHandle::is_finished)
    }
}

impl Drop for Session {
    fn drop(&mut self) {
        self.stop();
        if let Some(t) = self.thread.take()
            && t.join().is_err()
        {
            log!("setup: the page's thread panicked");
        }
    }
}

/// Whether the server goes on after a request.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Flow {
    Go,
    End,
}

/// The server's thread.
struct Server {
    serial: u64,
    code: String,
    wrong: u32,
    cfg: SetupConfig,
    post: Post,
    ssh: Option<Arc<SshGate>>,
    shared: Arc<Shared>,
    /// The thread's own end, should the loop's never come.
    until: Instant,
    /// The ids asked under so far.
    ids: u64,
}

impl Drop for Server {
    fn drop(&mut self) {
        crate::ssh::wipe_string(&mut self.code);
    }
}

fn respond(s: &mut TcpStream, status: &str, body: &str) {
    let head = format!(
        "HTTP/1.0 {status}\r\n\
Content-Type: text/html; charset=utf-8\r\n\
Content-Length: {}\r\n\
Cache-Control: no-store\r\n\
Pragma: no-cache\r\n\
Content-Security-Policy: default-src 'none'; style-src 'unsafe-inline'; form-action 'self'; frame-ancestors 'none'\r\n\
Referrer-Policy: no-referrer\r\n\
X-Content-Type-Options: nosniff\r\n\
Connection: close\r\n\r\n",
        body.len()
    );
    let _ = s.write_all(head.as_bytes());
    let _ = s.write_all(body.as_bytes());
    let _ = s.flush();
}

/// Where a head ends (after its blank line).
fn head_end(buf: &[u8]) -> Option<usize> {
    buf.windows(4).position(|w| w == b"\r\n\r\n").map(|i| i + 4)
}

/// The same bytes, compared in a time that doesn't depend on where they differ.
fn same_bytes(a: &[u8], b: &[u8]) -> bool {
    a.len() == b.len() && a.iter().zip(b).fold(0u8, |acc, (x, y)| acc | (x ^ y)) == 0
}

/// A request's head, read.
struct Head {
    method: String,
    path: String,
    query: String,
    length: Option<usize>,
    form_type: bool,
    /// HTTP/1.0 (else 1.1 or later 1.x).
    http10: bool,
    /// The `Host` header's value; how many there were.
    host: Option<String>,
    hosts: usize,
}

fn parse_head(head: &[u8]) -> Option<Head> {
    let text = std::str::from_utf8(head).ok()?;
    let mut lines = text.split("\r\n");
    let mut first = lines.next()?.split(' ');
    let method = first.next()?.to_string();
    let target = first.next()?;
    let version = first.next()?;
    if !version.starts_with("HTTP/1.") {
        return None;
    }
    let (path, query) = target.split_once('?').unwrap_or((target, ""));
    let mut length = None;
    let mut form_type = false;
    let mut host = None;
    let mut hosts = 0;
    for line in lines {
        let Some((name, value)) = line.split_once(':') else {
            continue;
        };
        let value = value.trim();
        if name.eq_ignore_ascii_case("host") {
            hosts += 1;
            host = Some(value.to_string());
        } else if name.eq_ignore_ascii_case("content-length") {
            length = Some(value.parse().ok()?);
        } else if name.eq_ignore_ascii_case("content-type") {
            form_type = value.split(';').next().is_some_and(|t| {
                t.trim()
                    .eq_ignore_ascii_case("application/x-www-form-urlencoded")
            });
        }
    }
    Some(Head {
        method,
        path: path.to_string(),
        query: query.to_string(),
        length,
        form_type,
        http10: version == "HTTP/1.0",
        host,
        hosts,
    })
}

impl Server {
    fn run(&mut self) {
        let mut failures = 0;
        while !self.shared.stop.load(Ordering::SeqCst) && Instant::now() < self.until {
            let accepted = match self.shared.listener.lock() {
                Ok(l) => match l.as_ref() {
                    Some(l) => l.accept(),
                    None => break,
                },
                Err(_) => break,
            };
            match accepted {
                Ok((s, peer)) => {
                    failures = 0;
                    if self.serve(s, peer) == Flow::End {
                        break;
                    }
                }
                Err(e) if e.kind() == io::ErrorKind::WouldBlock => std::thread::sleep(POLL),
                Err(e) => {
                    failures += 1;
                    if failures >= ACCEPT_FAILURES {
                        log!("setup: the page's socket fails ({e}): the session ends");
                        self.end(EndReason::Failed);
                        break;
                    }
                    std::thread::sleep(POLL);
                }
            }
        }
        // the socket closed as the thread ends, whatever the loop heard
        if let Ok(mut l) = self.shared.listener.lock() {
            drop(l.take());
        }
    }

    /// The session ended by the server: the reason kept for the loop (should the note not
    /// get through, its queue full), then told.
    fn end(&self, reason: EndReason) {
        if let Ok(mut e) = self.shared.ended.lock() {
            *e = Some(reason);
        }
        (self.post)(SetupNote::End {
            serial: self.serial,
            reason,
        });
    }

    /// One connection, answered and closed.
    fn serve(&mut self, mut s: TcpStream, peer: SocketAddr) -> Flow {
        let deadline = Instant::now() + self.cfg.per_request;
        let _ = s.set_nonblocking(false);
        let _ = s.set_write_timeout(Some(self.cfg.per_request));
        let flow = if (self.cfg.private)(peer.ip().to_canonical()) {
            match s.local_addr() {
                Ok(local) => self.handle(&mut s, deadline, local),
                Err(_) => {
                    respond(&mut s, "400 Bad Request", "");
                    Flow::Go
                }
            }
        } else {
            log!("setup: a request from outside the LAN refused");
            respond(&mut s, "403 Forbidden", "");
            Flow::Go
        };
        let _ = s.shutdown(Shutdown::Both);
        flow
    }

    /// Reads into `buf` until `done`, by `deadline`, at most `limit` bytes; false: too slow,
    /// gone, or too large.
    fn read_until(
        s: &mut TcpStream,
        buf: &mut Vec<u8>,
        deadline: Instant,
        limit: usize,
        done: impl Fn(&[u8]) -> bool,
    ) -> Result<(), &'static str> {
        let mut chunk = [0u8; 4096];
        while !done(buf) {
            let left = deadline.saturating_duration_since(Instant::now());
            if left.is_zero() || s.set_read_timeout(Some(left)).is_err() {
                crate::ssh::wipe(&mut chunk);
                return Err("408 Request Timeout");
            }
            match s.read(&mut chunk) {
                Ok(0) => return Err("400 Bad Request"),
                Ok(n) => {
                    buf.extend_from_slice(&chunk[..n]);
                    if buf.len() > limit {
                        crate::ssh::wipe(&mut chunk);
                        return Err("413 Content Too Large");
                    }
                }
                Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
                Err(_) => return Err("408 Request Timeout"),
            }
        }
        crate::ssh::wipe(&mut chunk);
        Ok(())
    }

    fn handle(&mut self, s: &mut TcpStream, deadline: Instant, local: SocketAddr) -> Flow {
        let mut buf = Wiped::default();
        let at = match Self::read_until(s, &mut buf.0, deadline, MAX_HEAD + MAX_BODY, |b| {
            head_end(b).is_some() || b.len() > MAX_HEAD
        }) {
            Ok(()) => head_end(&buf.0),
            Err(status) => {
                respond(s, status, "");
                return Flow::Go;
            }
        };
        let Some(at) = at.filter(|&at| at <= MAX_HEAD) else {
            respond(s, "431 Request Header Fields Too Large", "");
            return Flow::Go;
        };
        let Some(head) = parse_head(&buf.0[..at]) else {
            respond(s, "400 Bad Request", "");
            return Flow::Go;
        };
        if head.hosts > 1 || !crate::host_header::host_ok(head.host.as_deref(), head.http10, local)
        {
            log!("setup: a request for another host refused");
            respond(s, "400 Bad Request", "");
            return Flow::Go;
        }
        if head.path != "/setup" {
            respond(s, "404 Not Found", "");
            return Flow::Go;
        }
        match head.method.as_str() {
            "GET" => {
                let Some(query) = Form::parse(head.query.as_bytes()) else {
                    respond(s, "400 Bad Request", "");
                    return Flow::Go;
                };
                if let Err(flow) = self.code(s, query.get("code")) {
                    return flow;
                }
                self.page(s, "");
                Flow::Go
            }
            "POST" => {
                let Some(length) = head.length else {
                    respond(s, "411 Length Required", "");
                    return Flow::Go;
                };
                if length > MAX_BODY {
                    log!("setup: a form too large refused");
                    respond(s, "413 Content Too Large", "");
                    return Flow::Go;
                }
                if !head.form_type {
                    respond(s, "415 Unsupported Media Type", "");
                    return Flow::Go;
                }
                if let Err(status) = Self::read_until(s, &mut buf.0, deadline, at + length, |b| {
                    b.len() >= at + length
                }) {
                    respond(s, status, "");
                    return Flow::Go;
                }
                let Some(form) = Form::parse(&buf.0[at..at + length]) else {
                    respond(s, "400 Bad Request", "");
                    return Flow::Go;
                };
                drop(buf);
                if let Err(flow) = self.code(s, form.get("code")) {
                    return flow;
                }
                self.save(s, &form);
                Flow::Go
            }
            _ => {
                respond(s, "405 Method Not Allowed", "");
                Flow::Go
            }
        }
    }

    /// The code given checked: none asks for it; a wrong one counts.
    fn code(&mut self, s: &mut TcpStream, given: Option<&str>) -> Result<(), Flow> {
        let given = given.unwrap_or("").trim();
        if given.is_empty() {
            respond(s, "200 OK", &page::code_page(false));
            return Err(Flow::Go);
        }
        if same_bytes(given.as_bytes(), self.code.as_bytes()) {
            return Ok(());
        }
        self.wrong += 1;
        if self.wrong >= WRONG_CODES {
            log!("setup: {WRONG_CODES} wrong codes: the session ends");
            respond(s, "403 Forbidden", &page::ended_page());
            self.end(EndReason::WrongCodes);
            return Err(Flow::End);
        }
        log!("setup: a wrong code ({} of {WRONG_CODES})", self.wrong);
        respond(s, "403 Forbidden", &page::code_page(true));
        Err(Flow::Go)
    }

    /// Asks the loop, waiting [`LOOP_ANSWER`] at most (less once the session ends).
    fn call(&self, call: Call) -> Option<Reply> {
        let (tx, rx) = mpsc::sync_channel(1);
        if !(self.post)(SetupNote::Call {
            serial: self.serial,
            call,
            reply: tx,
        }) {
            return None;
        }
        let end = Instant::now() + LOOP_ANSWER;
        loop {
            match rx.recv_timeout(POLL) {
                Ok(Reply::Stale) => return None,
                Ok(r) => return Some(r),
                Err(RecvTimeoutError::Timeout)
                    if Instant::now() < end && !self.shared.stop.load(Ordering::SeqCst) => {}
                Err(_) => return None,
            }
        }
    }

    /// The page, with `notice` at its top.
    fn page(&self, s: &mut TcpStream, notice: &str) {
        let Some(Reply::View(mut data)) = self.call(Call::View) else {
            respond(
                s,
                "503 Service Unavailable",
                &format!("{}<p>The box is busy: try again.</p>", notice),
            );
            return;
        };
        data.ssh = self.ssh.as_ref().and_then(|g| g.status().ok());
        respond(s, "200 OK", &page::page(&data, &self.code, notice));
    }

    fn next_id(&mut self) -> u64 {
        self.ids += 1;
        IDS_FROM - self.ids
    }

    /// A section's form saved and checked, its outcome told and shown.
    fn save(&mut self, s: &mut TcpStream, form: &Form) {
        let section = match form.get("section") {
            Some("sources") => Section::Sources,
            Some("tmdb") => Section::Tmdb,
            Some("mdblist") => Section::Mdblist,
            Some("radarr") => Section::Radarr,
            Some("sonarr") => Section::Sonarr,
            Some("ssh") => Section::Ssh,
            _ => {
                respond(s, "400 Bad Request", "");
                return;
            }
        };
        let result = match section {
            Section::Sources => self.sources(form),
            Section::Tmdb => self.key(form, tern_core::prefs::LIBRARY_TMDB_KEY, true),
            Section::Mdblist => self.key(form, tern_core::prefs::LIBRARY_MDBLIST_KEY, false),
            Section::Radarr => self.arr(form, Service::Radarr),
            Section::Sonarr => self.arr(form, Service::Sonarr),
            Section::Ssh => Some(self.ssh(form)),
            Section::WireGuard => None,
        };
        let notice = match result {
            None => "<p>Nothing to save.</p>".to_string(),
            Some(result) => {
                log!("setup: {section:?} from the phone: {result:?}");
                let notice = page::notice(section, &result);
                (self.post)(SetupNote::Tell {
                    serial: self.serial,
                    event: SetupEvent::Section { section, result },
                });
                notice
            }
        };
        self.page(s, &notice);
    }

    /// Settings set through the loop: refused (`Invalid` for a value its rule doesn't take),
    /// or Radarr's and Sonarr's settings after.
    fn settings(&self, sets: Vec<(&'static str, Value)>) -> Result<ArrPrefs, SectionResult> {
        match self.call(Call::Settings(sets)) {
            Some(Reply::Settings { done: Ok(()), arr }) => Ok(*arr),
            Some(Reply::Settings {
                done: Err(Refusal::Invalid | Refusal::WrongKind),
                ..
            }) => Err(SectionResult::Refused(SectionRefusal::Invalid)),
            _ => Err(SectionResult::Refused(SectionRefusal::Failed)),
        }
    }

    /// TMDB's or MDBList's key: set (checked for TMDB), removed, or nothing given.
    fn key(&mut self, form: &Form, key: &'static str, check: bool) -> Option<SectionResult> {
        let clear = form.get("clear") == Some("1");
        let given = form.get("key").unwrap_or("").trim();
        if !clear && given.is_empty() {
            return None;
        }
        let text = if clear { "" } else { given };
        if let Err(r) = self.settings(vec![(key, Value::Text(text.to_string()))]) {
            return Some(r);
        }
        if clear || !check {
            return Some(SectionResult::SavedUnchecked);
        }
        Some(self.tmdb_check(given))
    }

    fn tmdb_check(&self, key: &str) -> SectionResult {
        let (Some(make), Some(key)) = (&self.cfg.tmdb, tern_library::tmdb::api::Key::parse(key))
        else {
            return SectionResult::SavedUnchecked;
        };
        let Some(mut t) = make() else {
            return SectionResult::SavedUnchecked;
        };
        let request = tern_library::tmdb::api::key_check(&key);
        match t.get(&request) {
            Ok(r) if (200..300).contains(&r.status) => SectionResult::Saved,
            Ok(r) if r.status == 401 => SectionResult::CheckFailed(CheckFailure::KeyRefused),
            Ok(_) | Err(_) => SectionResult::CheckFailed(CheckFailure::Unreachable),
        }
    }

    /// Radarr's or Sonarr's address (empty: off) and key (empty: kept), then its status.
    fn arr(&mut self, form: &Form, service: Service) -> Option<SectionResult> {
        let (url_key, api_key) = match service {
            Service::Radarr => (
                tern_core::prefs::RADARR_URL,
                tern_core::prefs::RADARR_API_KEY,
            ),
            Service::Sonarr => (
                tern_core::prefs::SONARR_URL,
                tern_core::prefs::SONARR_API_KEY,
            ),
        };
        let url = form.get("url").unwrap_or("").trim();
        let key = form.get("key").unwrap_or("").trim();
        let mut sets = vec![(url_key, Value::Text(url.to_string()))];
        if !key.is_empty() {
            sets.push((api_key, Value::Text(key.to_string())));
        }
        let arr = match self.settings(sets) {
            Ok(arr) => arr,
            Err(r) => return Some(r),
        };
        let inst = match service {
            Service::Radarr => &arr.radarr,
            Service::Sonarr => &arr.sonarr,
        };
        Some(self.arr_check(service, inst))
    }

    fn arr_check(&self, service: Service, inst: &ArrInstance) -> SectionResult {
        let (Some(make), Some((url, key))) = (&self.cfg.arr, inst.endpoint()) else {
            return SectionResult::SavedUnchecked;
        };
        let mut t = make(service, url.clone(), key);
        match arr::status(&mut *t, service) {
            Status::Connected(_) => SectionResult::Saved,
            Status::Off => SectionResult::SavedUnchecked,
            Status::KeyRefused => SectionResult::CheckFailed(CheckFailure::KeyRefused),
            Status::Unreachable => SectionResult::CheckFailed(CheckFailure::Unreachable),
            Status::Invalid => SectionResult::CheckFailed(CheckFailure::NotTheApp),
        }
    }

    /// A source added, changed or removed, as Settings › Media sources does it.
    fn sources(&mut self, form: &Form) -> Option<SectionResult> {
        let invalid = |e| Some(SectionResult::Refused(SectionRefusal::Sources(e)));
        let name = match SourceName::new(form.get("name").unwrap_or("").trim()) {
            Ok(n) => n,
            Err(e) => return invalid(e),
        };
        let id = SourcesId(self.next_id());
        let request = match form.get("action") {
            Some("remove") => {
                if form.get("sure") != Some("1") {
                    return None;
                }
                SourcesRequest::Remove { id, name }
            }
            Some(action @ ("add" | "update")) => {
                let kind = match form.get("type") {
                    Some("smb") => SourceKind::Smb,
                    _ => SourceKind::Nfs,
                };
                let user = form
                    .get("user")
                    .map(str::trim)
                    .filter(|u| !u.is_empty())
                    .map(String::from);
                let password = form
                    .get("password")
                    .filter(|p| !p.is_empty())
                    .map(SecretText::new);
                let draft = SourceDraft {
                    name: name.clone(),
                    kind,
                    host: form.get("host").unwrap_or("").trim().to_string(),
                    path: form.get("path").unwrap_or("").trim().to_string(),
                    user,
                    password,
                };
                if let Err(e) = draft.check() {
                    return invalid(e);
                }
                if action == "add" {
                    SourcesRequest::Add { id, draft }
                } else {
                    SourcesRequest::Update { id, name, draft }
                }
            }
            _ => return None,
        };
        Some(match self.call(Call::Sources(request)) {
            Some(Reply::Sources(Ok(_))) => SectionResult::SavedUnchecked,
            Some(Reply::Sources(Err(e))) => SectionResult::Refused(SectionRefusal::Sources(e)),
            _ => SectionResult::Refused(SectionRefusal::Failed),
        })
    }

    /// SSH on or off, and root's password when one is given (typed twice). The password is
    /// set first, and SSH switched on only once it is: a password that fails leaves SSH as it
    /// was (never on with the old one because of this form).
    fn ssh(&mut self, form: &Form) -> SectionResult {
        let refused = |e| SectionResult::Refused(SectionRefusal::Ssh(e));
        let Some(gate) = self.ssh.clone() else {
            return refused(SshError::Unavailable);
        };
        let on = form.get("ssh") == Some("on");
        let password = form.get("password").unwrap_or("");
        if on && !password.is_empty() {
            if !same_bytes(
                password.as_bytes(),
                form.get("password2").unwrap_or("").as_bytes(),
            ) {
                return SectionResult::Refused(SectionRefusal::Mismatch);
            }
            if let Err(p) = tern_api::setup::check_ssh_password(password) {
                return refused(SshError::Refused(p));
            }
        }
        if on && !password.is_empty() {
            let secret = Wiped::from_str(password);
            if let Err(e) = gate.set_password(&secret) {
                return refused(e);
            }
        }
        if let Err(e) = gate.switch(on) {
            return refused(e);
        }
        SectionResult::Saved
    }
}

#[cfg(test)]
pub(crate) mod tests;
