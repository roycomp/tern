// SPDX-License-Identifier: MIT
// Copyright (C) 2026-present Tern (https://github.com/roycomp/tern)

//! Subtitles got online, as the player's subtitle list has them (ADR-0021; the core's part is
//! `tern_api::subtitles`): the list's third row, "Get more subs…", opens the languages in the
//! same panel (the user's own first, the likeliest focused, so OK and OK again gets one; a
//! switch at the top for the forced ones only); a language picked is a search, whose steps and
//! end the panel says ([`Page`]). A subtitle surely this file's closes the panel; one only
//! likely says so, for [`LIKELY_FOR`], and how to get the next. A failure says what is missing
//! and what to do. Nothing is asked online but by a language picked (or its "Try again").
//!
//! This is the state and what it lists; the keys and the panel's place are the player's
//! ([`super::Player`]), the words [`words`]'.

use std::time::Duration;

use tern_api::playback::SessionId;
use tern_api::playback::tracks::{SubtitleOrigin, SubtitleTrack};
use tern_api::subtitles::{
    AccountState, Content, FindError, FindId, KeyState, Language, Offer, Refusal, Step,
    SubtitlesRequest, Timing,
};

use super::{Item, Pick};
use crate::languages;

pub mod words;

/// How long the panel says that a match is only likely, unless a key is pressed: the film may
/// be playing under it.
pub const LIKELY_FOR: Duration = Duration::from_secs(20);

/// What tells which language is wanted most, beyond the core's offer.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Wanted {
    /// The language a subtitle was last got in, since Tern started (Home keeps it from one
    /// file to the next).
    pub last: Option<Language>,
    /// The titles' language (`library.language`: `en-US`), for a box with no language set.
    pub titles: String,
}

/// Why there is no new subtitle: a search's own end, or a request the core didn't take.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Trouble {
    Find(FindError),
    /// The core never saw the request.
    Busy,
    /// The language isn't one the core searches in.
    NoSuchLanguage,
}

/// What the panel says of a search.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Page {
    Working(Step),
    Trouble(Trouble),
    /// A subtitle is on, only likely this film's; the downloads left today, when known.
    Likely {
        timing: Timing,
        left_today: Option<u32>,
    },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Run {
    Running,
    /// Its cancel was asked: its end shows nothing, unless it had found one already.
    Cancelled,
    Over,
}

/// The last search.
#[derive(Clone, Debug, PartialEq, Eq)]
struct Find {
    id: FindId,
    language: Language,
    content: Content,
    run: Run,
}

/// How the search the core tells of stands to the one the panel shows.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Ended {
    /// Not the last one: nothing to say.
    Old,
    /// The one shown.
    Shown,
    /// One given up on.
    GivenUp,
}

/// The state of getting subtitles online for one file.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Online {
    session: SessionId,
    pub wanted: Wanted,
    /// The core's last offer, asked each time the subtitle list opens.
    offer: Option<Offer>,
    asked: Option<FindId>,
    /// "Get more subs…" was chosen before the offer came: the languages open with it.
    pub waiting: bool,
    /// The languages as their list shows them, with their names; made as it opens, so it
    /// never changes under the focus.
    languages: Vec<(Language, String)>,
    /// Every line, or the forced ones only: the switch over the languages.
    pub content: Content,
    find: Option<Find>,
    pub page: Page,
    /// When the panel's "likely" goes.
    pub until: Option<Duration>,
    /// Requests made, for their ids.
    made: u64,
}

impl Online {
    pub fn new(session: SessionId) -> Online {
        Online {
            session,
            wanted: Wanted::default(),
            offer: None,
            asked: None,
            waiting: false,
            languages: Vec::new(),
            content: Content::Full,
            find: None,
            page: Page::Working(Step::Searching),
            until: None,
            made: 0,
        }
    }

    /// A new request's id: the session's own range, so that no two files' ids meet.
    fn id(&mut self) -> FindId {
        self.made += 1;
        FindId((self.session.0 << 20) | self.made)
    }

    // --- the offer ---

    /// Asks what online search offers now (nothing leaves the box for it).
    pub fn ask_offer(&mut self) -> SubtitlesRequest {
        let id = self.id();
        self.asked = Some(id);
        SubtitlesRequest::Offer { id }
    }

    /// The core's answer; whether it is to the last one asked.
    pub fn offered(&mut self, id: FindId, offer: Offer) -> bool {
        if self.asked != Some(id) {
            return false;
        }
        self.asked = None;
        self.offer = Some(offer);
        true
    }

    /// An offer the core never saw asked; whether it was the last.
    pub fn offer_refused(&mut self, id: FindId) -> bool {
        let last = self.asked == Some(id);
        if last {
            self.asked = None;
        }
        last
    }

    pub fn key(&self) -> Option<KeyState> {
        self.offer.as_ref().map(|o| o.key)
    }

    pub fn account(&self) -> AccountState {
        self.offer
            .as_ref()
            .map_or(AccountState::None, |o| o.account)
    }

    /// Every line, or the forced ones only: the other of the two.
    pub fn toggle_forced(&mut self) {
        self.content = match self.content {
            Content::Full => Content::ForcedOnly,
            Content::ForcedOnly => Content::Full,
        };
    }

    // --- the languages ---

    /// The language most likely wanted: the one last got; else the first of the user's (its
    /// variant as the titles are, where it has several); else the titles'; else English.
    fn likeliest(&self, o: &Offer) -> Option<Language> {
        let offered = |l: &&Language| o.languages.contains(l);
        if let Some(l) = self.wanted.last.as_ref().filter(offered) {
            return Some(l.clone());
        }
        let own = &o.languages[..o.preferred.min(o.languages.len())];
        let of = |code: Option<&str>| {
            o.languages
                .iter()
                .filter(move |l| code.is_none_or(|c| l.code == c))
                .filter_map(|l| languages::speaks(l, &self.wanted.titles).map(|n| (n, l)))
                // the first of the best
                .rev()
                .max_by_key(|(n, _)| *n)
                .map(|(_, l)| l.clone())
        };
        match own.first() {
            Some(first) => of(Some(&first.code)).or_else(|| Some(first.clone())),
            None => of(None).or_else(|| o.languages.iter().find(|l| l.code == "eng").cloned()),
        }
    }

    /// The languages' list as it opens: the user's first, in the core's order, then the
    /// likeliest when it isn't one of them, then the rest by name.
    pub fn list_languages(&mut self) {
        let Some(o) = &self.offer else {
            self.languages.clear();
            return;
        };
        let own = o.preferred.min(o.languages.len());
        let mut first: Vec<Language> = o.languages[..own].to_vec();
        if let Some(l) = self.likeliest(o).filter(|l| !first.contains(l)) {
            first.push(l);
        }
        let named = |l: &Language| (l.clone(), languages::full(l));
        let mut rest: Vec<(Language, String)> = o
            .languages
            .iter()
            .filter(|l| !first.contains(l))
            .map(named)
            .collect();
        rest.sort_by(|a, b| a.1.cmp(&b.1));
        self.languages = first.iter().map(named).chain(rest).collect();
    }

    /// The item the languages' list opens on: the likeliest (past the switch).
    pub fn likeliest_item(&self) -> usize {
        let l = self.offer.as_ref().and_then(|o| self.likeliest(o));
        self.item_of(l.as_ref())
    }

    /// The item of the language last searched in.
    pub fn searched_item(&self) -> usize {
        self.item_of(self.find.as_ref().map(|f| &f.language))
    }

    fn item_of(&self, l: Option<&Language>) -> usize {
        let at = l.and_then(|l| self.languages.iter().position(|(k, _)| k == l));
        (1 + at.unwrap_or(0)).min(self.languages.len())
    }

    pub fn language(&self, i: usize) -> Option<Language> {
        self.languages.get(i).map(|(l, _)| l.clone())
    }

    // --- a search ---

    /// Asks for a subtitle in `language`, of the kind the switch says.
    pub fn find(&mut self, language: Language) -> SubtitlesRequest {
        let id = self.id();
        self.page = Page::Working(Step::Searching);
        self.until = None;
        self.find = Some(Find {
            id,
            language: language.clone(),
            content: self.content,
            run: Run::Running,
        });
        SubtitlesRequest::Find {
            id,
            session: self.session,
            language,
            content: self.content,
        }
    }

    /// The last search again: the next best one.
    pub fn again(&mut self) -> Option<SubtitlesRequest> {
        let f = self.find.clone()?;
        self.content = f.content;
        Some(self.find(f.language))
    }

    /// Gives the running search up.
    pub fn cancel(&mut self) -> Option<SubtitlesRequest> {
        let f = self.find.as_mut().filter(|f| f.run == Run::Running)?;
        f.run = Run::Cancelled;
        Some(SubtitlesRequest::Cancel { id: f.id })
    }

    /// The running search is at `step`; whether that is the one shown.
    pub fn step(&mut self, id: FindId, step: Step) -> bool {
        let shown = self
            .find
            .as_ref()
            .is_some_and(|f| f.id == id && f.run == Run::Running);
        if shown {
            self.page = Page::Working(step);
        }
        shown
    }

    /// The search `id` is over (found, failed or refused).
    pub fn ended(&mut self, id: FindId) -> Ended {
        let Some(f) = self.find.as_mut().filter(|f| f.id == id) else {
            return Ended::Old;
        };
        match std::mem::replace(&mut f.run, Run::Over) {
            Run::Running => Ended::Shown,
            Run::Cancelled => Ended::GivenUp,
            Run::Over => Ended::Old,
        }
    }

    /// The language the last search got one in is the one wanted from now on.
    pub fn got(&mut self) {
        self.wanted.last = self.find.as_ref().map(|f| f.language.clone());
    }

    /// The last search's language by name, and the kind asked.
    fn searched(&self) -> (String, Content) {
        self.find.as_ref().map_or_else(
            || (String::new(), self.content),
            |f| (languages::full(&f.language), f.content),
        )
    }

    // --- what shows ---

    /// The subtitle list's row that gets more, after Off and Forced only.
    pub fn row(&self) -> Item {
        Item {
            detail: words::get_more(self.key()).to_string(),
            ..Item::plain(words::GET_MORE, Pick::GetMore)
        }
    }

    /// The languages' items: the switch, then a language each (one a subtitle was got in for
    /// this file says that another comes).
    pub fn languages_items(&self, tracks: &[SubtitleTrack]) -> Vec<Item> {
        let forced = self.content == Content::ForcedOnly;
        let got = |l: &Language| {
            let tag = l.tag();
            tracks.iter().any(|t| {
                t.origin == SubtitleOrigin::Online && t.language == tag && t.flags.forced == forced
            })
        };
        let switch = Item {
            detail: words::FORCED_DETAIL.to_string(),
            switch: Some(forced),
            ..Item::plain(words::FORCED, Pick::ForcedSwitch)
        };
        let named = self
            .languages
            .iter()
            .enumerate()
            .map(|(i, (l, name))| Item {
                detail: if got(l) {
                    words::GETS_ANOTHER.to_string()
                } else {
                    String::new()
                },
                ..Item::plain(name, Pick::Language(i))
            });
        std::iter::once(switch).chain(named).collect()
    }

    /// What can be done where the panel says how a search went.
    pub fn page_items(&self) -> Vec<Item> {
        let close = Item::plain("Close", Pick::Close);
        let again = Item::plain("Try again", Pick::Again);
        let other = Item::plain("Another language", Pick::Languages);
        match self.page {
            // Back gives it up: nothing for a stray OK to do
            Page::Working(_) => Vec::new(),
            Page::Likely { .. } => vec![
                Item::plain("Keep it", Pick::Close),
                Item::plain("Get another", Pick::Again),
            ],
            Page::Trouble(t) => match t {
                Trouble::Busy
                | Trouble::Find(
                    FindError::NoNetwork
                    | FindError::Service
                    | FindError::Unreadable
                    | FindError::Failed,
                ) => vec![again, close],
                Trouble::Find(FindError::NoneFits) => {
                    vec![Item::plain("Try the next ones", Pick::Again), close]
                }
                Trouble::NoSuchLanguage
                | Trouble::Find(FindError::NothingFound | FindError::AllTried) => {
                    vec![other, close]
                }
                Trouble::Find(
                    FindError::NoKey
                    | FindError::KeyRefused
                    | FindError::AccountNeeded
                    | FindError::DailyLimit { .. }
                    | FindError::Cancelled
                    | FindError::SessionOver,
                ) => vec![close],
            },
        }
    }

    /// The panel's title while a search shows: its language.
    pub fn page_title(&self) -> String {
        let no_key = self.page == Page::Trouble(Trouble::Find(FindError::NoKey));
        if self.find.is_none() || no_key {
            return words::GET_MORE_TITLE.to_string();
        }
        let (name, content) = self.searched();
        words::searched(&name, content)
    }

    /// What the panel says of the search: a line, and more under it.
    pub fn page_words(&self, episode: bool) -> (String, String) {
        let (name, content) = self.searched();
        match self.page {
            Page::Working(step) => words::working(step),
            Page::Likely { timing, left_today } => words::likely(timing, left_today),
            Page::Trouble(t) => words::trouble(t, &name, content, self.account(), episode),
        }
    }
}

/// A search the core didn't take, as the panel says it; none for a file that has ended.
pub fn refused(r: Refusal) -> Option<Trouble> {
    match r {
        Refusal::NotCurrent => None,
        Refusal::NoSuchLanguage => Some(Trouble::NoSuchLanguage),
        Refusal::Backlog => Some(Trouble::Busy),
    }
}
