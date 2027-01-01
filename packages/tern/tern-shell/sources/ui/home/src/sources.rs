// SPDX-License-Identifier: MIT
// Copyright (C) 2026-present Tern (https://github.com/roycomp/tern)

//! Settings' Media sources (ADR-0014; docs/ui/design.md, "Media sources"), as decisions, no
//! drawing: the network shares the box mounts read-only, as the core lists them
//! (`tern_api::sources`), each with its state, and an editor to add one, change one or remove
//! one. The list is the core's answer only; a change is a request, and the core's answer
//! (the new list, or why not) is what shows.
//!
//! While the section shows, the list is asked every [`POLL`] (a state changes as the mounts
//! happen, which nothing announces); never otherwise.
//!
//! The editor, a glass panel over Settings: Type (a list of NFS and SMB), Host, Path, and for
//! SMB User (empty: a guest) and, with a user, Password (shown only as set or not, typed
//! masked, never in the clear) and Clear password when one is set; Name for a new source
//! only (a source's name is fixed once made: the panel's title); then Save, and for a source
//! the box has, Browse (its folder in the folder browser) and Remove (OK twice). Back closes
//! the panel and keeps nothing of what was changed. Save sends the source as edited, its
//! password only when one was typed (or cleared); the core's refusal is said in a line on the
//! panel, and the fields stay as typed. The text fields are typed on the on-screen keyboard
//! ([`crate::keyboard::SOURCE`]).

use std::time::Duration;

use tern_api::sources::{
    SecretText, SourceDraft, SourceInfo, SourceKind, SourceName, SourceState, SourcesError,
    SourcesEvent, SourcesId, SourcesRequest,
};

use crate::keyboard::{self, Keyboard, Press, Step};
use crate::settings::Nav;

/// The section's name in Settings' column.
pub const SECTION: &str = "Media sources";
/// How often the list is asked while the section shows.
pub const POLL: Duration = Duration::from_secs(3);

/// The words of the section's empty list.
pub const NONE_YET: &str = "No media sources yet: add one";
/// While the first answer is on its way.
pub const LOOKING: &str = "Reading the media sources\u{2026}";
/// What Remove says on its row once chosen.
pub const SURE: &str = "Press OK again to remove";

/// A source's state as a dot's colour.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Dot {
    Mounted,
    Waiting,
    Offline,
    Invalid,
}

/// A state's dot and word.
pub fn state_word(s: &SourceState) -> (Dot, &'static str) {
    match s {
        SourceState::Mounted => (Dot::Mounted, "Mounted"),
        SourceState::Waiting => (Dot::Waiting, "Waiting for first use"),
        SourceState::NotConnected => (Dot::Offline, "Not connected yet"),
        SourceState::Offline => (Dot::Offline, "Offline"),
        SourceState::Invalid(_) => (Dot::Invalid, "Invalid"),
    }
}

/// A type's word.
pub fn kind_word(k: SourceKind) -> &'static str {
    match k {
        SourceKind::Nfs => "NFS",
        SourceKind::Smb => "SMB",
    }
}

/// A source on its row: `name · type host path`.
pub fn label(s: &SourceInfo) -> String {
    format!(
        "{} \u{b7} {} {} {}",
        s.name.as_str(),
        kind_word(s.kind),
        s.host,
        s.path
    )
}

/// Why a source is invalid, in words: the core's identifiers worded, the helper's reason as
/// it wrote it.
fn invalid_reason(why: &str) -> String {
    let worded = match why {
        "name" => "its name isn't one Tern takes",
        "type" => "its type is neither NFS nor SMB",
        "host" => "its host isn't a name or an address Tern takes",
        "path" => "its path has a character Tern doesn't take",
        "user" => "its user isn't one Tern takes",
        "password" => "its password isn't one Tern takes",
        "key" => "its entry in the list has a line Tern doesn't take",
        "twice" => "two sources have its name",
        other => return other.to_string(),
    };
    worded.to_string()
}

/// The line under the rows while a source has the focus.
pub fn note(s: &SourceInfo) -> String {
    let state = match &s.state {
        SourceState::Mounted => "Mounted: its files are there".to_string(),
        SourceState::Waiting => "Mounted, read-only, when it is first used".to_string(),
        SourceState::NotConnected => {
            "Not connected yet: Tern tries again by itself; if this stays, restart Tern".to_string()
        }
        SourceState::Offline => "The last library update couldn't reach it".to_string(),
        SourceState::Invalid(why) => format!("Invalid: {}", invalid_reason(why)),
    };
    format!("{state}. OK edits it")
}

/// The line under the rows on "Add a source".
pub const ADD_NOTE: &str =
    "A network share, NFS or SMB, mounted read-only: Tern never writes to it";

/// A refusal, in one plain line.
pub fn refusal(e: &SourcesError) -> String {
    match e {
        SourcesError::BadName => {
            "The name takes letters, digits, . _ and -, and can't start with . or -".to_string()
        }
        SourcesError::BadHost => {
            "The host isn't a name or an address Tern takes (like nas.example.test)".to_string()
        }
        SourcesError::BadPath => {
            "The path takes letters, digits and . _ - / + @ = ~, no space".to_string()
        }
        SourcesError::BadUser => "The user isn't one Tern takes".to_string(),
        SourcesError::BadPassword => "The password isn't one Tern takes".to_string(),
        SourcesError::Duplicate => "A source has that name already: choose another".to_string(),
        SourcesError::NoSuchSource => "That source is gone: Back, and see the list".to_string(),
        SourcesError::Failed(_) => "The list couldn't be saved on the box: try again".to_string(),
        SourcesError::Backlog => "Tern is busy: try again in a moment".to_string(),
    }
}

/// A row of the editor.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Field {
    Type,
    Host,
    Path,
    User,
    Password,
    ClearPassword,
    Name,
    Save,
    Browse,
    Remove,
}

/// The editor's password: as it was, cleared, or typed anew.
#[derive(Clone, Debug, PartialEq, Eq)]
enum Password {
    Keep,
    Clear,
    Typed(SecretText),
}

/// A row as it shows.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct EditRow {
    pub field: Field,
    pub label: &'static str,
    pub value: String,
}

/// The editor of a source, or of a new one.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Editor {
    /// The source as the list had it when the editor opened; none: a new one.
    pub original: Option<SourceInfo>,
    pub kind: SourceKind,
    pub host: String,
    pub path: String,
    pub user: String,
    /// A new source's name (a source's own is fixed).
    pub name: String,
    password: Password,
    /// The focused row, in [`Editor::rows`].
    pub focus: usize,
    /// Remove was chosen once: OK again removes.
    pub sure: bool,
    /// The type's list, open: its focus (0 NFS, 1 SMB).
    pub choosing: Option<usize>,
    /// The keyboard, open for a field.
    pub entry: Option<(Field, Keyboard)>,
    /// The core's refusal, or what is wrong before asking, in words.
    pub error: Option<String>,
    /// A Save or a Remove on its way.
    pub waiting: Option<SourcesId>,
}

impl Editor {
    fn new(original: Option<SourceInfo>) -> Editor {
        let (kind, host, path, user) = match &original {
            Some(s) => (
                s.kind,
                s.host.clone(),
                s.path.clone(),
                s.user.clone().unwrap_or_default(),
            ),
            None => (SourceKind::Nfs, String::new(), String::new(), String::new()),
        };
        Editor {
            original,
            kind,
            host,
            path,
            user,
            name: String::new(),
            password: Password::Keep,
            focus: 0,
            sure: false,
            choosing: None,
            entry: None,
            error: None,
            waiting: None,
        }
    }

    /// Whether a password shows as set (none for NFS or a guest).
    pub fn password_set(&self) -> bool {
        match &self.password {
            Password::Keep => self.original.as_ref().is_some_and(|s| s.password_set),
            Password::Clear => false,
            Password::Typed(p) => !p.is_empty(),
        }
    }

    /// The source has a user (SMB): it may have a password.
    fn has_user(&self) -> bool {
        self.kind == SourceKind::Smb && !self.user.is_empty()
    }

    /// The panel's title: the source's name, or that it is a new one.
    pub fn title(&self) -> String {
        match &self.original {
            Some(s) => s.name.as_str().to_string(),
            None => "A new source".to_string(),
        }
    }

    /// The rows, in order.
    pub fn fields(&self) -> Vec<Field> {
        let mut out = vec![Field::Type, Field::Host, Field::Path];
        if self.kind == SourceKind::Smb {
            out.push(Field::User);
            if self.has_user() {
                out.push(Field::Password);
                if self.password_set() {
                    out.push(Field::ClearPassword);
                }
            }
        }
        if self.original.is_none() {
            out.push(Field::Name);
        }
        out.push(Field::Save);
        if self.original.is_some() {
            out.extend([Field::Browse, Field::Remove]);
        }
        out
    }

    /// The rows as they show.
    pub fn rows(&self) -> Vec<EditRow> {
        let or = |s: &str, none: &str| {
            if s.is_empty() {
                none.to_string()
            } else {
                s.to_string()
            }
        };
        self.fields()
            .into_iter()
            .map(|field| {
                let (label, value) = match field {
                    Field::Type => ("Type", kind_word(self.kind).to_string()),
                    Field::Host => ("Host", or(&self.host, "Not set")),
                    Field::Path => ("Path", or(&self.path, "Not set")),
                    Field::User => ("User", or(&self.user, "Guest")),
                    Field::Password => (
                        "Password",
                        if self.password_set() {
                            "Set"
                        } else {
                            "Not set"
                        }
                        .to_string(),
                    ),
                    Field::ClearPassword => ("Clear password", String::new()),
                    Field::Name => ("Name", or(&self.name, "Not set")),
                    Field::Save => ("Save", String::new()),
                    Field::Browse => ("Browse", String::new()),
                    Field::Remove if self.sure => (SURE, String::new()),
                    Field::Remove => ("Remove", String::new()),
                };
                EditRow {
                    field,
                    label,
                    value,
                }
            })
            .collect()
    }

    fn field(&self) -> Option<Field> {
        self.fields().get(self.focus).copied()
    }

    /// The line under the panel's rows: what the focused row is for.
    pub fn hint(&self) -> String {
        let field = self
            .entry
            .as_ref()
            .map(|(f, _)| *f)
            .or_else(|| self.field());
        match field {
            Some(Field::Type) => "NFS for an export, SMB for a Windows or NAS share".to_string(),
            Some(Field::Host) => {
                "The server's name or address, like nas.example.test or 192.0.2.10".to_string()
            }
            Some(Field::Path) => match self.kind {
                SourceKind::Nfs => "The export, like /srv/media".to_string(),
                SourceKind::Smb => "The share and the folder in it, like media/films".to_string(),
            },
            Some(Field::User) => "The share's user; empty to connect as a guest".to_string(),
            Some(Field::Password) => {
                "Typed on the keyboard and never shown; OK types a new one".to_string()
            }
            Some(Field::ClearPassword) => "OK forgets the password when saved".to_string(),
            Some(Field::Name) => {
                "Its folder under Network shares: letters, digits, . _ and -; fixed once saved"
                    .to_string()
            }
            Some(Field::Save) => {
                "Saves the source; it is mounted, read-only, when first used".to_string()
            }
            Some(Field::Browse) => "Opens the source's folders".to_string(),
            Some(Field::Remove) => {
                "Takes the source and its titles out of Tern; the files on the share are never \
                 touched"
                    .to_string()
            }
            None => String::new(),
        }
    }

    /// The source as edited, as the core takes it; or why not, before asking.
    fn draft(&self) -> Result<SourceDraft, SourcesError> {
        let name = match &self.original {
            Some(s) => s.name.clone(),
            None => SourceName::new(self.name.clone())?,
        };
        let user = self.has_user().then(|| self.user.clone());
        // the password only when typed or cleared, and only for a user
        let password = match (&self.password, user.is_some()) {
            (Password::Typed(p), true) => Some(p.clone()),
            (Password::Clear, true) if self.original.is_some() => Some(SecretText::default()),
            (Password::Keep | Password::Clear | Password::Typed(_), _) => None,
        };
        let draft = SourceDraft {
            name,
            kind: self.kind,
            host: self.host.clone(),
            path: self.path.clone(),
            user,
            password,
        };
        draft.check()?;
        Ok(draft)
    }

    /// Whether anything differs from the source as it was.
    fn changed(&self) -> bool {
        let Some(s) = &self.original else {
            return true;
        };
        let user = self.has_user().then(|| self.user.clone());
        s.kind != self.kind
            || s.host != self.host
            || s.path != self.path
            || s.user != user
            || self.password != Password::Keep
    }

    /// The keyboard open for `field`, on its text (a password typed afresh, masked).
    fn type_into(&mut self, field: Field) {
        let kb = match field {
            Field::Host => Keyboard::new(keyboard::SOURCE, false, &self.host),
            Field::Path => Keyboard::new(keyboard::SOURCE, false, &self.path),
            Field::User => Keyboard::new(keyboard::SOURCE, false, &self.user),
            Field::Name => Keyboard::new(keyboard::SOURCE, false, &self.name),
            Field::Password => Keyboard::new(keyboard::SOURCE, true, "").unrevealed(),
            Field::Type | Field::ClearPassword | Field::Save | Field::Browse | Field::Remove => {
                return;
            }
        };
        self.entry = Some((field, kb));
    }

    /// The text typed for `field`, kept (not asked yet: Save asks).
    fn typed(&mut self, field: Field, text: String) {
        match field {
            Field::Host => self.host = text,
            Field::Path => self.path = text,
            Field::User => self.user = text.trim().to_string(),
            Field::Name => self.name = text,
            // nothing typed keeps the password as it was
            Field::Password if text.is_empty() => {}
            Field::Password => self.password = Password::Typed(SecretText::new(text)),
            Field::Type | Field::ClearPassword | Field::Save | Field::Browse | Field::Remove => {}
        }
        self.error = None;
    }

    /// The keyboard's title: the field's name.
    pub fn entry_title(&self) -> Option<String> {
        let (field, _) = self.entry.as_ref()?;
        let what = match field {
            Field::Host => "Host",
            Field::Path => "Path",
            Field::User => "User",
            Field::Password => "Password",
            Field::Name => "Name",
            Field::Type | Field::ClearPassword | Field::Save | Field::Browse | Field::Remove => "",
        };
        Some(format!("{}: {what}", self.title()))
    }
}

/// What a key in the editor asked.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Out {
    pub ask: Option<SourcesRequest>,
    /// Open the folder browser on this source.
    pub browse: Option<SourceName>,
    pub toast: Option<String>,
}

/// The section: the list as the core last gave it, the asking, the editor.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct SourcesView {
    /// The list; none before the first answer.
    pub list: Option<Vec<SourceInfo>>,
    /// Why the list couldn't be read, in words (the list shown, if any, is the last one).
    pub failed: Option<String>,
    pub editor: Option<Editor>,
    /// The list asked and not answered yet.
    listing: Option<SourcesId>,
    /// When the list is asked next; none while the section doesn't show.
    next_poll: Option<Duration>,
    next_id: u64,
}

impl SourcesView {
    pub fn new() -> SourcesView {
        SourcesView::default()
    }

    fn id(&mut self) -> SourcesId {
        self.next_id += 1;
        SourcesId(self.next_id)
    }

    /// The sources, as the core last listed them.
    pub fn sources(&self) -> &[SourceInfo] {
        self.list.as_deref().unwrap_or_default()
    }

    /// The time moved on, the section showing (`open`) or not: the list to ask, when due.
    pub fn poll(&mut self, open: bool, now: Duration) -> Option<SourcesRequest> {
        if !open {
            self.next_poll = None;
            return None;
        }
        let due = *self.next_poll.get_or_insert(now);
        if now < due || self.listing.is_some() {
            return None;
        }
        let id = self.id();
        self.listing = Some(id);
        self.next_poll = Some(now + POLL);
        Some(SourcesRequest::List { id })
    }

    /// When the list is next asked (while the section shows).
    pub fn deadline(&self) -> Option<Duration> {
        self.next_poll.filter(|_| self.listing.is_none())
    }

    /// Whether the list is being followed (the section shows).
    #[cfg(test)]
    pub fn polling(&self) -> bool {
        self.next_poll.is_some()
    }

    /// The core's answer or news, at `now`: a line to say, if any.
    pub fn on_event(&mut self, e: SourcesEvent, now: Duration) -> Option<String> {
        match e {
            SourcesEvent::Changed => {
                // asked again at once while the section shows
                if self.next_poll.is_some() {
                    self.next_poll = Some(now);
                }
                None
            }
            SourcesEvent::Sources { id, sources } => {
                if self.listing == Some(id) {
                    self.listing = None;
                    match sources {
                        Ok(list) => {
                            self.list = Some(list);
                            self.failed = None;
                        }
                        // asked again at the next poll
                        Err(SourcesError::Backlog) => {}
                        Err(e) => self.failed = Some(refusal(&e)),
                    }
                    return None;
                }
                let ed = self.editor.as_mut().filter(|e| e.waiting == Some(id))?;
                ed.waiting = None;
                match sources {
                    Ok(list) => {
                        let said = match (&ed.original, ed.sure) {
                            (Some(s), true) => format!(
                                "{} removed from Tern; nothing on the share was touched",
                                s.name.as_str()
                            ),
                            (Some(s), false) => {
                                format!("{} saved: it is mounted when first used", s.name.as_str())
                            }
                            (None, _) => {
                                format!("{} added: it is mounted when first used", ed.name)
                            }
                        };
                        self.list = Some(list);
                        self.failed = None;
                        self.editor = None;
                        Some(said)
                    }
                    Err(e) => {
                        ed.sure = false;
                        ed.error = Some(refusal(&e));
                        None
                    }
                }
            }
        }
    }

    /// Opens the editor on the source `name` (none: a new one).
    pub fn edit(&mut self, name: Option<&str>) {
        let original = name.and_then(|n| {
            self.sources()
                .iter()
                .find(|s| s.name.as_str() == n)
                .cloned()
        });
        if name.is_some() && original.is_none() {
            return;
        }
        self.editor = Some(Editor::new(original));
    }

    /// A key while the editor is open.
    pub fn key(&mut self, nav: Nav, now: Duration) -> Out {
        let mut out = Out::default();
        let Some(ed) = self.editor.as_mut() else {
            return out;
        };
        if let Some((field, kb)) = ed.entry.as_mut() {
            let press = match nav {
                Nav::Up => Press::Up,
                Nav::Down => Press::Down,
                Nav::Left => Press::Left,
                Nav::Right => Press::Right,
                Nav::Ok => Press::Ok,
                Nav::Back => Press::Back,
                Nav::Char(c) => Press::Char(c),
            };
            let field = *field;
            match kb.press(press, now) {
                Step::Stay => {}
                Step::Cancel => ed.entry = None,
                Step::Done(text) => {
                    ed.entry = None;
                    ed.typed(field, text);
                }
            }
            return out;
        }
        if let Some(at) = ed.choosing {
            match nav {
                Nav::Up => ed.choosing = Some(0),
                Nav::Down => ed.choosing = Some(1),
                Nav::Ok => {
                    let kind = SourceKind::ALL[at.min(1)];
                    if kind != ed.kind {
                        ed.kind = kind;
                        ed.error = None;
                    }
                    ed.choosing = None;
                    ed.focus = ed.focus.min(ed.fields().len().saturating_sub(1));
                }
                Nav::Back | Nav::Left => ed.choosing = None,
                Nav::Right | Nav::Char(_) => {}
            }
            return out;
        }
        let n = ed.fields().len();
        match nav {
            Nav::Up => {
                ed.focus = ed.focus.saturating_sub(1);
                ed.sure = false;
            }
            Nav::Down => {
                ed.focus = (ed.focus + 1).min(n.saturating_sub(1));
                ed.sure = false;
            }
            // Back discards whatever was changed, asking nothing
            Nav::Back => {
                if ed.waiting.is_none() {
                    self.editor = None;
                }
            }
            Nav::Left | Nav::Right | Nav::Char(_) => {}
            Nav::Ok => {
                if ed.waiting.is_some() {
                    return out;
                }
                match ed.field() {
                    Some(Field::Type) => {
                        ed.choosing = Some(usize::from(ed.kind == SourceKind::Smb));
                    }
                    Some(
                        f @ (Field::Host
                        | Field::Path
                        | Field::User
                        | Field::Name
                        | Field::Password),
                    ) => ed.type_into(f),
                    Some(Field::ClearPassword) => {
                        ed.password = if ed.original.as_ref().is_some_and(|s| s.password_set) {
                            Password::Clear
                        } else {
                            Password::Keep
                        };
                        ed.focus = ed.focus.min(ed.fields().len().saturating_sub(1));
                    }
                    Some(Field::Save) => {
                        if !ed.changed() {
                            out.toast = Some("Nothing changed".to_string());
                            return out;
                        }
                        match ed.draft() {
                            Err(e) => ed.error = Some(refusal(&e)),
                            Ok(draft) => {
                                ed.error = None;
                                let original = ed.original.as_ref().map(|s| s.name.clone());
                                let id = self.id();
                                if let Some(ed) = self.editor.as_mut() {
                                    ed.waiting = Some(id);
                                }
                                out.ask = Some(match original {
                                    Some(name) => SourcesRequest::Update { id, name, draft },
                                    None => SourcesRequest::Add { id, draft },
                                });
                            }
                        }
                    }
                    Some(Field::Browse) => {
                        out.browse = ed.original.as_ref().map(|s| s.name.clone());
                    }
                    Some(Field::Remove) => {
                        if !ed.sure {
                            ed.sure = true;
                            return out;
                        }
                        let Some(name) = ed.original.as_ref().map(|s| s.name.clone()) else {
                            return out;
                        };
                        let id = self.id();
                        if let Some(ed) = self.editor.as_mut() {
                            ed.waiting = Some(id);
                            ed.error = None;
                        }
                        out.ask = Some(SourcesRequest::Remove { id, name });
                    }
                    None => {}
                }
            }
        }
        out
    }

    /// The keyboard open in the editor, if any.
    pub fn keyboard(&self) -> Option<&Keyboard> {
        self.editor
            .as_ref()
            .and_then(|e| e.entry.as_ref())
            .map(|(_, kb)| kb)
    }

    /// The keyboard's time moved on: whether what shows changed.
    pub fn tick(&mut self, now: Duration) -> bool {
        self.editor
            .as_mut()
            .and_then(|e| e.entry.as_mut())
            .is_some_and(|(_, kb)| kb.tick(now))
    }

    /// The editor closed (Settings left).
    pub fn close(&mut self) {
        self.editor = None;
    }
}

#[cfg(test)]
mod tests;
