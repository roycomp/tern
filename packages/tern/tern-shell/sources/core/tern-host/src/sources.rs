// SPDX-License-Identifier: MIT
// Copyright (C) 2026-present Tern (https://github.com/roycomp/tern)

//! The media sources' keeper (docs/decisions/0014-media-sources-in-settings.md, point 4):
//! the list a UI's Settings shows and edits (`tern_api::sources`), kept as the root helper
//! `tern-sources` (packages/tern/tern-sources) reads it. The core never mounts, never runs the
//! helper and never writes to a share: it writes two files on the box's own storage and reads
//! what the system says.
//!
//! - **The list** ([`CONF`]; else the image's seed, [`SEED`], when the box has no list of its
//!   own, even an empty one; the program's first start with a seed keeps it as the box's own,
//!   [`SourcesConfig::adopt`]): INI, a `[name]` section per source with `type=nfs|smb`,
//!   `host=`, `path=` and SMB's optional `user=`; a value the rest of the line, trimmed;
//!   blank lines and lines starting with `#` or `;` are comments. Read as the helper reads it
//!   ([`Ini::parse`]). The first change writes the whole effective list as the box's own;
//!   each change writes it whole again. What the core doesn't change is written back as it
//!   was, line for line (comments, an entry edited by hand, keys it doesn't know); a source
//!   added or changed is written in the canonical form.
//! - **The passwords** ([`SECRETS`], mode 0600): the same INI, `[name]` and `password=` with
//!   the rest of the line exactly (spaces count). Read only to know whether a source has one
//!   and to write the file again; a password read or given is held only for that write and
//!   its bytes wiped once done ([`Secrets`]'s drop). None is ever answered, logged or kept.
//! - **Writes** go through `tern_core::store::save_with_mode` (a temporary file beside the
//!   file, flushed, given its mode, renamed over it; refused under the shares): the list
//!   0644, the passwords 0600. The passwords are written before the list (the helper, run by
//!   a change of either, then finds a new user's password already there), and after it for a
//!   removal. A write that fails refuses the request `Failed`, its error in the journal.
//! - **State**, read again at every request (a UI polls `List` while its page is open):
//!   `Invalid` with the helper's reason when its report ([`ERRORS`], `name<TAB>reason` lines)
//!   names the source, or the core's own identifier for an entry its checks refuse;
//!   `Mounted` when [`MOUNTINFO`] lists a mount other than the automount (`autofs`) at the
//!   source's folder; `NotConnected` when it lists neither; `Offline` when the library's last
//!   scan of the folder couldn't list it; else `Waiting`.
//! - **A change the system missed** ([`SourcesKeeper::not_connected`], looked at by the loop
//!   after each change, `Shell::sources_check_due`): the list is written again as it is
//!   ([`SourcesKeeper::write_again`]), which has the helper run again.
//!
//! Every path is the config's ([`SourcesConfig`]), so the tests use folders of their own.
//! The keeper runs on the main loop, as the time zone's choice is written: small files on the
//! box's own card.

use std::io::Read;
use std::path::{Path, PathBuf};

use tern_api::sources::{
    SecretText, SourceDraft, SourceInfo, SourceKind, SourceName, SourceState, SourcesError,
    SourcesEvent, SourcesRequest, check_host, check_password, check_path, check_user,
};
use tern_core::store;

macro_rules! log {
    ($($arg:tt)*) => { say(format!($($arg)*)) };
}

/// A line for the journal (and, in tests, for the test's sink: no password may reach it).
fn say(line: String) {
    eprintln!("tern-shell: {line}");
    #[cfg(test)]
    tests::SAID.with(|s| s.borrow_mut().push(line));
}

/// The box's own list, as the helper reads it first.
pub(crate) const CONF: &str = "/storage/.config/tern-sources.conf";
/// The image's list (`TERN_MEDIA_MOUNT`), read when the box has none of its own.
pub(crate) const SEED: &str = "/usr/share/tern-shell/sources.conf";
/// The passwords.
pub(crate) const SECRETS: &str = "/storage/.config/tern-sources.secrets";
/// The helper's report of the entries it skipped.
pub(crate) const ERRORS: &str = "/run/tern-sources/errors";
/// The mounts the program sees.
pub(crate) const MOUNTINFO: &str = "/proc/self/mountinfo";
/// The most of a file read (as the helper reads the list); a larger one is refused.
const MAX_FILE: u64 = 1 << 20;
/// The keys the list takes in an entry.
const KEYS: [&str; 4] = ["type", "host", "path", "user"];
/// The list's mode (the helper, root, reads it; nothing secret in it).
const CONF_MODE: u32 = 0o644;
/// The passwords' mode.
const SECRETS_MODE: u32 = 0o600;

/// Where the keeper reads and writes.
#[derive(Clone, Debug)]
pub(crate) struct SourcesConfig {
    pub(crate) conf: PathBuf,
    pub(crate) seed: PathBuf,
    pub(crate) secrets: PathBuf,
    pub(crate) errors: PathBuf,
    pub(crate) mountinfo: PathBuf,
    /// The sources' folders' folder ([`tern_api::sources::SOURCES_ROOT`]).
    pub(crate) root: PathBuf,
}

impl SourcesConfig {
    /// The effective list ([`CONF`], else [`SEED`]) and whether it is the image's.
    fn effective(&self) -> Result<(Ini, bool), String> {
        match read_text(&self.conf)? {
            Some(text) => Ok((Ini::parse(&text, true), false)),
            None => {
                let text = read_text(&self.seed)?.unwrap_or_default();
                Ok((Ini::parse(&text, true), true))
            }
        }
    }

    /// The folders of the sources the effective list names (a name the list doesn't take
    /// left out): the library's places under the shares' folder are these and no others, so
    /// a source removed is never scanned back in, even while its mount lingers.
    pub(crate) fn folders(&self) -> Result<Vec<PathBuf>, String> {
        let (list, _) = self.effective()?;
        let mut out: Vec<PathBuf> = Vec::new();
        for b in &list.blocks {
            let Some(name) = b.name.as_deref() else {
                continue;
            };
            if SourceName::new(name).is_err() {
                continue;
            }
            let folder = self.root.join(name);
            if !out.contains(&folder) {
                out.push(folder);
            }
        }
        Ok(out)
    }

    /// The box's own list and passwords, for a backup; none when it goes by the image's. Read
    /// off the loop, whose keeper may write meanwhile: again until the two go together.
    pub(crate) fn own(&self) -> Result<Option<OwnSources>, String> {
        let read = || -> Result<Option<OwnSources>, String> {
            let Some(list) = read_text(&self.conf)? else {
                return Ok(None);
            };
            let secrets = read_text(&self.secrets)?.unwrap_or_default();
            Ok(Some(OwnSources { list, secrets }))
        };
        let mut had = read()?;
        for _ in 0..3 {
            let now = read()?;
            if now == had {
                return Ok(had);
            }
            had = now;
        }
        Err("the media sources change all the time".into())
    }

    /// A box that still goes by the image's list gets it as its own, as the first change on it
    /// would write it: a later image has another, or none. The sources, their folders and their
    /// mounts are the same (`tern-sources` finds nothing changed). A list of the box's own stays
    /// as it is, an empty one too. A write that fails is in the journal, and the next start
    /// tries again.
    pub(crate) fn adopt(&self) {
        let (list, from_image) = match self.effective() {
            Ok(effective) => effective,
            Err(why) => return log!("sources: {why}"),
        };
        let named = list.blocks.iter().filter(|b| b.name.is_some()).count();
        if from_image && named > 0 && write_list(&self.conf, &list.to_text()).is_ok() {
            log!("sources: {named} of the image's kept as the box's own list");
        }
    }

    pub(crate) fn on_the_box() -> SourcesConfig {
        SourcesConfig {
            conf: PathBuf::from(CONF),
            seed: PathBuf::from(SEED),
            secrets: PathBuf::from(SECRETS),
            errors: PathBuf::from(ERRORS),
            mountinfo: PathBuf::from(MOUNTINFO),
            root: PathBuf::from(tern_api::sources::SOURCES_ROOT),
        }
    }
}

/// Overwrites a text's bytes before they are freed: a password's, or a file holding them.
fn wipe(text: &mut String) {
    let mut bytes = std::mem::take(text).into_bytes();
    bytes.fill(0);
    std::hint::black_box(&bytes);
}

/// A `[name]` section (or the lines before the first, or after a header the helper doesn't
/// take: `name` none), its lines as read, its keys and values, and whether a line of it is
/// one the helper doesn't take (not `key=value`, a key set twice). It may hold a password:
/// not `Clone` (a copy nothing wipes), and its `Debug` shows the name and the keys only.
#[derive(Default, PartialEq, Eq)]
struct Block {
    name: Option<String>,
    lines: Vec<String>,
    pairs: Vec<(String, String)>,
    problem: bool,
}

impl std::fmt::Debug for Block {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Block")
            .field("name", &self.name)
            .field(
                "keys",
                &self
                    .pairs
                    .iter()
                    .map(|(k, _)| k.as_str())
                    .collect::<Vec<_>>(),
            )
            .field("lines", &self.lines.len())
            .field("problem", &self.problem)
            .finish()
    }
}

impl Block {
    fn get(&self, key: &str) -> Option<&str> {
        self.pairs
            .iter()
            .find(|(k, _)| k == key)
            .map(|(_, v)| v.as_str())
    }

    /// A section in the canonical form, a blank line after it.
    fn canonical(name: &str, pairs: Vec<(String, String)>) -> Block {
        let mut lines = vec![format!("[{name}]")];
        lines.extend(pairs.iter().map(|(k, v)| format!("{k}={v}")));
        lines.push(String::new());
        Block {
            name: Some(name.to_string()),
            lines,
            pairs,
            problem: false,
        }
    }

    fn wipe(&mut self) {
        for l in &mut self.lines {
            wipe(l);
        }
        for (_, v) in &mut self.pairs {
            wipe(v);
        }
    }
}

/// An INI file as the helper reads it (its `parse`), every line kept for writing it back.
/// Its `Debug` is its sections' (no value shown); not `Clone`, as [`Block`].
#[derive(Debug, Default, PartialEq, Eq)]
struct Ini {
    blocks: Vec<Block>,
}

impl Ini {
    /// The file's text: values trimmed when `trim` (the list), exact otherwise (the
    /// passwords).
    fn parse(text: &str, trim: bool) -> Ini {
        let mut blocks = vec![Block::default()];
        let body = text.strip_suffix('\n').unwrap_or(text);
        if text.is_empty() {
            return Ini { blocks };
        }
        for raw in body.split('\n') {
            let line = raw.strip_suffix('\r').unwrap_or(raw);
            let bare = line.trim();
            if bare.starts_with('[') {
                let name = bare
                    .strip_prefix('[')
                    .and_then(|b| b.strip_suffix(']'))
                    .map(String::from);
                blocks.push(Block {
                    problem: name.is_none(),
                    name,
                    lines: vec![raw.to_string()],
                    pairs: Vec::new(),
                });
                continue;
            }
            let Some(block) = blocks.last_mut() else {
                continue;
            };
            block.lines.push(raw.to_string());
            if bare.is_empty() || bare.starts_with('#') || bare.starts_with(';') {
                continue;
            }
            if block.name.is_none() {
                block.problem = true;
                continue;
            }
            match line.split_once('=') {
                Some((key, value))
                    if !key.trim().is_empty()
                        && key
                            .trim()
                            .bytes()
                            .all(|c| c.is_ascii_lowercase() || c == b'_') =>
                {
                    let key = key.trim();
                    if block.get(key).is_some() {
                        block.problem = true;
                    } else {
                        let value = if trim { value.trim() } else { value };
                        block.pairs.push((key.to_string(), value.to_string()));
                    }
                }
                Some(_) | None => block.problem = true,
            }
        }
        Ini { blocks }
    }

    fn to_text(&self) -> String {
        let mut out = String::new();
        for b in &self.blocks {
            for l in &b.lines {
                out.push_str(l);
                out.push('\n');
            }
        }
        out
    }

    fn named(&self, name: &str) -> impl Iterator<Item = &Block> {
        self.blocks
            .iter()
            .filter(move |b| b.name.as_deref() == Some(name))
    }

    fn first(&self, name: &str) -> Option<&Block> {
        self.named(name).next()
    }

    fn has(&self, name: &str) -> bool {
        self.first(name).is_some()
    }

    /// Every section of `name` gone (wiped: it may hold a password); whether there was one.
    fn drop_named(&mut self, name: &str) -> bool {
        let mut found = false;
        for mut b in std::mem::take(&mut self.blocks) {
            if b.name.as_deref() == Some(name) {
                b.wipe();
                found = true;
            } else {
                self.blocks.push(b);
            }
        }
        found
    }

    /// The first section of `name` replaced by `block` (the others of the name gone, all
    /// wiped), or `block` added at the end.
    fn put(&mut self, name: &str, block: Block) {
        let mut block = Some(block);
        for mut b in std::mem::take(&mut self.blocks) {
            if b.name.as_deref() == Some(name) {
                b.wipe();
                if let Some(new) = block.take() {
                    self.blocks.push(new);
                }
            } else {
                self.blocks.push(b);
            }
        }
        if let Some(new) = block {
            // a blank line between what was there and a new section
            if let Some(last) = self.blocks.last_mut()
                && last.lines.last().is_some_and(|l| !l.trim().is_empty())
            {
                last.lines.push(String::new());
            }
            self.blocks.push(new);
        }
    }
}

/// The box's own list and passwords as they are written, wiped when dropped. Its `Debug` has
/// neither.
#[derive(Clone, Default, PartialEq, Eq)]
pub(crate) struct OwnSources {
    pub(crate) list: String,
    pub(crate) secrets: String,
}

impl std::fmt::Debug for OwnSources {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("OwnSources").finish_non_exhaustive()
    }
}

impl Drop for OwnSources {
    fn drop(&mut self) {
        wipe(&mut self.list);
        wipe(&mut self.secrets);
    }
}

impl OwnSources {
    /// How many sources are in the list.
    pub(crate) fn len(&self) -> usize {
        let names: std::collections::BTreeSet<String> = Ini::parse(&self.list, true)
            .blocks
            .iter()
            .filter_map(|b| b.name.clone())
            .collect();
        names.len()
    }
}

/// The passwords file, read for one request and wiped when dropped.
struct Secrets(Ini);

impl Secrets {
    /// The password of `name` (the first section's `password=`; none when empty).
    fn password(&self, name: &str) -> Option<&str> {
        self.0
            .first(name)
            .and_then(|b| b.get("password"))
            .filter(|p| !p.is_empty())
    }
}

impl Secrets {
    /// The file's text as written, wiped after `f`.
    fn text<T>(&self, f: impl FnOnce(&str) -> T) -> T {
        let mut text = self.0.to_text();
        let out = f(&text);
        wipe(&mut text);
        out
    }
}

impl Drop for Secrets {
    fn drop(&mut self) {
        for b in &mut self.0.blocks {
            b.wipe();
        }
    }
}

/// What a request did, for the loop.
#[derive(Debug, PartialEq, Eq)]
pub(crate) struct Answer {
    pub(crate) events: Vec<SourcesEvent>,
    /// A source removed: its folder, whose titles the library drops.
    pub(crate) removed: Option<PathBuf>,
}

/// The keeper: see the module's comment. It holds nothing but its paths.
pub(crate) struct SourcesKeeper {
    cfg: SourcesConfig,
}

/// A file's text; none when it doesn't exist. Refused: larger than [`MAX_FILE`], a NUL, not
/// UTF-8 (the bytes wiped either way, as they may be the passwords').
fn read_text(path: &Path) -> Result<Option<String>, String> {
    let file = match std::fs::File::open(path) {
        Ok(f) => f,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(format!("{}: {e}", path.display())),
    };
    let mut bytes = Vec::new();
    let read = file.take(MAX_FILE + 1).read_to_end(&mut bytes);
    let refuse = |mut bytes: Vec<u8>, why: String| {
        bytes.fill(0);
        std::hint::black_box(&bytes);
        Err(format!("{}: {why}", path.display()))
    };
    if let Err(e) = read {
        return refuse(bytes, e.to_string());
    }
    if bytes.len() as u64 > MAX_FILE {
        return refuse(bytes, "too large".into());
    }
    if bytes.contains(&0) {
        return refuse(bytes, "not text".into());
    }
    match String::from_utf8(bytes) {
        Ok(text) => Ok(Some(text)),
        Err(e) => refuse(e.into_bytes(), "not UTF-8".into()),
    }
}

/// The mount points `/proc/self/mountinfo` lists, with their file system types (its fifth
/// field, octal escapes undone, and the first after the ` - `).
fn mounts(text: &str) -> Vec<(PathBuf, String)> {
    text.lines()
        .filter_map(|line| {
            let (left, right) = line.split_once(" - ")?;
            let point = left.split(' ').nth(4)?;
            let fstype = right.split(' ').next()?;
            Some((PathBuf::from(unescape(point)), fstype.to_string()))
        })
        .collect()
}

/// `\040` and the like (the kernel's escapes of a space, a tab, a line break, `\`).
fn unescape(field: &str) -> String {
    let b = field.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        let octal = |c: &u8| (b'0'..=b'7').contains(c);
        if b[i] == b'\\' && b.get(i + 1..i + 4).is_some_and(|d| d.iter().all(octal)) {
            let v = b[i + 1..i + 4]
                .iter()
                .fold(0u32, |n, d| n * 8 + u32::from(d - b'0'));
            out.push(u8::try_from(v).unwrap_or(b'?'));
            i += 4;
        } else {
            out.push(b[i]);
            i += 1;
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// The helper's report: the first reason for each name (`-`, a fault outside any entry, left
/// out).
fn reported(text: &str) -> Vec<(String, String)> {
    let mut out: Vec<(String, String)> = Vec::new();
    for line in text.lines() {
        let Some((name, reason)) = line.split_once('\t') else {
            continue;
        };
        if name == "-" || name.is_empty() || out.iter().any(|(n, _)| n == name) {
            continue;
        }
        out.push((name.to_string(), reason.to_string()));
    }
    out
}

/// What the core's checks find wrong with an entry of the list, as an identifier
/// (`SourceState::Invalid`'s comment); none when the helper would take it.
fn entry_problem(list: &Ini, b: &Block, name: &str, secrets: Option<&Secrets>) -> Option<String> {
    let wrong = |what: &str| Some(what.to_string());
    if list.named(name).count() > 1 {
        return wrong("twice");
    }
    if b.problem || b.pairs.iter().any(|(k, _)| !KEYS.contains(&k.as_str())) {
        return wrong("key");
    }
    let Some(kind) = b.get("type").and_then(SourceKind::parse) else {
        return wrong("type");
    };
    if check_host(kind, b.get("host").unwrap_or("")).is_err() {
        return wrong("host");
    }
    if check_path(b.get("path").unwrap_or("")).is_err() {
        return wrong("path");
    }
    if check_user(kind, b.get("user")).is_err() {
        return wrong("user");
    }
    if b.get("user").is_some()
        && let Some(p) = secrets.and_then(|s| s.password(name))
        && check_password(p).is_err()
    {
        return wrong("password");
    }
    None
}

impl SourcesKeeper {
    pub(crate) fn new(cfg: SourcesConfig) -> SourcesKeeper {
        SourcesKeeper { cfg }
    }

    /// Carries out `request`: the answer under its id, `Changed` after a change made, and
    /// the folder of a source removed. `offline` are the places the library's last scan
    /// couldn't list.
    pub(crate) fn request(&mut self, request: &SourcesRequest, offline: &[PathBuf]) -> Answer {
        let id = request.id();
        let done = match request {
            SourcesRequest::List { .. } => Ok(None),
            SourcesRequest::Add { draft, .. } => self.add(draft).map(|()| None),
            SourcesRequest::Update { name, draft, .. } => self.update(name, draft).map(|()| None),
            SourcesRequest::Remove { name, .. } => self.remove(name).map(Some),
        };
        let changed = !matches!(request, SourcesRequest::List { .. });
        match done.and_then(|removed| Ok((self.list(offline)?, removed))) {
            Ok((sources, removed)) => {
                let mut events = vec![SourcesEvent::Sources {
                    id,
                    sources: Ok(sources),
                }];
                if changed {
                    events.push(SourcesEvent::Changed);
                }
                Answer { events, removed }
            }
            Err(e) => Answer {
                events: vec![SourcesEvent::Sources {
                    id,
                    sources: Err(e),
                }],
                removed: None,
            },
        }
    }

    /// The effective list and whether it is the image's.
    fn effective(&self) -> Result<(Ini, bool), SourcesError> {
        self.cfg.effective().map_err(fail)
    }

    fn secrets(&self) -> Result<Secrets, SourcesError> {
        let mut text = read_text(&self.cfg.secrets).map_err(fail)?;
        let ini = Ini::parse(text.as_deref().unwrap_or(""), false);
        if let Some(t) = text.as_mut() {
            wipe(t);
        }
        Ok(Secrets(ini))
    }

    /// The list as it is now, each source's state read now. An entry whose name the list
    /// doesn't take is left out (the helper reports it under `-` or its name).
    fn list(&self, offline: &[PathBuf]) -> Result<Vec<SourceInfo>, SourcesError> {
        let (list, from_image) = self.effective()?;
        // what can't be read of the state is taken as nothing said
        let secrets = self.secrets().ok();
        let errors = read_text(&self.cfg.errors)
            .ok()
            .flatten()
            .map(|t| reported(&t))
            .unwrap_or_default();
        let mounted = read_text(&self.cfg.mountinfo)
            .ok()
            .flatten()
            .map(|t| mounts(&t));
        let mounted_known = mounted.is_some();
        let mounted = mounted.unwrap_or_default();
        let mut out: Vec<SourceInfo> = Vec::new();
        for b in &list.blocks {
            let Some(name) = b.name.as_deref() else {
                continue;
            };
            let Ok(source) = SourceName::new(name) else {
                continue;
            };
            if out.iter().any(|s| s.name == source) {
                continue;
            }
            let user = b.get("user").map(String::from);
            let kind = match b.get("type").and_then(SourceKind::parse) {
                Some(k) => k,
                None if user.is_some() => SourceKind::Smb,
                None => SourceKind::Nfs,
            };
            let folder = self.cfg.root.join(name);
            let state = if let Some((_, why)) = errors.iter().find(|(n, _)| n == name) {
                SourceState::Invalid(why.clone())
            } else if let Some(what) = entry_problem(&list, b, name, secrets.as_ref()) {
                SourceState::Invalid(what)
            } else if mounted
                .iter()
                .any(|(p, fstype)| *p == folder && fstype != "autofs")
            {
                SourceState::Mounted
            } else if mounted_known && !mounted.iter().any(|(p, _)| *p == folder) {
                SourceState::NotConnected
            } else if offline.iter().any(|p| p.starts_with(&folder)) {
                SourceState::Offline
            } else {
                SourceState::Waiting
            };
            let takes = kind == SourceKind::Smb && user.is_some();
            out.push(SourceInfo {
                name: source,
                kind,
                host: b.get("host").unwrap_or("").to_string(),
                path: b.get("path").unwrap_or("").to_string(),
                user,
                password_set: takes && secrets.as_ref().is_some_and(|s| s.password(name).is_some()),
                state,
                from_image,
            });
        }
        Ok(out)
    }

    /// The sources of the list nothing is set up for on the system (`NotConnected`).
    pub(crate) fn not_connected(&self) -> Vec<SourceName> {
        let list = self.list(&[]).unwrap_or_default();
        list.into_iter()
            .filter(|s| s.state == SourceState::NotConnected)
            .map(|s| s.name)
            .collect()
    }

    /// The box's own list written again as it is (nothing while it goes by the image's): the
    /// helper goes through it again.
    pub(crate) fn write_again(&self) -> Result<(), SourcesError> {
        match read_text(&self.cfg.conf).map_err(fail)? {
            Some(text) => self.write_list(&text),
            None => Ok(()),
        }
    }

    fn add(&mut self, draft: &SourceDraft) -> Result<(), SourcesError> {
        draft.check()?;
        let (mut list, _) = self.effective()?;
        let name = draft.name.as_str();
        if list.has(name) {
            return Err(SourcesError::Duplicate);
        }
        let mut secrets = self.secrets()?;
        let password = draft
            .password
            .as_ref()
            .map(SecretText::expose)
            .filter(|_| takes_password(draft));
        let secrets_changed = set_password(&mut secrets.0, name, password);
        list.put(name, entry(draft));
        if secrets_changed {
            secrets.text(|t| self.write_secrets(t))?;
        }
        self.write_list(&list.to_text())?;
        log!("sources: {name} added ({})", draft.kind.as_str());
        Ok(())
    }

    /// The source `name` as drafted; a draft of another name refused `BadName` (a name is
    /// fixed once made: the folder, and the library's place there).
    fn update(&mut self, name: &SourceName, draft: &SourceDraft) -> Result<(), SourcesError> {
        if draft.name != *name {
            return Err(SourcesError::BadName);
        }
        draft.check()?;
        let (mut list, _) = self.effective()?;
        let name = name.as_str();
        if !list.has(name) {
            return Err(SourcesError::NoSuchSource);
        }
        // a password kept stays with its server and user: a draft that moves either (and
        // gives none) clears it, so it is never sent to another host
        let same_login = list.first(name).is_some_and(|b| {
            b.get("host")
                .is_some_and(|h| h.eq_ignore_ascii_case(draft.host.trim()))
                && b.get("user") == draft.user.as_deref()
        });
        let mut secrets = self.secrets()?;
        let mut password = match draft.password.as_ref() {
            _ if !takes_password(draft) => None,
            None if same_login => secrets.password(name).map(String::from),
            None => None,
            Some(p) => Some(p.expose().to_string()),
        };
        let secrets_changed = set_password(&mut secrets.0, name, password.as_deref());
        if let Some(p) = password.as_mut() {
            wipe(p);
        }
        list.put(name, entry(draft));
        if secrets_changed {
            secrets.text(|t| self.write_secrets(t))?;
        }
        self.write_list(&list.to_text())?;
        log!("sources: {name} changed ({})", draft.kind.as_str());
        Ok(())
    }

    /// The source gone from the list, then its password; its folder.
    fn remove(&mut self, name: &SourceName) -> Result<PathBuf, SourcesError> {
        let (mut list, _) = self.effective()?;
        if !list.drop_named(name.as_str()) {
            return Err(SourcesError::NoSuchSource);
        }
        self.write_list(&list.to_text())?;
        let mut secrets = self.secrets()?;
        if secrets.0.drop_named(name.as_str()) {
            // the source is gone already: a password left behind is logged, not refused
            if let Err(e) = secrets.text(|t| self.write_secrets(t)) {
                log!("sources: {name:?}'s password left in the passwords file ({e:?})");
            }
        }
        log!("sources: {} removed", name.as_str());
        Ok(self.cfg.root.join(name.as_str()))
    }

    /// A backup's list and passwords in place of today's (docs/decisions/0023-weekly-backup.md),
    /// both or neither, told as a change; the folders of the sources that are gone with it.
    pub(crate) fn restore(&mut self, to: &OwnSources) -> Result<Vec<PathBuf>, SourcesError> {
        let before = self.cfg.folders().map_err(fail)?;
        let list = read_text(&self.cfg.conf).map_err(fail)?;
        let was = OwnSources {
            list: list.clone().unwrap_or_default(),
            secrets: read_text(&self.cfg.secrets)
                .map_err(fail)?
                .unwrap_or_default(),
        };
        if was.secrets != to.secrets {
            self.write_secrets(&to.secrets)?;
        }
        if list.as_ref() != Some(&to.list)
            && let Err(e) = self.write_list(&to.list)
        {
            let _ = match was.secrets.is_empty() {
                true => store::remove(&self.cfg.secrets).map_err(|e| fail(e.to_string())),
                false => self.write_secrets(&was.secrets),
            };
            return Err(e);
        }
        // written: one that can't be read again is no reason to say it wasn't
        let after = self.cfg.folders().unwrap_or_else(|why| {
            log!("sources: {why}");
            before.clone()
        });
        log!(
            "sources: the list of a backup restored ({} source(s))",
            after.len()
        );
        Ok(before.into_iter().filter(|f| !after.contains(f)).collect())
    }

    fn write_list(&self, text: &str) -> Result<(), SourcesError> {
        write_list(&self.cfg.conf, text)
    }

    fn write_secrets(&self, text: &str) -> Result<(), SourcesError> {
        store::save_with_mode(&self.cfg.secrets, text.as_bytes(), SECRETS_MODE).map_err(|e| {
            log!("sources: writing the passwords failed: {e}");
            SourcesError::Failed(e.to_string())
        })
    }
}

fn write_list(conf: &Path, text: &str) -> Result<(), SourcesError> {
    store::save_with_mode(conf, text.as_bytes(), CONF_MODE).map_err(|e| {
        log!("sources: writing the list failed: {e}");
        SourcesError::Failed(e.to_string())
    })
}

fn fail(why: String) -> SourcesError {
    log!("sources: {why}");
    SourcesError::Failed(why)
}

/// Whether a source as drafted takes a password: SMB with a user.
fn takes_password(draft: &SourceDraft) -> bool {
    draft.kind == SourceKind::Smb && draft.user.is_some()
}

/// The passwords with `name`'s set to `password` (none or empty: none); whether the file
/// changes.
fn set_password(ini: &mut Ini, name: &str, password: Option<&str>) -> bool {
    let mut before = ini.to_text();
    match password.filter(|p| !p.is_empty()) {
        Some(p) => ini.put(
            name,
            Block::canonical(name, vec![("password".into(), p.to_string())]),
        ),
        None => {
            ini.drop_named(name);
        }
    }
    let mut after = ini.to_text();
    let changed = before != after;
    wipe(&mut before);
    wipe(&mut after);
    changed
}

/// A source's section in the canonical form.
fn entry(draft: &SourceDraft) -> Block {
    let mut pairs = vec![
        ("type".to_string(), draft.kind.as_str().to_string()),
        ("host".to_string(), draft.host.clone()),
        ("path".to_string(), draft.path.clone()),
    ];
    if let Some(user) = &draft.user {
        pairs.push(("user".to_string(), user.clone()));
    }
    Block::canonical(draft.name.as_str(), pairs)
}

#[cfg(test)]
pub(crate) mod tests;
