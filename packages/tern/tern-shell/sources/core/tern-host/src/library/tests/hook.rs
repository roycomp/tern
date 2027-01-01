// SPDX-License-Identifier: MIT
// Copyright (C) 2026-present Tern (https://github.com/roycomp/tern)

//! The notification entries end to end: a stand-in Radarr on 127.0.0.1 (invented answers in
//! API v3's shape, its notifications kept in memory) that really calls the URL it is given,
//! as Radarr's test does, the library's threads and the box's listener. An entry previewed,
//! installed, its calls reaching the library, removed; a test said done but never received;
//! the listener refusing what isn't its instance's; a call from another address; and only
//! GETs sent to an instance unless the user asks.

use std::io::{Read, Write};
use std::net::{SocketAddr, TcpListener, TcpStream};
use std::sync::atomic::{AtomicBool, Ordering};

use super::*;
use tern_api::library::{ArrApp, HookChange, HookFailure, HookState};
use tern_core::json::{self, Value};
use tern_core::prefs::{ArrInstance, ArrPrefs, ArrUrl};
use tern_library::recognise::Recognised;
use tern_library::store::Library;

/// An invented key, of the instances' shape.
const KEY: &str = "0f1e2d3c4b5a69788796a5b4c3d2e1f0";
const BOX_ID: &str = "a1b2c3d4e5f60718293a4b5c6d7e8f90";
const SECRET: &str = "1234567890abcdef1234567890abcdef1234567890abcdef1234567890abcdef";

/// The stand-in's state.
#[derive(Default)]
struct Inst {
    entries: Vec<Value>,
    next_id: i64,
    /// Every call, `METHOD /path` (no query).
    calls: Vec<String>,
    /// Its test says done without calling the URL.
    fake_test: bool,
    /// After an update, reading an entry by its id fails (`500`).
    put_breaks_reads: bool,
    /// An update is made but its answer never sent.
    put_unanswered: bool,
    put_done: bool,
}

/// A Radarr on 127.0.0.1.
struct Radarr {
    addr: SocketAddr,
    inst: Arc<Mutex<Inst>>,
    stop: Arc<AtomicBool>,
    thread: Option<std::thread::JoinHandle<()>>,
}

const TEMPLATE: &str = r#"{"id":0,"name":"","implementation":"Webhook","implementationName":"Webhook","configContract":"WebhookSettings","fields":[{"order":0,"name":"url","value":null},{"order":1,"name":"method","value":1},{"order":2,"name":"username","value":null},{"order":3,"name":"password","value":null},{"order":4,"name":"headers","value":[]}],"onGrab":false,"onDownload":false,"onUpgrade":false,"onRename":false,"onMovieAdded":false,"onMovieDelete":false,"onMovieFileDelete":false,"onMovieFileDeleteForUpgrade":false,"onHealthIssue":false,"includeHealthWarnings":false,"onHealthRestored":false,"onApplicationUpdate":false,"onManualInteractionRequired":false,"tags":[]}"#;

fn field<'a>(e: &'a Value, name: &str) -> Option<&'a str> {
    e.get("fields")?
        .items()
        .iter()
        .find(|f| f.get("name").and_then(Value::as_str) == Some(name))?
        .get("value")?
        .as_str()
}

/// One HTTP exchange's request: its head's lines and its body.
fn read_request(s: &mut TcpStream) -> Option<(String, Vec<u8>)> {
    let _ = s.set_read_timeout(Some(Duration::from_secs(5)));
    let mut raw = Vec::new();
    let mut buf = [0u8; 8192];
    loop {
        let n = s.read(&mut buf).ok()?;
        if n == 0 {
            return None;
        }
        raw.extend_from_slice(&buf[..n]);
        let Some(end) = raw.windows(4).position(|w| w == b"\r\n\r\n") else {
            continue;
        };
        let head = String::from_utf8_lossy(&raw[..end]).to_string();
        let length = head
            .lines()
            .find_map(|l| {
                l.to_ascii_lowercase()
                    .strip_prefix("content-length:")
                    .and_then(|v| v.trim().parse::<usize>().ok())
            })
            .unwrap_or(0);
        if raw.len() >= end + 4 + length {
            return Some((head, raw[end + 4..end + 4 + length].to_vec()));
        }
    }
}

/// A raw call to `addr`: the status of its answer (none: closed unanswered).
fn raw_call(addr: SocketAddr, bytes: &[u8]) -> Option<u16> {
    let mut s = TcpStream::connect(addr).ok()?;
    let _ = s.set_read_timeout(Some(Duration::from_secs(5)));
    let _ = s.write_all(bytes);
    let mut out = Vec::new();
    let _ = s.read_to_end(&mut out);
    let text = String::from_utf8_lossy(&out);
    text.split(' ').nth(1).and_then(|c| c.parse().ok())
}

/// A POST of `body` to `path` on `addr` with `auth`.
fn post(addr: SocketAddr, path: &str, auth: Option<&str>, body: &str) -> Option<u16> {
    let auth = auth
        .map(|a| format!("Authorization: {a}\r\n"))
        .unwrap_or_default();
    raw_call(
        addr,
        format!(
            "POST {path} HTTP/1.1\r\nHost: {addr}\r\n{auth}Content-Type: application/json\r\n\
             Content-Length: {}\r\n\r\n{body}",
            body.len()
        )
        .as_bytes(),
    )
}

/// What the stand-in's test does: a `Test` POSTed to the entry's URL with its
/// credentials; whether it was answered `2xx`.
fn test_call(entry: &Value) -> bool {
    let (Some(url), Some(user), Some(pass)) = (
        field(entry, "url"),
        field(entry, "username"),
        field(entry, "password"),
    ) else {
        return false;
    };
    let Some(rest) = url.strip_prefix("http://") else {
        return false;
    };
    let Some((authority, path)) = rest.split_once('/') else {
        return false;
    };
    let Ok(addr) = authority.parse::<SocketAddr>() else {
        return false;
    };
    let auth = crate::library::hook::basic_for(user, pass);
    let body = r#"{"eventType":"Test","instanceName":"Shelf","movie":{"id":1,"title":"Test Title","folderPath":"C:\\testpath","tmdbId":0}}"#;
    post(addr, &format!("/{path}"), Some(&auth), body).is_some_and(|s| (200..300).contains(&s))
}

impl Radarr {
    fn start() -> Radarr {
        let listener = TcpListener::bind("127.0.0.1:0").expect("a port");
        let addr = listener.local_addr().expect("its address");
        let inst = Arc::new(Mutex::new(Inst {
            next_id: 7,
            ..Inst::default()
        }));
        let stop = Arc::new(AtomicBool::new(false));
        let (state, st) = (inst.clone(), stop.clone());
        let thread = std::thread::spawn(move || {
            for stream in listener.incoming() {
                if st.load(Ordering::SeqCst) {
                    break;
                }
                let Ok(mut s) = stream else { continue };
                let Some((head, body)) = read_request(&mut s) else {
                    continue;
                };
                let line = head.lines().next().unwrap_or_default().to_string();
                let mut parts = line.split(' ');
                let method = parts.next().unwrap_or_default().to_string();
                let target = parts.next().unwrap_or_default().to_string();
                let path = target.split('?').next().unwrap_or_default().to_string();
                let (status, out) = answer(&state, &method, &path, &body);
                if status == 0 {
                    // the answer lost
                    continue;
                }
                let _ = s.write_all(
                    format!(
                        "HTTP/1.1 {status} X\r\nContent-Length: {}\r\n\r\n{out}",
                        out.len()
                    )
                    .as_bytes(),
                );
            }
        });
        Radarr {
            addr,
            inst,
            stop,
            thread: Some(thread),
        }
    }

    fn prefs(&self) -> ArrPrefs {
        ArrPrefs {
            radarr: ArrInstance {
                url: ArrUrl::parse(&format!("http://{}/", self.addr)),
                api_key: Some(KEY.into()),
                ..ArrInstance::default()
            },
            ..ArrPrefs::default()
        }
    }

    fn calls(&self) -> Vec<String> {
        self.inst.lock().expect("inst").calls.clone()
    }

    fn entries(&self) -> Vec<Value> {
        self.inst.lock().expect("inst").entries.clone()
    }
}

impl Drop for Radarr {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::SeqCst);
        let _ = TcpStream::connect(self.addr);
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
    }
}

/// The stand-in's answer.
fn answer(state: &Mutex<Inst>, method: &str, path: &str, body: &[u8]) -> (u16, String) {
    let parsed = json::parse(body).unwrap_or(Value::Null);
    let (fake_test, entries, reads_fail) = {
        let mut i = state.lock().expect("inst");
        i.calls.push(format!("{method} {path}"));
        (
            i.fake_test,
            i.entries.clone(),
            i.put_breaks_reads && i.put_done,
        )
    };
    let by_id = path
        .strip_prefix("/api/v3/notification/")
        .and_then(|i| i.parse::<i64>().ok());
    // the test (also run by a create and an update) calls the URL, the lock not held
    let tested = |e: &Value| fake_test || test_call(e);
    match (method, path, by_id) {
        ("GET", "/api/v3/system/status", _) => (
            200,
            r#"{"appName":"Radarr","instanceName":"Shelf","version":"5.16.3.9541"}"#.into(),
        ),
        ("GET", "/api/v3/history/since", _) => (200, "[]".into()),
        ("GET", "/api/v3/rootfolder", _) => (200, r#"[{"id":1,"path":"/data/movies"}]"#.into()),
        ("GET", "/api/v3/movie", _) => (200, "[]".into()),
        ("GET", "/api/v3/notification", _) => (200, Value::Array(entries).to_text()),
        ("GET", "/api/v3/notification/schema", _) => (200, format!("[{TEMPLATE}]")),
        ("POST", "/api/v3/notification/test", _) => {
            if tested(&parsed) {
                (200, "{}".into())
            } else {
                (
                    400,
                    r#"[{"errorMessage":"Unable to send test message"}]"#.into(),
                )
            }
        }
        ("POST", "/api/v3/notification", _) => {
            if !tested(&parsed) {
                return (400, "[]".into());
            }
            let mut i = state.lock().expect("inst");
            let mut e = parsed;
            e.set("id", Value::Number(i.next_id as f64));
            i.next_id += 1;
            i.entries.push(e.clone());
            (201, e.to_text())
        }
        ("PUT", _, Some(id)) => {
            if !tested(&parsed) {
                return (400, "[]".into());
            }
            let mut i = state.lock().expect("inst");
            let Some(e) = i
                .entries
                .iter_mut()
                .find(|e| e.get("id").and_then(Value::as_i64) == Some(id))
            else {
                return (404, String::new());
            };
            *e = parsed;
            let text = e.to_text();
            i.put_done = true;
            if i.put_unanswered {
                return (0, String::new());
            }
            (202, text)
        }
        ("GET", _, Some(_)) if reads_fail => (500, String::new()),
        ("GET", _, Some(id)) => entries
            .iter()
            .find(|e| e.get("id").and_then(Value::as_i64) == Some(id))
            .map_or((404, String::new()), |e| (200, e.to_text())),
        ("DELETE", _, Some(id)) => {
            let mut i = state.lock().expect("inst");
            i.entries
                .retain(|e| e.get("id").and_then(Value::as_i64) != Some(id));
            (200, "{}".into())
        }
        _ => (404, String::new()),
    }
}

/// A port free a moment ago, for a listener whose URL a test must know beforehand.
fn free_port() -> u16 {
    TcpListener::bind("127.0.0.1:0")
        .and_then(|l| l.local_addr())
        .map(|a| a.port())
        .expect("a port")
}

/// The kept file, as an install left it (written by the box's own writer).
fn kept(scratch: &Scratch, sender: &str) {
    use crate::library::hook::{AppHook, HookData, save};
    let mut d = HookData::default();
    d.box_id = Some(BOX_ID.into());
    d.apps.insert(
        tern_library::arr::Service::Radarr,
        AppHook {
            secret: SECRET.into(),
            entry: Some(7),
            sender: sender.parse().ok(),
            url: format!("http://127.0.0.1/tern/{BOX_ID}/radarr"),
            unconfirmed: false,
        },
    );
    save(&scratch.0.join("arr-hooks.conf"), &d).expect("kept");
}

/// Waits (5 s at most) until something listens at `addr`.
fn listening(addr: SocketAddr) {
    let end = Instant::now() + Duration::from_secs(5);
    while TcpStream::connect(addr).is_err() {
        assert!(Instant::now() < end, "nothing listens");
        std::thread::sleep(Duration::from_millis(20));
    }
}

impl Rig {
    fn hook(&mut self, r: LibraryRequest) -> LibraryEvent {
        let id = match &r {
            LibraryRequest::ArrHookPreview { id, .. }
            | LibraryRequest::ArrHookInstall { id, .. }
            | LibraryRequest::ArrHookRemove { id, .. } => *id,
            _ => panic!("not a hook request"),
        };
        self.host.ask(r).expect("taken");
        self.wait("the hook's answer", |n| match n {
            LibraryNote::Event(
                e @ (LibraryEvent::ArrHookPreview { id: i, .. }
                | LibraryEvent::ArrHookDone { id: i, .. }),
                _,
            ) if *i == id => Some(e.clone()),
            LibraryNote::Event(..) | LibraryNote::Resolved { .. } | LibraryNote::Follows { .. } => {
                None
            }
        })
    }

    fn radarr_hook(&mut self) -> Option<HookState> {
        let id = self.id();
        self.host
            .ask(LibraryRequest::ArrStatus { id })
            .expect("taken");
        self.wait("the states", |n| match n {
            LibraryNote::Event(
                LibraryEvent::ArrStatus {
                    id: i, radarr_hook, ..
                },
                _,
            ) if *i == id => Some(radarr_hook.clone()),
            LibraryNote::Event(..) | LibraryNote::Resolved { .. } | LibraryNote::Follows { .. } => {
                None
            }
        })
    }
}

fn done(e: &LibraryEvent) -> Result<(), HookFailure> {
    match e {
        LibraryEvent::ArrHookDone { result, .. } => result.clone(),
        other => panic!("not done: {other:?}"),
    }
}

fn nothing_private_said(secret: &str) {
    let said = crate::library::arr::SAID
        .lock()
        .map(|s| s.clone())
        .unwrap_or_default();
    for line in said.iter().filter(|l| l.starts_with("hooks")) {
        for hidden in [KEY, secret, BOX_ID, "/tern/", "Film", "603", "127.0.0.1:"] {
            if hidden.is_empty() {
                continue;
            }
            if hidden == "127.0.0.1:" && line.contains(" at 127.0.0.1:") {
                // host:port of a failure, as ADR-0015
                continue;
            }
            // (a port the system picked may hold any number)
            let line = line
                .split("127.0.0.1:")
                .enumerate()
                .map(|(i, part)| match i {
                    0 => part,
                    _ => part.trim_start_matches(|c: char| c.is_ascii_digit()),
                })
                .collect::<Vec<_>>()
                .join("127.0.0.1:");
            assert!(!line.contains(hidden), "{line:?} carries {hidden}");
        }
    }
}

#[test]
fn an_entry_is_installed_at_the_user_s_word_and_its_calls_reach_the_library() {
    if no_sqlite() {
        return;
    }
    let scratch = Scratch::new(line!());
    let fs = Fs::with(&[(
        "/media/network/films/Old Film (2019)/Old Film (2019).mkv",
        5,
    )]);
    let radarr = Radarr::start();
    let mut r = Rig::start(config(&scratch, &fs));
    r.scanned();
    r.host.set_arr(radarr.prefs());
    assert_eq!(r.radarr_hook(), Some(HookState::NotInstalled));
    // what would be added
    let id = r.id();
    let p = match r.hook(LibraryRequest::ArrHookPreview {
        id,
        app: ArrApp::Radarr,
    }) {
        LibraryEvent::ArrHookPreview { result, .. } => result.expect("a preview"),
        other => panic!("{other:?}"),
    };
    assert_eq!(p.name, "Tern (tern-box)");
    assert_eq!(p.instance_name, "Shelf");
    assert_eq!(p.version, "5.16.3.9541");
    assert!(p.url.starts_with("http://127.0.0.1:") && p.url.contains("/tern/"));
    assert!(p.url.ends_with("/radarr"));
    assert_eq!(p.events.len(), 5);
    assert!(!p.update);
    assert!(radarr.entries().is_empty(), "a preview adds nothing");
    // added
    let id = r.id();
    assert_eq!(
        done(&r.hook(LibraryRequest::ArrHookInstall {
            id,
            app: ArrApp::Radarr
        })),
        Ok(())
    );
    use tern_library::arr::Service;
    assert_eq!(r.host.entries_on(), [Service::Radarr]);
    let entries = radarr.entries();
    assert_eq!(entries.len(), 1);
    let url = field(&entries[0], "url").expect("its URL").to_string();
    let secret = field(&entries[0], "password")
        .expect("its password")
        .to_string();
    assert_eq!(secret.len(), 64);
    assert!(!url.contains(&secret));
    // kept on the box, its alone
    let kept_at = scratch.0.join("arr-hooks.conf");
    let text = std::fs::read_to_string(&kept_at).expect("kept");
    assert!(text.contains(&format!("radarr.secret={secret}")), "{text}");
    assert!(text.contains("radarr.entry=7"));
    assert!(text.contains("radarr.sender=127.0.0.1"));
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = std::fs::metadata(&kept_at)
            .expect("meta")
            .permissions()
            .mode();
        assert_eq!(mode & 0o777, 0o600);
    }
    assert_eq!(r.radarr_hook(), Some(HookState::Installed));
    // a call of the instance's reaches the library: the folder scanned with its id
    let new = "/media/network/films/New Film (2021)/New Film (2021).mkv";
    fs.add(new, 7);
    let (authority, path) = url
        .strip_prefix("http://")
        .and_then(|u| u.split_once('/'))
        .expect("the URL's parts");
    let addr: SocketAddr = authority.parse().expect("an address");
    let payload = r#"{"eventType":"Download","instanceName":"Shelf","isUpgrade":false,"movie":{"id":7,"title":"New Film","year":2021,"folderPath":"/data/movies/New Film (2021)","tmdbId":603},"movieFile":{"id":9,"relativePath":"New Film (2021).mkv","path":"/data/movies/New Film (2021)/New Film (2021).mkv"}}"#;
    let auth = crate::library::hook::basic_for("tern", &secret);
    assert_eq!(
        post(addr, &format!("/{path}"), Some(&auth), payload),
        Some(200)
    );
    let end = Instant::now() + Duration::from_secs(10);
    loop {
        let found = Library::open(&scratch.db()).is_ok_and(|mut lib| {
            lib.films().is_ok_and(|films| {
                films.iter().flat_map(|t| &t.files).any(|i| {
                    i.path == Path::new(new)
                        && matches!(&i.what, Recognised::Film(f) if f.ids.tmdb == Some(603))
                })
            })
        });
        if found {
            break;
        }
        assert!(Instant::now() < end, "the call's file never came");
        std::thread::sleep(Duration::from_millis(20));
    }
    // asked again: Tern's entry updated, not another made
    let id = r.id();
    let p = match r.hook(LibraryRequest::ArrHookPreview {
        id,
        app: ArrApp::Radarr,
    }) {
        LibraryEvent::ArrHookPreview { result, .. } => result.expect("a preview"),
        other => panic!("{other:?}"),
    };
    assert!(p.update);
    // removed: the entry gone, nothing kept, the listener stopped
    let id = r.id();
    assert_eq!(
        done(&r.hook(LibraryRequest::ArrHookRemove {
            id,
            app: ArrApp::Radarr
        })),
        Ok(())
    );
    assert!(r.host.entries_on().is_empty());
    assert!(radarr.entries().is_empty());
    let text = std::fs::read_to_string(&kept_at).expect("kept");
    assert!(!text.contains("radarr."), "{text}");
    assert!(text.contains("box_id="), "the box's id stays");
    let end = Instant::now() + Duration::from_secs(5);
    while TcpStream::connect(addr).is_ok() {
        assert!(Instant::now() < end, "the listener still runs");
        std::thread::sleep(Duration::from_millis(20));
    }
    assert_eq!(r.radarr_hook(), Some(HookState::NotInstalled));
    // the writes: the test, the create, the read back, the removal; nothing else
    let writes: Vec<String> = radarr
        .calls()
        .into_iter()
        .filter(|c| !c.starts_with("GET "))
        .collect();
    assert_eq!(
        writes,
        [
            "POST /api/v3/notification/test",
            "POST /api/v3/notification",
            "DELETE /api/v3/notification/7"
        ]
    );
    nothing_private_said(&secret);
}

/// An update the instance took but the box couldn't read back: the new secret kept (the
/// instance's calls still come in), the entry said to need updating; one whose answer was
/// lost: the entry said to need updating too; a good update clears it.
#[test]
fn an_update_taken_but_not_read_back_keeps_the_new_secret_and_needs_updating() {
    let scratch = Scratch::new(line!());
    let fs = Fs::with(&[]);
    let radarr = Radarr::start();
    let mut r = Rig::start(config(&scratch, &fs));
    r.host.set_arr(radarr.prefs());
    let install = |r: &mut Rig| {
        let id = r.id();
        done(&r.hook(LibraryRequest::ArrHookInstall {
            id,
            app: ArrApp::Radarr,
        }))
    };
    let secret = || {
        let e = radarr.entries();
        field(&e[0], "password").expect("its password").to_string()
    };
    let kept_at = scratch.0.join("arr-hooks.conf");
    let kept_text = || std::fs::read_to_string(&kept_at).expect("kept");
    assert_eq!(install(&mut r), Ok(()));
    let first = secret();
    let addr = {
        let e = radarr.entries();
        let url = field(&e[0], "url").expect("its URL").to_string();
        url.strip_prefix("http://")
            .and_then(|u| u.split_once('/'))
            .and_then(|(a, _)| a.parse::<SocketAddr>().ok())
            .expect("an address")
    };
    let grab = r#"{"eventType":"Grab","movie":{"id":1,"folderPath":"/data/movies/X","tmdbId":5}}"#;
    let call = |secret: &str| {
        let auth = crate::library::hook::basic_for("tern", secret);
        post(
            addr,
            &format!("/tern/{}/radarr", box_id(&kept_text())),
            Some(&auth),
            grab,
        )
    };
    // taken, not read back
    radarr.inst.lock().expect("inst").put_breaks_reads = true;
    assert_eq!(install(&mut r), Err(HookFailure::ReadBackDiffers));
    let second = secret();
    assert_ne!(first, second, "the instance has the new secret");
    assert_eq!(radarr.entries().len(), 1, "nothing deleted");
    assert!(kept_text().contains(&format!("radarr.secret={second}")));
    assert!(kept_text().contains("radarr.unconfirmed=1"));
    assert_eq!(
        r.radarr_hook(),
        Some(HookState::NeedsUpdate(HookChange::EntryAltered))
    );
    assert_eq!(
        call(&second),
        Some(200),
        "the instance's calls still come in"
    );
    assert_eq!(call(&first), Some(401));
    // a good update: installed again
    {
        let mut i = radarr.inst.lock().expect("inst");
        i.put_breaks_reads = false;
        i.put_done = false;
    }
    assert_eq!(install(&mut r), Ok(()));
    assert!(!kept_text().contains("unconfirmed"));
    assert_eq!(r.radarr_hook(), Some(HookState::Installed));
    // the update's answer lost: the instance may hold either; the entry needs updating
    let third = secret();
    radarr.inst.lock().expect("inst").put_unanswered = true;
    assert_eq!(install(&mut r), Err(HookFailure::Unreachable));
    assert!(kept_text().contains(&format!("radarr.secret={third}")));
    assert!(kept_text().contains("radarr.unconfirmed=1"));
    assert_eq!(
        r.radarr_hook(),
        Some(HookState::NeedsUpdate(HookChange::EntryAltered))
    );
    nothing_private_said(&second);
}

/// The box's id in the kept file's text.
fn box_id(text: &str) -> String {
    text.lines()
        .find_map(|l| l.strip_prefix("box_id="))
        .expect("the box's id")
        .to_string()
}

#[test]
fn a_test_said_done_but_never_received_adds_nothing() {
    let scratch = Scratch::new(line!());
    let fs = Fs::with(&[]);
    let radarr = Radarr::start();
    radarr.inst.lock().expect("inst").fake_test = true;
    let mut r = Rig::start(config(&scratch, &fs));
    r.host.set_arr(radarr.prefs());
    let id = r.id();
    assert_eq!(
        done(&r.hook(LibraryRequest::ArrHookInstall {
            id,
            app: ArrApp::Radarr
        })),
        Err(HookFailure::TestNotReceived)
    );
    assert!(radarr.entries().is_empty());
    assert!(
        !radarr
            .calls()
            .contains(&"POST /api/v3/notification".to_string())
    );
    let text = std::fs::read_to_string(scratch.0.join("arr-hooks.conf")).unwrap_or_default();
    assert!(!text.contains("radarr."), "{text}");
    // without an instance: not configured, nothing asked
    r.host.set_arr(ArrPrefs::default());
    let id = r.id();
    assert_eq!(
        done(&r.hook(LibraryRequest::ArrHookRemove {
            id,
            app: ArrApp::Radarr
        })),
        Err(HookFailure::NotConfigured)
    );
}

#[test]
fn the_listener_refuses_what_isn_t_its_instance_s() {
    let scratch = Scratch::new(line!());
    kept(&scratch, "127.0.0.1");
    let port = free_port();
    let mut cfg = config(&scratch, &Fs::with(&[]));
    cfg.hook.listen = vec![SocketAddr::from(([127, 0, 0, 1], port))];
    let _r = Rig::start(cfg);
    let addr = SocketAddr::from(([127, 0, 0, 1], port));
    listening(addr);
    let ours = format!("/tern/{BOX_ID}/radarr");
    let good = crate::library::hook::basic_for("tern", SECRET);
    let grab = r#"{"eventType":"Grab","movie":{"id":1,"folderPath":"/data/movies/X","tmdbId":5}}"#;
    assert_eq!(
        post(addr, &ours, Some(&good), grab),
        Some(200),
        "ignored, answered"
    );
    assert_eq!(post(addr, &ours, None, grab), Some(401));
    let wrong = crate::library::hook::basic_for("tern", &SECRET.replace('1', "2"));
    assert_eq!(post(addr, &ours, Some(&wrong), grab), Some(401));
    let user = crate::library::hook::basic_for("admin", SECRET);
    assert_eq!(post(addr, &ours, Some(&user), grab), Some(401));
    let other = format!("/tern/{}/radarr", BOX_ID.replace('a', "b"));
    assert_eq!(post(addr, &other, Some(&good), grab), Some(404));
    assert_eq!(
        post(addr, &format!("/tern/{BOX_ID}/sonarr"), Some(&good), grab),
        Some(404)
    );
    assert_eq!(
        post(addr, &format!("{ours}/"), Some(&good), grab),
        Some(404)
    );
    assert_eq!(
        raw_call(
            addr,
            format!("GET {ours} HTTP/1.0\r\nAuthorization: {good}\r\n\r\n").as_bytes()
        ),
        Some(404)
    );
    // too large, by its length
    assert_eq!(
        raw_call(
            addr,
            format!(
                "POST {ours} HTTP/1.0\r\nAuthorization: {good}\r\nContent-Length: {}\r\n\r\n{{",
                (1 << 20) + 1
            )
            .as_bytes()
        ),
        Some(413)
    );
    // no length
    assert_eq!(
        raw_call(
            addr,
            format!(
                "POST {ours} HTTP/1.0\r\nAuthorization: {good}\r\nTransfer-Encoding: chunked\r\n\r\n0\r\n\r\n"
            )
            .as_bytes()
        ),
        Some(400)
    );
    assert_eq!(post(addr, &ours, Some(&good), "not json"), Some(400));
    // a head that never ends, and a body that stalls: dropped unanswered, in time
    let started = Instant::now();
    assert_eq!(
        raw_call(addr, format!("POST {ours} HTTP/1.0\r\n").as_bytes()),
        None
    );
    assert_eq!(
        raw_call(
            addr,
            format!(
                "POST {ours} HTTP/1.0\r\nAuthorization: {good}\r\nContent-Length: 50\r\n\r\n{{\"a\""
            )
            .as_bytes()
        ),
        None
    );
    assert!(
        started.elapsed() < Duration::from_secs(4),
        "{:?}",
        started.elapsed()
    );
    // a Host other than the box's own address and port (DNS rebinding), or none in
    // HTTP/1.1: refused, even with the right credentials
    for host in [
        "Host: evil.example.test:{port}\r\n".replace("{port}", &port.to_string()),
        format!("Host: 127.0.0.1:{}\r\n", port ^ 1),
        String::new(),
        format!("Host: {addr}\r\nHost: {addr}\r\n"),
    ] {
        assert_eq!(
            raw_call(
                addr,
                format!(
                    "POST {ours} HTTP/1.1\r\n{host}Authorization: {good}\r\nContent-Length: {}\r\n\r\n{grab}",
                    grab.len()
                )
                .as_bytes()
            ),
            Some(400),
            "{host:?}"
        );
    }
    // a head sent apart from a large body: the head's own length counts
    {
        let body = format!(
            r#"{{"eventType":"Grab","pad":"{}","movie":{{"id":1,"folderPath":"/x","tmdbId":5}}}}"#,
            "x".repeat(12 * 1024)
        );
        let mut c = TcpStream::connect(addr).expect("connect");
        c.set_read_timeout(Some(Duration::from_secs(5)))
            .expect("timeout");
        let head = format!(
            "POST {ours} HTTP/1.1\r\nHost: {addr}\r\nAuthorization: {good}\r\nContent-Length: {}\r\n",
            body.len()
        );
        c.write_all(head.as_bytes()).expect("head");
        std::thread::sleep(Duration::from_millis(50));
        c.write_all(format!("\r\n{body}").as_bytes()).expect("body");
        let mut out = Vec::new();
        let _ = c.read_to_end(&mut out);
        assert!(
            String::from_utf8_lossy(&out).starts_with("HTTP/1.1 200"),
            "{}",
            String::from_utf8_lossy(&out)
        );
    }
    // still listening
    assert_eq!(post(addr, &ours, Some(&good), grab), Some(200));
}

/// A sender outside the private ranges is refused as it connects, before anything is read.
#[test]
fn the_listener_refuses_a_sender_outside_the_lan_before_reading() {
    let scratch = Scratch::new(line!());
    kept(&scratch, "127.0.0.1");
    let port = free_port();
    let mut cfg = config(&scratch, &Fs::with(&[]));
    cfg.hook.listen = vec![SocketAddr::from(([127, 0, 0, 1], port))];
    cfg.hook.private = |_| false;
    let _r = Rig::start(cfg);
    let addr = SocketAddr::from(([127, 0, 0, 1], port));
    listening(addr);
    // nothing sent at all: answered 403 all the same
    let mut c = TcpStream::connect(addr).expect("connect");
    c.set_read_timeout(Some(Duration::from_secs(5)))
        .expect("timeout");
    let mut out = Vec::new();
    let _ = c.read_to_end(&mut out);
    assert!(String::from_utf8_lossy(&out).starts_with("HTTP/1.1 403"));
    let good = crate::library::hook::basic_for("tern", SECRET);
    assert_eq!(
        post(addr, &format!("/tern/{BOX_ID}/radarr"), Some(&good), "{}"),
        Some(403)
    );
}

#[test]
fn a_call_from_another_address_is_refused_and_the_entry_needs_updating() {
    let scratch = Scratch::new(line!());
    // the test came from another address than the calls do now
    kept(&scratch, "10.9.8.7");
    let port = free_port();
    let radarr = Radarr::start();
    {
        let entry = TEMPLATE
            .replacen(
                r#""id":0,"name":"""#,
                r#""id":7,"name":"Tern (tern-box)""#,
                1,
            )
            .replacen(
                r#""name":"url","value":null"#,
                &format!(r#""name":"url","value":"http://127.0.0.1:{port}/tern/{BOX_ID}/radarr""#),
                1,
            )
            .replacen(
                r#""name":"username","value":null"#,
                r#""name":"username","value":"tern""#,
                1,
            )
            .replacen(
                r#""name":"password","value":null"#,
                r#""name":"password","value":"********""#,
                1,
            )
            .replace(r#""onDownload":false"#, r#""onDownload":true"#)
            .replace(r#""onUpgrade":false"#, r#""onUpgrade":true"#)
            .replace(r#""onRename":false"#, r#""onRename":true"#)
            .replace(r#""onMovieDelete":false"#, r#""onMovieDelete":true"#)
            .replace(
                r#""onMovieFileDelete":false"#,
                r#""onMovieFileDelete":true"#,
            );
        let entry = json::parse(entry.as_bytes()).expect("an entry");
        radarr.inst.lock().expect("inst").entries.push(entry);
    }
    let mut cfg = config(&scratch, &Fs::with(&[]));
    cfg.hook.listen = vec![SocketAddr::from(([127, 0, 0, 1], port))];
    let mut r = Rig::start(cfg);
    r.host.set_arr(radarr.prefs());
    assert_eq!(r.radarr_hook(), Some(HookState::Installed));
    let addr = SocketAddr::from(([127, 0, 0, 1], port));
    listening(addr);
    let good = crate::library::hook::basic_for("tern", SECRET);
    let grab = r#"{"eventType":"Grab","movie":{"id":1,"folderPath":"/data/movies/X","tmdbId":5}}"#;
    assert_eq!(
        post(addr, &format!("/tern/{BOX_ID}/radarr"), Some(&good), grab),
        Some(401)
    );
    assert_eq!(
        r.radarr_hook(),
        Some(HookState::NeedsUpdate(HookChange::Sender))
    );
    // altered in the instance
    radarr.inst.lock().expect("inst").entries[0].set("onGrab", Value::Bool(true));
    assert_eq!(
        r.radarr_hook(),
        Some(HookState::NeedsUpdate(HookChange::EntryAltered))
    );
    // removed there
    radarr.inst.lock().expect("inst").entries.clear();
    assert_eq!(r.radarr_hook(), Some(HookState::Missing));
    assert!(radarr.calls().iter().all(|c| c.starts_with("GET ")));
}

#[test]
fn only_gets_go_to_an_instance_unless_the_user_asks() {
    if no_sqlite() {
        return;
    }
    let scratch = Scratch::new(line!());
    let radarr = Radarr::start();
    let mut cfg = config(&scratch, &Fs::with(&[]));
    cfg.arr_timing.catch_up = Some(Duration::from_millis(60));
    cfg.arr_timing.titles = Duration::from_millis(60);
    let mut r = Rig::start(cfg);
    r.scanned();
    // the URL and key set: status, the catch-up, the titles compared
    r.host.set_arr(radarr.prefs());
    let _ = r.radarr_hook();
    let end = Instant::now() + Duration::from_secs(10);
    loop {
        let calls = radarr.calls();
        let n = |p: &str| calls.iter().filter(|c| c.as_str() == p).count();
        if n("GET /api/v3/history/since") >= 2 && n("GET /api/v3/movie") >= 2 {
            break;
        }
        assert!(Instant::now() < end, "the catch-up never came: {calls:?}");
        std::thread::sleep(Duration::from_millis(20));
    }
    let _ = r.radarr_hook();
    let calls = radarr.calls();
    assert!(calls.iter().all(|c| c.starts_with("GET ")), "{calls:?}");
    assert!(calls.contains(&"GET /api/v3/system/status".to_string()));
}
