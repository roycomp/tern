// SPDX-License-Identifier: MIT
// Copyright (C) 2026-present Tern (https://github.com/roycomp/tern)

//! Tern's notification entry on a Radarr or Sonarr (docs/decisions/0016-radarr-and-sonarr-
//! tell-tern.md, 3 to 5): a "Webhook" connection that calls the box, added, updated or
//! removed **only at the user's word** (a UI's request); nothing here runs on its own.
//!
//! - [`preview`]: what an install would add (read-only: `GET /system/status`,
//!   `GET /notification`, `GET /notification/schema`).
//! - [`install`]: every check of the ADR's 4.1 to 4.7 in turn, nothing written to the
//!   instance until all before it passed:
//!   1. `GET /system/status`: the key accepted, `appName` the instance's, at least
//!      [`RADARR_MIN`] or [`SONARR_MIN`];
//!   2. the box's address: the local address of the box's own connection to the instance
//!      ([`ArrTransport::local_ip`]), a private one ([`private`]);
//!   3. `GET /notification`: Tern's entry found by its marker ([`marker`]: the box's id, in
//!      its URL's path), never by its name; an entry of someone else's with Tern's name
//!      stops it;
//!   4. the entry built from the instance's own `GET /notification/schema` Webhook template
//!      ([`build`]): only the name, URL, method (POST), username and password, and the
//!      events' switches set; every other switch off (`onImportComplete` too); `tags: []`;
//!   5. `POST /notification/test`: a `2xx`, **and** the box received that authenticated
//!      `Test` ([`HookBox`]);
//!   6. `POST /notification` (or `PUT /notification/<id>` for Tern's own), read back by its
//!      id and compared ([`same`]); an entry just made that differs is deleted again; an
//!      update the instance answered `2xx` stands whatever its read-back (it has the new
//!      secret), and one whose answer was lost may: both [`HookFail::UpdateUnconfirmed`],
//!      the entry then to be updated again;
//! - [`remove`]: Tern's entry read by its id, deleted only when its URL carries the marker;
//! - [`state`]: how the entry stands (read-only), for a settings page.
//!
//! Creating and updating make the instance test the URL too (its listener must answer by
//! then; `forceSave` doesn't skip that test). Only these functions write to an instance, and
//! only with [`Method::Put`](super::http::Method), `DELETE` or a `POST` to `/notification`.
//! Nothing here says a key, a password, a URL or an instance's message anywhere; a refusal's
//! message goes to the UI only ([`HookFail::Refused`]).

use std::net::IpAddr;

use tern_core::json::{self, Value};

use super::http::{ArrRequest, ArrTransport};
use super::{MAX_MESSAGE, MAX_VERSION, Service, clean};
use crate::tmdb::http::Response;

/// The oldest Radarr Tern adds its entry to (its Webhook's events and fields as read).
pub const RADARR_MIN: [u32; 3] = [5, 0, 0];
/// The oldest Sonarr Tern adds its entry to (a show's TMDB id in its payloads).
pub const SONARR_MIN: [u32; 3] = [4, 0, 5];
/// The entry's HTTP Basic user name (the password is the instance's secret).
pub const USERNAME: &str = "tern";
/// What an entry's name starts with.
pub const NAME_PREFIX: &str = "Tern";
/// A box's name in an entry's at most this many characters.
const MAX_HOSTNAME: usize = 63;

/// The events Tern asks an instance for, by their switches (its other switches off).
pub fn switches(service: Service) -> [(&'static str, HookKind); 5] {
    match service {
        Service::Radarr => [
            ("onDownload", HookKind::Import),
            ("onUpgrade", HookKind::Upgrade),
            ("onRename", HookKind::Rename),
            ("onMovieFileDelete", HookKind::FileDeleted),
            ("onMovieDelete", HookKind::TitleDeleted),
        ],
        Service::Sonarr => [
            ("onDownload", HookKind::Import),
            ("onUpgrade", HookKind::Upgrade),
            ("onRename", HookKind::Rename),
            ("onEpisodeFileDelete", HookKind::FileDeleted),
            ("onSeriesDelete", HookKind::TitleDeleted),
        ],
    }
}

/// An event an entry tells.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum HookKind {
    Import,
    Upgrade,
    Rename,
    FileDeleted,
    TitleDeleted,
}

/// Which check stopped a hook request (`tern_api::library::HookFailure`'s). Its `Debug`
/// gives a refusal's message by its length only.
#[derive(Clone, PartialEq, Eq)]
pub enum HookFail {
    Unreachable,
    KeyRefused,
    WrongApp,
    TooOld(String),
    NoWebhook,
    NoBoxAddress,
    NotPrivate,
    NameTaken,
    NotOurs,
    NotInstalled,
    TestFailed,
    TestNotReceived,
    ReadBackDiffers,
    Refused(String),
    /// An update of Tern's own entry the instance may hold: `Some` when it answered the
    /// `PUT` `2xx` (it has the new entry, its secret with it: the box keeps that, though the
    /// read-back failed or differed), none when its answer was lost (it may or may not have
    /// it). Either way the entry needs updating again.
    UpdateUnconfirmed(Option<Installed>),
}

impl std::fmt::Debug for HookFail {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            HookFail::Refused(m) => write!(f, "Refused(<{} characters>)", m.chars().count()),
            HookFail::TooOld(v) => write!(f, "TooOld({v})"),
            HookFail::Unreachable => f.write_str("Unreachable"),
            HookFail::KeyRefused => f.write_str("KeyRefused"),
            HookFail::WrongApp => f.write_str("WrongApp"),
            HookFail::NoWebhook => f.write_str("NoWebhook"),
            HookFail::NoBoxAddress => f.write_str("NoBoxAddress"),
            HookFail::NotPrivate => f.write_str("NotPrivate"),
            HookFail::NameTaken => f.write_str("NameTaken"),
            HookFail::NotOurs => f.write_str("NotOurs"),
            HookFail::NotInstalled => f.write_str("NotInstalled"),
            HookFail::TestFailed => f.write_str("TestFailed"),
            HookFail::TestNotReceived => f.write_str("TestNotReceived"),
            HookFail::ReadBackDiffers => f.write_str("ReadBackDiffers"),
            HookFail::UpdateUnconfirmed(applied) => {
                write!(f, "UpdateUnconfirmed(applied: {})", applied.is_some())
            }
        }
    }
}

/// What the box knows of its entry on an instance, and how to make one.
#[derive(Clone)]
pub struct HookSetup {
    /// The box's id: the marker's (hex).
    pub box_id: String,
    /// The box's name, for the entry's.
    pub hostname: String,
    /// The port the box listens on.
    pub port: u16,
    /// The instance's secret (the entry's password).
    pub secret: String,
    /// The id of Tern's entry there, when it made one.
    pub entry: Option<i64>,
    /// Whether an address may be the box's toward an instance ([`private`] on the box).
    pub private: fn(IpAddr) -> bool,
}

impl std::fmt::Debug for HookSetup {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "HookSetup(entry {:?})", self.entry)
    }
}

/// The box's side of an install: its listener's word on the instance's `Test`.
pub trait HookBox {
    /// A `Test` from `service` is awaited from now on (one received before is forgotten).
    fn expect_test(&mut self, service: Service);
    /// The sender of the authenticated `Test` received since [`HookBox::expect_test`].
    fn test_from(&mut self, service: Service) -> Option<IpAddr>;
}

/// What an install would do, for the user to confirm.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Preview {
    pub instance_name: String,
    pub version: String,
    pub name: String,
    pub url: String,
    pub events: Vec<HookKind>,
    /// Tern's entry is there: it is updated.
    pub update: bool,
}

/// An install done: the entry's id, the address its `Test` came from, its URL.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Installed {
    pub entry: i64,
    pub sender: IpAddr,
    pub url: String,
}

/// How Tern's entry stands ([`state`]).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Standing {
    NotInstalled,
    Installed,
    /// The URL calls another address than the box's now.
    BoxAddressChanged,
    /// Changed in the instance.
    Altered,
    /// Tern made one and it is gone.
    Missing,
    /// Too old: its version.
    Unsupported(String),
}

/// Whether `ip` is a private address (IPv4 RFC 1918, IPv6 ULA `fc00::/7`; an IPv4 one in
/// IPv6 dress taken as IPv4).
pub fn private(ip: IpAddr) -> bool {
    match ip.to_canonical() {
        IpAddr::V4(v4) => v4.is_private(),
        IpAddr::V6(v6) => (v6.segments()[0] & 0xfe00) == 0xfc00,
    }
}

/// The marker of the box's entry on `service`: the path its URL calls.
pub fn marker(box_id: &str, service: Service) -> String {
    let app = match service {
        Service::Radarr => "radarr",
        Service::Sonarr => "sonarr",
    };
    format!("/tern/{box_id}/{app}")
}

/// The URL the entry calls: the box's address and port, the marker's path.
pub fn hook_url(ip: IpAddr, port: u16, box_id: &str, service: Service) -> String {
    let host = match ip.to_canonical() {
        IpAddr::V4(v4) => v4.to_string(),
        IpAddr::V6(v6) => format!("[{v6}]"),
    };
    format!("http://{host}:{port}{}", marker(box_id, service))
}

/// The entry's name: "Tern (<the box's name>)" (letters, digits, `-` and `.` of it).
pub fn entry_name(hostname: &str) -> String {
    let host: String = hostname
        .trim()
        .chars()
        .filter(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '.'))
        .take(MAX_HOSTNAME)
        .collect();
    if host.is_empty() {
        NAME_PREFIX.to_string()
    } else {
        format!("{NAME_PREFIX} ({host})")
    }
}

/// Whether the version `v` (`major.minor.patch.build`) is at least `min`.
pub fn at_least(v: &str, min: &[u32; 3]) -> bool {
    let mut parts = v.trim().split('.').map(|p| p.parse::<u32>().ok());
    let mut got = [0u32; 3];
    for g in &mut got {
        match parts.next() {
            Some(Some(n)) => *g = n,
            Some(None) => return false,
            None => break,
        }
    }
    got >= *min
}

fn min_of(service: Service) -> &'static [u32; 3] {
    match service {
        Service::Radarr => &RADARR_MIN,
        Service::Sonarr => &SONARR_MIN,
    }
}

/// `req` sent: its answer, `401`/`403` the key refused.
fn call(t: &mut dyn ArrTransport, req: &ArrRequest) -> Result<Response, HookFail> {
    let resp = t.send(req).map_err(|_| HookFail::Unreachable)?;
    if matches!(resp.status, 401 | 403) {
        return Err(HookFail::KeyRefused);
    }
    Ok(resp)
}

/// A `2xx` answer's JSON.
fn json_of(resp: &Response) -> Result<Value, HookFail> {
    if !(200..300).contains(&resp.status) {
        return Err(HookFail::Unreachable);
    }
    json::parse(&resp.body).map_err(|_| HookFail::Unreachable)
}

/// Check 1: the instance's name and version, the key accepted, the app the right one and
/// new enough.
fn checked_status(
    t: &mut dyn ArrTransport,
    service: Service,
) -> Result<(String, String), HookFail> {
    let v = json_of(&call(t, &ArrRequest::get("/api/v3/system/status"))?)?;
    let app = v.get("appName").and_then(Value::as_text).unwrap_or("");
    if !app.eq_ignore_ascii_case(service.name()) {
        return Err(HookFail::WrongApp);
    }
    let version = v
        .get("version")
        .and_then(Value::as_text)
        .map(|s| clean(s, MAX_VERSION))
        .ok_or(HookFail::Unreachable)?;
    if !at_least(&version, min_of(service)) {
        return Err(HookFail::TooOld(version));
    }
    let name = v
        .get("instanceName")
        .and_then(Value::as_text)
        .map(|s| clean(s, 64))
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| service.name().to_string());
    Ok((name, version))
}

/// Check 2: the box's address toward the instance, a private one.
fn box_address(t: &mut dyn ArrTransport, setup: &HookSetup) -> Result<IpAddr, HookFail> {
    let ip = t.local_ip().ok_or(HookFail::NoBoxAddress)?;
    if !(setup.private)(ip) {
        return Err(HookFail::NotPrivate);
    }
    Ok(ip.to_canonical())
}

/// An entry's field's value.
fn field<'a>(entry: &'a Value, name: &str) -> Option<&'a Value> {
    entry
        .get("fields")?
        .items()
        .iter()
        .find(|f| f.get("name").and_then(Value::as_str) == Some(name))?
        .get("value")
}

/// Whether `entry`'s URL carries the box's marker for `service`.
fn is_ours(entry: &Value, box_id: &str, service: Service) -> bool {
    let Some(url) = field(entry, "url").and_then(Value::as_str) else {
        return false;
    };
    let mark = marker(box_id, service);
    // the path after the authority, exactly the marker
    url.split_once("://")
        .and_then(|(_, rest)| rest.find('/').map(|i| &rest[i..]))
        .is_some_and(|path| path == mark)
}

fn id_of(entry: &Value) -> Option<i64> {
    entry.get("id").and_then(Value::as_i64).filter(|id| *id > 0)
}

/// Check 3: the instance's entries: Tern's (by its marker), and whether another has Tern's
/// name.
fn entries(
    t: &mut dyn ArrTransport,
    setup: &HookSetup,
    service: Service,
) -> Result<(Option<Value>, bool), HookFail> {
    let list = json_of(&call(t, &ArrRequest::get("/api/v3/notification"))?)?;
    if !matches!(list, Value::Array(_)) {
        return Err(HookFail::Unreachable);
    }
    let name = entry_name(&setup.hostname);
    let mut ours = None;
    let mut taken = false;
    for e in list.items() {
        if is_ours(e, &setup.box_id, service) {
            // the one made last, if there are two (the id the box knows first)
            let known = setup.entry.is_some() && id_of(e) == setup.entry;
            if ours.is_none() || known {
                ours = Some(e.clone());
            }
        } else if e
            .get("name")
            .and_then(Value::as_str)
            .is_some_and(|n| n.trim().eq_ignore_ascii_case(&name))
        {
            taken = true;
        }
    }
    Ok((ours, taken))
}

/// Check 4's template: the instance's own Webhook.
fn template(t: &mut dyn ArrTransport) -> Result<Value, HookFail> {
    let list = json_of(&call(t, &ArrRequest::get("/api/v3/notification/schema"))?)?;
    list.items()
        .iter()
        .find(|s| s.get("implementation").and_then(Value::as_str) == Some("Webhook"))
        .cloned()
        .ok_or(HookFail::NoWebhook)
}

/// Check 4: the entry from the template: only the name, URL, method, user name and
/// password, and the switches set (Tern's on, every other `on…` off, the health warnings
/// too); `tags: []`; `id` the entry's to update, else none.
pub fn build(
    template: &Value,
    service: Service,
    name: &str,
    url: &str,
    secret: &str,
    id: Option<i64>,
) -> Result<Value, HookFail> {
    let mut entry = template.clone();
    let ours = switches(service);
    // every switch of ours must be the template's (else the instance can't tell them)
    for (flag, _) in ours {
        if entry.get(flag).and_then(Value::as_bool).is_none() {
            return Err(HookFail::NoWebhook);
        }
    }
    if let Value::Object(pairs) = &mut entry {
        for (k, v) in pairs.iter_mut() {
            let switch = k.starts_with("on") && k.len() > 2 && matches!(v, Value::Bool(_));
            if switch || k == "includeHealthWarnings" {
                *v = Value::Bool(ours.iter().any(|(f, _)| f == k));
            }
        }
    }
    let set = |fields: &mut Vec<Value>, key: &str, value: Value| -> bool {
        match fields
            .iter_mut()
            .find(|f| f.get("name").and_then(Value::as_str) == Some(key))
        {
            Some(f) => {
                f.set("value", value);
                true
            }
            None => false,
        }
    };
    let mut fields = match entry.get("fields") {
        Some(Value::Array(f)) => f.clone(),
        _ => return Err(HookFail::NoWebhook),
    };
    let all = set(&mut fields, "url", Value::String(url.into()))
        & set(&mut fields, "method", Value::Number(1.0))
        & set(&mut fields, "username", Value::String(USERNAME.into()))
        & set(&mut fields, "password", Value::String(secret.into()));
    if !all {
        return Err(HookFail::NoWebhook);
    }
    entry.set("fields", Value::Array(fields));
    entry.set("name", Value::String(name.into()));
    entry.set("tags", Value::Array(Vec::new()));
    entry.remove("id");
    if let Some(id) = id {
        entry.set("id", Value::Number(id as f64));
    }
    Ok(entry)
}

/// How `got` differs from what Tern made (`url` its URL now): none, its address, or
/// otherwise. The password isn't compared (an instance may hide it).
fn differs(got: &Value, service: Service, name: &str, url: &str) -> Option<Standing> {
    let text = |v: Option<&Value>| v.and_then(Value::as_str).map(str::to_string);
    let ours = switches(service);
    let switches_ok = match got {
        Value::Object(pairs) => pairs.iter().all(|(k, v)| {
            let switch = k.starts_with("on") && k.len() > 2 && matches!(v, Value::Bool(_));
            !(switch || k == "includeHealthWarnings")
                || v.as_bool() == Some(ours.iter().any(|(f, _)| f == k))
        }),
        _ => false,
    };
    let altered = text(got.get("name")).as_deref() != Some(name)
        || text(got.get("implementation")).as_deref() != Some("Webhook")
        || field(got, "method").and_then(Value::as_i64) != Some(1)
        || text(field(got, "username")).as_deref() != Some(USERNAME)
        || !got.get("tags").is_some_and(|t| t.items().is_empty())
        || !switches_ok;
    if altered {
        return Some(Standing::Altered);
    }
    match text(field(got, "url")) {
        Some(u) if u == url => None,
        Some(_) => Some(Standing::BoxAddressChanged),
        None => Some(Standing::Altered),
    }
}

/// Whether the entry read back is the one sent ([`differs`] finds nothing).
pub fn same(got: &Value, service: Service, name: &str, url: &str) -> bool {
    differs(got, service, name, url).is_none()
}

/// What an install would add (read-only).
pub fn preview(
    t: &mut dyn ArrTransport,
    service: Service,
    setup: &HookSetup,
) -> Result<Preview, HookFail> {
    let (instance_name, version) = checked_status(t, service)?;
    let ip = box_address(t, setup)?;
    let (ours, taken) = entries(t, setup, service)?;
    if ours.is_none() && taken {
        return Err(HookFail::NameTaken);
    }
    template(t)?;
    Ok(Preview {
        instance_name,
        version,
        name: entry_name(&setup.hostname),
        url: hook_url(ip, setup.port, &setup.box_id, service),
        events: switches(service).iter().map(|(_, k)| *k).collect(),
        update: ours.is_some(),
    })
}

/// A write's answer: `2xx` its JSON (none for an empty body), a `400`'s first message
/// [`HookFail::Refused`], anything else no answer.
fn written(resp: &Response) -> Result<Option<Value>, HookFail> {
    match resp.status {
        200..=299 if resp.body.iter().all(u8::is_ascii_whitespace) => Ok(None),
        200..=299 => json::parse(&resp.body)
            .map(Some)
            .map_err(|_| HookFail::Unreachable),
        400 | 409 | 422 => Err(HookFail::Refused(first_message(resp))),
        _ => Err(HookFail::Unreachable),
    }
}

/// A refusal's first message (else its status's digits).
fn first_message(resp: &Response) -> String {
    let v = json::parse(&resp.body).unwrap_or(Value::Null);
    let entries: Vec<&Value> = match &v {
        Value::Array(items) => items.iter().collect(),
        Value::Object(_) => vec![&v],
        Value::Null | Value::Bool(_) | Value::Number(_) | Value::String(_) => Vec::new(),
    };
    entries
        .iter()
        .find_map(|e| {
            e.get("errorMessage")
                .or_else(|| e.get("message"))
                .and_then(Value::as_text)
        })
        .map(|m| clean(m, MAX_MESSAGE))
        .filter(|m| !m.is_empty())
        .unwrap_or_else(|| resp.status.to_string())
}

/// Adds Tern's entry, or updates Tern's own (the module's comment, 1 to 6). The box's
/// listener must answer `hb`'s `Test` by then.
pub fn install(
    t: &mut dyn ArrTransport,
    service: Service,
    setup: &HookSetup,
    hb: &mut dyn HookBox,
) -> Result<Installed, HookFail> {
    checked_status(t, service)?;
    let ip = box_address(t, setup)?;
    let (ours, taken) = entries(t, setup, service)?;
    if ours.is_none() && taken {
        return Err(HookFail::NameTaken);
    }
    let update = ours.as_ref().and_then(id_of);
    let name = entry_name(&setup.hostname);
    let url = hook_url(ip, setup.port, &setup.box_id, service);
    let entry = build(&template(t)?, service, &name, &url, &setup.secret, update)?;
    let body = entry.to_text().into_bytes();
    // 5: the instance's test, and the box's word that it came
    hb.expect_test(service);
    let tested = call(
        t,
        &ArrRequest::post("/api/v3/notification/test", body.clone()),
    )?;
    match tested.status {
        200..=299 => {}
        400 | 500 => return Err(HookFail::TestFailed),
        _ => return Err(HookFail::Unreachable),
    }
    let Some(sender) = hb.test_from(service) else {
        return Err(HookFail::TestNotReceived);
    };
    // 6: made or updated (the instance tests it again), read back
    let id = match update {
        Some(id) => {
            let put = ArrRequest::put(format!("/api/v3/notification/{id}"), body);
            match t.send(&put) {
                Ok(r) if (200..300).contains(&r.status) => {}
                Ok(r) if matches!(r.status, 401 | 403) => return Err(HookFail::KeyRefused),
                // gone meanwhile: nothing taken
                Ok(r) if r.status == 404 => return Err(HookFail::Unreachable),
                Ok(r) if matches!(r.status, 400 | 409 | 422) => {
                    return Err(HookFail::Refused(first_message(&r)));
                }
                // no answer, or one that doesn't say whether it was taken
                Ok(_) | Err(_) => return Err(HookFail::UpdateUnconfirmed(None)),
            }
            id
        }
        None => {
            let resp = call(t, &ArrRequest::post("/api/v3/notification", body))?;
            let made = written(&resp)?;
            made.as_ref().and_then(id_of).ok_or(HookFail::Unreachable)?
        }
    };
    let installed = Installed {
        entry: id,
        sender: sender.to_canonical(),
        url: url.clone(),
    };
    let back =
        call(t, &ArrRequest::get(format!("/api/v3/notification/{id}"))).and_then(|r| json_of(&r));
    let ok = back.as_ref().is_ok_and(|b| {
        id_of(b) == Some(id) && is_ours(b, &setup.box_id, service) && same(b, service, &name, &url)
    });
    if !ok {
        if update.is_some() {
            // the instance took the update: its entry has the new secret, which the box keeps
            return Err(HookFail::UpdateUnconfirmed(Some(installed)));
        }
        // only the entry just made, and only when it is still Tern's
        if back.is_ok_and(|b| is_ours(&b, &setup.box_id, service)) {
            let _ = call(t, &ArrRequest::delete(format!("/api/v3/notification/{id}")));
        }
        return Err(HookFail::ReadBackDiffers);
    }
    Ok(installed)
}

/// Removes Tern's entry: the one the box knows (else the one with its marker), read by its
/// id and deleted only when its URL carries the marker. One gone already is done
/// ([`HookFail::NotInstalled`] when there was none to know of).
pub fn remove(
    t: &mut dyn ArrTransport,
    service: Service,
    setup: &HookSetup,
) -> Result<(), HookFail> {
    let id = match setup.entry {
        Some(id) => id,
        None => {
            let (ours, _) = entries(t, setup, service)?;
            ours.as_ref()
                .and_then(id_of)
                .ok_or(HookFail::NotInstalled)?
        }
    };
    let resp = call(t, &ArrRequest::get(format!("/api/v3/notification/{id}")))?;
    if resp.status == 404 {
        return Ok(());
    }
    let entry = json_of(&resp)?;
    if id_of(&entry) != Some(id) || !is_ours(&entry, &setup.box_id, service) {
        return Err(HookFail::NotOurs);
    }
    let resp = call(t, &ArrRequest::delete(format!("/api/v3/notification/{id}")))?;
    match resp.status {
        200..=299 | 404 => Ok(()),
        _ => Err(HookFail::Unreachable),
    }
}

/// How Tern's entry stands (read-only; none when the instance doesn't answer as itself).
pub fn state(t: &mut dyn ArrTransport, service: Service, setup: &HookSetup) -> Option<Standing> {
    match checked_status(t, service) {
        Ok(_) => {}
        Err(HookFail::TooOld(v)) => return Some(Standing::Unsupported(v)),
        Err(_) => return None,
    }
    let (ours, _) = entries(t, setup, service).ok()?;
    let Some(entry) = ours else {
        return Some(if setup.entry.is_some() {
            Standing::Missing
        } else {
            Standing::NotInstalled
        });
    };
    let name = entry_name(&setup.hostname);
    let url = box_address(t, setup)
        .ok()
        .map(|ip| hook_url(ip, setup.port, &setup.box_id, service));
    let Some(url) = url else {
        return Some(Standing::BoxAddressChanged);
    };
    if setup.entry.is_none() || setup.entry != id_of(&entry) {
        // Tern's marker on an entry the box didn't record (its state lost): made again
        return Some(Standing::Altered);
    }
    Some(differs(&entry, service, &name, &url).unwrap_or(Standing::Installed))
}

#[cfg(test)]
mod tests;
