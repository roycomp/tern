// SPDX-License-Identifier: MIT
// Copyright (C) 2026-present Tern (https://github.com/roycomp/tern)

//! The entry's checks against an invented Radarr and Sonarr kept in memory: each refusal
//! writes nothing, an install creates or updates by id, a read-back that differs deletes the
//! entry just made, a removal touches Tern's own entry only.

use std::net::{IpAddr, Ipv4Addr, Ipv6Addr};

use super::*;
use crate::tmdb::http::NetError;

const BOX_ID: &str = "00112233445566778899aabbccddeeff";
const SECRET: &str = "5ec7e75ec7e75ec7e75ec7e75ec7e75ec7e75ec7e75ec7e75ec7e75ec7e75ec7";
const LAN: IpAddr = IpAddr::V4(Ipv4Addr::new(172, 31, 200, 20));
const SENDER: IpAddr = IpAddr::V4(Ipv4Addr::new(172, 31, 200, 9));

fn template(service: Service) -> String {
    let switches = match service {
        Service::Radarr => {
            r#""onGrab":false,"onDownload":false,"onUpgrade":false,"onRename":false,"onMovieAdded":false,"onMovieDelete":false,"onMovieFileDelete":false,"onMovieFileDeleteForUpgrade":false,"onHealthIssue":false,"includeHealthWarnings":false,"onHealthRestored":false,"onApplicationUpdate":false,"onManualInteractionRequired":false"#
        }
        Service::Sonarr => {
            r#""onGrab":false,"onDownload":false,"onUpgrade":false,"onImportComplete":false,"onRename":false,"onSeriesAdd":false,"onSeriesDelete":false,"onEpisodeFileDelete":false,"onEpisodeFileDeleteForUpgrade":false,"onHealthIssue":false,"includeHealthWarnings":false,"onHealthRestored":false,"onApplicationUpdate":false,"onManualInteractionRequired":false"#
        }
    };
    format!(
        r#"{{"id":0,"name":"","implementation":"Webhook","implementationName":"Webhook","configContract":"WebhookSettings","infoLink":"https://example.invalid/webhook","fields":[{{"order":0,"name":"url","value":null,"type":"url"}},{{"order":1,"name":"method","value":1,"type":"select"}},{{"order":2,"name":"username","value":null}},{{"order":3,"name":"password","value":null,"type":"password"}},{{"order":4,"name":"headers","value":[],"advanced":true}}],{switches},"supportsOnGrab":true,"supportsOnDownload":true,"tags":[]}}"#
    )
}

/// An instance in memory.
struct Inst {
    service: Service,
    app: &'static str,
    version: &'static str,
    key_ok: bool,
    local: Option<IpAddr>,
    entries: Vec<Value>,
    next_id: i64,
    test_status: u16,
    /// What the instance changes in an entry it saves (a read-back that differs).
    alter: bool,
    /// Hides the password on reading (as Radarr may).
    mask: bool,
    calls: Vec<String>,
}

impl Inst {
    fn new(service: Service) -> Inst {
        Inst {
            service,
            app: service.name(),
            version: match service {
                Service::Radarr => "5.16.3.9541",
                Service::Sonarr => "4.0.5.1760",
            },
            key_ok: true,
            local: Some(LAN),
            entries: Vec::new(),
            next_id: 7,
            test_status: 200,
            alter: false,
            mask: true,
            calls: Vec::new(),
        }
    }

    fn writes(&self) -> Vec<&String> {
        self.calls
            .iter()
            .filter(|c| !c.starts_with("GET "))
            .collect()
    }

    fn read(&self, e: &Value) -> Value {
        let mut e = e.clone();
        if self.mask
            && let Some(Value::Array(fields)) = e.get("fields").cloned()
        {
            let fields = fields
                .into_iter()
                .map(|mut f| {
                    if f.get("name").and_then(Value::as_str) == Some("password") {
                        f.set("value", Value::String("********".into()));
                    }
                    f
                })
                .collect();
            e.set("fields", Value::Array(fields));
        }
        e
    }
}

fn ok(status: u16, body: impl Into<String>) -> Result<Response, NetError> {
    Ok(Response {
        status,
        body: body.into().into_bytes(),
        ..Response::default()
    })
}

impl ArrTransport for Inst {
    fn send(&mut self, req: &ArrRequest) -> Result<Response, NetError> {
        let m = format!("{:?}", req.method).to_uppercase();
        self.calls.push(format!("{m} {}", req.target));
        if !self.key_ok {
            return ok(401, "");
        }
        let body = req
            .body
            .as_deref()
            .and_then(|b| json::parse(b).ok())
            .unwrap_or(Value::Null);
        let by_id = req
            .target
            .strip_prefix("/api/v3/notification/")
            .and_then(|i| i.parse::<i64>().ok());
        match (m.as_str(), req.target.as_str(), by_id) {
            ("GET", "/api/v3/system/status", _) => ok(
                200,
                format!(
                    r#"{{"appName":"{}","instanceName":"Shelf","version":"{}"}}"#,
                    self.app, self.version
                ),
            ),
            ("GET", "/api/v3/notification", _) => {
                let list: Vec<Value> = self.entries.iter().map(|e| self.read(e)).collect();
                ok(200, Value::Array(list).to_text())
            }
            ("GET", "/api/v3/notification/schema", _) => ok(
                200,
                format!(
                    r#"[{{"implementation":"Slack","fields":[]}},{}]"#,
                    template(self.service)
                ),
            ),
            ("POST", "/api/v3/notification/test", _) => ok(self.test_status, "{}"),
            ("POST", "/api/v3/notification", _) => {
                let mut e = body;
                e.set("id", Value::Number(self.next_id as f64));
                self.next_id += 1;
                if self.alter {
                    e.set("onGrab", Value::Bool(true));
                }
                self.entries.push(e.clone());
                ok(201, self.read(&e).to_text())
            }
            ("PUT", _, Some(id)) => {
                match self
                    .entries
                    .iter_mut()
                    .find(|e| e.get("id").and_then(Value::as_i64) == Some(id))
                {
                    Some(e) => {
                        *e = body;
                        ok(202, e.to_text())
                    }
                    None => ok(404, ""),
                }
            }
            ("GET", _, Some(id)) => match self
                .entries
                .iter()
                .find(|e| e.get("id").and_then(Value::as_i64) == Some(id))
            {
                Some(e) => ok(200, self.read(e).to_text()),
                None => ok(404, ""),
            },
            ("DELETE", _, Some(id)) => {
                self.entries
                    .retain(|e| e.get("id").and_then(Value::as_i64) != Some(id));
                ok(200, "{}")
            }
            _ => ok(404, ""),
        }
    }

    fn authority(&self) -> String {
        "127.0.0.1:7878".into()
    }

    fn local_ip(&mut self) -> Option<IpAddr> {
        self.local
    }
}

/// The box's listener: a `Test` arrives (from [`SENDER`]) when `arrives`.
struct Listener {
    arrives: bool,
    expected: Vec<Service>,
}

impl HookBox for Listener {
    fn expect_test(&mut self, service: Service) {
        self.expected.push(service);
    }

    fn test_from(&mut self, service: Service) -> Option<IpAddr> {
        (self.arrives && self.expected.contains(&service)).then_some(SENDER)
    }
}

fn listener() -> Listener {
    Listener {
        arrives: true,
        expected: Vec::new(),
    }
}

fn setup() -> HookSetup {
    HookSetup {
        box_id: BOX_ID.into(),
        hostname: "tern-box".into(),
        port: 8376,
        secret: SECRET.into(),
        entry: None,
        private,
    }
}

fn foreign(id: i64, name: &str) -> Value {
    json::parse(
        format!(
            r#"{{"id":{id},"name":"{name}","implementation":"Webhook","fields":[{{"name":"url","value":"http://172.31.200.30:9000/somewhere"}}],"onDownload":true,"tags":[]}}"#
        )
        .as_bytes(),
    )
    .expect("json")
}

#[test]
fn an_entry_is_made_from_the_template_and_read_back() {
    let mut inst = Inst::new(Service::Radarr);
    let mut lb = listener();
    let done = install(&mut inst, Service::Radarr, &setup(), &mut lb).expect("installed");
    let url = format!("http://172.31.200.20:8376/tern/{BOX_ID}/radarr");
    assert_eq!(
        done,
        Installed {
            entry: 7,
            sender: SENDER,
            url: url.clone()
        }
    );
    assert_eq!(
        inst.calls,
        [
            "GET /api/v3/system/status",
            "GET /api/v3/notification",
            "GET /api/v3/notification/schema",
            "POST /api/v3/notification/test",
            "POST /api/v3/notification",
            "GET /api/v3/notification/7",
        ]
    );
    let e = &inst.entries[0];
    assert_eq!(
        e.get("name").and_then(Value::as_str),
        Some("Tern (tern-box)")
    );
    assert_eq!(field(e, "url").and_then(Value::as_str), Some(url.as_str()));
    assert_eq!(field(e, "method").and_then(Value::as_i64), Some(1));
    assert_eq!(field(e, "username").and_then(Value::as_str), Some("tern"));
    assert_eq!(field(e, "password").and_then(Value::as_str), Some(SECRET));
    assert!(
        field(e, "headers").is_some_and(|h| h.items().is_empty()),
        "the template's"
    );
    for (flag, on) in [
        ("onDownload", true),
        ("onUpgrade", true),
        ("onRename", true),
        ("onMovieFileDelete", true),
        ("onMovieDelete", true),
        ("onGrab", false),
        ("onMovieAdded", false),
        ("onMovieFileDeleteForUpgrade", false),
        ("onHealthIssue", false),
        ("includeHealthWarnings", false),
        ("onApplicationUpdate", false),
    ] {
        assert_eq!(e.get(flag).and_then(Value::as_bool), Some(on), "{flag}");
    }
    assert_eq!(e.get("supportsOnGrab").and_then(Value::as_bool), Some(true));
    assert_eq!(
        e.get("configContract").and_then(Value::as_str),
        Some("WebhookSettings")
    );
    assert!(e.get("tags").is_some_and(|t| t.items().is_empty()));
    assert_eq!(lb.expected, [Service::Radarr]);
}

#[test]
fn a_sonarr_entry_leaves_import_complete_off() {
    let mut inst = Inst::new(Service::Sonarr);
    install(&mut inst, Service::Sonarr, &setup(), &mut listener()).expect("installed");
    let e = &inst.entries[0];
    for (flag, on) in [
        ("onDownload", true),
        ("onUpgrade", true),
        ("onRename", true),
        ("onEpisodeFileDelete", true),
        ("onSeriesDelete", true),
        ("onImportComplete", false),
        ("onSeriesAdd", false),
        ("onEpisodeFileDeleteForUpgrade", false),
    ] {
        assert_eq!(e.get(flag).and_then(Value::as_bool), Some(on), "{flag}");
    }
    assert!(
        field(e, "url")
            .and_then(Value::as_str)
            .is_some_and(|u| u.ends_with("/sonarr"))
    );
}

#[test]
fn checks_that_fail_write_nothing() {
    type Twist = fn(&mut Inst, &mut Listener);
    let cases: [(&str, Twist, HookFail); 9] = [
        ("wrong app", |i, _| i.app = "Sonarr", HookFail::WrongApp),
        (
            "too old",
            |i, _| i.version = "4.7.5.7809",
            HookFail::TooOld("4.7.5.7809".into()),
        ),
        ("key refused", |i, _| i.key_ok = false, HookFail::KeyRefused),
        (
            "a public address",
            |i, _| i.local = Some(IpAddr::V4(Ipv4Addr::new(203, 0, 113, 5))),
            HookFail::NotPrivate,
        ),
        ("no address", |i, _| i.local = None, HookFail::NoBoxAddress),
        (
            "a stranger's entry with Tern's name",
            |i, _| i.entries.push(foreign(3, "tern (TERN-BOX)")),
            HookFail::NameTaken,
        ),
        (
            "the test fails",
            |i, _| i.test_status = 400,
            HookFail::TestFailed,
        ),
        (
            "the test unreachable",
            |i, _| i.test_status = 500,
            HookFail::TestFailed,
        ),
        (
            "the test said done, never received",
            |_, l| l.arrives = false,
            HookFail::TestNotReceived,
        ),
    ];
    for (what, twist, want) in cases {
        let mut inst = Inst::new(Service::Radarr);
        let mut lb = listener();
        twist(&mut inst, &mut lb);
        let before = inst.entries.clone();
        assert_eq!(
            install(&mut inst, Service::Radarr, &setup(), &mut lb),
            Err(want.clone()),
            "{what}"
        );
        let writes: Vec<_> = inst
            .writes()
            .into_iter()
            .filter(|c| *c != "POST /api/v3/notification/test")
            .collect();
        assert!(writes.is_empty(), "{what}: {writes:?}");
        assert_eq!(inst.entries, before, "{what}");
        if want != HookFail::NameTaken {
            let mut inst = Inst::new(Service::Radarr);
            let mut lb = listener();
            twist(&mut inst, &mut lb);
            let p = preview(&mut inst, Service::Radarr, &setup());
            if matches!(want, HookFail::TestFailed | HookFail::TestNotReceived) {
                assert!(p.is_ok(), "{what}: a preview tests nothing");
            } else {
                assert_eq!(p, Err(want), "{what}");
            }
            assert!(inst.writes().is_empty(), "{what}: a preview writes nothing");
        }
    }
    let mut sonarr = Inst::new(Service::Sonarr);
    sonarr.version = "4.0.4.1491";
    assert_eq!(
        install(&mut sonarr, Service::Sonarr, &setup(), &mut listener()),
        Err(HookFail::TooOld("4.0.4.1491".into()))
    );
}

#[test]
fn tern_s_own_entry_is_updated_by_its_id() {
    let mut inst = Inst::new(Service::Radarr);
    inst.entries.push(foreign(3, "Someone else"));
    install(&mut inst, Service::Radarr, &setup(), &mut listener()).expect("made");
    // the box moved: the same entry (by its marker) updated, nothing made
    inst.local = Some(IpAddr::V4(Ipv4Addr::new(10, 1, 2, 3)));
    inst.calls.clear();
    let mut s = setup();
    s.entry = Some(7);
    let p = preview(&mut inst, Service::Radarr, &s).expect("a preview");
    assert!(p.update);
    assert_eq!(p.url, format!("http://10.1.2.3:8376/tern/{BOX_ID}/radarr"));
    assert_eq!(p.instance_name, "Shelf");
    assert_eq!(p.events.len(), 5);
    let done = install(&mut inst, Service::Radarr, &s, &mut listener()).expect("updated");
    assert_eq!(done.entry, 7);
    assert!(
        inst.writes()
            .contains(&&"PUT /api/v3/notification/7".to_string())
    );
    assert!(
        !inst
            .writes()
            .contains(&&"POST /api/v3/notification".to_string())
    );
    assert_eq!(inst.entries.len(), 2);
    assert_eq!(
        field(&inst.entries[0], "url").and_then(Value::as_str),
        Some("http://172.31.200.30:9000/somewhere"),
        "the stranger's untouched"
    );
}

#[test]
fn an_entry_that_reads_back_otherwise_is_deleted_again() {
    let mut inst = Inst::new(Service::Radarr);
    inst.alter = true;
    assert_eq!(
        install(&mut inst, Service::Radarr, &setup(), &mut listener()),
        Err(HookFail::ReadBackDiffers)
    );
    assert_eq!(
        inst.calls.last().map(String::as_str),
        Some("DELETE /api/v3/notification/7")
    );
    assert!(inst.entries.is_empty());
}

/// An update the instance took (`2xx`) stands though its read-back fails: the install says
/// so with what it made (the box keeps the new secret) and deletes nothing; one whose answer
/// was lost says so with nothing made; a refused one is a refusal.
#[test]
fn an_update_the_instance_took_is_kept_though_its_read_back_fails() {
    /// The instance, its answers to the `PUT` and to the reads after it changed.
    struct Flaky {
        inst: Inst,
        lose_put: bool,
        put_status: Option<u16>,
        put_done: bool,
    }
    impl ArrTransport for Flaky {
        fn send(&mut self, req: &ArrRequest) -> Result<Response, NetError> {
            let put = req.method == super::super::http::Method::Put;
            if put && let Some(status) = self.put_status {
                return ok(status, r#"[{"errorMessage":"No"}]"#);
            }
            if self.put_done && req.method == super::super::http::Method::Get {
                return ok(500, "");
            }
            let r = self.inst.send(req);
            if put {
                self.put_done = true;
                if self.lose_put {
                    return Err(NetError::Timeout);
                }
            }
            r
        }
        fn authority(&self) -> String {
            self.inst.authority()
        }
        fn local_ip(&mut self) -> Option<IpAddr> {
            self.inst.local_ip()
        }
    }
    let flaky = |lose_put, put_status| {
        let mut inst = Inst::new(Service::Radarr);
        install(&mut inst, Service::Radarr, &setup(), &mut listener()).expect("made");
        inst.calls.clear();
        Flaky {
            inst,
            lose_put,
            put_status,
            put_done: false,
        }
    };
    let mut s = setup();
    s.entry = Some(7);
    s.secret = "ab".repeat(32);
    let password = |t: &Flaky| {
        field(&t.inst.entries[0], "password")
            .and_then(Value::as_str)
            .map(String::from)
    };
    // taken, read back with a failure
    let mut t = flaky(false, None);
    let got = install(&mut t, Service::Radarr, &s, &mut listener());
    assert_eq!(
        got,
        Err(HookFail::UpdateUnconfirmed(Some(Installed {
            entry: 7,
            sender: SENDER,
            url: format!("http://{LAN}:8376/tern/{BOX_ID}/radarr"),
        })))
    );
    assert_eq!(password(&t).as_deref(), Some(s.secret.as_str()));
    assert!(!t.inst.writes().iter().any(|w| w.starts_with("DELETE")));
    assert_eq!(t.inst.entries.len(), 1, "nothing deleted");
    assert_eq!(
        format!("{:?}", got.expect_err("failed")),
        "UpdateUnconfirmed(applied: true)",
        "no secret or URL in its Debug"
    );
    // its answer lost
    let mut t = flaky(true, None);
    assert_eq!(
        install(&mut t, Service::Radarr, &s, &mut listener()),
        Err(HookFail::UpdateUnconfirmed(None))
    );
    // refused, or gone: not taken
    let mut t = flaky(false, Some(400));
    assert_eq!(
        install(&mut t, Service::Radarr, &s, &mut listener()),
        Err(HookFail::Refused("No".into()))
    );
    assert_eq!(password(&t).as_deref(), Some(SECRET));
    let mut t = flaky(false, Some(404));
    assert_eq!(
        install(&mut t, Service::Radarr, &s, &mut listener()),
        Err(HookFail::Unreachable)
    );
}

#[test]
fn a_refused_save_gives_its_first_message() {
    struct Refusing(Inst);
    impl ArrTransport for Refusing {
        fn send(&mut self, req: &ArrRequest) -> Result<Response, NetError> {
            if req.target == "/api/v3/notification"
                && req.method == super::super::http::Method::Post
            {
                return ok(
                    400,
                    r#"[{"propertyName":"Name","errorMessage":"Should be unique"}]"#,
                );
            }
            self.0.send(req)
        }
        fn authority(&self) -> String {
            self.0.authority()
        }
        fn local_ip(&mut self) -> Option<IpAddr> {
            self.0.local_ip()
        }
    }
    let mut t = Refusing(Inst::new(Service::Radarr));
    assert_eq!(
        install(&mut t, Service::Radarr, &setup(), &mut listener()),
        Err(HookFail::Refused("Should be unique".into()))
    );
    assert!(t.0.entries.is_empty());
}

#[test]
fn removal_touches_tern_s_own_entry_only() {
    let mut inst = Inst::new(Service::Radarr);
    inst.entries.push(foreign(3, "Someone else"));
    let mut s = setup();
    // the id the box knows is someone else's now
    s.entry = Some(3);
    assert_eq!(
        remove(&mut inst, Service::Radarr, &s),
        Err(HookFail::NotOurs)
    );
    assert!(inst.writes().is_empty());
    assert_eq!(inst.entries.len(), 1);
    // nothing of Tern's there
    s.entry = None;
    assert_eq!(
        remove(&mut inst, Service::Radarr, &s),
        Err(HookFail::NotInstalled)
    );
    install(&mut inst, Service::Radarr, &s, &mut listener()).expect("made");
    inst.calls.clear();
    s.entry = Some(7);
    assert_eq!(remove(&mut inst, Service::Radarr, &s), Ok(()));
    assert_eq!(
        inst.calls,
        [
            "GET /api/v3/notification/7",
            "DELETE /api/v3/notification/7"
        ]
    );
    assert_eq!(inst.entries.len(), 1, "the stranger's kept");
    // gone already: done
    assert_eq!(remove(&mut inst, Service::Radarr, &s), Ok(()));
}

#[test]
fn the_entry_s_standing_is_read_without_writing() {
    let mut inst = Inst::new(Service::Radarr);
    let mut s = setup();
    assert_eq!(
        state(&mut inst, Service::Radarr, &s),
        Some(Standing::NotInstalled)
    );
    install(&mut inst, Service::Radarr, &s, &mut listener()).expect("made");
    s.entry = Some(7);
    inst.calls.clear();
    assert_eq!(
        state(&mut inst, Service::Radarr, &s),
        Some(Standing::Installed)
    );
    inst.local = Some(IpAddr::V4(Ipv4Addr::new(10, 1, 2, 3)));
    assert_eq!(
        state(&mut inst, Service::Radarr, &s),
        Some(Standing::BoxAddressChanged)
    );
    inst.local = Some(LAN);
    inst.entries[0].set("onGrab", Value::Bool(true));
    assert_eq!(
        state(&mut inst, Service::Radarr, &s),
        Some(Standing::Altered)
    );
    inst.entries.clear();
    assert_eq!(
        state(&mut inst, Service::Radarr, &s),
        Some(Standing::Missing)
    );
    inst.version = "4.7.5.7809";
    assert_eq!(
        state(&mut inst, Service::Radarr, &s),
        Some(Standing::Unsupported("4.7.5.7809".into()))
    );
    inst.app = "Lidarr";
    assert_eq!(state(&mut inst, Service::Radarr, &s), None);
    assert!(inst.writes().is_empty());
}

#[test]
fn addresses_versions_and_names() {
    for (ip, want) in [
        (IpAddr::V4(Ipv4Addr::new(10, 0, 0, 1)), true),
        (IpAddr::V4(Ipv4Addr::new(172, 16, 0, 1)), true),
        (IpAddr::V4(Ipv4Addr::new(172, 32, 0, 1)), false),
        (IpAddr::V4(Ipv4Addr::new(192, 168, 1, 1)), true),
        (IpAddr::V4(Ipv4Addr::new(127, 0, 0, 1)), false),
        (IpAddr::V4(Ipv4Addr::new(100, 64, 0, 1)), false),
        (IpAddr::V4(Ipv4Addr::new(203, 0, 113, 5)), false),
        (
            IpAddr::V6("fd12:3456::1".parse::<Ipv6Addr>().expect("v6")),
            true,
        ),
        (
            IpAddr::V6("fe80::1".parse::<Ipv6Addr>().expect("v6")),
            false,
        ),
        (
            IpAddr::V6("2001:db8::1".parse::<Ipv6Addr>().expect("v6")),
            false,
        ),
        (
            IpAddr::V6("::ffff:192.168.1.1".parse::<Ipv6Addr>().expect("v6")),
            true,
        ),
        (IpAddr::V6(Ipv6Addr::LOCALHOST), false),
    ] {
        assert_eq!(private(ip), want, "{ip}");
    }
    assert!(at_least("5.0.0.0", &RADARR_MIN));
    assert!(at_least("5", &RADARR_MIN));
    assert!(at_least("6.4.4.10685", &RADARR_MIN));
    assert!(!at_least("4.7.5.7809", &RADARR_MIN));
    assert!(at_least("4.0.5.1760", &SONARR_MIN));
    assert!(at_least("4.1.0.1", &SONARR_MIN));
    assert!(!at_least("4.0.4.1491", &SONARR_MIN));
    assert!(!at_least("v5.0", &RADARR_MIN));
    assert!(!at_least("", &RADARR_MIN));
    assert_eq!(entry_name("tern-box\n"), "Tern (tern-box)");
    assert_eq!(entry_name(" box (\"x\") "), "Tern (boxx)");
    assert_eq!(entry_name(""), "Tern");
    assert_eq!(
        hook_url(
            IpAddr::V6("fd00::5".parse::<Ipv6Addr>().expect("v6")),
            8376,
            BOX_ID,
            Service::Sonarr
        ),
        format!("http://[fd00::5]:8376/tern/{BOX_ID}/sonarr")
    );
    assert_eq!(
        hook_url(
            IpAddr::V6("::ffff:10.0.0.2".parse::<Ipv6Addr>().expect("v6")),
            8376,
            BOX_ID,
            Service::Radarr
        ),
        format!("http://10.0.0.2:8376/tern/{BOX_ID}/radarr")
    );
    // the marker is the path, exactly
    let mut e = foreign(1, "x");
    for (url, ours) in [
        (format!("http://10.0.0.2:8376/tern/{BOX_ID}/radarr"), true),
        (format!("http://10.0.0.2:8376/tern/{BOX_ID}/sonarr"), false),
        (
            format!("http://10.0.0.2:8376/tern/{BOX_ID}/radarr/x"),
            false,
        ),
        (
            format!("http://10.0.0.2:8376/x/tern/{BOX_ID}/radarr"),
            false,
        ),
        (
            format!("http://elsewhere.invalid/?u=/tern/{BOX_ID}/radarr"),
            false,
        ),
    ] {
        e.set(
            "fields",
            Value::Array(vec![Value::Object(vec![
                ("name".into(), Value::String("url".into())),
                ("value".into(), Value::String(url.clone())),
            ])]),
        );
        assert_eq!(is_ours(&e, BOX_ID, Service::Radarr), ours, "{url}");
    }
    assert_eq!(
        format!("{:?}", HookFail::Refused("a path".into())),
        "Refused(<6 characters>)"
    );
}
