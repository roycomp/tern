// SPDX-License-Identifier: MIT
// Copyright (C) 2026-present Tern (https://github.com/roycomp/tern)

//! HTTPS GET to TMDB's two hosts, and nothing else: a request ([`Request`]: one of
//! [`HOSTS`], a path and query, a bearer token or none), an answer ([`Response`]: the status,
//! `Retry-After`, the body), behind [`Transport`], so everything above is tested with a fake
//! and no test ever reaches the network.
//!
//! [`Https`] is the real transport: HTTP/1.1 written and read here, over a TLS stream a
//! [`Connector`] opens (FFmpeg's `tls` protocol on the Pi, with the certificate verified
//! against the image's CA bundle and the host name checked: `crate::ff`). One request per
//! connection (`Connection: close`), no compression asked, the body read to its
//! `Content-Length`, its chunks or the connection's end, at most [`Limits::max_body`]; the
//! whole exchange within [`Limits::timeout`]. A redirect is followed only to one of
//! [`HOSTS`] over HTTPS, at most [`MAX_REDIRECTS`] times, and the bearer token only to the
//! host it was for; anything else is refused ([`NetError::Redirect`]).
//!
//! A request's text names its key when the key is TMDB's v3 `api_key` (in the query): logs
//! take [`Request::redacted`], never the request itself.

use std::fmt;
use std::io::{self, Read, Write};
use std::time::{Duration, Instant};

/// TMDB's API.
pub const API_HOST: &str = "api.themoviedb.org";
/// TMDB's pictures.
pub const IMAGE_HOST: &str = "image.tmdb.org";
/// The only hosts a request goes to.
pub const HOSTS: [&str; 2] = [API_HOST, IMAGE_HOST];
/// Redirects followed at most, each to one of [`HOSTS`].
pub const MAX_REDIRECTS: usize = 3;
/// An answer's head (status line and headers) is at most this long.
const MAX_HEAD: usize = 32 * 1024;

/// A GET to one of [`HOSTS`].
#[derive(Clone, PartialEq, Eq)]
pub struct Request {
    pub host: &'static str,
    /// From `/`, with its query, percent-encoded ([`query`]).
    pub target: String,
    /// `Authorization: Bearer` (TMDB's v4 token), for [`API_HOST`] only.
    pub bearer: Option<String>,
    /// What `Accept` says.
    pub accept: &'static str,
}

impl Request {
    /// The request for a log: host and path, the query's `api_key` value and the bearer
    /// token left out.
    pub fn redacted(&self) -> String {
        let (path, query) = match self.target.split_once('?') {
            Some((p, q)) => (p, Some(q)),
            None => (self.target.as_str(), None),
        };
        let query = query.map(|q| {
            q.split('&')
                .map(|kv| match kv.split_once('=') {
                    Some(("api_key", _)) => "api_key=…".to_string(),
                    Some((k, v)) => format!("{k}={v}"),
                    None => kv.to_string(),
                })
                .collect::<Vec<_>>()
                .join("&")
        });
        match query {
            Some(q) => format!("https://{}{path}?{q}", self.host),
            None => format!("https://{}{path}", self.host),
        }
    }
}

impl fmt::Debug for Request {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.redacted())
    }
}

/// An answer.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Response {
    pub status: u16,
    /// `Retry-After` in seconds (a date isn't read: none).
    pub retry_after: Option<Duration>,
    pub content_type: Option<String>,
    pub body: Vec<u8>,
}

/// Why a request got no answer.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum NetError {
    /// No connection: the name not resolved, the host not reached, TLS refused (a
    /// certificate not verified among them). The text is the connector's.
    Connect(String),
    /// The exchange took longer than [`Limits::timeout`].
    Timeout,
    /// The body is larger than [`Limits::max_body`] (or the head than its own limit).
    TooLarge,
    /// Not HTTP/1.x as this reader takes it.
    BadResponse(&'static str),
    /// A redirect elsewhere than [`HOSTS`] over HTTPS, or too many.
    Redirect,
    /// A host not in [`HOSTS`]: never sent.
    Refused,
    /// Reading or writing the connection failed.
    Io(String),
}

impl fmt::Display for NetError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            NetError::Connect(e) => write!(f, "can't connect: {e}"),
            NetError::Timeout => write!(f, "timed out"),
            NetError::TooLarge => write!(f, "the answer is too large"),
            NetError::BadResponse(why) => write!(f, "a bad answer: {why}"),
            NetError::Redirect => write!(f, "redirected elsewhere"),
            NetError::Refused => write!(f, "not one of TMDB's hosts"),
            NetError::Io(e) => write!(f, "{e}"),
        }
    }
}

impl std::error::Error for NetError {}

/// Gets answers. A test's transport gives canned ones.
pub trait Transport: Send {
    fn get(&mut self, req: &Request) -> Result<Response, NetError>;
}

/// A connection's two directions.
pub trait Stream: Read + Write {}
impl<T: Read + Write> Stream for T {}

/// Opens a TLS connection to `host` on port 443, its certificate verified and its name
/// checked; reads and writes give up by `deadline`.
pub trait Connector: Send {
    fn connect(&mut self, host: &str, deadline: Instant) -> Result<Box<dyn Stream>, NetError>;
}

impl<C: Connector + ?Sized> Connector for &mut C {
    fn connect(&mut self, host: &str, deadline: Instant) -> Result<Box<dyn Stream>, NetError> {
        (**self).connect(host, deadline)
    }
}

/// The limits of one exchange.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Limits {
    pub timeout: Duration,
    pub max_body: usize,
}

impl Default for Limits {
    /// 20 s, 8 MiB.
    fn default() -> Limits {
        Limits {
            timeout: Duration::from_secs(20),
            max_body: 8 << 20,
        }
    }
}

/// HTTPS over a [`Connector`] (the module's comment).
pub struct Https<C: Connector> {
    pub connector: C,
    pub limits: Limits,
}

impl<C: Connector> Https<C> {
    pub fn new(connector: C, limits: Limits) -> Https<C> {
        Https { connector, limits }
    }
}

impl<C: Connector> Transport for Https<C> {
    fn get(&mut self, req: &Request) -> Result<Response, NetError> {
        let mut req = req.clone();
        for _ in 0..=MAX_REDIRECTS {
            if !HOSTS.contains(&req.host) || !sendable(&req.target) {
                return Err(NetError::Refused);
            }
            let deadline = Instant::now() + self.limits.timeout;
            let mut stream = self.connector.connect(req.host, deadline)?;
            let (resp, location) = exchange(&mut stream, &req, self.limits.max_body)?;
            match (resp.status, location) {
                (301 | 302 | 303 | 307 | 308, Some(loc)) => {
                    req = redirected(&req, &loc)?;
                }
                _ => return Ok(resp),
            }
        }
        Err(NetError::Redirect)
    }
}

/// The request a redirect to `location` makes of `req`: only to one of [`HOSTS`] over
/// HTTPS (or a path on the same host); the bearer token only to its own host.
pub fn redirected(req: &Request, location: &str) -> Result<Request, NetError> {
    let location = location.trim();
    let (host, target) = if location.starts_with('/') && !location.starts_with("//") {
        (req.host, location.to_string())
    } else {
        let rest = location
            .strip_prefix("https://")
            .ok_or(NetError::Redirect)?;
        let (authority, path) = match rest.find('/') {
            Some(i) => (&rest[..i], &rest[i..]),
            None => (rest, "/"),
        };
        let authority = authority.strip_suffix(":443").unwrap_or(authority);
        let host = HOSTS
            .iter()
            .find(|h| h.eq_ignore_ascii_case(authority))
            .ok_or(NetError::Redirect)?;
        (*host, path.to_string())
    };
    if target.bytes().any(|b| b <= b' ' || b == 0x7f) {
        return Err(NetError::Redirect);
    }
    Ok(Request {
        host,
        target,
        bearer: if host == req.host {
            req.bearer.clone()
        } else {
            None
        },
        accept: req.accept,
    })
}

/// The request's bytes.
pub fn request_bytes(req: &Request) -> Vec<u8> {
    let mut out = format!(
        "GET {} HTTP/1.1\r\nHost: {}\r\nUser-Agent: Tern\r\nAccept: {}\r\n\
         Accept-Encoding: identity\r\nConnection: close\r\n",
        req.target, req.host, req.accept
    );
    if let Some(token) = req.bearer.as_deref().filter(|_| req.host == API_HOST) {
        out.push_str("Authorization: Bearer ");
        out.push_str(token);
        out.push_str("\r\n");
    }
    out.push_str("\r\n");
    out.into_bytes()
}

fn io_error(e: io::Error) -> NetError {
    match e.kind() {
        io::ErrorKind::TimedOut | io::ErrorKind::WouldBlock => NetError::Timeout,
        _ => NetError::Io(e.to_string()),
    }
}

/// Whether a request's target fits a request line: from `/`, no space or control.
fn sendable(target: &str) -> bool {
    target.starts_with('/') && !target.bytes().any(|b| b <= b' ' || b == 0x7f)
}

/// One request written and its answer read: the answer and its `Location`.
pub fn exchange(
    stream: &mut dyn Stream,
    req: &Request,
    max_body: usize,
) -> Result<(Response, Option<String>), NetError> {
    if !sendable(&req.target) {
        return Err(NetError::Refused);
    }
    stream.write_all(&request_bytes(req)).map_err(io_error)?;
    stream.flush().map_err(io_error)?;
    // the whole answer, at most its head and body's limits
    let cap = MAX_HEAD + max_body + 64 * 1024;
    let mut raw = Vec::new();
    let mut buf = [0u8; 16 * 1024];
    loop {
        let n = match stream.read(&mut buf) {
            Ok(n) => n,
            Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
            // TLS peers often end without close_notify: what came is the answer
            Err(e) if e.kind() == io::ErrorKind::UnexpectedEof => 0,
            Err(e) => return Err(io_error(e)),
        };
        if n == 0 {
            break;
        }
        raw.extend_from_slice(&buf[..n]);
        if raw.len() > cap {
            return Err(NetError::TooLarge);
        }
        // a whole answer with a length or its last chunk: no need to wait for the end
        if let Ok(Some(_)) = complete(&raw, max_body) {
            break;
        }
    }
    parse_response(&raw, max_body)
}

/// Whether `raw` holds a whole answer already (by its length or its last chunk).
fn complete(raw: &[u8], max_body: usize) -> Result<Option<usize>, NetError> {
    let Some(head_end) = find(raw, b"\r\n\r\n") else {
        return Ok(None);
    };
    let head = parse_head(&raw[..head_end])?;
    let body = &raw[head_end + 4..];
    if head.chunked {
        return Ok(dechunk(body, max_body)?.map(|_| raw.len()));
    }
    match head.length {
        Some(n) if body.len() >= n => Ok(Some(head_end + 4 + n)),
        Some(_) | None => Ok(None),
    }
}

fn find(hay: &[u8], needle: &[u8]) -> Option<usize> {
    hay.windows(needle.len()).position(|w| w == needle)
}

/// An answer's head, parsed.
#[derive(Debug, PartialEq, Eq)]
struct Head {
    status: u16,
    length: Option<usize>,
    chunked: bool,
    retry_after: Option<Duration>,
    content_type: Option<String>,
    location: Option<String>,
}

fn parse_head(head: &[u8]) -> Result<Head, NetError> {
    if head.len() > MAX_HEAD {
        return Err(NetError::TooLarge);
    }
    let text = std::str::from_utf8(head).map_err(|_| NetError::BadResponse("head not text"))?;
    let mut lines = text.split("\r\n");
    let status_line = lines.next().unwrap_or_default();
    let mut parts = status_line.splitn(3, ' ');
    let version = parts.next().unwrap_or_default();
    if version != "HTTP/1.1" && version != "HTTP/1.0" {
        return Err(NetError::BadResponse("not HTTP/1.x"));
    }
    let status = parts
        .next()
        .filter(|s| s.len() == 3 && s.bytes().all(|b| b.is_ascii_digit()))
        .and_then(|s| s.parse::<u16>().ok())
        .filter(|s| (100..600).contains(s))
        .ok_or(NetError::BadResponse("no status"))?;
    let mut h = Head {
        status,
        length: None,
        chunked: false,
        retry_after: None,
        content_type: None,
        location: None,
    };
    for line in lines {
        let Some((name, value)) = line.split_once(':') else {
            return Err(NetError::BadResponse("a header without a colon"));
        };
        let value = value.trim();
        match name.trim().to_ascii_lowercase().as_str() {
            "content-length" => {
                let n = value
                    .parse::<usize>()
                    .map_err(|_| NetError::BadResponse("a bad Content-Length"))?;
                if h.length.is_some_and(|m| m != n) {
                    return Err(NetError::BadResponse("two Content-Lengths"));
                }
                h.length = Some(n);
            }
            "transfer-encoding" => {
                let last = value.rsplit(',').next().unwrap_or_default().trim();
                if last.eq_ignore_ascii_case("chunked") {
                    h.chunked = true;
                } else if !last.eq_ignore_ascii_case("identity") {
                    return Err(NetError::BadResponse("a transfer coding not asked for"));
                }
            }
            "content-encoding" => {
                if !value.eq_ignore_ascii_case("identity") {
                    return Err(NetError::BadResponse("a content coding not asked for"));
                }
            }
            "retry-after" => {
                h.retry_after = value
                    .parse::<u64>()
                    .ok()
                    .map(|s| Duration::from_secs(s.min(24 * 3600)));
            }
            "content-type" => h.content_type = Some(value.to_string()),
            "location" => h.location = Some(value.to_string()),
            _ => {}
        }
    }
    if h.chunked {
        h.length = None;
    }
    Ok(h)
}

/// A chunked body's data, once its last chunk has come (none before); at most `max` bytes.
fn dechunk(mut body: &[u8], max: usize) -> Result<Option<Vec<u8>>, NetError> {
    let mut out = Vec::new();
    loop {
        let Some(eol) = find(body, b"\r\n") else {
            return Ok(None);
        };
        let size_text = std::str::from_utf8(&body[..eol])
            .map_err(|_| NetError::BadResponse("a bad chunk size"))?;
        let size_text = size_text.split(';').next().unwrap_or_default().trim();
        if size_text.is_empty() || size_text.len() > 8 {
            return Err(NetError::BadResponse("a bad chunk size"));
        }
        let size = usize::from_str_radix(size_text, 16)
            .map_err(|_| NetError::BadResponse("a bad chunk size"))?;
        body = &body[eol + 2..];
        if size == 0 {
            // trailers, then the end: what matters has come
            return Ok(Some(out));
        }
        if out.len() + size > max {
            return Err(NetError::TooLarge);
        }
        if body.len() < size + 2 {
            return Ok(None);
        }
        out.extend_from_slice(&body[..size]);
        if &body[size..size + 2] != b"\r\n" {
            return Err(NetError::BadResponse("a chunk without its end"));
        }
        body = &body[size + 2..];
    }
}

/// A whole answer's bytes, parsed: the answer and its `Location`.
pub fn parse_response(raw: &[u8], max_body: usize) -> Result<(Response, Option<String>), NetError> {
    let head_end =
        find(raw, b"\r\n\r\n").ok_or(NetError::BadResponse("the answer ends in its head"))?;
    let head = parse_head(&raw[..head_end])?;
    let body = &raw[head_end + 4..];
    let body = if head.chunked {
        dechunk(body, max_body)?.ok_or(NetError::BadResponse("the answer ends in a chunk"))?
    } else if let Some(n) = head.length {
        if n > max_body {
            return Err(NetError::TooLarge);
        }
        if body.len() < n {
            return Err(NetError::BadResponse("the answer is shorter than it said"));
        }
        body[..n].to_vec()
    } else {
        if body.len() > max_body {
            return Err(NetError::TooLarge);
        }
        body.to_vec()
    };
    Ok((
        Response {
            status: head.status,
            retry_after: head.retry_after,
            content_type: head.content_type,
            body,
        },
        head.location,
    ))
}

/// `v` percent-encoded for a query (RFC 3986's unreserved characters kept).
pub fn encode(v: &str) -> String {
    let mut out = String::with_capacity(v.len());
    for b in v.bytes() {
        match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                out.push(char::from(b))
            }
            _ => out.push_str(&format!("%{b:02X}")),
        }
    }
    out
}

/// `path?k=v&…` with each value encoded.
pub fn query(path: &str, params: &[(&str, &str)]) -> String {
    if params.is_empty() {
        return path.to_string();
    }
    let q: Vec<String> = params
        .iter()
        .map(|(k, v)| format!("{k}={}", encode(v)))
        .collect();
    format!("{path}?{}", q.join("&"))
}

#[cfg(test)]
mod tests;
