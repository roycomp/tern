// SPDX-License-Identifier: MIT
// Copyright (C) 2026-present Tern (https://github.com/roycomp/tern)

//! HTTP to the user's Radarr or Sonarr on the LAN, and to nothing else: [`Lan`] is made with
//! one instance's URL and key and only ever connects to that URL's host and port. Plain
//! `http://` over a TCP connection of the standard library, or `https://` over FFmpeg's TLS
//! on the Pi (`crate::ff::Tls::open`: the certificate checked against the image's CA bundle,
//! its name against the host; none in a build without FFmpeg, where such a URL is
//! unreachable). The HTTP/1.1 is TMDB's client's (`crate::tmdb::http`: its answer reader,
//! [`read_response`]): one request per connection, no compression, the body at most
//! [`MAX_BODY`], the whole exchange within [`TIMEOUT`]; the catch-up's lists (an instance's
//! whole history since a time, all its titles: ADR-0016) at most [`LARGE_BODY`] within
//! [`LARGE_TIMEOUT`], asked so by the request alone ([`ArrRequest::large`]). A redirect is never followed: a
//! `3xx` is an answer like any other (which no Radarr gives its API's callers).
//!
//! The key goes in the `X-Api-Key` header only, never in a URL. A request's `Debug` is its
//! method and path ([`ArrRequest`]); a transport's is its host and port: neither carries
//! the key, the base path or the query.

use std::io::{self, Read, Write};
use std::net::{IpAddr, SocketAddr, TcpStream, ToSocketAddrs};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{Duration, Instant};

use tern_core::prefs::ArrUrl;

use crate::tmdb::http::{NetError, Response, Stream, read_response};

/// The longest one exchange takes (connecting, sending, reading the answer).
pub const TIMEOUT: Duration = Duration::from_secs(10);
/// An answer's body is at most this long.
pub const MAX_BODY: usize = 1 << 20;
/// A large list's body ([`ArrRequest::large`]) is at most this long.
pub const LARGE_BODY: usize = 32 << 20;
/// The longest one exchange for a large list takes.
pub const LARGE_TIMEOUT: Duration = Duration::from_secs(30);

/// A request's method.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Method {
    Get,
    Post,
    /// Only Tern's own notification entry, at the user's word (ADR-0016), and a show's
    /// seasons set monitored at the user's request (ADR-0015; `super::seasons`).
    Put,
    /// Only Tern's own notification entry, at the user's word (ADR-0016).
    Delete,
}

/// A request to an instance: its path from `/api/` with its query (the URL's base path is
/// put before it), a POST's JSON body, and whether its answer may be a large list.
#[derive(Clone, PartialEq, Eq)]
pub struct ArrRequest {
    pub method: Method,
    pub target: String,
    pub body: Option<Vec<u8>>,
    /// The answer may be [`LARGE_BODY`] long and take [`LARGE_TIMEOUT`].
    pub large: bool,
}

impl ArrRequest {
    pub fn get(target: impl Into<String>) -> ArrRequest {
        ArrRequest {
            method: Method::Get,
            target: target.into(),
            body: None,
            large: false,
        }
    }

    pub fn put(target: impl Into<String>, body: Vec<u8>) -> ArrRequest {
        ArrRequest {
            method: Method::Put,
            ..ArrRequest::post(target, body)
        }
    }

    pub fn delete(target: impl Into<String>) -> ArrRequest {
        ArrRequest {
            method: Method::Delete,
            ..ArrRequest::get(target)
        }
    }

    /// A GET whose answer is a large list (the module's comment).
    pub fn large(target: impl Into<String>) -> ArrRequest {
        ArrRequest {
            large: true,
            ..ArrRequest::get(target)
        }
    }

    pub fn post(target: impl Into<String>, body: Vec<u8>) -> ArrRequest {
        ArrRequest {
            method: Method::Post,
            target: target.into(),
            body: Some(body),
            large: false,
        }
    }

    /// Its path, without the query.
    pub fn path(&self) -> &str {
        self.target.split('?').next().unwrap_or_default()
    }
}

impl std::fmt::Debug for ArrRequest {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{:?} {}", self.method, self.path())
    }
}

/// Sends requests to one instance. A test's transport gives canned answers.
pub trait ArrTransport: Send {
    /// `req` sent and its answer read.
    fn send(&mut self, req: &ArrRequest) -> Result<Response, NetError>;
    /// `host:port`, for a log line.
    fn authority(&self) -> String;
    /// The box's own address on a connection to the instance (a TCP connection opened and
    /// closed for it, nothing sent); none when it can't be told.
    fn local_ip(&mut self) -> Option<IpAddr> {
        None
    }
}

/// Opens a connection to an instance's host and port (TLS for `https://`); reads and writes
/// give up by `deadline`.
pub trait LanConnector: Send {
    fn connect(&mut self, url: &ArrUrl, deadline: Instant) -> Result<Box<dyn Stream>, NetError>;
}

/// The box's connections: TCP, and TLS over FFmpeg on the Pi.
pub struct Tcp {
    #[cfg(tern_hw)]
    tls: Option<crate::ff::Tls>,
}

impl Tcp {
    /// Plain TCP, and TLS checked against the CA bundle `ca_file` where the build has it.
    pub fn new(ca_file: &std::path::Path) -> Tcp {
        #[cfg(tern_hw)]
        {
            let tls = ca_file.to_str().and_then(|ca| crate::ff::Tls::new(ca).ok());
            Tcp { tls }
        }
        #[cfg(not(tern_hw))]
        {
            let _ = ca_file;
            Tcp {}
        }
    }
}

impl LanConnector for Tcp {
    fn connect(&mut self, url: &ArrUrl, deadline: Instant) -> Result<Box<dyn Stream>, NetError> {
        if url.tls {
            #[cfg(tern_hw)]
            {
                return match &mut self.tls {
                    Some(tls) => tls.open(&url.host, url.port, deadline),
                    None => Err(NetError::Connect("no TLS".into())),
                };
            }
            #[cfg(not(tern_hw))]
            return Err(NetError::Connect("no TLS in this build".into()));
        }
        let stream = tcp(url, deadline)?;
        Ok(Box::new(Deadlined { stream, deadline }))
    }
}

/// A TCP connection to the URL's host and port, each address tried in turn until
/// `deadline`.
fn tcp(url: &ArrUrl, deadline: Instant) -> Result<TcpStream, NetError> {
    let addrs = resolve(&url.host, url.port, deadline)?;
    let mut last = NetError::Connect("no address".into());
    for addr in addrs {
        let left = deadline.saturating_duration_since(Instant::now());
        if left.is_zero() {
            return Err(NetError::Timeout);
        }
        match TcpStream::connect_timeout(&addr, left) {
            Ok(s) => return Ok(s),
            Err(e) if e.kind() == io::ErrorKind::TimedOut => last = NetError::Timeout,
            Err(e) => last = NetError::Connect(e.kind().to_string()),
        }
    }
    Err(last)
}

/// Name lookups under way at most ([`resolve`]): past it a lookup is refused at once.
pub const MAX_LOOKUPS: usize = 4;

/// Name lookups under way (their threads not yet ended).
static LOOKUPS: AtomicUsize = AtomicUsize::new(0);

/// A lookup counted in [`LOOKUPS`] while its thread runs.
struct Lookup;

impl Lookup {
    fn take() -> Option<Lookup> {
        LOOKUPS
            .try_update(Ordering::SeqCst, Ordering::SeqCst, |n| {
                (n < MAX_LOOKUPS).then_some(n + 1)
            })
            .ok()
            .map(|_| Lookup)
    }
}

impl Drop for Lookup {
    fn drop(&mut self) {
        LOOKUPS.fetch_sub(1, Ordering::SeqCst);
    }
}

/// The addresses of `host`: an address as it is, a name asked of the resolver on a thread of
/// its own, given up at `deadline`. A lookup that answers in time is joined; the resolver
/// can't be stopped, so one that outlives `deadline` is left to end on its own, holding
/// nothing but its answer's channel, and counted until it does: at most [`MAX_LOOKUPS`]
/// are under way (an unanswering resolver can't pile threads up), more refused at once.
pub fn resolve(host: &str, port: u16, deadline: Instant) -> Result<Vec<SocketAddr>, NetError> {
    if let Ok(ip) = host.parse::<IpAddr>() {
        return Ok(vec![SocketAddr::new(ip, port)]);
    }
    let lookup = Lookup::take().ok_or_else(|| NetError::Connect("too many name lookups".into()))?;
    let (tx, rx) = std::sync::mpsc::sync_channel(1);
    let name = host.to_string();
    let thread = std::thread::Builder::new()
        .name("arr-resolve".into())
        .spawn(move || {
            let _counted = lookup;
            let found = (name.as_str(), port)
                .to_socket_addrs()
                .map(|a| a.collect::<Vec<_>>())
                .map_err(|e| e.kind());
            let _ = tx.send(found);
        })
        .map_err(|e| NetError::Connect(e.kind().to_string()))?;
    let left = deadline.saturating_duration_since(Instant::now());
    let found = rx.recv_timeout(left);
    if found.is_ok() {
        // it has answered: it ends at once
        let _ = thread.join();
    }
    match found {
        Ok(Ok(addrs)) => Ok(addrs),
        Ok(Err(kind)) => Err(NetError::Connect(kind.to_string())),
        Err(_) => Err(NetError::Timeout),
    }
}

/// A TCP stream whose every read and write ends by the exchange's deadline.
struct Deadlined {
    stream: TcpStream,
    deadline: Instant,
}

impl Deadlined {
    fn left(&self) -> io::Result<Duration> {
        let left = self.deadline.saturating_duration_since(Instant::now());
        if left.is_zero() {
            return Err(io::ErrorKind::TimedOut.into());
        }
        Ok(left)
    }
}

impl Read for Deadlined {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        let left = self.left()?;
        self.stream.set_read_timeout(Some(left))?;
        self.stream.read(buf)
    }
}

impl Write for Deadlined {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        let left = self.left()?;
        self.stream.set_write_timeout(Some(left))?;
        self.stream.write(buf)
    }

    fn flush(&mut self) -> io::Result<()> {
        self.stream.flush()
    }
}

/// HTTP to one instance (the module's comment).
pub struct Lan<C: LanConnector> {
    url: ArrUrl,
    key: String,
    connector: C,
    timeout: Duration,
    /// A large list's ([`ArrRequest::large`]).
    large_timeout: Duration,
    max_body: usize,
}

impl<C: LanConnector> Lan<C> {
    /// To the instance at `url`, with its API key `key`.
    pub fn new(url: ArrUrl, key: &str, connector: C) -> Lan<C> {
        Lan {
            url,
            key: key.trim().to_string(),
            connector,
            timeout: TIMEOUT,
            large_timeout: LARGE_TIMEOUT,
            max_body: MAX_BODY,
        }
    }

    /// With another timeout for each exchange, a large list's too (a test's).
    pub fn with_timeout(mut self, timeout: Duration) -> Lan<C> {
        self.timeout = timeout;
        self.large_timeout = timeout;
        self
    }

    /// The request's bytes.
    fn bytes(&self, req: &ArrRequest) -> Vec<u8> {
        let method = match req.method {
            Method::Get => "GET",
            Method::Post => "POST",
            Method::Put => "PUT",
            Method::Delete => "DELETE",
        };
        let mut out = format!(
            "{method} {}{} HTTP/1.1\r\nHost: {}\r\nUser-Agent: Tern\r\n\
             Accept: application/json\r\nAccept-Encoding: identity\r\nConnection: close\r\n\
             X-Api-Key: {}\r\n",
            self.url.base,
            req.target,
            self.url.authority(),
            self.key
        );
        let body = req.body.as_deref();
        if let Some(body) = body {
            out.push_str(&format!(
                "Content-Type: application/json\r\nContent-Length: {}\r\n",
                body.len()
            ));
        }
        out.push_str("\r\n");
        let mut out = out.into_bytes();
        out.extend_from_slice(body.unwrap_or_default());
        out
    }
}

impl<C: LanConnector> std::fmt::Debug for Lan<C> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "Lan({})", self.url.authority())
    }
}

/// Whether a target fits a request line (from `/api/`, no space or control) and a key a
/// header (printable ASCII, no space).
fn sendable(target: &str, key: &str) -> bool {
    target.starts_with("/api/")
        && !target.bytes().any(|b| b <= b' ' || b == 0x7f)
        && !key.is_empty()
        && key.bytes().all(|b| b.is_ascii_graphic())
}

impl<C: LanConnector> ArrTransport for Lan<C> {
    fn send(&mut self, req: &ArrRequest) -> Result<Response, NetError> {
        if !sendable(&req.target, &self.key) {
            return Err(NetError::Refused);
        }
        let (timeout, cap) = if req.large {
            (self.large_timeout, LARGE_BODY)
        } else {
            (self.timeout, self.max_body)
        };
        let deadline = Instant::now() + timeout;
        let mut stream = self.connector.connect(&self.url, deadline)?;
        let write = |s: &mut Box<dyn Stream>| -> io::Result<()> {
            s.write_all(&self.bytes(req))?;
            s.flush()
        };
        write(&mut stream).map_err(|e| match e.kind() {
            io::ErrorKind::TimedOut | io::ErrorKind::WouldBlock => NetError::Timeout,
            k => NetError::Io(k.to_string()),
        })?;
        // a redirect's `Location` isn't followed
        read_response(&mut stream, cap).map(|(resp, _)| resp)
    }

    fn authority(&self) -> String {
        self.url.authority()
    }

    fn local_ip(&mut self) -> Option<IpAddr> {
        let s = tcp(&self.url, Instant::now() + self.timeout).ok()?;
        s.local_addr().ok().map(|a| a.ip().to_canonical())
    }
}

/// The box's transport to the instance at `url` with the key `key`: TCP, and TLS checked
/// against `ca_file` on the Pi.
pub fn box_transport(url: ArrUrl, key: &str, ca_file: &std::path::Path) -> Box<dyn ArrTransport> {
    Box::new(Lan::new(url, key, Tcp::new(ca_file)))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// At most [`MAX_LOOKUPS`] name lookups are counted at once; one ended frees its place.
    /// An address is never looked up.
    #[test]
    fn name_lookups_are_bounded() {
        let mut held = Vec::new();
        while let Some(l) = Lookup::take() {
            held.push(l);
            assert!(held.len() <= MAX_LOOKUPS);
        }
        assert!(!held.is_empty());
        let far = Instant::now() + Duration::from_secs(5);
        assert!(matches!(
            resolve("media.example.test", 7878, far),
            Err(NetError::Connect(_))
        ));
        assert_eq!(
            resolve("192.0.2.10", 7878, far).ok(),
            Some(vec![SocketAddr::from(([192, 0, 2, 10], 7878))])
        );
        held.pop();
        assert!(Lookup::take().is_some(), "a place freed");
    }
}
