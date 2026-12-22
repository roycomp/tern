// SPDX-License-Identifier: MIT
// Copyright (C) 2026-present Tern (https://github.com/roycomp/tern)

use super::*;
use std::collections::VecDeque;
use std::sync::{Arc, Mutex};

/// What a fake connection was sent, and the answer it gives (in pieces, as TLS records come).
struct FakeStream {
    sent: Arc<Mutex<Vec<u8>>>,
    answer: VecDeque<Vec<u8>>,
}

impl Read for FakeStream {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        let Some(mut piece) = self.answer.pop_front() else {
            return Ok(0);
        };
        let n = piece.len().min(buf.len());
        buf[..n].copy_from_slice(&piece[..n]);
        if n < piece.len() {
            self.answer.push_front(piece.split_off(n));
        }
        Ok(n)
    }
}

impl Write for FakeStream {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        self.sent.lock().expect("lock").extend_from_slice(buf);
        Ok(buf.len())
    }
    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

/// A connector giving one canned answer per connection, keeping what each was sent.
#[derive(Default)]
struct FakeConnector {
    answers: VecDeque<Vec<Vec<u8>>>,
    hosts: Vec<String>,
    sent: Vec<Arc<Mutex<Vec<u8>>>>,
}

impl FakeConnector {
    fn with(answers: &[&[u8]]) -> FakeConnector {
        FakeConnector {
            answers: answers.iter().map(|a| vec![a.to_vec()]).collect(),
            ..FakeConnector::default()
        }
    }
    fn sent(&self, i: usize) -> String {
        String::from_utf8_lossy(&self.sent[i].lock().expect("lock")).into_owned()
    }
}

impl Connector for FakeConnector {
    fn connect(&mut self, host: &str, _: Instant) -> Result<Box<dyn Stream>, NetError> {
        self.hosts.push(host.to_string());
        let answer = self
            .answers
            .pop_front()
            .ok_or(NetError::Connect("no answer left".into()))?;
        let sent = Arc::new(Mutex::new(Vec::new()));
        self.sent.push(sent.clone());
        Ok(Box::new(FakeStream {
            sent,
            answer: answer.into(),
        }))
    }
}

fn api(target: &str, bearer: Option<&str>) -> Request {
    Request {
        host: API_HOST,
        target: target.into(),
        bearer: bearer.map(str::to_string),
        api_key: None,
        accept: "application/json",
        body: None,
    }
}

#[test]
fn a_request_s_bytes_and_its_token() {
    let r = api("/3/search/movie?query=Paper%20Boat", Some("tok.en"));
    assert_eq!(
        String::from_utf8(request_bytes(&r)).expect("text"),
        "GET /3/search/movie?query=Paper%20Boat HTTP/1.1\r\nHost: api.themoviedb.org\r\n\
         User-Agent: Tern\r\nAccept: application/json\r\nAccept-Encoding: identity\r\n\
         Connection: close\r\nAuthorization: Bearer tok.en\r\n\r\n"
    );
    // never to the picture host, even if a request carried one
    let pic = Request {
        host: IMAGE_HOST,
        target: "/t/p/w342/a.jpg".into(),
        bearer: Some("tok.en".into()),
        api_key: None,
        accept: "image/jpeg",
        body: None,
    };
    assert!(!String::from_utf8_lossy(&request_bytes(&pic)).contains("Authorization"));
}

#[test]
fn queries_are_encoded_and_keys_redacted() {
    assert_eq!(encode("Café & Co/1?"), "Caf%C3%A9%20%26%20Co%2F1%3F");
    assert_eq!(
        query("/3/x", &[("query", "a b"), ("api_key", "0123abcd")]),
        "/3/x?query=a%20b&api_key=0123abcd"
    );
    let r = api("/3/x?query=a%20b&api_key=0123abcd&page=1", None);
    assert_eq!(
        r.redacted(),
        "https://api.themoviedb.org/3/x?query=…&api_key=…&page=1"
    );
    assert!(!format!("{r:?}").contains("a%20b"), "a search's text");
    assert!(!format!("{r:?}").contains("0123abcd"));
    assert_eq!(query("/3/x", &[]), "/3/x");
}

#[test]
fn answers_by_length_chunks_and_end() {
    let (r, loc) = parse_response(
        b"HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: 2\r\n\r\n{}",
        100,
    )
    .expect("parsed");
    assert_eq!(
        (r.status, r.body.as_slice(), r.content_type.as_deref(), loc),
        (200, &b"{}"[..], Some("application/json"), None)
    );
    let (r, _) = parse_response(
        b"HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n3;x=y\r\nabc\r\n2\r\nde\r\n0\r\n\r\n",
        100,
    )
    .expect("chunked");
    assert_eq!(r.body, b"abcde");
    let (r, _) = parse_response(b"HTTP/1.0 404 Not Found\r\n\r\nnothing", 100).expect("to the end");
    assert_eq!((r.status, r.body.as_slice()), (404, &b"nothing"[..]));
    let (r, _) = parse_response(
        b"HTTP/1.1 429 Too Many\r\nRetry-After: 7\r\nContent-Length: 0\r\n\r\n",
        100,
    )
    .expect("429");
    assert_eq!(
        (r.status, r.retry_after),
        (429, Some(Duration::from_secs(7)))
    );
    let (r, _) = parse_response(
        b"HTTP/1.1 429 Too Many\r\nRetry-After: Wed, 21 Oct 2026 07:28:00 GMT\r\n\r\n",
        100,
    )
    .expect("a date");
    assert_eq!(r.retry_after, None);
}

#[test]
fn bad_and_large_answers_are_errors() {
    let bad: &[(&[u8], NetError)] = &[
        (b"", NetError::BadResponse("the answer ends in its head")),
        (
            b"HTTP/1.1 200 OK\r\n",
            NetError::BadResponse("the answer ends in its head"),
        ),
        (b"HTTP/2 200\r\n\r\n", NetError::BadResponse("not HTTP/1.x")),
        (
            b"HTTP/1.1 2000 OK\r\n\r\n",
            NetError::BadResponse("no status"),
        ),
        (
            b"HTTP/1.1 099 OK\r\n\r\n",
            NetError::BadResponse("no status"),
        ),
        (
            b"HTTP/1.1 200 OK\r\nbroken\r\n\r\n",
            NetError::BadResponse("a header without a colon"),
        ),
        (
            b"HTTP/1.1 200 OK\r\nContent-Length: 5\r\n\r\nabc",
            NetError::BadResponse("the answer is shorter than it said"),
        ),
        (
            b"HTTP/1.1 200 OK\r\nContent-Length: 1\r\nContent-Length: 2\r\n\r\nab",
            NetError::BadResponse("two Content-Lengths"),
        ),
        (
            b"HTTP/1.1 200 OK\r\nContent-Encoding: gzip\r\n\r\n",
            NetError::BadResponse("a content coding not asked for"),
        ),
        (
            b"HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n3\r\nab",
            NetError::BadResponse("the answer ends in a chunk"),
        ),
        (
            b"HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\nzz\r\n",
            NetError::BadResponse("a bad chunk size"),
        ),
        (
            b"HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n2\r\nabXY0\r\n\r\n",
            NetError::BadResponse("a chunk without its end"),
        ),
        (
            b"HTTP/1.1 200 OK\r\nContent-Length: 11\r\n\r\n01234567890",
            NetError::TooLarge,
        ),
        (b"HTTP/1.1 200 OK\r\n\r\n01234567890", NetError::TooLarge),
        (
            b"HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\nb\r\n01234567890\r\n0\r\n\r\n",
            NetError::TooLarge,
        ),
    ];
    for (raw, want) in bad {
        assert_eq!(
            parse_response(raw, 10).err().as_ref(),
            Some(want),
            "{}",
            String::from_utf8_lossy(raw)
        );
    }
    let mut huge = b"HTTP/1.1 200 OK\r\nX: ".to_vec();
    huge.extend(std::iter::repeat_n(b'a', MAX_HEAD));
    huge.extend_from_slice(b"\r\n\r\n");
    assert_eq!(parse_response(&huge, 10).err(), Some(NetError::TooLarge));
    // every prefix of a good answer is an error or that answer, never a panic
    let good = b"HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n3\r\nabc\r\n0\r\n\r\n";
    for n in 0..good.len() {
        let _ = parse_response(&good[..n], 10);
    }
}

#[test]
fn https_reads_an_answer_in_pieces_and_stops_at_its_length() {
    let mut c = FakeConnector::default();
    c.answers.push_back(vec![
        b"HTTP/1.1 200 OK\r\nContent-Le".to_vec(),
        b"ngth: 4\r\n\r\nab".to_vec(),
        b"cd".to_vec(),
        // never read: the length says the answer is whole
        b"garbage".to_vec(),
    ]);
    let mut https = Https::new(c, Limits::default());
    let r = https.get(&api("/3/movie/1", Some("t"))).expect("answer");
    assert_eq!((r.status, r.body.as_slice()), (200, &b"abcd"[..]));
    assert_eq!(https.connector.hosts, ["api.themoviedb.org"]);
    assert!(
        https
            .connector
            .sent(0)
            .starts_with("GET /3/movie/1 HTTP/1.1\r\n")
    );
}

#[test]
fn redirects_only_to_tmdb_s_hosts_over_https() {
    let to = |loc: &str| redirected(&api("/3/a", Some("t")), loc);
    let r = to("/3/b").expect("same host");
    assert_eq!(
        (r.host, r.target.as_str(), r.bearer.as_deref()),
        (API_HOST, "/3/b", Some("t"))
    );
    let r = to("https://image.tmdb.org:443/t/p/w342/x.jpg").expect("the picture host");
    assert_eq!(
        (r.host, r.bearer),
        (IMAGE_HOST, None),
        "the token stays with its host"
    );
    let r = to("https://API.THEMOVIEDB.ORG/3/c").expect("case");
    assert_eq!(r.host, API_HOST);
    for bad in [
        "http://api.themoviedb.org/3/b",
        "https://example.org/3/b",
        "https://api.themoviedb.org.example.org/x",
        "https://api.themoviedb.org:8443/x",
        "//example.org/x",
        "ftp://api.themoviedb.org/x",
        "/3/b c",
        "https://user@api.themoviedb.org/x",
    ] {
        assert_eq!(to(bad).err(), Some(NetError::Redirect), "{bad}");
    }
    // followed, then refused after too many
    let mut c = FakeConnector::with(&[
        b"HTTP/1.1 301 Moved\r\nLocation: https://image.tmdb.org/t/p/w342/b.jpg\r\nContent-Length: 0\r\n\r\n",
        b"HTTP/1.1 200 OK\r\nContent-Length: 3\r\n\r\npic",
    ]);
    let r = Https::new(&mut c, Limits::default()).get(&api("/3/x", Some("secret-token")));
    assert_eq!(r.map(|r| r.body), Ok(b"pic".to_vec()));
    assert_eq!(c.hosts, ["api.themoviedb.org", "image.tmdb.org"]);
    assert!(c.sent(0).contains("Bearer secret-token"));
    assert!(!c.sent(1).contains("Authorization"), "{}", c.sent(1));
    let loop_: &[u8] = b"HTTP/1.1 302 Found\r\nLocation: /3/again\r\nContent-Length: 0\r\n\r\n";
    let mut c = FakeConnector::with(&[loop_; 8]);
    assert_eq!(
        Https::new(&mut c, Limits::default())
            .get(&api("/3/x", None))
            .err(),
        Some(NetError::Redirect)
    );
    assert_eq!(c.hosts.len(), MAX_REDIRECTS + 1);
    let mut c = FakeConnector::with(&[
        b"HTTP/1.1 302 Found\r\nLocation: https://elsewhere.example/x\r\n\r\n",
    ]);
    assert_eq!(
        Https::new(&mut c, Limits::default())
            .get(&api("/3/x", None))
            .err(),
        Some(NetError::Redirect)
    );
}

#[test]
fn other_hosts_and_bad_targets_are_never_sent() {
    let mut c = FakeConnector::default();
    let mut https = Https::new(&mut c, Limits::default());
    let r = Request {
        host: "example.org",
        target: "/".into(),
        bearer: None,
        api_key: None,
        accept: "*/*",
        body: None,
    };
    assert_eq!(https.get(&r).err(), Some(NetError::Refused));
    assert_eq!(
        https.get(&api("/3/a b", None)).err(),
        Some(NetError::Refused),
        "a space would split the request line"
    );
    assert_eq!(https.get(&api("3/a", None)).err(), Some(NetError::Refused));
    assert!(c.hosts.iter().all(|h| HOSTS.contains(&h.as_str())));
}

#[test]
fn a_body_over_the_cap_is_refused_while_read() {
    let mut big = b"HTTP/1.1 200 OK\r\n\r\n".to_vec();
    big.extend(std::iter::repeat_n(b'x', 200_000));
    let mut c = FakeConnector::with(&[&big]);
    let limits = Limits {
        max_body: 1000,
        ..Limits::default()
    };
    assert_eq!(
        Https::new(&mut c, limits).get(&api("/3/x", None)).err(),
        Some(NetError::TooLarge)
    );
}

/// Whether an answer is whole is found from what is new only: a chunked answer fed a byte
/// at a time is walked once (each chunk counted as it comes, never read again), whole at its
/// last chunk, as `parse_response` reads it.
#[test]
fn a_chunked_answer_read_in_pieces_is_walked_once() {
    let mut raw = b"HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n".to_vec();
    let head = raw.len();
    for _ in 0..100 {
        raw.extend_from_slice(b"10\r\n0123456789abcdef\r\n");
    }
    raw.extend_from_slice(b"0\r\n\r\n");
    let mut p = Progress::default();
    let mut last = 0;
    for n in 1..=raw.len() {
        let whole = p.complete(&raw[..n], 1 << 20).expect("an answer");
        assert_eq!(whole, n >= raw.len() - 2, "{n}");
        assert!(p.chunk >= last, "never back");
        last = p.chunk;
        // the chunks wholly come, and nothing more
        let body = n.saturating_sub(head);
        assert_eq!(p.data, 16 * (body / 22).min(100), "{n}");
    }
    assert_eq!(p.chunk, 100 * 22);
    let (r, _) = parse_response(&raw, 1 << 20).expect("parsed");
    assert_eq!(r.body.len(), 1600);
    // a chunk over the room left is refused as soon as its size is read
    let mut p = Progress::default();
    let big =
        b"HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n10\r\n0123456789abcdef\r\n10\r\n";
    assert_eq!(p.complete(big, 20), Err(NetError::TooLarge));
    // a size line that never ends
    let mut p = Progress::default();
    let mut endless = b"HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n1".to_vec();
    endless.extend(std::iter::repeat_n(b'0', 5000));
    assert!(matches!(
        p.complete(&endless, 1 << 20),
        Err(NetError::BadResponse(_))
    ));
}

/// MDBList's: a POST with its JSON body and length, its key redacted in the log, its
/// `X-RateLimit-*` read, and a POST never redirected.
#[test]
fn a_post_to_mdblist_its_limits_and_no_redirect() {
    let r = Request {
        host: MDBLIST_HOST,
        target: "/tmdb/movie?apikey=invented-KEY-1".into(),
        bearer: None,
        api_key: None,
        accept: "application/json",
        body: Some(br#"{"ids":[11,12]}"#.to_vec()),
    };
    assert_eq!(
        String::from_utf8(request_bytes(&r)).expect("text"),
        "POST /tmdb/movie?apikey=invented-KEY-1 HTTP/1.1\r\nHost: api.mdblist.com\r\n\
         User-Agent: Tern\r\nAccept: application/json\r\nAccept-Encoding: identity\r\n\
         Connection: close\r\nContent-Type: application/json\r\nContent-Length: 15\r\n\r\n\
         {\"ids\":[11,12]}"
    );
    assert_eq!(r.redacted(), "https://api.mdblist.com/tmdb/movie?apikey=…");
    assert!(!format!("{r:?}").contains("KEY"));
    let raw = b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\nX-RateLimit-Limit: 1000\r\n\
                X-RateLimit-Remaining: 997\r\nx-ratelimit-reset: 1800003600\r\n\r\n[]";
    let mut c = FakeConnector::with(&[raw]);
    let got = Https::new(&mut c, Limits::default())
        .get(&r)
        .expect("an answer");
    assert_eq!(
        got.rate,
        RateLimit {
            limit: Some(1000),
            remaining: Some(997),
            reset: Some(1_800_003_600),
        }
    );
    assert!(c.sent(0).ends_with("{\"ids\":[11,12]}"));
    let moved: &[u8] =
        b"HTTP/1.1 307 Temporary\r\nLocation: https://api.mdblist.com/x\r\nContent-Length: 0\r\n\r\n";
    let mut c = FakeConnector::with(&[moved, raw]);
    assert_eq!(
        Https::new(&mut c, Limits::default()).get(&r).err(),
        Some(NetError::Redirect)
    );
    assert_eq!(c.hosts.len(), 1, "not followed");
}

/// OpenSubtitles.com's: its key, a login's token and the name it asks for, to its API's hosts
/// only; a download link's redirect within its own hosts, and no service's to another's.
#[test]
fn opensubtitles_key_token_and_hosts() {
    let ask = |host: &'static str, target: &str| Request {
        host,
        target: target.into(),
        bearer: Some("invented.token".into()),
        api_key: Some("inventedKEY".into()),
        accept: "application/json",
        body: None,
    };
    let r = ask(
        SUBTITLES_HOST,
        "/api/v1/subtitles?languages=en&moviehash=0123456789abcdef&tmdb_id=7",
    );
    assert_eq!(
        String::from_utf8(request_bytes(&r)).expect("text"),
        format!(
            "GET /api/v1/subtitles?languages=en&moviehash=0123456789abcdef&tmdb_id=7 HTTP/1.1\r\n\
             Host: api.opensubtitles.com\r\nUser-Agent: {SUBTITLES_AGENT}\r\n\
             Accept: application/json\r\nAccept-Encoding: identity\r\nConnection: close\r\n\
             Api-Key: inventedKEY\r\nAuthorization: Bearer invented.token\r\n\r\n"
        )
    );
    assert!(SUBTITLES_AGENT.starts_with("Tern v0") || SUBTITLES_AGENT.starts_with("Tern v1"));
    assert_eq!(
        format!("{r:?}"),
        "https://api.opensubtitles.com/api/v1/subtitles?languages=en&moviehash=…&tmdb_id=7"
    );
    // neither goes where the files are, nor to another service
    for host in [SUBTITLES_FILE_HOST, API_HOST, MDBLIST_HOST, IMAGE_HOST] {
        let sent = String::from_utf8(request_bytes(&ask(host, "/a/b"))).expect("text");
        assert!(!sent.contains("Api-Key"), "{sent}");
        assert_eq!(sent.contains("Bearer"), host == API_HOST, "{sent}");
    }
    let link = ask(SUBTITLES_FILE_HOST, "/download/permission/x.srt");
    assert_eq!(link.redacted(), "https://www.opensubtitles.com/…");
    // a redirect stays with the service, and leaves the key and the token behind
    let on = redirected(&r, "https://vip-api.opensubtitles.com/api/v1/subtitles").expect("its own");
    assert_eq!(
        (on.host, on.bearer, on.api_key),
        (SUBTITLES_VIP_HOST, None, None)
    );
    let on = redirected(&r, "/api/v1/other").expect("the same host");
    assert_eq!(on.api_key.as_deref(), Some("inventedKEY"));
    for elsewhere in [
        "https://image.tmdb.org/a",
        "https://api.mdblist.com/a",
        "https://opensubtitles.com/a",
        "https://dl.opensubtitles.com.example.org/a",
    ] {
        assert_eq!(redirected(&r, elsewhere).err(), Some(NetError::Redirect));
    }
    assert_eq!(
        redirected(&api("/3/a", None), "https://www.opensubtitles.com/x").err(),
        Some(NetError::Redirect)
    );
    // a token an answer gave can't add a header
    let mut c = FakeConnector::default();
    for bad in ["a\r\nX: y", "a\u{7f}", "\u{e9}"] {
        let mut r = ask(SUBTITLES_HOST, "/a");
        r.bearer = Some(bad.into());
        assert_eq!(
            Https::new(&mut c, Limits::default()).get(&r).err(),
            Some(NetError::Refused)
        );
    }
    assert!(c.hosts.is_empty());
}

#[test]
fn a_known_url_is_https_to_a_known_host() {
    assert_eq!(
        known_url("https://www.opensubtitles.com/download/a/b.srt?x=1"),
        Some((SUBTITLES_FILE_HOST, "/download/a/b.srt?x=1".to_string()))
    );
    for bad in [
        "http://www.opensubtitles.com/a",
        "https://www.opensubtitles.com:8443/a",
        "https://me@www.opensubtitles.com/a",
        "https://www.opensubtitles.com.example.org/a",
        "https://www.opensubtitles.com/a b",
        "https://www.opensubtitles.com/a\r\nX: y",
        "https://192.0.2.7/a",
        "file:///etc/passwd",
        "",
    ] {
        assert_eq!(known_url(bad), None, "{bad}");
    }
}
