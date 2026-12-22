// SPDX-License-Identifier: MIT
// Copyright (C) 2026-present Tern (https://github.com/roycomp/tern)

//! One search, from a language to a file on the box (docs/decisions/0021-subtitles-found-
//! online.md, points 6 to 10).
//!
//! 1. **Search:** the film's fingerprint is read (128 KiB, through the read-only opener) and the
//!    provider asked, with the key alone. What it has is ranked ([`super::rank`]); those tried
//!    for this film before are passed over. A further page is asked for only when nothing new is
//!    on the ones read, [`MAX_PAGES`] at most.
//! 2. **Download:** the best one. With an account a login comes first, its token kept in memory
//!    only and for [`TOKEN_LASTS`]; an account refused isn't tried again until it changes
//!    ([`Client::set`]), and the search goes on as a guest's.
//! 3. **Check** ([`super::check`]) against the film's length and its own full track
//!    ([`World::reference`]). One that doesn't fit is marked tried and the next downloaded, at
//!    most [`MAX_DOWNLOADS`] in one search. One that can't be told to be in time is held while the
//!    next is looked at, and shown when that one isn't better.
//! 4. **Keep** ([`super::keep`]): the file, corrected where the check said so.
//!
//! A request the provider is too busy for, or fails (a 5xx), is made once more after a short
//! wait. The caller's [`World`] can end the search between any two steps.

use std::path::{Path, PathBuf};
use std::time::Duration;

use tern_core::kept::{KeptKind, KeptSub};
use tern_core::{readonly, subfile};

use super::api::{self, Asked, Fault, Key, Login, Query, Title};
use super::check::{self, About, Verdict};
use super::keep::Keeper;
use super::rank::{self, Candidate};
use super::release::{Alike, Release};
use super::{hash, lang, srt};
use crate::tmdb::http::{Limits, Request, Response, Transport};

/// Downloads in one search at most: each counts against the day's.
pub const MAX_DOWNLOADS: usize = 2;
/// Pages of the provider's answer read at most.
pub const MAX_PAGES: u32 = 3;
/// A token is good for a day; a new one is asked for after half of it.
const TOKEN_LASTS: i64 = 12 * 3600;
/// The wait before a request is made once more, unless the provider says another; a longer one
/// than [`MAX_WAIT`] isn't waited for.
const WAIT: Duration = Duration::from_secs(1);
const MAX_WAIT: Duration = Duration::from_secs(5);

/// The limits of one exchange with the provider: a subtitle's size, and a time a person waits.
pub const LIMITS: Limits = Limits {
    timeout: Duration::from_secs(15),
    max_body: srt::MAX_BYTES,
};

/// The film a subtitle is looked for.
#[derive(Clone, Debug, PartialEq)]
pub struct Film {
    pub file: PathBuf,
    pub title: Title,
    /// In milliseconds, when known.
    pub duration: Option<i64>,
    /// Frames a second, when known.
    pub fps: Option<f64>,
}

/// What is asked for.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Wanted {
    /// ISO 639-2/T and a region, one of [`lang::ALL`].
    pub code: String,
    pub region: Option<String>,
    pub forced: bool,
}

/// How far a search is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Step {
    Searching,
    Downloading,
    Checking,
}

/// What a search needs of the program around it.
pub trait World {
    /// A step begins.
    fn step(&mut self, step: Step);
    /// Whether the search is no longer wanted.
    fn over(&self) -> bool;
    /// The starts of the lines of the film's own full subtitle track, in milliseconds; empty
    /// when it has none or they can't be read cheaply. Asked for once at most.
    fn reference(&mut self) -> Vec<i64>;
    /// Seconds since the epoch.
    fn now(&self) -> i64;
    /// Lets this much time go by (or less, once the search is over).
    fn wait(&mut self, time: Duration);
    /// A line for the journal: counts and outcomes, never a name, an address or a key.
    fn note(&mut self, line: &str);
}

/// How sure the match is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Matched {
    Likely,
    SameRelease,
    ThisFile,
}

/// What the comparison with the film's own track made of the times.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Timing {
    NotCompared,
    InTime,
    Corrected { shift_millis: i64, rate: bool },
}

/// A subtitle got and kept.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Got {
    pub path: PathBuf,
    pub kept: KeptSub,
    pub matched: Matched,
    pub timing: Timing,
    /// The day's downloads left, when the provider said.
    pub left: Option<u32>,
}

/// Why nothing was got.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Fail {
    NoKey,
    KeyRefused,
    /// Downloads need an account: none is set, or it was refused.
    AccountNeeded,
    NoNetwork,
    NothingFound,
    AllTried,
    DailyLimit {
        resets_in: Option<Duration>,
    },
    Service,
    NoneFits,
    /// The film's file can't be read.
    Unreadable,
    /// The box can't keep the file.
    NotKept,
    Over,
}

/// The provider's client: the key, the account, a login while it lasts.
pub struct Client {
    net: Box<dyn Transport>,
    keeper: Keeper,
    key: Option<Key>,
    account: Option<(String, String)>,
    login: Option<(Login, i64)>,
    key_refused: bool,
    account_refused: bool,
}

/// A subtitle downloaded, that may be kept.
struct Ready {
    candidate: Candidate,
    cues: Vec<srt::Cue>,
    timing: Timing,
}

impl Client {
    pub fn new(net: Box<dyn Transport>, keeper: Keeper) -> Client {
        Client {
            net,
            keeper,
            key: None,
            account: None,
            login: None,
            key_refused: false,
            account_refused: false,
        }
    }

    /// The key and the account (a name and its password) as the settings have them now. What the
    /// provider refused is tried again only when it changed.
    pub fn set(&mut self, key: &str, account: Option<(String, String)>) {
        let key = Key::parse(key);
        if key != self.key {
            self.key = key;
            self.key_refused = false;
            self.login = None;
        }
        if account != self.account {
            self.account = account;
            self.account_refused = false;
            self.login = None;
        }
    }

    /// Whether the provider refused the key at the last search.
    pub fn key_refused(&self) -> bool {
        self.key_refused
    }

    /// Whether the provider refused the account.
    pub fn account_refused(&self) -> bool {
        self.account_refused
    }

    /// Finds, checks and keeps the subtitle that fits `film` best of those not tried yet.
    pub fn find(
        &mut self,
        film: &Film,
        wanted: &Wanted,
        world: &mut dyn World,
    ) -> Result<Got, Fail> {
        let key = self.key.clone().ok_or(Fail::NoKey)?;
        let codes = lang::provider_codes(&wanted.code, wanted.region.as_deref())
            .ok_or(Fail::NothingFound)?;
        world.step(Step::Searching);
        let stat = readonly::metadata(&film.file).map_err(|_| Fail::Unreadable)?;
        let print = fingerprint(&film.file).map_err(|_| Fail::Unreadable)?;
        let folder = self.keeper.folder(&stat);
        let new = self.search(&key, film, wanted.forced, codes, print, &folder, world)?;

        let mut reference: Option<Vec<i64>> = None;
        let mut held: Option<Ready> = None;
        let mut left = None;
        for candidate in new.into_iter().take(MAX_DOWNLOADS) {
            world.step(Step::Downloading);
            let file = candidate.entry.file;
            let bytes = match self.fetch(&key, file, &mut left, world) {
                Ok(b) => b,
                Err(Stop::Fault(Fault::TooLarge)) => {
                    world.note("subtitles: a file too large for a subtitle");
                    self.tried(&folder, file, world);
                    continue;
                }
                // one that may fit is there already
                Err(Stop::Fault(_) | Stop::AccountNeeded) if held.is_some() => break,
                Err(stop) => return Err(self.failed(stop, world)),
            };
            if world.over() {
                return Err(Fail::Over);
            }
            world.step(Step::Checking);
            let (text, _) = subfile::decode_text(&bytes, &wanted.code);
            let Some(cues) = srt::parse(&text) else {
                world.note("subtitles: a file that holds no subtitle");
                self.tried(&folder, file, world);
                continue;
            };
            let reference = reference.get_or_insert_with(|| world.reference());
            let verdict = check::check(
                &cues,
                &About {
                    duration: film.duration,
                    reference: Some(reference.as_slice()).filter(|r| !r.is_empty()),
                    forced: wanted.forced,
                    hash_match: candidate.entry.hash_match,
                },
            );
            world.note(&format!(
                "subtitles: {} line(s) checked against {} of the film's own: {}",
                cues.len(),
                reference.len(),
                match verdict {
                    Verdict::InTime => "in time".to_string(),
                    Verdict::Correct(c) =>
                        format!("corrected by {} ms, times {:.4}", c.shift, c.ratio),
                    Verdict::NotCompared => "nothing to compare with".to_string(),
                    Verdict::Unclear => "no clear agreement".to_string(),
                    Verdict::Unfit => "doesn't fit the film".to_string(),
                }
            ));
            if world.over() {
                return Err(Fail::Over);
            }
            let sure = candidate.entry.hash_match;
            let ready = |cues, timing| Ready {
                candidate,
                cues,
                timing,
            };
            match verdict {
                Verdict::Unfit => self.tried(&folder, file, world),
                Verdict::InTime => {
                    return self.keep(ready(cues, Timing::InTime), wanted, &folder, left, world);
                }
                Verdict::NotCompared => {
                    return self.keep(
                        ready(cues, Timing::NotCompared),
                        wanted,
                        &folder,
                        left,
                        world,
                    );
                }
                Verdict::Correct(c) => {
                    let timing = Timing::Corrected {
                        shift_millis: c.shift,
                        rate: c.is_rate(),
                    };
                    let cues = check::corrected(&cues, c);
                    return self.keep(ready(cues, timing), wanted, &folder, left, world);
                }
                Verdict::Unclear => {
                    let r = ready(cues, Timing::NotCompared);
                    if sure {
                        return self.keep(r, wanted, &folder, left, world);
                    }
                    // the first is the better match by its names. The one not taken isn't
                    // marked: it was never shown, nor found not to fit
                    held.get_or_insert(r);
                }
            }
        }
        match held {
            Some(r) => self.keep(r, wanted, &folder, left, world),
            None => Err(Fail::NoneFits),
        }
    }

    /// Those that may fit and weren't tried, the best first; never empty.
    #[allow(clippy::too_many_arguments)]
    fn search(
        &mut self,
        key: &Key,
        film: &Film,
        forced: bool,
        codes: &[&str],
        print: Option<String>,
        folder: &Path,
        world: &mut dyn World,
    ) -> Result<Vec<Candidate>, Fail> {
        let about = rank::Film {
            title: &film.title,
            languages: codes,
            forced,
            fps: film.fps,
            release: release_of(&film.file),
        };
        let tried = self.keeper.tried(folder);
        let mut entries = Vec::new();
        let mut page = 1;
        loop {
            let q = Query {
                title: &film.title,
                hash: print.as_deref(),
                languages: codes,
                forced,
                page,
            };
            // a short file nothing is known of
            let request = api::search(key, &q).ok_or(Fail::NothingFound)?;
            let read = self
                .send(Asked::Search, &request, world)
                .and_then(|r| api::read_page(&r.body).map_err(Stop::Fault))
                .map_err(|s| self.failed(s, world))?;
            self.key_refused = false;
            let last = read.entries.is_empty() || page >= read.pages.min(MAX_PAGES);
            entries.extend(read.entries);
            let fit = rank::ranked(&about, entries.clone());
            let (count, any) = (entries.len(), !fit.is_empty());
            let new: Vec<Candidate> = fit
                .into_iter()
                .filter(|c| !tried.contains(&c.entry.file))
                .collect();
            if new.is_empty() && !last {
                page += 1;
                continue;
            }
            world.note(&format!(
                "subtitles: {count} found, {} may fit and weren't tried{}",
                new.len(),
                if new.first().is_some_and(|c| c.entry.hash_match) {
                    ", the best by the file's fingerprint"
                } else {
                    ""
                }
            ));
            return match (new.is_empty(), any) {
                (false, _) => Ok(new),
                (true, true) => Err(Fail::AllTried),
                (true, false) => Err(Fail::NothingFound),
            };
        }
    }

    /// A request sent and its answer, a fault or the search's end; once more when the provider
    /// is busy or fails.
    fn send(
        &mut self,
        asked: Asked,
        request: &Request,
        world: &mut dyn World,
    ) -> Result<Response, Stop> {
        let mut again = true;
        loop {
            if world.over() {
                return Err(Stop::Over);
            }
            let answer = self.net.get(request);
            let r = answer.map_err(|e| Stop::Fault(e.into()))?;
            let fault = match api::fault(asked, &r, world.now()) {
                None => return Ok(r),
                Some(f) => f,
            };
            let wait = match fault {
                Fault::Busy { wait } => wait.unwrap_or(WAIT).max(WAIT),
                Fault::Down => WAIT,
                _ => return Err(Stop::Fault(fault)),
            };
            if !again || wait > MAX_WAIT {
                return Err(Stop::Fault(fault));
            }
            again = false;
            world.wait(wait);
        }
    }

    /// The login to download with: the one there is, or a new one; none as a guest.
    fn login(&mut self, key: &Key, world: &mut dyn World) -> Result<Option<Login>, Stop> {
        let Some((user, password)) = self.account.clone().filter(|_| !self.account_refused) else {
            return Ok(None);
        };
        let now = world.now();
        if let Some((l, at)) = &self.login
            && (0..TOKEN_LASTS).contains(&(now - at))
        {
            return Ok(Some(l.clone()));
        }
        self.login = None;
        let r = self
            .send(Asked::Login, &api::login(key, &user, &password), world)
            .and_then(|r| api::read_login(&r.body).map_err(Stop::Fault));
        match r {
            Ok(l) => {
                self.login = Some((l.clone(), now));
                Ok(Some(l))
            }
            Err(Stop::Fault(Fault::Login)) => {
                world.note("subtitles: the account was refused; going on as a guest");
                self.account_refused = true;
                Ok(None)
            }
            // the login fails, not the rest: a guest's download may do
            Err(Stop::Fault(
                Fault::Busy { .. } | Fault::Down | Fault::Nonsense | Fault::TooLarge | Fault::Gone,
            )) => {
                world.note("subtitles: no login just now; going on as a guest");
                Ok(None)
            }
            Err(stop) => Err(stop),
        }
    }

    /// The file's bytes; the day's downloads left go to `left`.
    fn fetch(
        &mut self,
        key: &Key,
        file: u64,
        left: &mut Option<u32>,
        world: &mut dyn World,
    ) -> Result<Vec<u8>, Stop> {
        let mut login = self.login(key, world)?;
        let mut r = self.send(
            Asked::Download,
            &api::download(key, login.as_ref(), file),
            world,
        );
        if matches!(r, Err(Stop::Fault(Fault::Login))) && login.is_some() {
            // the token is over before its time: a new one, once
            self.login = None;
            login = self.login(key, world)?;
            r = self.send(
                Asked::Download,
                &api::download(key, login.as_ref(), file),
                world,
            );
        }
        let r = match r {
            Err(Stop::Fault(Fault::Login)) if login.is_none() => return Err(Stop::AccountNeeded),
            other => other?,
        };
        let link = api::read_link(&r.body, world.now()).map_err(Stop::Fault)?;
        *left = link.left.or(*left);
        Ok(self.send(Asked::Link, &link.request, world)?.body)
    }

    /// What ended the search, told as the caller knows it.
    fn failed(&mut self, stop: Stop, world: &mut dyn World) -> Fail {
        let fault = match stop {
            Stop::Over => return Fail::Over,
            Stop::AccountNeeded => return Fail::AccountNeeded,
            Stop::Fault(f) => f,
        };
        world.note(&format!("subtitles: the provider: {fault:?}"));
        match fault {
            Fault::Network => Fail::NoNetwork,
            Fault::Key => {
                self.key_refused = true;
                Fail::KeyRefused
            }
            Fault::Limit { resets_in } => Fail::DailyLimit { resets_in },
            Fault::Login
            | Fault::Busy { .. }
            | Fault::Down
            | Fault::Gone
            | Fault::TooLarge
            | Fault::Nonsense => Fail::Service,
        }
    }

    fn tried(&self, folder: &Path, file: u64, world: &mut dyn World) {
        if let Err(e) = self.keeper.mark_tried(folder, file) {
            world.note(&format!("subtitles: the record of those tried: {e}"));
        }
    }

    fn keep(
        &self,
        ready: Ready,
        wanted: &Wanted,
        folder: &Path,
        left: Option<u32>,
        world: &mut dyn World,
    ) -> Result<Got, Fail> {
        let e = &ready.candidate.entry;
        let sub = KeptSub {
            number: 0,
            language: match &wanted.region {
                Some(r) => format!("{}-{r}", wanted.code),
                None => wanted.code.clone(),
            },
            kind: match (wanted.forced, e.hearing_impaired) {
                (true, _) => KeptKind::Forced,
                (false, true) => KeptKind::Sdh,
                (false, false) => KeptKind::Full,
            },
            release: made_for(e),
        };
        self.tried(folder, e.file, world);
        let (path, kept) = self
            .keeper
            .save(folder, sub, &srt::write(&ready.cues))
            .map_err(|e| {
                world.note(&format!("subtitles: not kept: {e}"));
                Fail::NotKept
            })?;
        Ok(Got {
            path,
            kept,
            matched: match (e.hash_match, ready.candidate.alike) {
                (true, _) => Matched::ThisFile,
                (false, Alike::Same) => Matched::SameRelease,
                (false, Alike::Source | Alike::Unknown | Alike::OtherCut) => Matched::Likely,
            },
            timing: ready.timing,
            left,
        })
    }
}

/// What ends a search's step.
enum Stop {
    Fault(Fault),
    AccountNeeded,
    Over,
}

/// The film's fingerprint; none for a short file.
fn fingerprint(path: &Path) -> std::io::Result<Option<String>> {
    let mut f = readonly::MediaFile::open(path)?;
    let size = f.len()?;
    hash::of(&mut f, size)
}

/// What the film's file's name says of its release, and its folder's where that names one (a
/// folder of films called "web" doesn't).
fn release_of(file: &Path) -> Release {
    let name = |p: Option<&std::ffi::OsStr>| {
        p.map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default()
    };
    let own = Release::read(&name(file.file_name()));
    let folder = name(file.parent().and_then(Path::file_name));
    let year = folder
        .split(|c: char| !c.is_ascii_digit())
        .any(|w| w.len() == 4 && (w.starts_with("19") || w.starts_with("20")));
    let of_folder = Release::read(&folder);
    if year || of_folder.group.is_some() {
        own.or(of_folder)
    } else {
        own
    }
}

/// The release a subtitle was made for, for its name on the box: the first it names, else its
/// file's name.
fn made_for(e: &api::Entry) -> String {
    let first = e
        .release
        .split(['\n', '\r', ',', '|', ';'])
        .map(str::trim)
        .find(|r| !r.is_empty());
    match first {
        Some(r) => r.to_string(),
        None => e
            .file_name
            .strip_suffix(".srt")
            .unwrap_or(&e.file_name)
            .to_string(),
    }
}

#[cfg(test)]
mod tests;
