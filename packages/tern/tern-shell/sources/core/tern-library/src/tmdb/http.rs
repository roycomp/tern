// SPDX-License-Identifier: MIT
// Copyright (C) 2026-present Tern (https://github.com/roycomp/tern)

//! HTTPS to TMDB's two hosts, MDBList's, OpenSubtitles.com's and IntroDB's, and nothing else: a request
//! ([`Request`]: one of [`HOSTS`], a path and query, a bearer token or none, OpenSubtitles.com's
//! `Api-Key` or none, a JSON body for a POST), an answer
//! ([`Response`]: the status, `Retry-After`, MDBList's `X-RateLimit-*`, the body), behind
//! [`Transport`], so everything above is tested with a fake and no test ever reaches the
//! network.
//!
//! [`Https`] is the real transport: HTTP/1.1 written and read here, over a TLS stream a
//! [`Connector`] opens (FFmpeg's `tls` protocol on the Pi, with the certificate verified
//! against the image's CA bundle and the host name checked: `crate::ff`). One request per
//! connection (`Connection: close`), no compression asked, the body read to its
//! `Content-Length`, its chunks or the connection's end, at most [`Limits::max_body`]; the
//! whole exchange within [`Limits::timeout`]. A redirect is followed only to a host of the
//! same service ([`HOSTS`], [`Service`]) over HTTPS, at most [`MAX_REDIRECTS`] times, the
//! bearer token and the key only to the host they were for; anything else is refused
//! ([`NetError::Redirect`]), and a POST's redirect always.
//!
//! A request's text names its key when the key is TMDB's v3 `api_key` or MDBList's `apikey`
//! (in the query), a search's text (`query`) and a film's fingerprint (`moviehash`): logs take
//! [`Request::redacted`], never the request itself.

use std::fmt;
use std::io::{self, Read, Write};
use std::time::{Duration, Instant};

/// TMDB's API.
pub const API_HOST: &str = "api.themoviedb.org";
/// TMDB's pictures.
pub const IMAGE_HOST: &str = "image.tmdb.org";
/// MDBList's API (ratings, its catalogue).
pub const MDBLIST_HOST: &str = "api.mdblist.com";
/// OpenSubtitles.com's API, and the one its paying accounts are told to use.
pub const SUBTITLES_HOST: &str = "api.opensubtitles.com";
pub const SUBTITLES_VIP_HOST: &str = "vip-api.opensubtitles.com";
/// Where its download links lead (docs/logs/2026-12-22-subtitle-providers.md).
pub const SUBTITLES_FILE_HOST: &str = "www.opensubtitles.com";
/// IntroDB's open data (`crate::introdb`): two files, asked for without a word of why.
pub const INTRODB_HOST: &str = "data.introdb.app";
/// The only hosts a request goes to.
pub const HOSTS: [&str; 7] = [
    API_HOST,
    IMAGE_HOST,
    MDBLIST_HOST,
    SUBTITLES_HOST,
    SUBTITLES_VIP_HOST,
    SUBTITLES_FILE_HOST,
    INTRODB_HOST,
];
/// What OpenSubtitles.com asks every program to call itself: its name and version (a bare or a
/// library's name is refused).
pub const SUBTITLES_AGENT: &str = concat!("Tern v", env!("CARGO_PKG_VERSION"));

/// Whose a host is: a redirect stays within one.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Service {
    Tmdb,
    MdbList,
    OpenSubtitles,
    IntroDb,
}

/// The service of one of [`HOSTS`]; none for any other host.
pub fn service(host: &str) -> Option<Service> {
    match host {
        API_HOST | IMAGE_HOST => Some(Service::Tmdb),
        MDBLIST_HOST => Some(Service::MdbList),
        SUBTITLES_HOST | SUBTITLES_VIP_HOST | SUBTITLES_FILE_HOST => Some(Service::OpenSubtitles),
        INTRODB_HOST => Some(Service::IntroDb),
        _ => None,
    }
}

/// Redirects followed at most, each to one of [`HOSTS`].
pub const MAX_REDIRECTS: usize = 3;
/// An answer's head (status line and headers) is at most this long.
const MAX_HEAD: usize = 32 * 1024;

/// A GET (or, with a body, a POST) to one of [`HOSTS`].
#[derive(Clone, PartialEq, Eq)]
pub struct Request {
    pub host: &'static str,
    /// From `/`, with its query, percent-encoded ([`query`]).
    pub target: String,
    /// `Authorization: Bearer` (TMDB's v4 token, an OpenSubtitles.com login's), for
    /// [`API_HOST`], [`SUBTITLES_HOST`] and [`SUBTITLES_VIP_HOST`] only.
    pub bearer: Option<String>,
    /// `Api-Key`, for [`SUBTITLES_HOST`] and [`SUBTITLES_VIP_HOST`] only.
    pub api_key: Option<String>,
    /// What `Accept` says.
    pub accept: &'static str,
    /// A POST's JSON body (`Content-Type: application/json`); none: a GET.
    pub body: Option<Vec<u8>>,
}

impl Request {
    /// The request for a log: host and path, the query's `api_key`, `apikey`, `query`
    /// (a search's text) and `moviehash` values, the bearer token and the key left out, and the
    /// body (ids, or a login). A download link's path is left out whole: it is the permission
    /// to fetch it.
    pub fn redacted(&self) -> String {
        if self.host == SUBTITLES_FILE_HOST {
            return format!("https://{}/…", self.host);
        }
        let (path, query) = match self.target.split_once('?') {
            Some((p, q)) => (p, Some(q)),
            None => (self.target.as_str(), None),
        };
        let query = query.map(|q| {
            q.split('&')
                .map(|kv| match kv.split_once('=') {
                    Some(("api_key", _)) => "api_key=…".to_string(),
                    Some(("apikey", _)) => "apikey=…".to_string(),
                    // a search's text: what the user typed, or a title from a file's name
                    Some(("query", _)) => "query=…".to_string(),
                    // which file is played
                    Some(("moviehash", _)) => "moviehash=…".to_string(),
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

/// What an answer's `X-RateLimit-*` headers say (MDBList's), each none when absent.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct RateLimit {
    pub limit: Option<u64>,
    pub remaining: Option<u64>,
    /// When the count starts again, in seconds since the epoch.
    pub reset: Option<i64>,
}

/// An answer.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Response {
    pub status: u16,
    /// `Retry-After` in seconds (a date isn't read: none).
    pub retry_after: Option<Duration>,
    /// `X-RateLimit-Limit`, `-Remaining`, `-Reset`.
    pub rate: RateLimit,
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
    /// A redirect elsewhere than the same service's [`HOSTS`] over HTTPS, or too many.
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
            NetError::Refused => write!(f, "not one of the library's hosts"),
            NetError::Io(e) => write!(f, "{e}"),
        }
    }
}

impl std::error::Error for NetError {}

/// Gets answers. A test's transport gives canned ones.
pub trait Transport: Send {
    /// `req` sent (a GET, or a POST when it has a body) and its answer read.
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
    /// 20 s, 24 MiB: the largest picture kept (`crate::pictures::MAX_FILE`), for every
    /// host; a JSON answer is refused past 8 MiB by its parser.
    fn default() -> Limits {
        Limits {
            timeout: Duration::from_secs(20),
            max_body: crate::pictures::MAX_FILE,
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
            if !HOSTS.contains(&req.host) || !sendable(&req) {
                return Err(NetError::Refused);
            }
            let deadline = Instant::now() + self.limits.timeout;
            let mut stream = self.connector.connect(req.host, deadline)?;
            let (resp, location) = exchange(&mut stream, &req, self.limits.max_body)?;
            match (resp.status, location) {
                // a POST isn't sent anywhere else
                (301 | 302 | 303 | 307 | 308, Some(_)) if req.body.is_some() => {
                    return Err(NetError::Redirect);
                }
                (301 | 302 | 303 | 307 | 308, Some(loc)) => {
                    req = redirected(&req, &loc)?;
                }
                _ => return Ok(resp),
            }
        }
        Err(NetError::Redirect)
    }
}

/// An `https://` URL taken apart, for one of [`HOSTS`] on the usual port only: the host and
/// the target. None for anything else (another scheme, host or port, a user in it, a space or
/// a control character).
pub fn known_url(url: &str) -> Option<(&'static str, String)> {
    let rest = url.trim().strip_prefix("https://")?;
    let (authority, path) = match rest.find('/') {
        Some(i) => (&rest[..i], &rest[i..]),
        None => (rest, "/"),
    };
    let authority = authority.strip_suffix(":443").unwrap_or(authority);
    let host = HOSTS.iter().find(|h| h.eq_ignore_ascii_case(authority))?;
    good_target(path).then(|| (*host, path.to_string()))
}

/// The request a redirect to `location` makes of `req`: only to a host of the same service
/// over HTTPS (or a path on the same host); the bearer token and the key only to their own
/// host.
pub fn redirected(req: &Request, location: &str) -> Result<Request, NetError> {
    let location = location.trim();
    let (host, target) = if location.starts_with('/') && !location.starts_with("//") {
        (req.host, location.to_string())
    } else {
        known_url(location).ok_or(NetError::Redirect)?
    };
    if !good_target(&target) || service(host) != service(req.host) {
        return Err(NetError::Redirect);
    }
    let same = host == req.host;
    Ok(Request {
        host,
        target,
        bearer: req.bearer.clone().filter(|_| same),
        api_key: req.api_key.clone().filter(|_| same),
        accept: req.accept,
        body: None,
    })
}

/// The request's bytes.
pub fn request_bytes(req: &Request) -> Vec<u8> {
    let method = if req.body.is_some() { "POST" } else { "GET" };
    let agent = match service(req.host) {
        Some(Service::OpenSubtitles) => SUBTITLES_AGENT,
        Some(Service::Tmdb | Service::MdbList | Service::IntroDb) | None => "Tern",
    };
    let mut out = format!(
        "{method} {} HTTP/1.1\r\nHost: {}\r\nUser-Agent: {agent}\r\nAccept: {}\r\n\
         Accept-Encoding: identity\r\nConnection: close\r\n",
        req.target, req.host, req.accept
    );
    if let Some(body) = &req.body {
        out.push_str(&format!(
            "Content-Type: application/json\r\nContent-Length: {}\r\n",
            body.len()
        ));
    }
    let subtitles = matches!(req.host, SUBTITLES_HOST | SUBTITLES_VIP_HOST);
    if let Some(key) = req.api_key.as_deref().filter(|_| subtitles) {
        out.push_str("Api-Key: ");
        out.push_str(key);
        out.push_str("\r\n");
    }
    let takes_token = subtitles || req.host == API_HOST;
    if let Some(token) = req.bearer.as_deref().filter(|_| takes_token) {
        out.push_str("Authorization: Bearer ");
        out.push_str(token);
        out.push_str("\r\n");
    }
    out.push_str("\r\n");
    let mut out = out.into_bytes();
    if let Some(body) = &req.body {
        out.extend_from_slice(body);
    }
    out
}

fn io_error(e: io::Error) -> NetError {
    match e.kind() {
        io::ErrorKind::TimedOut | io::ErrorKind::WouldBlock => NetError::Timeout,
        _ => NetError::Io(e.to_string()),
    }
}

/// Whether a target fits a request line: from `/`, no space or control.
fn good_target(target: &str) -> bool {
    target.starts_with('/') && !target.bytes().any(|b| b <= b' ' || b == 0x7f)
}

/// Whether a request can be written: its target fits its line, its token and key a header each
/// (no control character: a token comes from an answer).
fn sendable(req: &Request) -> bool {
    let header = |v: &Option<String>| {
        v.as_deref()
            .is_none_or(|v| v.bytes().all(|b| (b' '..0x7f).contains(&b)))
    };
    good_target(&req.target) && header(&req.bearer) && header(&req.api_key)
}

/// One request written and its answer read: the answer and its `Location`.
pub fn exchange(
    stream: &mut dyn Stream,
    req: &Request,
    max_body: usize,
) -> Result<(Response, Option<String>), NetError> {
    if !sendable(req) {
        return Err(NetError::Refused);
    }
    stream.write_all(&request_bytes(req)).map_err(io_error)?;
    stream.flush().map_err(io_error)?;
    read_response(stream, max_body)
}

/// An answer read from `stream` to its end (or once whole: by its length or its last
/// chunk), at most `max_body` of body: the answer and its `Location`.
pub fn read_response(
    stream: &mut dyn Stream,
    max_body: usize,
) -> Result<(Response, Option<String>), NetError> {
    // the whole answer, at most its head and body's limits
    let cap = MAX_HEAD + max_body + 64 * 1024;
    let mut raw = Vec::new();
    let mut buf = [0u8; 16 * 1024];
    let mut progress = Progress::default();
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
        if let Ok(true) = progress.complete(&raw, max_body) {
            break;
        }
    }
    parse_response(&raw, max_body)
}

/// How much of an answer being read is known: where its head ends once it has come, and
/// for a chunked body where the first chunk not wholly read starts, so each read looks only
/// at what is new (not the whole answer again: linear in its length).
#[derive(Debug, Default)]
struct Progress {
    /// How far the head's end was looked for.
    searched: usize,
    /// The head's end (its blank line's start), and the head.
    head: Option<(usize, Head)>,
    /// In the body: where the next chunk starts, and the data of those before it.
    chunk: usize,
    data: usize,
}

impl Progress {
    /// Whether `raw` (what came, the bytes before as last time) holds a whole answer
    /// already: by its length, or its last chunk.
    fn complete(&mut self, raw: &[u8], max_body: usize) -> Result<bool, NetError> {
        if self.head.is_none() {
            // the blank line may have started in the last piece
            let from = self.searched.saturating_sub(3).min(raw.len());
            let Some(i) = find(&raw[from..], b"\r\n\r\n") else {
                self.searched = raw.len();
                return Ok(false);
            };
            let end = from + i;
            self.head = Some((end, parse_head(&raw[..end])?));
        }
        let Some((end, head)) = &self.head else {
            return Ok(false);
        };
        let body = raw.get(end + 4..).unwrap_or_default();
        if !head.chunked {
            return Ok(head.length.is_some_and(|n| body.len() >= n));
        }
        loop {
            let rest = body.get(self.chunk..).unwrap_or_default();
            match next_chunk(rest, max_body.saturating_sub(self.data))? {
                None => return Ok(false),
                Some(Chunk::Last) => return Ok(true),
                Some(Chunk::Data { size, len, .. }) => {
                    self.data += size;
                    self.chunk += len;
                }
            }
        }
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
    rate: RateLimit,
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
        rate: RateLimit::default(),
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
            "x-ratelimit-limit" => h.rate.limit = value.parse().ok(),
            "x-ratelimit-remaining" => h.rate.remaining = value.parse().ok(),
            "x-ratelimit-reset" => h.rate.reset = value.parse().ok(),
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

/// A chunk at a body's start.
enum Chunk {
    /// Its data is `start..start + size` of what was given; `len` bytes in all, its end
    /// included.
    Data {
        start: usize,
        size: usize,
        len: usize,
    },
    /// The last chunk (trailers may follow: what matters has come).
    Last,
}

/// The longest chunk-size line taken (a size and its extensions).
const MAX_CHUNK_LINE: usize = 4096;

/// The chunk at the start of `body`, once it has wholly come (none before); its data at most
/// `room` bytes.
fn next_chunk(body: &[u8], room: usize) -> Result<Option<Chunk>, NetError> {
    let line = &body[..body.len().min(MAX_CHUNK_LINE)];
    let Some(eol) = find(line, b"\r\n") else {
        if body.len() >= MAX_CHUNK_LINE {
            return Err(NetError::BadResponse("a bad chunk size"));
        }
        return Ok(None);
    };
    let size_text =
        std::str::from_utf8(&body[..eol]).map_err(|_| NetError::BadResponse("a bad chunk size"))?;
    let size_text = size_text.split(';').next().unwrap_or_default().trim();
    if size_text.is_empty() || size_text.len() > 8 {
        return Err(NetError::BadResponse("a bad chunk size"));
    }
    let size = usize::from_str_radix(size_text, 16)
        .map_err(|_| NetError::BadResponse("a bad chunk size"))?;
    if size == 0 {
        return Ok(Some(Chunk::Last));
    }
    if size > room {
        return Err(NetError::TooLarge);
    }
    let start = eol + 2;
    if body.len() < start + size + 2 {
        return Ok(None);
    }
    if &body[start + size..start + size + 2] != b"\r\n" {
        return Err(NetError::BadResponse("a chunk without its end"));
    }
    Ok(Some(Chunk::Data {
        start,
        size,
        len: start + size + 2,
    }))
}

/// A chunked body's data, once its last chunk has come (none before); at most `max` bytes.
fn dechunk(body: &[u8], max: usize) -> Result<Option<Vec<u8>>, NetError> {
    let mut out = Vec::new();
    let mut at = 0;
    loop {
        let rest = body.get(at..).unwrap_or_default();
        match next_chunk(rest, max.saturating_sub(out.len()))? {
            None => return Ok(None),
            Some(Chunk::Last) => return Ok(Some(out)),
            Some(Chunk::Data { start, size, len }) => {
                out.extend_from_slice(&rest[start..start + size]);
                at += len;
            }
        }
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
            rate: head.rate,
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
