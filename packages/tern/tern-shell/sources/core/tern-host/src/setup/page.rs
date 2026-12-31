// SPDX-License-Identifier: MIT
// Copyright (C) 2026-present Tern (https://github.com/roycomp/tern)

//! The setup page's HTML and its forms (docs/decisions/0017-phone-setup-first-boot-and-ssh.md,
//! point 1): one small page, its style inline, no script, no picture, nothing from elsewhere;
//! every section a form posted to `/setup` with the code in it (WireGuard's with a file:
//! `super::multipart`; its state looked at again by a form that gets the page). Every value written into it
//! is escaped ([`html`]); a key, a password or a config is never written into it, only
//! whether it is set (a key's last 4 characters when the core shows them; WireGuard's server).

use tern_api::settings::Value;
use tern_api::setup::{CheckFailure, PasswordProblem, Section, SectionRefusal, SectionResult};
use tern_api::setup::{SshError, SshSharing, SshStatus};
use tern_api::setup::{
    WireGuardConfig, WireGuardError, WireGuardProblem, WireGuardState, WireGuardStatus,
    WireGuardTrouble,
};
use tern_api::sources::{SourceInfo, SourceKind, SourceState, SourcesError};

use crate::ssh::wipe_string;

const HEAD: &str = "<!doctype html><html lang=en><head><meta charset=utf-8>\
<meta name=viewport content=\"width=device-width,initial-scale=1\"><title>Tern setup</title>\
<style>body{font:16px system-ui,sans-serif;max-width:34em;margin:auto;padding:0 1em 2em}\
fieldset{margin:1em 0;border:1px solid #999;border-radius:6px}\
label{display:block;margin:.4em 0}input,select,textarea{font:inherit;width:100%;box-sizing:border-box}\
input[type=checkbox],input[type=radio]{width:auto}button{font:inherit;padding:.3em 1em}\
.ok{color:#060}.bad{color:#a00}small{color:#555}</style></head><body><h1>Tern setup</h1>";
const TAIL: &str = "</body></html>";

/// `text` for HTML, in text or a quoted attribute.
pub(crate) fn html(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for c in text.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&#39;"),
            c => out.push(c),
        }
    }
    out
}

/// What the page shows of the settings and the sources.
#[derive(Clone, Debug, Default)]
pub(crate) struct PageData {
    /// The page's settings as a UI sees them: keys as `Value::Secret`, addresses as text.
    pub(crate) values: Vec<(String, Value)>,
    pub(crate) sources: Option<Vec<SourceInfo>>,
    pub(crate) ssh: Option<SshStatus>,
    pub(crate) wireguard: Option<WireGuardStatus>,
}

impl PageData {
    fn value(&self, key: &str) -> Option<&Value> {
        self.values.iter().find(|(k, _)| k == key).map(|(_, v)| v)
    }

    fn text(&self, key: &str) -> String {
        match self.value(key) {
            Some(Value::Text(t)) => t.clone(),
            _ => String::new(),
        }
    }

    /// "set (…last 4)", "set" or "not set".
    fn secret(&self, key: &str) -> String {
        match self.value(key) {
            Some(Value::Secret { set: true, last4 }) if !last4.is_empty() => {
                format!("set (…{})", html(last4))
            }
            Some(Value::Secret { set: true, .. }) => "set".into(),
            _ => "not set".into(),
        }
    }
}

/// The page asking for the code (none given, or a wrong one).
pub(crate) fn code_page(wrong: bool) -> String {
    let mut p = String::from(HEAD);
    if wrong {
        p.push_str("<p class=bad>That code isn't the one on the TV.</p>");
    }
    p.push_str(
        "<form method=get action=/setup><label>The code shown on the TV \
<input name=code inputmode=numeric autocomplete=off maxlength=6></label>\
<button>Open</button></form>",
    );
    p.push_str(TAIL);
    p
}

/// The page that says the session is over.
pub(crate) fn ended_page() -> String {
    format!("{HEAD}<p class=bad>This setup is closed. Start it again on the TV.</p>{TAIL}")
}

/// The page for a form over the limit: in practice, a file that isn't a config.
pub(crate) fn too_large_page() -> String {
    format!(
        "{HEAD}<p class=bad>That is too large to be a WireGuard config. Go back and pick the \
.conf file your VPN gave you.</p>{TAIL}"
    )
}

fn form(code: &str, section: &str) -> String {
    format!(
        "<form method=post action=/setup><input type=hidden name=code value=\"{}\">\
<input type=hidden name=section value={section}>",
        html(code)
    )
}

fn input(label: &str, name: &str, value: &str, extra: &str) -> String {
    format!(
        "<label>{label}<input name={name} value=\"{}\" autocomplete=off autocapitalize=off \
spellcheck=false{extra}></label>",
        html(value)
    )
}

fn key_section(p: &mut String, d: &PageData, code: &str, name: &str, title: &str, key: &str) {
    p.push_str(&form(code, name));
    p.push_str(&format!(
        "<fieldset><legend>{title}</legend><p>Now: {}</p>",
        d.secret(key)
    ));
    p.push_str(&input("New key", "key", "", ""));
    p.push_str(
        "<label><input type=checkbox name=clear value=1> Remove the key</label>\
<button>Save</button></fieldset></form>",
    );
}

fn opensubtitles_section(p: &mut String, d: &PageData, code: &str) {
    p.push_str(&form(code, "opensubtitles"));
    p.push_str(&format!(
        "<fieldset><legend>OpenSubtitles.com (optional)</legend>\
<p>For getting more subtitles from the player. Key now: {}</p>",
        d.secret("library.opensubtitles_key")
    ));
    p.push_str(&input("New key", "key", "", ""));
    p.push_str("<label><input type=checkbox name=clear value=1> Remove the key</label>");
    p.push_str("<p>With an account there, more subtitles a day (optional):</p>");
    p.push_str(&input(
        "User name (empty: no account)",
        "user",
        &d.text("library.opensubtitles_user"),
        "",
    ));
    p.push_str(&format!(
        "<label>Password <small>({}; empty keeps it)</small>\
<input type=password name=password autocomplete=new-password></label>\
<button>Save</button></fieldset></form>",
        d.secret("library.opensubtitles_password")
    ));
}

fn arr_section(p: &mut String, d: &PageData, code: &str, name: &str, title: &str) {
    p.push_str(&form(code, name));
    p.push_str(&format!("<fieldset><legend>{title} (optional)</legend>"));
    p.push_str(&input(
        "Address",
        "url",
        &d.text(&format!("{name}.url")),
        " placeholder=\"http://address:port\"",
    ));
    p.push_str(&format!(
        "<p>API key now: {}</p>",
        d.secret(&format!("{name}.api_key"))
    ));
    p.push_str(&input("New API key", "key", "", ""));
    p.push_str("<button>Save</button></fieldset></form>");
}

fn state(s: &SourceState) -> String {
    match s {
        SourceState::Mounted => "mounted".into(),
        SourceState::Waiting => "mounted when first used".into(),
        SourceState::Offline => "offline".into(),
        SourceState::Invalid(why) => format!("not used: {}", html(why)),
    }
}

fn source_fields(p: &mut String, s: Option<&SourceInfo>) {
    let smb = s.is_some_and(|s| s.kind == SourceKind::Smb);
    p.push_str(&format!(
        "<label>Type<select name=type><option value=nfs{}>NFS</option>\
<option value=smb{}>SMB</option></select></label>",
        if smb { "" } else { " selected" },
        if smb { " selected" } else { "" }
    ));
    p.push_str(&input(
        "Server",
        "host",
        s.map_or("", |s| s.host.as_str()),
        "",
    ));
    p.push_str(&input(
        "Path (NFS: the export; SMB: share/folder)",
        "path",
        s.map_or("", |s| s.path.as_str()),
        "",
    ));
    p.push_str(&input(
        "User (SMB; empty: guest)",
        "user",
        s.and_then(|s| s.user.as_deref()).unwrap_or(""),
        "",
    ));
    let now = match s {
        Some(s) if s.password_set => " <small>(set; empty keeps it)</small>",
        Some(_) => " <small>(not set)</small>",
        None => "",
    };
    p.push_str(&format!(
        "<label>Password (SMB){now}<input type=password name=password autocomplete=new-password></label>"
    ));
}

fn sources_section(p: &mut String, d: &PageData, code: &str) {
    p.push_str("<h2>Media sources</h2>");
    match &d.sources {
        None => p.push_str("<p class=bad>The sources can't be read now.</p>"),
        Some(list) => {
            for s in list {
                p.push_str(&form(code, "sources"));
                p.push_str(&format!(
                    "<input type=hidden name=name value=\"{}\"><fieldset><legend>{} \
<small>({})</small></legend>",
                    html(s.name.as_str()),
                    html(s.name.as_str()),
                    state(&s.state)
                ));
                source_fields(p, Some(s));
                p.push_str(
                    "<button name=action value=update>Save</button> \
<label><input type=checkbox name=sure value=1> Remove it (its titles leave the library)\
</label><button name=action value=remove>Remove</button></fieldset></form>",
                );
            }
        }
    }
    p.push_str(&form(code, "sources"));
    p.push_str("<fieldset><legend>Add a source</legend>");
    p.push_str(&input(
        "Name (letters, digits, - _ .)",
        "name",
        "",
        " maxlength=48",
    ));
    source_fields(p, None);
    p.push_str("<button name=action value=add>Add</button></fieldset></form>");
}

fn ssh_section(p: &mut String, d: &PageData, code: &str) {
    p.push_str(&form(code, "ssh"));
    p.push_str(
        "<fieldset><legend>SSH</legend><p>SSH lets a computer on your network control this \
box. Most people don't need it.</p>",
    );
    let on = match d.ssh {
        Some(s) => {
            // the shared folders open with the same login, SSH on or off
            if s.warn() {
                p.push_str(
                    "<p class=bad>This box still has the default password (root / tern), which \
anyone can look up.</p>",
                );
            }
            if s.sharing == SshSharing::PasswordNeeded {
                p.push_str(
                    "<p class=bad>Shared folders stay closed until you set the password again. \
It can be the same one.</p>",
                );
            }
            s.on
        }
        None => {
            p.push_str("<p class=bad>SSH's state can't be read now.</p>");
            false
        }
    };
    p.push_str(&format!(
        "<label><input type=radio name=ssh value=off{}> Off</label>\
<label><input type=radio name=ssh value=on{}> On</label>",
        if on { "" } else { " checked" },
        if on { " checked" } else { "" }
    ));
    p.push_str(
        "<p>The login is root / tern, for SSH and for the box's shared folders. Change the \
password (strongly recommended), at least 8 characters; leave both empty to keep it.</p>\
<label>New password<input type=password name=password autocomplete=new-password></label>\
<label>Again<input type=password name=password2 autocomplete=new-password></label>\
<button>Save</button></fieldset></form>",
    );
}

/// What the WireGuard section did.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum WireGuardAction {
    Import,
    On,
    Off,
    Remove,
}

/// A button that loads the page again, at WireGuard's section: the state as it is then.
fn wireguard_look(code: &str) -> String {
    format!(
        "<form method=get action=/setup#wireguard><input type=hidden name=code value=\"{}\">\
<button>Show the state now</button></form>",
        html(code)
    )
}

fn wireguard_trouble(t: Option<WireGuardTrouble>) -> &'static str {
    match t {
        None => "",
        Some(WireGuardTrouble::NoNetwork) => ": this box has no network",
        Some(WireGuardTrouble::EndpointLookup) => ": the VPN server's name can't be found",
        Some(WireGuardTrouble::NoHandshake) => {
            ": the VPN server doesn't answer. If this stays, get a new config from your VPN"
        }
        Some(WireGuardTrouble::Internal) => {
            ": something failed on this box. Turn it off and on again"
        }
    }
}

/// WireGuard's state in words, and whether it is as it should be.
fn wireguard_state(w: &WireGuardStatus) -> (bool, String) {
    match (w.config, w.enabled, w.state) {
        (WireGuardConfig::None, false, _) => (true, "Not set up".into()),
        (WireGuardConfig::None, true, _) => (false, "On, but its config is gone".into()),
        (WireGuardConfig::Invalid(p), on, _) => (
            false,
            format!(
                "{}, but its config can't be used: {}",
                if on { "On" } else { "Off" },
                wireguard_problem(p)
            ),
        ),
        (WireGuardConfig::Ok, false, _) => (true, "Off".into()),
        (WireGuardConfig::Ok, true, WireGuardState::Connected) => (true, "On, connected".into()),
        (WireGuardConfig::Ok, true, WireGuardState::Connecting | WireGuardState::Off) => (
            w.trouble.is_none(),
            format!("On, connecting{}", wireguard_trouble(w.trouble)),
        ),
        (WireGuardConfig::Ok, true, WireGuardState::Failed) => (
            false,
            format!("On, not connected{}", wireguard_trouble(w.trouble)),
        ),
    }
}

fn wireguard_section(p: &mut String, d: &PageData, code: &str) {
    p.push_str(
        "<fieldset id=wireguard><legend>WireGuard VPN (optional)</legend><p>With a config from \
your VPN, everything between this box and the internet goes through it, from every start. While \
it can't connect, the box has no internet. Your home network always works.</p>",
    );
    match &d.wireguard {
        None => p.push_str("<p class=bad>WireGuard's state can't be read now.</p>"),
        Some(w) => {
            let (ok, words) = wireguard_state(w);
            p.push_str(&format!(
                "<p class={}>Now: {words}.</p>",
                if ok { "ok" } else { "bad" }
            ));
            if let Some(e) = &w.endpoint {
                p.push_str(&format!("<p>Server: {}</p>", html(e)));
            }
            if !w.ignored.is_empty() {
                p.push_str(&format!(
                    "<p><small>Lines of the config this box doesn't use: {}</small></p>",
                    html(&w.ignored.join(", "))
                ));
            }
            if w.enabled {
                p.push_str(&wireguard_look(code));
            }
            if w.enabled || w.config != WireGuardConfig::None {
                p.push_str(&form(code, "wireguard"));
                if w.enabled {
                    p.push_str("<button name=action value=off>Turn off</button>");
                } else if w.config == WireGuardConfig::Ok {
                    p.push_str("<button name=action value=on>Turn on</button>");
                }
                p.push_str(
                    "<label><input type=checkbox name=sure value=1> Remove it (its config is \
deleted)</label><button name=action value=remove>Remove</button></form>",
                );
            }
        }
    }
    // no `accept` on the file: a phone that knows no type for .conf would let none be picked
    p.push_str(&format!(
        "<form method=post action=/setup enctype=multipart/form-data>\
<input type=hidden name=code value=\"{}\"><input type=hidden name=section value=wireguard>\
<label>New config: the .conf file<input type=file name=file></label>\
<label>Or its text<textarea name=config rows=6 autocomplete=off autocapitalize=off \
spellcheck=false placeholder=\"[Interface]\"></textarea></label>\
<button>Save and connect</button></form></fieldset>",
        html(code)
    ));
}

/// What is wrong with a config, and what to do about it.
fn wireguard_problem(p: WireGuardProblem) -> &'static str {
    match p {
        WireGuardProblem::TooBig => {
            "it is too large to be a WireGuard config. Pick the .conf file your VPN gave you"
        }
        WireGuardProblem::NotAConfig => {
            "this isn't a WireGuard config. It should start with [Interface]: pick the .conf \
file your VPN gave you, or paste all of its text"
        }
        WireGuardProblem::BadPrivateKey => {
            "its PrivateKey is missing or incomplete. Copy the whole config again, or get a new \
one from your VPN"
        }
        WireGuardProblem::BadAddress => {
            "its Address is missing or isn't valid. Copy the whole config again"
        }
        WireGuardProblem::NoPeer => {
            "its [Peer] part, the VPN's server, is missing. Copy the whole config again"
        }
        WireGuardProblem::ManyPeers => {
            "it has more than one [Peer]. This box connects to one server: get a config for one"
        }
        WireGuardProblem::BadPublicKey => {
            "the server's PublicKey is missing or incomplete. Copy the whole config again"
        }
        WireGuardProblem::BadPresharedKey => {
            "its PresharedKey is incomplete. Copy the whole config again"
        }
        WireGuardProblem::BadEndpoint => {
            "its Endpoint, the server's address, is missing or isn't valid. It should look like \
vpn.example.com:51820"
        }
        WireGuardProblem::NotAllTraffic => {
            "this config doesn't send all traffic through the VPN: AllowedIPs must include \
0.0.0.0/0"
        }
        WireGuardProblem::BadValue => {
            "one of its lines has a value that isn't valid. Copy the whole config again"
        }
        WireGuardProblem::Other => "this box can't use this config. Get a new one from your VPN",
    }
}

fn wireguard_words(e: WireGuardError) -> &'static str {
    match e {
        WireGuardError::Refused(p) => wireguard_problem(p),
        WireGuardError::NoConfig => "there is no config yet. Add one first",
        WireGuardError::Unavailable => "WireGuard can't be used on this system",
        WireGuardError::Failed => "the box couldn't do it. Try again",
        WireGuardError::Busy | WireGuardError::Backlog => "the box is busy. Try again",
    }
}

/// What the WireGuard section's action came to, in words.
pub(crate) fn wireguard_notice(
    action: WireGuardAction,
    done: Result<(), WireGuardError>,
    code: &str,
) -> String {
    let connecting = |what: &str| {
        format!(
            "<p class=ok>WireGuard: {what}. Connecting: this takes a few seconds.</p>{}",
            wireguard_look(code)
        )
    };
    match (done, action) {
        (Ok(()), WireGuardAction::Import) => connecting("Saved"),
        (Ok(()), WireGuardAction::On) => connecting("Turned on"),
        (Ok(()), WireGuardAction::Off) => {
            "<p class=ok>WireGuard: Turned off. The box uses the internet without the VPN now.</p>"
                .into()
        }
        (Ok(()), WireGuardAction::Remove) => {
            "<p class=ok>WireGuard: Removed. The box uses the internet without the VPN now.</p>"
                .into()
        }
        (Err(e), WireGuardAction::Import) => format!(
            "<p class=bad>WireGuard: not saved: {}.</p>",
            wireguard_words(e)
        ),
        (Err(e), _) => format!(
            "<p class=bad>WireGuard: not done: {}.</p>",
            wireguard_words(e)
        ),
    }
}

fn section_name(s: Section) -> &'static str {
    match s {
        Section::Sources => "Media sources",
        Section::Tmdb => "TMDB key",
        Section::Mdblist => "MDBList key",
        Section::OpenSubtitles => "OpenSubtitles",
        Section::Radarr => "Radarr",
        Section::Sonarr => "Sonarr",
        Section::Ssh => "SSH",
        Section::WireGuard => "WireGuard",
    }
}

fn ssh_words(e: &SshError) -> &'static str {
    match e {
        SshError::Refused(PasswordProblem::TooShort) => "the password is too short (8 at least)",
        SshError::Refused(PasswordProblem::TooLong) => "the password is too long",
        SshError::Refused(PasswordProblem::BadCharacter) => {
            "the password has a character it can't take"
        }
        SshError::Unavailable => "SSH can't be changed on this system",
        SshError::Failed => "the change failed",
        SshError::Busy | SshError::Backlog => "the box is busy: try again",
    }
}

fn sources_words(e: &SourcesError) -> &'static str {
    match e {
        SourcesError::BadName => "the name isn't valid",
        SourcesError::BadHost => "the server isn't valid",
        SourcesError::BadPath => "the path isn't valid",
        SourcesError::BadUser => "the user isn't valid",
        SourcesError::BadPassword => "the password isn't valid for this source",
        SourcesError::Duplicate => "a source has that name already",
        SourcesError::NoSuchSource => "no source has that name",
        SourcesError::Failed(_) => "the list couldn't be written",
        SourcesError::Backlog => "the box is busy: try again",
    }
}

/// A save's outcome in words.
pub(crate) fn notice(section: Section, result: &SectionResult) -> String {
    let what = section_name(section);
    let app = match section {
        Section::Sonarr => "Sonarr",
        _ => "Radarr",
    };
    let (ok, text) = match result {
        SectionResult::Saved => (true, "saved and checked.".to_string()),
        SectionResult::SavedUnchecked => (true, "saved.".to_string()),
        SectionResult::CheckFailed(CheckFailure::KeyRefused) => {
            (false, "saved, but the key was refused.".into())
        }
        SectionResult::CheckFailed(CheckFailure::Unreachable) => {
            (false, "saved, but no answer came.".into())
        }
        SectionResult::CheckFailed(CheckFailure::NotTheApp) => {
            (false, format!("saved, but what answers there isn't {app}."))
        }
        SectionResult::Refused(SectionRefusal::Invalid) => {
            (false, "not saved: a value isn't valid.".into())
        }
        SectionResult::Refused(SectionRefusal::Mismatch) => {
            (false, "not saved: the two passwords differ.".into())
        }
        SectionResult::Refused(SectionRefusal::Failed) => {
            (false, "not saved: the box couldn't keep it.".into())
        }
        SectionResult::Refused(SectionRefusal::Sources(e)) => {
            (false, format!("not saved: {}.", sources_words(e)))
        }
        SectionResult::Refused(SectionRefusal::Ssh(e)) => {
            (false, format!("not done: {}.", ssh_words(e)))
        }
        SectionResult::Refused(SectionRefusal::WireGuard(e)) => {
            (false, format!("not done: {}.", wireguard_words(*e)))
        }
    };
    format!(
        "<p class={}>{what}: {text}</p>",
        if ok { "ok" } else { "bad" }
    )
}

/// The whole page, with `notice` (a save's outcome) at the top.
pub(crate) fn page(d: &PageData, code: &str, notice: &str) -> String {
    let mut p = String::with_capacity(8 * 1024);
    p.push_str(HEAD);
    p.push_str(notice);
    p.push_str(
        "<p>Save each part on its own; each is checked at once. Keys and passwords are never \
shown again, only whether they are set. Everything can be changed later in Settings.</p>",
    );
    sources_section(&mut p, d, code);
    p.push_str("<h2>Services</h2>");
    key_section(&mut p, d, code, "tmdb", "TMDB key", "library.tmdb_key");
    key_section(
        &mut p,
        d,
        code,
        "mdblist",
        "MDBList key (optional)",
        "library.mdblist_key",
    );
    opensubtitles_section(&mut p, d, code);
    arr_section(&mut p, d, code, "radarr", "Radarr");
    arr_section(&mut p, d, code, "sonarr", "Sonarr");
    ssh_section(&mut p, d, code);
    wireguard_section(&mut p, d, code);
    p.push_str(TAIL);
    p
}

/// A form's fields (`application/x-www-form-urlencoded`, or a URL's query), decoded; zeroed
/// when dropped (they may hold a key or a password).
#[derive(Default)]
pub(crate) struct Form(Vec<(String, String)>);

impl Form {
    /// None when a field isn't UTF-8 once decoded, or a `%` isn't followed by two hex digits.
    pub(crate) fn parse(text: &[u8]) -> Option<Form> {
        let mut fields = Form::default();
        for part in text.split(|&b| b == b'&').filter(|p| !p.is_empty()) {
            let (k, v) = match part.iter().position(|&b| b == b'=') {
                Some(i) => (&part[..i], &part[i + 1..]),
                None => (part, &[][..]),
            };
            let k = decode(k)?;
            let v = decode(v)?;
            fields.0.push((k, v));
        }
        Some(fields)
    }

    /// The first field named `name`.
    pub(crate) fn get(&self, name: &str) -> Option<&str> {
        self.0
            .iter()
            .find(|(k, _)| k == name)
            .map(|(_, v)| v.as_str())
    }
}

impl Drop for Form {
    fn drop(&mut self) {
        for (k, v) in &mut self.0 {
            wipe_string(k);
            wipe_string(v);
        }
    }
}

fn decode(raw: &[u8]) -> Option<String> {
    let mut out = Vec::with_capacity(raw.len());
    let mut i = 0;
    while i < raw.len() {
        match raw[i] {
            b'+' => out.push(b' '),
            b'%' => {
                let hex = raw.get(i + 1..i + 3)?;
                if !hex.iter().all(u8::is_ascii_hexdigit) {
                    return None;
                }
                let hex = std::str::from_utf8(hex).ok()?;
                out.push(u8::from_str_radix(hex, 16).ok()?);
                i += 2;
            }
            b => out.push(b),
        }
        i += 1;
    }
    match String::from_utf8(out) {
        Ok(s) => Some(s),
        Err(e) => {
            let mut bytes = e.into_bytes();
            crate::ssh::wipe(&mut bytes);
            None
        }
    }
}
