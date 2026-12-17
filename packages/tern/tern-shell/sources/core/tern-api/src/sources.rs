// SPDX-License-Identifier: MIT
// Copyright (C) 2026-present Tern (https://github.com/roycomp/tern)

//! Media sources (docs/decisions/0014-media-sources-in-settings.md): the network shares the
//! box mounts, read-only, each at [`SOURCES_ROOT`]`/<name>`, as a UI's Settings shows and
//! edits them. The core keeps the list on the box and never mounts anything itself: the
//! root helper `tern-sources` (packages/tern/tern-sources) turns the list into read-only
//! automounts whenever it changes, and the next access mounts a share.
//!
//! # The list
//!
//! A [`SourceInfo`] per source: its [`SourceName`] (the folder under [`SOURCES_ROOT`]), its
//! [`SourceKind`], host and path, its user (SMB only; none: guest), whether a password is
//! set (never the password), its [`SourceState`], and whether it is still the image's
//! ([`SourceInfo::from_image`]: the box has no list of its own yet and shows the image's
//! seed; the first change writes the whole list as the box's own, every source in it
//! editable).
//!
//! # Asking and being answered
//!
//! A UI asks with a [`SourcesRequest`] under an id of its own minting ([`SourcesId`], a new
//! one each time: a counter will do). Each is answered once, under its id, by
//! [`SourcesEvent::Sources`]: the list as it is then, or why the request was refused
//! ([`SourcesError`]; nothing changed then). A change that was made ([`SourcesRequest::Add`],
//! [`SourcesRequest::Update`], [`SourcesRequest::Remove`]) is answered with the new list,
//! then [`SourcesEvent::Changed`] says the list changed (merged while it waits), for any
//! other view showing it.
//!
//! - [`SourcesRequest::List`]: the list with each source's state read now. The core reads
//!   it all again each time (the files, the mounts, the helper's report), so a UI whose
//!   page is open asks every few seconds to follow the states.
//! - [`SourcesRequest::Add`]: a new source from a [`SourceDraft`]; refused
//!   [`SourcesError::Duplicate`] when a source has its name.
//! - [`SourcesRequest::Update`]: the source `name` becomes the draft. A rename is an update
//!   whose draft has the new name. The draft's password: none keeps the one set (moved to
//!   the new name on a rename), an empty one clears it, any other sets it. A source that has
//!   no user, or is NFS, keeps no password.
//! - [`SourcesRequest::Remove`]: the source goes from the list (its mount goes with it), and
//!   the library drops its titles at once (what the box knows of them: marks and resume
//!   points too); its files on the share are never touched, as nothing on a share is.
//!
//! # What a source takes
//!
//! The same as the helper, so the core refuses what the helper would skip ([`SourceDraft::check`],
//! which a UI may call as the user types):
//! - the name: 1 to [`NAME_MAX`] of letters, digits, `_`, `.` and `-`, not starting with `.`
//!   or `-` ([`SourceName::new`]);
//! - the host: a DNS name (letters, digits, `.`, `-`; starting and ending with a letter or a
//!   digit), an IPv4 address, or for NFS only an IPv6 address (no zone); at most
//!   [`HOST_MAX`] characters;
//! - the path: NFS the export, SMB the share and the folder in it (`media/films`), a leading
//!   `/` optional either way; 1 to [`PATH_MAX`] of letters, digits and `. _ - / + @ = ~`
//!   (no space, comma, `%`, `\`, quote or other character), with no empty, `.` or `..`
//!   part;
//! - the user: SMB only, 1 to [`USER_MAX`] characters, no control character, no white space
//!   at either end;
//! - the password: SMB with a user only, at most [`PASSWORD_MAX`] characters, no control
//!   character (spaces count, kept exactly).
//!
//! The password crosses as a [`SecretText`], whose `Debug` shows nothing of it: a log line
//! or a panic's message built from a request can't carry it. The core never gives one back.

use std::net::{Ipv4Addr, Ipv6Addr};
use std::path::PathBuf;

/// The sources' fake, for a UI's tests: behind the `fake` feature (`crate::fake`).
#[cfg(any(test, feature = "fake"))]
pub mod fake;

/// Where the sources are mounted on the box: each at `<SOURCES_ROOT>/<name>`.
pub const SOURCES_ROOT: &str = "/storage/network";
/// The longest name, in characters.
pub const NAME_MAX: usize = 48;
/// The longest host, in characters.
pub const HOST_MAX: usize = 253;
/// The longest path, in characters.
pub const PATH_MAX: usize = 1024;
/// The longest user, in characters.
pub const USER_MAX: usize = 64;
/// The longest password, in characters.
pub const PASSWORD_MAX: usize = 256;

/// A sources request's id, minted by the UI; the core answers under it.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct SourcesId(pub u64);

/// How a source is reached.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum SourceKind {
    /// An NFS export.
    Nfs,
    /// An SMB (CIFS) share.
    Smb,
}

impl SourceKind {
    pub const ALL: [SourceKind; 2] = [SourceKind::Nfs, SourceKind::Smb];

    /// As the list writes it (`nfs`, `smb`): an identifier, not a word for a screen.
    pub fn as_str(self) -> &'static str {
        match self {
            SourceKind::Nfs => "nfs",
            SourceKind::Smb => "smb",
        }
    }

    /// From the list's text; none for anything else.
    pub fn parse(text: &str) -> Option<SourceKind> {
        SourceKind::ALL.into_iter().find(|k| k.as_str() == text)
    }
}

/// A source's name: the folder it is mounted at under [`SOURCES_ROOT`]. Made only valid
/// ([`SourceName::new`]): 1 to [`NAME_MAX`] of `A-Z a-z 0-9 _ . -`, not starting with `.`
/// or `-`.
#[derive(Clone, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct SourceName(String);

impl SourceName {
    /// The name, or [`SourcesError::BadName`].
    pub fn new(name: impl Into<String>) -> Result<SourceName, SourcesError> {
        let name = name.into();
        if valid_name(&name) {
            Ok(SourceName(name))
        } else {
            Err(SourcesError::BadName)
        }
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }

    /// Where the source is mounted on the box: [`SOURCES_ROOT`]`/<name>`.
    pub fn folder(&self) -> PathBuf {
        PathBuf::from(SOURCES_ROOT).join(&self.0)
    }
}

/// Whether `name` is a source's name ([`SourceName`]).
pub fn valid_name(name: &str) -> bool {
    let b = name.as_bytes();
    let part = |c: &u8| c.is_ascii_alphanumeric() || matches!(c, b'_' | b'.' | b'-');
    match b.split_first() {
        Some((first, rest)) => {
            (first.is_ascii_alphanumeric() || *first == b'_')
                && rest.len() < NAME_MAX
                && rest.iter().all(part)
        }
        None => false,
    }
}

/// A password, or none (empty). Its `Debug` shows nothing of it, not even its length.
#[derive(Clone, Default, PartialEq, Eq, Hash)]
pub struct SecretText(String);

impl SecretText {
    pub fn new(text: impl Into<String>) -> SecretText {
        SecretText(text.into())
    }

    /// The text, for the core to write it and a UI's entry to edit it; never to show or log.
    pub fn expose(&self) -> &str {
        &self.0
    }

    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }
}

impl std::fmt::Debug for SecretText {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("SecretText(..)")
    }
}

/// What a source's state is now.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum SourceState {
    /// Mounted: its files are there.
    Mounted,
    /// Set up, mounted at the first access (or the helper hasn't been through the list since
    /// it changed).
    Waiting,
    /// The library's last scan couldn't reach it (the server off, the network down).
    Offline,
    /// The helper skipped it, and why: its reason as it wrote it (`/run/tern-sources/errors`),
    /// for a UI to show as it is or not at all. Before the helper has been through it, a
    /// source in the list that the core's checks refuse ([`SourceDraft::check`]; an entry
    /// edited by hand) is `Invalid` with an identifier of what is wrong: `name`, `type`,
    /// `host`, `path`, `user`, `password`, `key` (a key the list doesn't take, or set twice),
    /// `twice` (two sources of one name).
    Invalid(String),
}

/// A source as the list has it, and its state.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct SourceInfo {
    pub name: SourceName,
    /// An entry edited by hand whose type is neither `nfs` nor `smb` is `Smb` when it has a
    /// user, else `Nfs`, and its state is `Invalid`.
    pub kind: SourceKind,
    pub host: String,
    pub path: String,
    /// SMB's user; none: guest.
    pub user: Option<String>,
    /// Whether a password is set (never the password).
    pub password_set: bool,
    pub state: SourceState,
    /// The box has no list of its own yet: this is the image's (still editable: the first
    /// change makes the whole list the box's).
    pub from_image: bool,
}

/// A source as a UI asks for it to be.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct SourceDraft {
    pub name: SourceName,
    pub kind: SourceKind,
    pub host: String,
    pub path: String,
    /// SMB's user; none: guest. NFS takes none.
    pub user: Option<String>,
    /// Add: the password, none or empty for none. Update: none keeps the one set, empty
    /// clears it, any other sets it.
    pub password: Option<SecretText>,
}

impl SourceDraft {
    /// Whether the core takes the draft as it is (the module's comment, "What a source
    /// takes"): the first refusal, field by field in the struct's order.
    pub fn check(&self) -> Result<(), SourcesError> {
        if !valid_name(self.name.as_str()) {
            return Err(SourcesError::BadName);
        }
        check_host(self.kind, &self.host)?;
        check_path(&self.path)?;
        check_user(self.kind, self.user.as_deref())?;
        let password = self.password.as_ref().map(SecretText::expose);
        match password {
            Some(p) if !p.is_empty() => {
                if self.kind == SourceKind::Nfs || self.user.is_none() {
                    return Err(SourcesError::BadPassword);
                }
                check_password(p)
            }
            Some(_) | None => Ok(()),
        }
    }
}

/// A host the helper takes for `kind` ([`SourcesError::BadHost`] otherwise).
pub fn check_host(kind: SourceKind, host: &str) -> Result<(), SourcesError> {
    let bad = Err(SourcesError::BadHost);
    if host.is_empty() || host.chars().count() > HOST_MAX {
        return bad;
    }
    if host.bytes().all(|c| c.is_ascii_digit() || c == b'.') {
        return host.parse::<Ipv4Addr>().map(drop).or(bad);
    }
    if host.contains(':') {
        if kind != SourceKind::Nfs {
            return bad;
        }
        return host.parse::<Ipv6Addr>().map(drop).or(bad);
    }
    let b = host.as_bytes();
    let ends = |c: Option<&u8>| c.is_some_and(u8::is_ascii_alphanumeric);
    if ends(b.first())
        && ends(b.last())
        && b.iter()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'.' | b'-'))
    {
        Ok(())
    } else {
        bad
    }
}

/// A path the helper takes ([`SourcesError::BadPath`] otherwise).
pub fn check_path(path: &str) -> Result<(), SourcesError> {
    let bad = Err(SourcesError::BadPath);
    if path.is_empty() || path.chars().count() > PATH_MAX {
        return bad;
    }
    let allowed = |c: u8| c.is_ascii_alphanumeric() || b"._/+@=~-".contains(&c);
    if !path.bytes().all(allowed) {
        return bad;
    }
    if path
        .trim_matches('/')
        .split('/')
        .any(|part| matches!(part, "" | "." | ".."))
    {
        return bad;
    }
    Ok(())
}

/// A user the helper takes for `kind` ([`SourcesError::BadUser`] otherwise): none, or for
/// SMB 1 to [`USER_MAX`] characters with no control character and no white space at either
/// end (the list's values are read trimmed).
pub fn check_user(kind: SourceKind, user: Option<&str>) -> Result<(), SourcesError> {
    let Some(user) = user else {
        return Ok(());
    };
    if kind == SourceKind::Nfs
        || user.is_empty()
        || user.chars().count() > USER_MAX
        || user.trim() != user
        || !printable(user)
    {
        return Err(SourcesError::BadUser);
    }
    Ok(())
}

/// A password the helper takes ([`SourcesError::BadPassword`] otherwise): at most
/// [`PASSWORD_MAX`] characters, no control character.
pub fn check_password(password: &str) -> Result<(), SourcesError> {
    if password.chars().count() > PASSWORD_MAX || !printable(password) {
        return Err(SourcesError::BadPassword);
    }
    Ok(())
}

/// No control character, nor white space but the plain space (a line break, a tab).
fn printable(text: &str) -> bool {
    !text
        .chars()
        .any(|c| c.is_control() || (c.is_whitespace() && c != ' '))
}

/// What a UI asks of the sources. Each is answered once, under its id (the module's
/// comment).
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum SourcesRequest {
    /// The list, each source's state read now.
    List { id: SourcesId },
    /// A new source.
    Add { id: SourcesId, draft: SourceDraft },
    /// The source `name` becomes `draft` (renamed when the draft's name differs).
    Update {
        id: SourcesId,
        name: SourceName,
        draft: SourceDraft,
    },
    /// The source goes, and its titles from the library.
    Remove { id: SourcesId, name: SourceName },
}

impl SourcesRequest {
    pub fn id(&self) -> SourcesId {
        match self {
            SourcesRequest::List { id }
            | SourcesRequest::Add { id, .. }
            | SourcesRequest::Update { id, .. }
            | SourcesRequest::Remove { id, .. } => *id,
        }
    }
}

/// Why a sources request has no list for an answer.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum SourcesError {
    /// A name the list doesn't take ([`SourceName`]).
    BadName,
    /// A host the list doesn't take for the source's kind.
    BadHost,
    /// A path the list doesn't take.
    BadPath,
    /// A user the list doesn't take (any user for NFS).
    BadUser,
    /// A password the list doesn't take, or one for a source that takes none (NFS, or no
    /// user).
    BadPassword,
    /// A source has that name already.
    Duplicate,
    /// No source has that name.
    NoSuchSource,
    /// The list or the passwords couldn't be read or written: the system's error, for the
    /// journal or a detail line (never a password in it). Nothing changed, or for a change
    /// that wrote the passwords first, only those (the list stays as it was).
    Failed(String),
    /// The core never saw the request: [`crate::ui::REQUESTS`] waited already. Ask again
    /// (the same in every area: [`crate::playback::Refusal::Backlog`]).
    Backlog,
}

/// What the core tells a UI about the sources.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum SourcesEvent {
    /// The answer to a request: the list as it is now, or why it was refused.
    Sources {
        id: SourcesId,
        sources: Result<Vec<SourceInfo>, SourcesError>,
    },
    /// The list changed (after a change's answer): a view showing it asks again.
    Changed,
}

#[cfg(test)]
mod tests {
    use super::*;

    fn name(n: &str) -> SourceName {
        SourceName::new(n).expect("a valid name")
    }

    fn draft(kind: SourceKind, host: &str, path: &str) -> SourceDraft {
        SourceDraft {
            name: name("films"),
            kind,
            host: host.into(),
            path: path.into(),
            user: None,
            password: None,
        }
    }

    #[test]
    fn names_are_taken_as_the_helper_takes_them() {
        for good in ["films", "a", "_x", "0", "my.share-2", &"a".repeat(48)] {
            assert!(SourceName::new(good).is_ok(), "{good}");
        }
        for bad in [
            "",
            ".hidden",
            "-x",
            "a b",
            "a/b",
            "é",
            "a,b",
            &"a".repeat(49),
            "..",
        ] {
            assert_eq!(SourceName::new(bad), Err(SourcesError::BadName), "{bad}");
        }
        assert_eq!(
            name("films").folder(),
            PathBuf::from("/storage/network/films")
        );
    }

    #[test]
    fn hosts_are_taken_as_the_helper_takes_them() {
        use SourceKind::{Nfs, Smb};
        for (kind, good) in [
            (Nfs, "nas.example.test"),
            (Smb, "nas"),
            (Smb, "192.0.2.10"),
            (Nfs, "2001:db8::1"),
            (Nfs, "::1"),
            (Smb, "a-b.example.test"),
            (Smb, &"a".repeat(253)),
        ] {
            assert_eq!(check_host(kind, good), Ok(()), "{good}");
        }
        for (kind, bad) in [
            (Smb, ""),
            (Smb, "2001:db8::1"),
            (Nfs, "fe80::1%eth0"),
            (Nfs, "256.0.0.1"),
            (Nfs, "1.2.3"),
            (Nfs, "01.2.3.4"),
            (Nfs, "-nas"),
            (Nfs, "nas-"),
            (Nfs, "nas_1"),
            (Nfs, "nas example"),
            (Nfs, "nas,ro"),
            (Smb, &"a".repeat(254)),
        ] {
            assert_eq!(check_host(kind, bad), Err(SourcesError::BadHost), "{bad}");
        }
    }

    #[test]
    fn paths_are_taken_as_the_helper_takes_them() {
        for good in [
            "/srv/films",
            "srv/films",
            "media",
            "/a/b/",
            "x+y@z=w~v.u_t-s",
            &"a".repeat(1024),
        ] {
            assert_eq!(check_path(good), Ok(()), "{good}");
        }
        for bad in [
            "",
            "/",
            "a//b",
            "a/./b",
            "a/../b",
            "..",
            "a b",
            "a,rw",
            "a%20",
            "a\\b",
            "a\"b",
            "é",
            "a\nb",
            &"a".repeat(1025),
        ] {
            assert_eq!(check_path(bad), Err(SourcesError::BadPath), "{bad:?}");
        }
    }

    #[test]
    fn users_and_passwords_only_where_they_belong() {
        let mut d = draft(SourceKind::Smb, "nas.example.test", "media/films");
        assert_eq!(d.check(), Ok(()));
        d.user = Some("guest one".into());
        d.password = Some(SecretText::new(" invented pass "));
        assert_eq!(d.check(), Ok(()));
        d.password = Some(SecretText::new("a\tb"));
        assert_eq!(d.check(), Err(SourcesError::BadPassword));
        d.password = Some(SecretText::new("x".repeat(257)));
        assert_eq!(d.check(), Err(SourcesError::BadPassword));
        d.password = Some(SecretText::new(""));
        assert_eq!(d.check(), Ok(()), "empty: none");
        for bad in ["", " lead", "trail ", "a\nb", &"u".repeat(65)] {
            d.user = Some(bad.into());
            assert_eq!(d.check(), Err(SourcesError::BadUser), "{bad:?}");
        }
        d.user = None;
        d.password = Some(SecretText::new("invented"));
        assert_eq!(d.check(), Err(SourcesError::BadPassword), "no user");
        let mut n = draft(SourceKind::Nfs, "nas.example.test", "/srv/films");
        assert_eq!(n.check(), Ok(()));
        n.user = Some("someone".into());
        assert_eq!(n.check(), Err(SourcesError::BadUser));
        n.user = None;
        n.password = Some(SecretText::new("invented"));
        assert_eq!(n.check(), Err(SourcesError::BadPassword));
        n.password = None;
        n.host = "2001:db8::1".into();
        assert_eq!(n.check(), Ok(()));
        n.kind = SourceKind::Smb;
        assert_eq!(n.check(), Err(SourcesError::BadHost));
    }

    /// No `Debug` of a draft, a request or a secret shows the password, nor its length.
    #[test]
    fn debug_never_shows_a_password() {
        let secret = "Invented-Pass-Phrase-1234";
        let mut d = draft(SourceKind::Smb, "nas.example.test", "media");
        d.user = Some("someone".into());
        d.password = Some(SecretText::new(secret));
        let add = SourcesRequest::Add {
            id: SourcesId(3),
            draft: d.clone(),
        };
        let update = SourcesRequest::Update {
            id: SourcesId(4),
            name: name("films"),
            draft: d,
        };
        for text in [
            format!("{add:?}"),
            format!("{add:#?}"),
            format!("{update:?}"),
            format!("{:?}", SecretText::new(secret)),
        ] {
            for part in ["Invented", "Pass", "Phrase", "1234", "25"] {
                assert!(!text.contains(part), "{part} in {text}");
            }
            assert!(text.contains("SecretText(..)"));
        }
        assert_eq!(add.id(), SourcesId(3));
        assert_eq!(update.id(), SourcesId(4));
    }

    #[test]
    fn kinds_read_and_write_as_the_list_has_them() {
        for k in SourceKind::ALL {
            assert_eq!(SourceKind::parse(k.as_str()), Some(k));
        }
        assert_eq!(SourceKind::parse("NFS"), None);
        assert_eq!(SourceKind::parse("cifs"), None);
    }
}
