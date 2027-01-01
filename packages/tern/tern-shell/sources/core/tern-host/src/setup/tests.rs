// SPDX-License-Identifier: MIT
// Copyright (C) 2026-present Tern (https://github.com/roycomp/tern)

use super::*;
use crate::ssh::tests::FakeHelper;
use crate::wireguard::tests::{CONFIG, FakeWireGuard, SECRETS};
use tern_api::setup::{SSH_PASSWORD_MIN, SshPassword, SshSharing, SshStatus};
use tern_api::setup::{
    WireGuardConfig, WireGuardProblem, WireGuardState, WireGuardStatus, WireGuardTrouble,
};
use tern_library::arr::http::{ArrRequest, ArrTransport};
use tern_library::tmdb::http::{NetError, Request as TmdbRequest, Response, Transport};

// --- the pure parts ---

#[test]
fn only_private_senders_may_use_the_page() {
    for (ip, ok) in [
        ("192.168.200.77", true),
        ("10.1.2.3", true),
        ("172.16.0.9", true),
        ("172.32.0.9", false),
        ("8.8.8.8", false),
        ("127.0.0.1", false),
        ("169.254.1.1", false),
        ("fd12:3456::1", true),
        ("fe80::1", true),
        ("2001:db8::1", false),
        ("::1", false),
        ("::ffff:192.168.200.77", true),
        ("::ffff:8.8.8.8", false),
    ] {
        assert_eq!(private(ip.parse().expect("ip")), ok, "{ip}");
    }
}

#[test]
fn the_box_s_address_is_read_from_the_kernel_s_tables() {
    // as the kernel prints them on this machine (the network's bytes as one number)
    let hex = |a: [u8; 4]| format!("{:08X}", u32::from_ne_bytes(a));
    let route = |name: &str, to: [u8; 4], via: [u8; 4], flags: u32, metric: u32, mask: [u8; 4]| {
        format!(
            "{name}\t{}\t{}\t{flags:04X}\t0\t0\t{metric}\t{}\t0\t0\t0\n",
            hex(to),
            hex(via),
            hex(mask)
        )
    };
    const ANY: [u8; 4] = [0; 4];
    const HEAD: &str =
        "Iface\tDestination\tGateway \tFlags\tRefCnt\tUse\tMetric\tMask\t\tMTU\tWindow\tIRTT\n";
    let lan = |name: &str| name.starts_with("eth") || name.starts_with("wlan");
    // the box: two LANs, and a tunnel that would answer for everything else
    let source = |to: Ipv4Addr| match to.octets() {
        [10, 20, 30, _] => Some(Ipv4Addr::new(10, 20, 30, 40)),
        [192, 168, 50, _] => Some(Ipv4Addr::new(192, 168, 50, 7)),
        _ => Some(Ipv4Addr::new(10, 99, 0, 2)),
    };
    let address =
        |routes: &[String]| lan_address(&format!("{HEAD}{}", routes.concat()), &lan, &source);
    let wired = route("eth0", ANY, [10, 20, 30, 1], 3, 0, ANY);
    let wifi = route("wlan0", ANY, [192, 168, 50, 1], 3, 600, ANY);
    let wired_net = route("eth0", [10, 20, 30, 0], ANY, 1, 0, [255, 255, 255, 0]);
    let tunnel = route("tern-wg0", ANY, ANY, 1, 0, ANY);
    let tunnel_net = route("tern-wg0", [10, 99, 0, 0], ANY, 1, 0, [255, 255, 255, 0]);
    let box_ = Some(Ipv4Addr::new(10, 20, 30, 40));
    // the tunnel down, then up, also with routes of its own before the LAN's
    assert_eq!(address(&[wired.clone(), wired_net.clone()]), box_);
    assert_eq!(
        address(&[tunnel, tunnel_net.clone(), wired.clone(), wired_net.clone()]),
        box_
    );
    // the lowest metric's router first
    assert_eq!(address(&[wifi.clone(), wired]), box_);
    assert_eq!(address(&[wifi]), Some(Ipv4Addr::new(192, 168, 50, 7)));
    // no router: the subnet it is connected to
    assert_eq!(address(&[tunnel_net.clone(), wired_net]), box_);
    // nothing of a LAN, a route that is down, garbage: none
    let down = route("eth0", ANY, [10, 20, 30, 1], 2, 0, ANY);
    for none in [
        vec![],
        vec![tunnel_net],
        vec![down],
        vec!["eth0 zz\n\n".into()],
    ] {
        assert_eq!(address(&none), None, "{none:?}");
    }
    let inet6 = "00000000000000000000000000000001 01 80 10 80       lo\n\
fe800000000000000000000000000001 02 40 20 80     eth0\n\
fd999999999999999999999999999999 05 80 00 80 tern-wg0\n\
fd123456789a00000000000000000023 02 40 00 00     eth0\n";
    assert_eq!(
        inet6_ula(inet6, &lan),
        Some("fd12:3456:789a::23".parse().expect("ip"))
    );
    assert_eq!(inet6_ula("garbage\n", &lan), None);

    // an address of any kind but link-local, on a LAN
    let subnet = |routes: &[String]| on_a_subnet(&format!("{HEAD}{}", routes.concat()), &lan);
    let net = |name: &str, to| route(name, to, ANY, 1, 0, [255, 255, 0, 0]);
    for there in [[10, 20, 0, 0], [100, 64, 0, 0], [203, 0, 113, 0]] {
        assert!(subnet(&[net("eth0", there)]), "{there:?}");
    }
    for none in [
        net("tern-wg0", [10, 99, 0, 0]),
        net("eth0", [169, 254, 0, 0]),
        net("eth0", [224, 0, 0, 0]),
        net("eth0", ANY),
        "eth0 zz\n\n".into(),
    ] {
        assert!(!subnet(std::slice::from_ref(&none)), "{none}");
    }
    assert!(inet6_global(inet6, &lan));
    let global = "20010db8000000000000000000000001 02 40 00 00     eth0\n";
    assert!(inet6_global(global, &lan));
    for none in [
        global.replace("00 00 ", "00 40 "),
        global.replace("eth0", "tern-wg0"),
        global.replace("40 00", "40 20"),
        "garbage\n".into(),
    ] {
        assert!(!inet6_global(&none, &lan), "{none}");
    }
}

#[test]
fn a_code_is_six_digits_and_uniform() {
    let fixed = |n: u32| move || -> io::Result<u32> { Ok(n) };
    assert_eq!(make_code(&fixed(7)).expect("code"), "000007");
    assert_eq!(make_code(&fixed(123_456_789)).expect("code"), "456789");
    // the top of the range is drawn again (so every code is as likely)
    assert!(make_code(&fixed(u32::MAX)).is_err());
    let failing = || -> io::Result<u32> { Err(io::Error::other("no")) };
    assert!(make_code(&failing).is_err());
    assert_eq!(
        url("10.77.0.5".parse().expect("ip"), 8377, "000123"),
        "http://10.77.0.5:8377/setup?code=000123"
    );
    assert_eq!(
        url("fd00::5".parse().expect("ip"), 8377, "000123"),
        "http://[fd00::5]:8377/setup?code=000123"
    );
}

#[test]
fn forms_are_decoded_and_strange_ones_refused() {
    let f = Form::parse(b"code=123456&section=tmdb&key=a%2Bb+c&empty=&flag").expect("form");
    assert_eq!(f.get("code"), Some("123456"));
    assert_eq!(f.get("key"), Some("a+b c"));
    assert_eq!(f.get("empty"), Some(""));
    assert_eq!(f.get("flag"), Some(""));
    assert_eq!(f.get("missing"), None);
    assert_eq!(
        Form::parse("name=caf%C3%A9".as_bytes())
            .expect("form")
            .get("name"),
        Some("café")
    );
    for bad in [&b"a=%zz"[..], b"a=%4", b"a=%+1", b"a=%ff"] {
        assert!(Form::parse(bad).is_none(), "{bad:?}");
    }
    assert_eq!(
        page::html("<a href=\"x\">&'"),
        "&lt;a href=&quot;x&quot;&gt;&amp;&#39;"
    );
}

fn sample() -> PageData {
    let secret = |set, last4: &str| Value::Secret {
        set,
        last4: last4.into(),
    };
    PageData {
        values: vec![
            ("library.tmdb_key".into(), secret(true, "6789")),
            ("library.mdblist_key".into(), secret(false, "")),
            (
                "radarr.url".into(),
                Value::Text("http://10.77.0.9:7878".into()),
            ),
            ("radarr.api_key".into(), secret(true, "")),
            ("sonarr.url".into(), Value::Text(String::new())),
            ("sonarr.api_key".into(), secret(false, "")),
        ],
        sources: Some(
            [
                ("films", SourceState::Mounted),
                ("shows<x>", SourceState::Waiting),
            ]
            .into_iter()
            .filter_map(|(n, state)| {
                Some(SourceInfo {
                    name: SourceName::new(n).ok()?,
                    kind: SourceKind::Smb,
                    host: "nas.example.test".into(),
                    path: "media/films".into(),
                    user: Some("viewer".into()),
                    password_set: true,
                    state,
                    from_image: false,
                })
            })
            .collect(),
        ),
        ssh: Some(SshStatus {
            on: true,
            password: SshPassword::Default,
            sharing: SshSharing::Ready,
        }),
        wireguard: Some(WireGuardStatus {
            config: WireGuardConfig::Ok,
            enabled: true,
            state: WireGuardState::Connected,
            endpoint: Some("vpn<x>.example.test:51820".into()),
            handshake: Some(Duration::from_secs(9)),
            ignored: vec!["PostUp".into(), "PostDown".into()],
            ..WireGuardStatus::none()
        }),
        helpers: Vec::new(),
    }
}

#[test]
fn the_page_is_small_self_contained_and_shows_secrets_only_as_set() {
    let none = Notice::default();
    let body = page::page(&sample(), "123456", &none);
    assert!(body.len() < 12 * 1024, "{} bytes", body.len());
    for outside in [
        "<script", "src=", "href=", "<link", "<img", "@import", "url(",
    ] {
        assert!(!body.contains(outside), "{outside}");
    }
    assert!(body.contains("set (…6789)"));
    assert!(body.contains("http://10.77.0.9:7878"));
    assert!(body.contains("default password"));
    // what the shared folders need is said with SSH off too
    let says = |password, sharing| {
        let mut d = sample();
        d.ssh = Some(SshStatus {
            on: false,
            password,
            sharing,
        });
        let body = page::page(&d, "123456", &none);
        (
            body.contains("default password"),
            body.contains("Shared folders stay closed"),
        )
    };
    use tern_api::setup::SshSharing as Sharing;
    assert_eq!(says(SshPassword::Default, Sharing::Ready), (true, false));
    assert_eq!(says(SshPassword::Default, Sharing::None), (false, false));
    assert_eq!(
        says(SshPassword::Changed, Sharing::PasswordNeeded),
        (false, true)
    );
    // every form is posted to the page with the code
    let forms = body.matches("<form ").count();
    assert_eq!(forms, body.matches("name=code value=\"123456\"").count());
    assert_eq!(
        forms,
        body.matches("<form method=post action=\"/setup#").count()
    );
    assert!(body.contains("On, connected") && body.contains("vpn&lt;x&gt;.example"));
    assert!(body.contains("PostUp, PostDown"));
    // ten sources still fit in a page of modest size
    let mut many = sample();
    if let Some(list) = many.sources.as_mut() {
        let one = list[0].clone();
        for n in 0..10 {
            let mut s = one.clone();
            s.name = SourceName::new(format!("source{n}")).expect("name");
            list.push(s);
        }
    }
    assert!(page::page(&many, "123456", &none).len() < 26 * 1024);
}

/// The places the page's forms send the browser back to, and those the page has.
fn places(body: &str) -> (Vec<String>, Vec<String>) {
    let after = |mark: &str| -> Vec<String> {
        body.split(mark)
            .skip(1)
            .map(|rest| {
                let rest = rest.trim_start_matches('"');
                let end = rest.find(['"', ' ', '>']).unwrap_or(rest.len());
                rest[..end].to_string()
            })
            .collect()
    };
    (after("action=\"/setup#"), after(" id="))
}

/// A browser shows the answer to a form at the place its address names: each is there, once,
/// and what came of the form is said in it, before its first field.
#[test]
fn what_came_of_a_form_is_said_where_it_was_sent_from() {
    let mut d = sample();
    d.helpers = vec![Service::Radarr];
    let (to, there) = places(&page::page(&d, "123456", &Notice::default()));
    assert!(to.len() > 10, "{to:?}");
    for place in &to {
        assert_eq!(there.iter().filter(|t| *t == place).count(), 1, "{place}");
    }
    for place in &there {
        let body = page::page(&d, "123456", &Notice::new(place.as_str(), "<p>SAID</p>"));
        assert_eq!(body.matches("SAID").count(), 1, "{place}");
        let at = |what: &str| body.find(what);
        let quoted = at(&format!(" id=\"{place}\"")).or_else(|| at(&format!(" id={place}>")));
        let (start, said) = (quoted.expect("the place"), at("SAID").expect("said"));
        assert!(start < said, "{place}");
        for field in ["<button", "<select", "</fieldset"] {
            assert!(
                !body[start..said].contains(field),
                "{place}: {field} before"
            );
        }
    }
    // a source that is gone: at the top
    let body = page::page(&d, "123456", &Notice::new("source-gone", "<p>SAID</p>"));
    assert!(body.find("SAID") < body.find("Save each part"));
}

// --- the server, against a stand-in loop ---

/// What the stand-in loop saw and answers.
#[derive(Default)]
struct Box_ {
    set: Vec<(String, Value)>,
    sources: Vec<SourcesRequest>,
    told: Vec<SetupEvent>,
    ended: Vec<EndReason>,
    calls: usize,
    arr: ArrPrefs,
    /// The helper's buttons pressed, and the answers to give, in order.
    helper: Vec<(ArrApp, HelperAsk)>,
    helper_says: Vec<Result<Option<HookPreview>, HookFailure>>,
}

struct Stand {
    state: Arc<Mutex<Box_>>,
    session: Option<Session>,
    url: String,
    code: String,
}

impl Stand {
    fn port(&self) -> u16 {
        self.session.as_ref().map_or(0, |s| s.port)
    }

    fn state(&self) -> std::sync::MutexGuard<'_, Box_> {
        self.state.lock().expect("state")
    }
}

pub(crate) fn config() -> SetupConfig {
    SetupConfig {
        listen: vec![SocketAddr::from((Ipv4Addr::LOCALHOST, 0))],
        private: |ip| ip.is_loopback() || private(ip),
        address: Arc::new(|| Some(IpAddr::V4(Ipv4Addr::new(10, 11, 12, 13)))),
        random: Arc::new(|| Ok(482_916)),
        session_for: Duration::from_secs(600),
        per_request: Duration::from_secs(2),
        tmdb: None,
        arr: None,
        made: Arc::new(AtomicUsize::new(0)),
    }
}

fn stand(cfg: SetupConfig, ssh: Option<Arc<SshGate>>) -> Stand {
    stand_with(
        cfg,
        Helpers {
            ssh,
            wireguard: None,
        },
    )
}

fn stand_with(cfg: SetupConfig, helpers: Helpers) -> Stand {
    let state = Arc::new(Mutex::new(Box_::default()));
    let st = state.clone();
    let post: Post = Arc::new(move |n| {
        let mut s = st.lock().expect("state");
        match n {
            SetupNote::Call { call, reply, .. } => {
                s.calls += 1;
                let r = match call {
                    Call::View => Reply::View(sample()),
                    Call::Settings(sets) => {
                        let refused = sets
                            .iter()
                            .any(|(_, v)| matches!(v, Value::Text(t) if t.contains(' ')));
                        for (k, v) in sets {
                            if k == tern_core::prefs::RADARR_URL
                                && let Value::Text(t) = &v
                            {
                                s.arr.radarr.url = tern_core::prefs::ArrUrl::parse(t);
                            }
                            if k == tern_core::prefs::RADARR_API_KEY
                                && let Value::Text(t) = &v
                            {
                                s.arr.radarr.api_key = Some(t.clone());
                            }
                            s.set.push((k.to_string(), v));
                        }
                        Reply::Settings {
                            done: if refused {
                                Err(Refusal::Invalid)
                            } else {
                                Ok(())
                            },
                            arr: Box::new(s.arr.clone()),
                        }
                    }
                    Call::Sources(SourcesRequest::List { .. }) => Reply::Sources(Ok(Vec::new())),
                    Call::Sources(r) => {
                        s.sources.push(r);
                        Reply::Sources(Ok(Vec::new()))
                    }
                    Call::Helper(app, ask) => {
                        s.helper.push((app, ask));
                        Reply::Helper(Box::new(s.helper_says.remove(0)))
                    }
                };
                let _ = reply.try_send(r);
            }
            SetupNote::Tell { event, .. } => s.told.push(event),
            SetupNote::End { reason, .. } => s.ended.push(reason),
            SetupNote::Answer(_) => {}
        }
        true
    });
    let (session, told) = Session::start(&cfg, 1, Duration::ZERO, post, helpers).expect("session");
    Stand {
        state,
        session: Some(session),
        url: told.url,
        code: told.code,
    }
}

/// One request, its whole answer: the status line, the head, the body.
fn http(port: u16, request: &[u8]) -> (String, String, String) {
    let mut s = TcpStream::connect((Ipv4Addr::LOCALHOST, port)).expect("connect");
    s.set_read_timeout(Some(Duration::from_secs(20)))
        .expect("timeout");
    s.write_all(request).expect("written");
    let mut out = Vec::new();
    let _ = s.read_to_end(&mut out);
    let text = String::from_utf8(out).expect("utf-8");
    let (head, body) = text.split_once("\r\n\r\n").unwrap_or((&text, ""));
    let status = head.lines().next().unwrap_or("").to_string();
    (status, head.to_string(), body.to_string())
}

fn get(port: u16, target: &str) -> (String, String, String) {
    http(
        port,
        format!("GET {target} HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\n\r\n").as_bytes(),
    )
}

fn post(port: u16, body: &str) -> (String, String, String) {
    http(
        port,
        format!(
            "POST /setup HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nContent-Type: application/x-www-form-urlencoded\r\n\
Content-Length: {}\r\n\r\n{body}",
            body.len()
        )
        .as_bytes(),
    )
}

#[test]
fn the_session_s_address_holds_its_code_and_its_qr_code_holds_the_address() {
    let s = stand(config(), None);
    assert_eq!(s.code, "482916");
    assert_eq!(
        s.url,
        format!("http://10.11.12.13:{}/setup?code=482916", s.port())
    );
    let fake_url = tern_api::fake::FAKE_URL;
    let qr = tern_core::qr::encode(fake_url.as_bytes()).expect("qr");
    assert_eq!(qr.modules(), tern_api::fake::fake_qr().modules.as_slice());
}

#[test]
fn every_request_needs_the_code_and_five_wrong_ones_end_the_session() {
    let mut s = stand(config(), None);
    let port = s.port();
    let (status, head, body) = get(port, "/setup");
    assert_eq!(status, "HTTP/1.0 200 OK");
    assert!(body.contains("name=code") && !body.contains("Media sources"));
    for h in [
        "Cache-Control: no-store",
        "Connection: close",
        "Referrer-Policy: no-referrer",
        "Content-Security-Policy: default-src 'none'",
    ] {
        assert!(head.contains(h), "{h}");
    }
    assert_eq!(
        s.state().calls,
        0,
        "nothing asked of the loop without the code"
    );
    for _ in 0..4 {
        let (status, _, body) = get(port, "/setup?code=111111");
        assert_eq!(status, "HTTP/1.0 403 Forbidden");
        assert!(body.contains("isn't the one"));
    }
    // a form with a wrong code is refused too, and saves nothing
    let (status, _, body) = get(port, "/setup?code=482916");
    assert_eq!(status, "HTTP/1.0 200 OK");
    assert!(body.contains("Media sources") && body.contains("set (…6789)"));
    let (status, _, _) = post(port, "code=999999&section=tmdb&key=abc");
    assert_eq!(status, "HTTP/1.0 403 Forbidden");
    assert!(s.state().set.is_empty());
    assert_eq!(s.state().ended, [EndReason::WrongCodes]);
    let session = s.session.take().expect("session");
    let end = Instant::now() + Duration::from_secs(5);
    while !session.finished() && Instant::now() < end {
        std::thread::sleep(Duration::from_millis(10));
    }
    assert!(session.finished(), "the thread ends by itself");
    drop(session);
    assert!(TcpStream::connect((Ipv4Addr::LOCALHOST, port)).is_err());
}

#[test]
fn a_sender_outside_the_lan_is_refused_before_anything() {
    let cfg = SetupConfig {
        private: |_| false,
        ..config()
    };
    let s = stand(cfg, None);
    let (status, _, body) = get(s.port(), "/setup?code=482916");
    assert_eq!(status, "HTTP/1.0 403 Forbidden");
    assert!(body.is_empty());
    assert_eq!(s.state().calls, 0);
}

#[test]
fn what_isn_t_the_page_s_is_refused() {
    let s = stand(config(), None);
    let port = s.port();
    assert_eq!(get(port, "/favicon.ico").0, "HTTP/1.0 404 Not Found");
    assert_eq!(
        http(port, b"PUT /setup HTTP/1.0\r\n\r\n").0,
        "HTTP/1.0 405 Method Not Allowed"
    );
    assert_eq!(
        http(
            port,
            b"POST /setup HTTP/1.0\r\nContent-Type: application/x-www-form-urlencoded\r\n\r\n"
        )
        .0,
        "HTTP/1.0 411 Length Required"
    );
    let big = format!(
        "POST /setup HTTP/1.0\r\nContent-Type: application/x-www-form-urlencoded\r\nContent-Length: {}\r\n\r\n",
        MAX_BODY + 1
    );
    assert_eq!(
        http(port, big.as_bytes()).0,
        "HTTP/1.0 413 Content Too Large"
    );
    assert_eq!(
        http(
            port,
            b"POST /setup HTTP/1.0\r\nContent-Type: text/plain\r\nContent-Length: 4\r\n\r\ncode"
        )
        .0,
        "HTTP/1.0 415 Unsupported Media Type"
    );
    let long_head = format!("GET /setup?code={} HTTP/1.0\r\n\r\n", "1".repeat(MAX_HEAD));
    assert_eq!(
        http(port, long_head.as_bytes()).0,
        "HTTP/1.0 431 Request Header Fields Too Large"
    );
    assert_eq!(
        http(port, b"nonsense\r\n\r\n").0,
        "HTTP/1.0 400 Bad Request"
    );
    // a Host other than the box's own address and port (DNS rebinding), none in HTTP/1.1,
    // or two: refused before anything, the code not even looked at
    for request in [
        format!("GET /setup?code=482916 HTTP/1.1\r\nHost: evil.example.test:{port}\r\n\r\n"),
        format!(
            "GET /setup?code=482916 HTTP/1.1\r\nHost: 127.0.0.1:{}\r\n\r\n",
            port ^ 1
        ),
        format!("GET /setup?code=482916 HTTP/1.1\r\nHost: 127.0.0.2:{port}\r\n\r\n"),
        "GET /setup?code=482916 HTTP/1.1\r\n\r\n".to_string(),
        format!(
            "GET /setup?code=482916 HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nHost: 127.0.0.1:{port}\r\n\r\n"
        ),
        "GET /setup?code=111111 HTTP/1.0\r\nHost: evil.example.test\r\n\r\n".to_string(),
    ] {
        assert_eq!(
            http(port, request.as_bytes()).0,
            "HTTP/1.0 400 Bad Request",
            "{request}"
        );
    }
    assert_eq!(s.state().calls, 0, "nothing asked of the loop");
    assert_eq!(
        http(port, b"GET /setup?code=482916 HTTP/1.0\r\n\r\n").0,
        "HTTP/1.0 200 OK",
        "HTTP/1.0 may give no Host"
    );
    // none of it counted as a wrong code
    assert!(s.state().ended.is_empty());
    assert_eq!(get(port, "/setup?code=482916").0, "HTTP/1.0 200 OK");
}

/// TMDB's stand-in: 200 for one key, 401 for any other.
struct Tmdb(&'static str);

impl Transport for Tmdb {
    fn get(&mut self, req: &TmdbRequest) -> Result<Response, NetError> {
        let status = if req.target.ends_with(self.0) {
            200
        } else {
            401
        };
        Ok(Response {
            status,
            ..Response::default()
        })
    }
}

/// An instance's stand-in: Radarr with the key `good`.
struct Inst(String);

impl ArrTransport for Inst {
    fn send(&mut self, _req: &ArrRequest) -> Result<Response, NetError> {
        if self.0 != "goodgoodgoodgoodgoodgoodgoodgood" {
            return Ok(Response {
                status: 401,
                ..Response::default()
            });
        }
        Ok(Response {
            status: 200,
            body: br#"{"appName":"Radarr","version":"5.9.1"}"#.to_vec(),
            ..Response::default()
        })
    }

    fn authority(&self) -> String {
        "10.77.0.9:7878".into()
    }
}

#[test]
fn each_section_is_saved_checked_told_and_no_secret_comes_back() {
    const TMDB: &str = "0123456789abcdef0123456789abcdef";
    const ARR_KEY: &str = "goodgoodgoodgoodgoodgoodgoodgood";
    const SMB_PASSWORD: &str = "smb-pass-WORD-77";
    const SSH_PASSWORD: &str = "a new root password";
    const SUBS_PASSWORD: &str = "subs-pass-WORD-88";
    let cfg = SetupConfig {
        tmdb: Some(Arc::new(
            || Some(Box::new(Tmdb(TMDB)) as Box<dyn Transport>),
        )),
        arr: Some(Arc::new(|_, _, key| {
            Box::new(Inst(key.to_string())) as Box<dyn ArrTransport>
        })),
        ..config()
    };
    let helper = Arc::new(FakeHelper::default());
    let s = stand(cfg, Some(SshGate::new(Box::new(helper.clone()))));
    let port = s.port();
    let mut bodies = Vec::new();
    let mut send = |form: String| {
        let (status, _, body) = post(port, &form);
        assert_eq!(status, "HTTP/1.0 200 OK", "{form}");
        bodies.push(body);
    };
    send(format!("code=482916&section=tmdb&key={TMDB}"));
    send("code=482916&section=tmdb&key=ffffffffffffffffffffffffffffffff".into());
    send("code=482916&section=mdblist&key=mdb-key-1234567890".into());
    send(format!(
        "code=482916&section=opensubtitles&key=app-key-1234567890&user=some-one&password={SUBS_PASSWORD}"
    ));
    send("code=482916&section=opensubtitles&clear=1&user=".into());
    send("code=482916&section=opensubtitles&key=&user=some-one&password=".into());
    send(format!(
        "code=482916&section=radarr&url=http%3A%2F%2F10.77.0.9%3A7878&key={ARR_KEY}"
    ));
    send(format!(
        "code=482916&section=sources&action=add&name=films&type=smb&host=nas.example.test\
&path=media%2Ffilms&user=viewer&password={SMB_PASSWORD}"
    ));
    send("code=482916&section=sources&action=add&name=..bad&type=nfs&host=h&path=p".into());
    send("code=482916&section=sources&action=remove&name=films".into());
    send(format!(
        "code=482916&section=ssh&ssh=on&password={}&password2=other-password",
        SSH_PASSWORD.replace(' ', "+")
    ));
    send(format!(
        "code=482916&section=ssh&ssh=on&password={p}&password2={p}",
        p = SSH_PASSWORD.replace(' ', "+")
    ));
    send("code=482916&section=ssh&ssh=on&password=short&password2=short".into());
    send("code=482916&section=tmdb".into());
    let st = s.state();
    let sections: Vec<(Section, SectionResult)> = st
        .told
        .iter()
        .filter_map(|e| match e {
            SetupEvent::Section { section, result } => Some((*section, result.clone())),
            _ => None,
        })
        .collect();
    use SectionRefusal as R;
    use SectionResult as S;
    assert_eq!(
        sections,
        [
            (Section::Tmdb, S::Saved),
            (Section::Tmdb, S::CheckFailed(CheckFailure::KeyRefused)),
            (Section::Mdblist, S::SavedUnchecked),
            (Section::OpenSubtitles, S::SavedUnchecked),
            (Section::OpenSubtitles, S::SavedUnchecked),
            (Section::OpenSubtitles, S::SavedUnchecked),
            (Section::Radarr, S::Saved),
            (Section::Sources, S::SavedUnchecked),
            (
                Section::Sources,
                S::Refused(R::Sources(SourcesError::BadName))
            ),
            (Section::Ssh, S::Refused(R::Mismatch)),
            (Section::Ssh, S::Saved),
            (
                Section::Ssh,
                S::Refused(R::Ssh(SshError::Refused(
                    tern_api::setup::PasswordProblem::TooShort
                )))
            ),
        ]
    );
    // the remove without "sure", and the empty form, changed nothing and told nothing
    assert_eq!(st.sources.len(), 1);
    // the same paths as Settings: the settings' keys and the sources' request
    let keys: Vec<&str> = st.set.iter().map(|(k, _)| k.as_str()).collect();
    assert_eq!(
        keys,
        [
            "library.tmdb_key",
            "library.tmdb_key",
            "library.mdblist_key",
            "library.opensubtitles_key",
            "library.opensubtitles_user",
            "library.opensubtitles_password",
            "library.opensubtitles_key",
            "library.opensubtitles_user",
            "library.opensubtitles_password",
            "library.opensubtitles_user",
            "radarr.url",
            "radarr.api_key"
        ]
    );
    assert!(matches!(
        &st.sources[0],
        SourcesRequest::Add { draft, .. }
            if draft.password.as_ref().map(SecretText::expose) == Some(SMB_PASSWORD)
    ));
    assert_eq!(
        helper.state.lock().expect("helper").status.password,
        SshPassword::Changed
    );
    assert!(SSH_PASSWORD.len() >= SSH_PASSWORD_MIN);
    // nothing secret in any answer, nor in what the UI is told
    let told = format!("{:?}", st.told);
    for secret in [
        TMDB,
        ARR_KEY,
        SMB_PASSWORD,
        SSH_PASSWORD,
        SUBS_PASSWORD,
        "app-key-1234567890",
        "mdb-key-1234567890",
    ] {
        for b in &bodies {
            assert!(!b.contains(secret), "{secret} in a page");
            assert!(!b.contains(&secret.replace(' ', "+")), "{secret} in a page");
        }
        assert!(!told.contains(secret), "{secret} told");
    }
    let calls = helper.state.lock().expect("helper").calls.clone();
    assert!(!format!("{calls:?}").contains(SSH_PASSWORD));
    assert!(bodies.iter().all(|b| b.len() < 12 * 1024));
}

fn helper_preview(update: bool) -> HookPreview {
    use tern_api::library::HookEvent;
    HookPreview {
        app: ArrApp::Radarr,
        instance_name: "Radarr <4K>".into(),
        version: "5.9.1".into(),
        name: "Tern (box)".into(),
        url: "http://10.77.0.5:8376/tern/0123/radarr".into(),
        events: vec![HookEvent::Import, HookEvent::TitleDeleted],
        update,
    }
}

/// The Tern helper's buttons: offered once the instance is set, installed only by the second
/// one, after the page has shown what would be added; removed only when sure.
#[test]
fn the_helper_is_shown_first_and_installed_only_at_the_user_s_word() {
    let part = |body: &str, name: &str| {
        let from = body
            .find(&format!("<fieldset id={name}>"))
            .expect("section");
        let rest = &body[from..];
        rest[..rest.find("</fieldset>").expect("its end")].to_string()
    };
    // Radarr set up, Sonarr not
    let body = page::page(&sample(), "123456", &Notice::default());
    assert!(part(&body, "radarr").contains("Install it in Radarr"));
    let sonarr = part(&body, "sonarr");
    assert!(sonarr.contains("Save Sonarr's address and API key first"));
    assert!(!sonarr.contains("value=preview"));
    // one installed: checked or removed
    let mut d = sample();
    d.helpers = vec![Service::Radarr];
    let radarr = part(&page::page(&d, "123456", &Notice::default()), "radarr");
    assert!(radarr.contains("Installed in Radarr") && radarr.contains("value=remove"));
    assert!(!radarr.contains("Install it in Radarr"));

    let s = stand(config(), None);
    s.state().helper_says = vec![
        Ok(Some(helper_preview(false))),
        Ok(None),
        Ok(Some(helper_preview(true))),
        Err(HookFailure::NameTaken),
        Err(HookFailure::Refused("<b>no</b>".into())),
        Ok(None),
    ];
    let press = |fields: &str| {
        let (status, _, body) = post(s.port(), &format!("code=482916&{fields}"));
        assert_eq!(status, "HTTP/1.0 200 OK", "{fields}");
        body
    };
    let asked = part(&press("section=radarr&action=preview"), "radarr");
    for said in [
        "Add the Tern helper to Radarr?",
        "Radarr &lt;4K&gt; 5.9.1",
        "Tern (box)",
        "http://10.77.0.5:8376/tern/0123/radarr",
        "a file is added; a film is deleted",
        "value=install>Yes, add it",
    ] {
        assert!(asked.contains(said), "{said}");
    }
    assert_eq!(s.state().helper, [(ArrApp::Radarr, HelperAsk::Preview)]);
    assert!(part(&press("section=radarr&action=install"), "radarr").contains("is installed"));
    assert!(part(&press("section=sonarr&action=preview"), "sonarr").contains("Yes, update it"));
    let taken = part(&press("section=sonarr&action=install"), "sonarr");
    assert!(taken.contains("already has an entry with Tern's name") && taken.contains("Delete it"));
    assert!(press("section=sonarr&action=install").contains("&lt;b&gt;no&lt;/b&gt;"));
    // a removal not said to be sure, and an unknown button, ask nothing
    assert!(press("section=radarr&action=remove").contains("Nothing changed"));
    assert!(press("section=radarr&action=what").contains("Nothing changed"));
    assert!(press("section=radarr&action=remove&sure=1").contains("removed from Radarr"));
    let st = s.state();
    use HelperAsk::{Install, Preview, Remove};
    assert_eq!(
        st.helper,
        [
            (ArrApp::Radarr, Preview),
            (ArrApp::Radarr, Install),
            (ArrApp::Sonarr, Preview),
            (ArrApp::Sonarr, Install),
            (ArrApp::Sonarr, Install),
            (ArrApp::Radarr, Remove),
        ]
    );
    // none of the buttons saved a setting
    assert!(st.set.is_empty() && st.told.is_empty());
    drop(st);
    // without the code, nothing is asked
    post(s.port(), "code=000000&section=radarr&action=install");
    assert_eq!(s.state().helper.len(), 6);
}

/// SSH asked on with a new password: the password first, SSH on only once it is set; a
/// password that fails leaves SSH off.
#[test]
fn ssh_is_switched_on_only_after_its_new_password() {
    const PASSWORD: &str = "a+new+root+password";
    let form = format!("code=482916&section=ssh&ssh=on&password={PASSWORD}&password2={PASSWORD}");
    let helper = Arc::new(FakeHelper::default());
    {
        let mut h = helper.state.lock().expect("helper");
        h.status.on = false;
        h.fail_password = Some(SshError::Failed);
    }
    let s = stand(config(), Some(SshGate::new(Box::new(helper.clone()))));
    let (status, _, _) = post(s.port(), &form);
    assert_eq!(status, "HTTP/1.0 200 OK");
    {
        let mut h = helper.state.lock().expect("helper");
        assert!(!h.status.on, "SSH stays off when its password fails");
        assert!(
            !h.calls.iter().any(|c| c.starts_with("switch")),
            "{:?}",
            h.calls
        );
        h.fail_password = None;
        h.calls.clear();
    }
    let (status, _, _) = post(s.port(), &form);
    assert_eq!(status, "HTTP/1.0 200 OK");
    let h = helper.state.lock().expect("helper");
    assert!(h.status.on && h.status.password == SshPassword::Changed);
    let order: Vec<&str> = h
        .calls
        .iter()
        .map(String::as_str)
        .filter(|c| *c != "status")
        .collect();
    assert_eq!(order, ["set-password (19 bytes)", "switch true"]);
    drop(h);
    let told: Vec<SectionResult> = s
        .state()
        .told
        .iter()
        .filter_map(|e| match e {
            SetupEvent::Section { result, .. } => Some(result.clone()),
            _ => None,
        })
        .collect();
    assert_eq!(
        told,
        [
            SectionResult::Refused(SectionRefusal::Ssh(SshError::Failed)),
            SectionResult::Saved
        ]
    );
}

/// SSH off with a new password: set all the same, the shared folders open with it. Without
/// one, only the switch.
#[test]
fn a_new_password_is_set_with_ssh_off_too() {
    const PASSWORD: &str = "a+new+root+password";
    let helper = Arc::new(FakeHelper::default());
    let s = stand(config(), Some(SshGate::new(Box::new(helper.clone()))));
    for (password, calls) in [
        (PASSWORD, &["set-password (19 bytes)", "switch false"][..]),
        ("", &["switch false"][..]),
    ] {
        helper.state.lock().expect("helper").calls.clear();
        let form =
            format!("code=482916&section=ssh&ssh=off&password={password}&password2={password}");
        assert_eq!(post(s.port(), &form).0, "HTTP/1.0 200 OK");
        let h = helper.state.lock().expect("helper");
        let asked = h.calls.iter().map(String::as_str);
        let order: Vec<&str> = asked.filter(|c| *c != "status").collect();
        assert_eq!(order, calls);
        assert!(!h.status.on && h.status.password == SshPassword::Changed);
    }
}

/// A form as a browser writes one with a file: each part's name, its file's name, its bytes.
fn post_multipart(port: u16, parts: &[(&str, Option<&str>, &[u8])]) -> (String, String, String) {
    let mut body = Vec::new();
    for (name, file, bytes) in parts {
        let file = file.map_or(String::new(), |f| {
            format!("; filename=\"{f}\"\r\nContent-Type: application/octet-stream")
        });
        body.extend_from_slice(
            format!("--Bound4ry\r\nContent-Disposition: form-data; name=\"{name}\"{file}\r\n\r\n")
                .as_bytes(),
        );
        body.extend_from_slice(bytes);
        body.extend_from_slice(b"\r\n");
    }
    body.extend_from_slice(b"--Bound4ry--\r\n");
    let mut request = format!(
        "POST /setup HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\n\
Content-Type: multipart/form-data; boundary=Bound4ry\r\nContent-Length: {}\r\n\r\n",
        body.len()
    )
    .into_bytes();
    request.extend_from_slice(&body);
    http(port, &request)
}

fn wireguard_stand() -> (Stand, Arc<FakeWireGuard>) {
    let helper = Arc::new(FakeWireGuard::default());
    let gate = WireGuardGate::new(Box::new(helper.clone()));
    let s = stand_with(
        config(),
        Helpers {
            ssh: None,
            wireguard: Some(gate),
        },
    );
    (s, helper)
}

const CODE: (&str, Option<&str>, &[u8]) = ("code", None, b"482916");
const SECTION: (&str, Option<&str>, &[u8]) = ("section", None, b"wireguard");

#[test]
fn a_wireguard_config_is_taken_as_text_or_file_and_never_shown_again() {
    let (s, helper) = wireguard_stand();
    let port = s.port();
    let mut bodies = Vec::new();
    let (_, _, body) = get(port, "/setup?code=482916");
    assert!(body.contains("Not set up") && body.contains("enctype=multipart/form-data"));
    assert!(!body.contains("value=remove>Remove</button></form><form method=post"));
    // pasted, no file picked (its part is there, empty)
    let text = ("config", None, CONFIG.as_bytes());
    let (status, _, body) = post_multipart(port, &[CODE, SECTION, ("file", Some(""), b""), text]);
    assert_eq!(status, "HTTP/1.0 200 OK");
    assert!(body.contains("Saved. Connecting") && body.contains("Show the state now"));
    assert!(body.contains("On, connecting") && body.contains("vpn.example.test:51820"));
    assert_eq!(helper.lock().given, CONFIG.as_bytes());
    bodies.push(body);
    // the state later, by the page's own button
    {
        let mut h = helper.lock();
        h.status.state = WireGuardState::Connected;
        h.given.clear();
    }
    let (_, _, body) = get(port, "/setup?code=482916");
    assert!(body.contains("On, connected"));
    bodies.push(body);
    // a file, which goes before the text
    let file = format!("# a file\r\n{CONFIG}");
    let (_, _, body) = post_multipart(
        port,
        &[
            CODE,
            SECTION,
            ("file", Some("home; \u{e9}.conf"), file.as_bytes()),
            ("config", None, b"something else"),
        ],
    );
    assert!(body.contains("Saved. Connecting") && !body.contains("home;"));
    assert_eq!(helper.lock().given, file.as_bytes(), "byte for byte");
    bodies.push(body);
    // off, on, and removed only when sure
    for (form, words) in [
        ("action=off", "Turned off"),
        ("action=on", "Turned on. Connecting"),
        ("action=remove", "Nothing changed"),
        ("action=remove&sure=1", "Removed"),
        ("action=on", "there is no config yet"),
        ("action=other", "Nothing changed"),
        ("config=%5BInterface%5D", "Nothing changed"),
    ] {
        let (status, _, body) = post(port, &format!("code=482916&section=wireguard&{form}"));
        assert_eq!(status, "HTTP/1.0 200 OK");
        assert!(body.contains(words), "{form}: {body}");
        bodies.push(body);
    }
    let calls: Vec<String> = (helper.lock().calls.iter())
        .filter(|c| *c != "status")
        .cloned()
        .collect();
    assert_eq!(
        calls,
        [
            format!("import ({} bytes)", CONFIG.len()),
            format!("import ({} bytes)", file.len()),
            "switch false".into(),
            "switch true".into(),
            "remove".into()
        ]
    );
    use SectionResult as S;
    let told: Vec<SetupEvent> = [
        S::SavedUnchecked,
        S::SavedUnchecked,
        S::Saved,
        S::Saved,
        S::Saved,
        S::Refused(SectionRefusal::WireGuard(WireGuardError::NoConfig)),
    ]
    .map(|result| SetupEvent::Section {
        section: Section::WireGuard,
        result,
    })
    .into();
    assert_eq!(s.state().told, told);
    let shown = format!("{:?}{bodies:?}", s.state().told);
    for secret in SECRETS {
        assert!(!shown.contains(secret), "{secret}");
    }
    assert!(bodies.iter().all(|b| b.len() < 14 * 1024));
}

#[test]
fn each_refusal_of_a_config_has_its_own_plain_words() {
    let (s, helper) = wireguard_stand();
    let mut seen = Vec::new();
    for p in WireGuardProblem::ALL {
        helper.lock().refuse = Some(p);
        let (_, _, body) = post_multipart(
            s.port(),
            &[CODE, SECTION, ("config", None, CONFIG.as_bytes())],
        );
        let words = (body.split("WireGuard: not saved: ").nth(1))
            .and_then(|b| b.split("</p>").next())
            .unwrap_or_else(|| panic!("{p:?}: {body}"))
            .to_string();
        assert!(words.len() > 30 && !seen.contains(&words), "{p:?}: {words}");
        seen.push(words);
        assert!(body.contains("Not set up"), "nothing changed");
    }
    assert!(
        seen.iter()
            .any(|w| w.contains("AllowedIPs must include 0.0.0.0/0"))
    );
    // nothing given: nothing asked of the helper, nothing told
    let (before, told) = (helper.lock().calls.len(), s.state().told.len());
    let (_, _, body) = post_multipart(s.port(), &[CODE, SECTION, ("config", None, b" \r\n")]);
    assert!(body.contains("Nothing to save"));
    assert_eq!(helper.lock().calls.len(), before + 1, "the page's status");
    assert_eq!(s.state().told.len(), told);
    // no helper on this system
    let none = stand(config(), None);
    let (_, _, body) = post_multipart(
        none.port(),
        &[CODE, SECTION, ("config", None, CONFIG.as_bytes())],
    );
    assert!(body.contains("can't be used on this system"));
}

#[test]
fn wireguard_s_state_is_said_in_words() {
    let say = |config, enabled, state, trouble| {
        let mut d = sample();
        d.wireguard = Some(WireGuardStatus {
            config,
            enabled,
            state,
            trouble,
            ..WireGuardStatus::none()
        });
        page::page(&d, "123456", &Notice::default())
    };
    use WireGuardConfig as C;
    use WireGuardState as S;
    use WireGuardTrouble as T;
    for (config, enabled, state, trouble, words, off, on, look) in [
        (
            C::None,
            false,
            S::Off,
            None,
            "Now: Not set up.",
            false,
            false,
            false,
        ),
        (C::Ok, false, S::Off, None, "Now: Off.", false, true, false),
        (
            C::Ok,
            true,
            S::Connecting,
            None,
            "Now: On, connecting.",
            true,
            false,
            true,
        ),
        (
            C::Ok,
            true,
            S::Connected,
            None,
            "Now: On, connected.",
            true,
            false,
            true,
        ),
        (
            C::Ok,
            true,
            S::Failed,
            Some(T::NoHandshake),
            "On, not connected: the VPN server doesn't answer",
            true,
            false,
            true,
        ),
        (
            C::Invalid(WireGuardProblem::NoPeer),
            false,
            S::Off,
            None,
            "Off, but its config can't be used: its [Peer] part",
            false,
            false,
            false,
        ),
    ] {
        let body = say(config, enabled, state, trouble);
        assert!(body.contains(words), "{words}");
        assert_eq!(body.contains("value=off>Turn off"), off, "{words}");
        assert_eq!(body.contains("value=on>Turn on"), on, "{words}");
        assert_eq!(body.contains("Show the state now"), look, "{words}");
    }
    let mut d = sample();
    d.wireguard = None;
    let body = page::page(&d, "123456", &Notice::default());
    assert!(body.contains("state can't be read"));
}

#[test]
fn hostile_file_forms_change_nothing() {
    let (s, helper) = wireguard_stand();
    let port = s.port();
    let config = ("config", None, CONFIG.as_bytes());
    // the code: none, a wrong one, twice
    let (_, _, body) = post_multipart(port, &[SECTION, config]);
    assert!(body.contains("name=code") && !body.contains("Media sources"));
    let (status, _, _) = post_multipart(port, &[("code", None, b"111111"), SECTION, config]);
    assert_eq!(status, "HTTP/1.0 403 Forbidden");
    let bad = "HTTP/1.0 400 Bad Request";
    assert_eq!(post_multipart(port, &[CODE, CODE, SECTION, config]).0, bad);
    // another section's form doesn't come so
    for section in [&b"tmdb"[..], b"ssh", b"", b"\xff"] {
        let parts = [CODE, ("section", None, section), ("key", None, b"abc")];
        assert_eq!(post_multipart(port, &parts).0, bad);
    }
    let raw = |kind: &str, length: usize, body: &str| {
        http(
            port,
            format!(
                "POST /setup HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nContent-Type: {kind}\r\n\
Content-Length: {length}\r\n\r\n{body}"
            )
            .as_bytes(),
        )
    };
    let form = "multipart/form-data; boundary=b";
    assert_eq!(raw(form, 5, "hello").0, bad);
    assert_eq!(raw(form, 0, "").0, bad);
    for kind in ["multipart/form-data", "multipart/mixed; boundary=b"] {
        assert_eq!(
            raw(kind, 5, "hello").0,
            "HTTP/1.0 415 Unsupported Media Type"
        );
    }
    // a photo picked by mistake: the browser gets to the words, though it sends it all
    let photo = "x".repeat(3 * 1024 * 1024);
    let (status, _, body) = raw(form, photo.len(), &photo);
    assert_eq!(status, "HTTP/1.0 413 Content Too Large");
    assert!(body.contains("too large to be a WireGuard config"));
    assert!(helper.lock().calls.iter().all(|c| c == "status"));
    assert!(helper.lock().given.is_empty());
    assert!(s.state().told.is_empty() && s.state().set.is_empty());
    assert!(s.state().ended.is_empty());
}

/// The server ends the session itself (five wrong codes) while the loop's queue is full: its
/// note dropped, the socket is closed all the same, and the loop finds why.
#[test]
fn a_session_the_server_ends_closes_though_its_note_is_dropped() {
    let post: Post = Arc::new(|n| !matches!(n, SetupNote::End { .. }));
    let (session, told) =
        Session::start(&config(), 1, Duration::ZERO, post, Helpers::default()).expect("session");
    let port = session.port;
    assert!(told.url.contains(&port.to_string()));
    assert_eq!(session.ended_itself(), None);
    for _ in 0..WRONG_CODES {
        get(port, "/setup?code=111111");
    }
    let end = Instant::now() + Duration::from_secs(5);
    while !session.finished() && Instant::now() < end {
        std::thread::sleep(Duration::from_millis(10));
    }
    assert!(session.finished(), "the thread ends by itself");
    assert_eq!(session.ended_itself(), Some(EndReason::WrongCodes));
    assert!(
        TcpStream::connect((Ipv4Addr::LOCALHOST, port)).is_err(),
        "closed before the loop drops the session"
    );
    drop(session);
}

#[test]
fn stopping_closes_the_port_at_once() {
    let mut s = stand(config(), None);
    let port = s.port();
    let session = s.session.take().expect("session");
    session.stop();
    assert!(TcpStream::connect((Ipv4Addr::LOCALHOST, port)).is_err());
    drop(session);
}

/// The only place a session is made: the loop's answer to a UI's `Start`.
#[test]
fn no_other_path_starts_a_session() {
    fn walk(dir: &std::path::Path, out: &mut Vec<std::path::PathBuf>) {
        for e in std::fs::read_dir(dir).expect("dir").flatten() {
            let p = e.path();
            if p.is_dir() {
                walk(&p, out);
            } else if p.extension().is_some_and(|x| x == "rs") {
                out.push(p);
            }
        }
    }
    let src = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
    let mut files = Vec::new();
    walk(&src, &mut files);
    let mut found = Vec::new();
    for f in files {
        let text = std::fs::read_to_string(&f).expect("source");
        let name = f
            .strip_prefix(&src)
            .expect("under src")
            .display()
            .to_string();
        if name.ends_with("tests.rs") || name.contains("/tests/") {
            continue;
        }
        let mut in_fn = "";
        for line in text.lines() {
            let bare = line
                .trim_start()
                .trim_start_matches("pub(crate) ")
                .trim_start_matches("pub ");
            if let Some(rest) = bare.strip_prefix("fn ") {
                in_fn = rest.split('(').next().unwrap_or("");
            }
            if line.contains("Session::start(") && !line.trim_start().starts_with("//") {
                found.push(format!("{name}:{in_fn}"));
            }
        }
    }
    assert_eq!(found, ["shell.rs:setup_request"]);
}
