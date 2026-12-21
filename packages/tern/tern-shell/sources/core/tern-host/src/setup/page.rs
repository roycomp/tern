// SPDX-License-Identifier: MIT
// Copyright (C) 2026-present Tern (https://github.com/roycomp/tern)

//! The setup page's HTML and its forms (docs/decisions/0017-phone-setup-first-boot-and-ssh.md,
//! point 1): one small page, its style inline, no script, no picture, nothing from elsewhere;
//! every section a form posted to `/setup` with the code in it. Every value written into it
//! is escaped ([`html`]); a key or a password is never written into it, only whether it is
//! set (a key's last 4 characters when the core shows them).

use tern_api::settings::Value;
use tern_api::setup::{CheckFailure, PasswordProblem, Section, SectionRefusal, SectionResult};
use tern_api::setup::{SshError, SshPassword, SshStatus};
use tern_api::sources::{SourceInfo, SourceKind, SourceState, SourcesError};

use crate::ssh::wipe_string;

const HEAD: &str = "<!doctype html><html lang=en><head><meta charset=utf-8>\
<meta name=viewport content=\"width=device-width,initial-scale=1\"><title>Tern setup</title>\
<style>body{font:16px system-ui,sans-serif;max-width:34em;margin:auto;padding:0 1em 2em}\
fieldset{margin:1em 0;border:1px solid #999;border-radius:6px}\
label{display:block;margin:.4em 0}input,select{font:inherit;width:100%;box-sizing:border-box}\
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
            if s.on && s.password == SshPassword::Default {
                p.push_str(
                    "<p class=bad>SSH is on with the default password (root / tern), which \
anyone can look up.</p>",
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
        "<p>When on, the login is root / tern. Change the password (strongly recommended), at \
least 8 characters; leave both empty to keep it.</p>\
<label>New password<input type=password name=password autocomplete=new-password></label>\
<label>Again<input type=password name=password2 autocomplete=new-password></label>\
<button>Save</button></fieldset></form>",
    );
}

fn section_name(s: Section) -> &'static str {
    match s {
        Section::Sources => "Media sources",
        Section::Tmdb => "TMDB key",
        Section::Mdblist => "MDBList key",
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
        SectionResult::Refused(SectionRefusal::WireGuard(_)) => (false, "not done.".into()),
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
    arr_section(&mut p, d, code, "radarr", "Radarr");
    arr_section(&mut p, d, code, "sonarr", "Sonarr");
    ssh_section(&mut p, d, code);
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
