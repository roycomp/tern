// SPDX-License-Identifier: MIT
// Copyright (C) 2026-present Tern (https://github.com/roycomp/tern)

//! The playing file's subtitles as a list over the video (the blue key on the playback
//! screen): off, forced only, "Get more subs…", which looks for one online
//! (`tern_api::subtitles`) in a language picked from a second list, the user's own languages
//! first, then each track: a film with many leaves that row where it is (ADR-0021, point 2).
//! What a search does and how it ended shows on its row and in a line under the list; asked
//! again, the core gets the next best.
//!
//! Keys: Up and Down move (Page and Channel by a page), OK chooses, Back (or Left) stops a
//! search that runs, else goes back a list, from the first to the video; Blue and Exit go
//! there at once. The play keys work as without the list. A search doesn't outlive the list:
//! closing it stops the search.
//!
//! No pixels and no session of its own: [`crate::app::App`] hands it keys, the file's tracks
//! and the core's events, and sends what it asks.

use tern_api::Request;
use tern_api::input::Key;
use tern_api::playback::tracks::{SubtitleMode, SubtitleSelection, SubtitleTrack, TrackId};
use tern_api::playback::{PlaybackRequest, SessionId};
use tern_api::subtitles::{
    AccountState, Content, FindError, FindId, KeyState, Language, Match, Offer, Refusal, Shown,
    Step, SubtitlesEvent, SubtitlesRequest, Timing,
};

use crate::app::{ROWS_VISIBLE, scroll_top};
use crate::settings::page;

/// The row that gets one online.
pub const MORE: &str = "Get more subs…";

/// The names of the languages subtitles are found in and the settings don't offer
/// ([`page::LANGUAGES`] has the others).
const NAMES: [(&str, &str); 30] = [
    ("afr", "Afrikaans"),
    ("sqi", "Albanian"),
    ("hye", "Armenian"),
    ("aze", "Azerbaijani"),
    ("eus", "Basque"),
    ("bel", "Belarusian"),
    ("ben", "Bengali"),
    ("bos", "Bosnian"),
    ("bre", "Breton"),
    ("mya", "Burmese"),
    ("cat", "Catalan"),
    ("epo", "Esperanto"),
    ("est", "Estonian"),
    ("glg", "Galician"),
    ("kat", "Georgian"),
    ("gle", "Irish"),
    ("kan", "Kannada"),
    ("kaz", "Kazakh"),
    ("khm", "Khmer"),
    ("lav", "Latvian"),
    ("lit", "Lithuanian"),
    ("ltz", "Luxembourgish"),
    ("mkd", "Macedonian"),
    ("mal", "Malayalam"),
    ("mon", "Mongolian"),
    ("oci", "Occitan"),
    ("sin", "Sinhala"),
    ("tgl", "Tagalog"),
    ("tam", "Tamil"),
    ("tel", "Telugu"),
];

/// A language's name, its variant said: "Portuguese (Brazil)".
pub fn language_name(l: &Language) -> String {
    let name = NAMES
        .iter()
        .chain(&page::LANGUAGES)
        .find(|(c, _)| *c == l.code)
        .map_or(l.code.as_str(), |(_, n)| n);
    let variant = match (l.code.as_str(), l.region.as_deref()) {
        (_, None) => return name.to_string(),
        ("zho", Some("CN")) => "simplified",
        ("zho", Some("TW")) => "traditional",
        ("zho", Some("HK")) => "Cantonese",
        ("por", Some("BR")) => "Brazil",
        ("por", Some("PT")) => "Portugal",
        ("spa", Some("419")) => "Latin America",
        (_, Some(region)) => region,
    };
    format!("{name} ({variant})")
}

/// A row of the first list.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Row {
    Off,
    Forced,
    Track(TrackId),
    More,
}

/// The first list's rows for a file with these tracks.
pub fn rows(tracks: &[SubtitleTrack]) -> Vec<Row> {
    [Row::Off, Row::Forced, Row::More]
        .into_iter()
        .chain(tracks.iter().map(|t| Row::Track(t.id)))
        .collect()
}

/// The languages' list: its first row switches between every line and the forced ones.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Languages {
    pub focus: usize,
    pub top: usize,
}

/// The search that runs.
#[derive(Clone, Debug, PartialEq, Eq)]
struct Finding {
    id: FindId,
    language: Language,
    step: Step,
}

/// The list over the video, while it is open.
#[derive(Clone, Debug)]
pub struct Menu {
    session: SessionId,
    /// The first list's focused row, by what it is: a track got meanwhile moves no focus.
    pub focus: Row,
    pub languages: Option<Languages>,
    pub content: Content,
    asked: FindId,
    pub offer: Option<Offer>,
    finding: Option<Finding>,
    /// How the last search ended.
    pub said: Option<String>,
}

/// What a key did.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Outcome {
    pub requests: Vec<Request>,
    pub close: bool,
}

impl Outcome {
    fn ask(r: impl Into<Request>) -> Outcome {
        Outcome {
            requests: vec![r.into()],
            close: false,
        }
    }
}

impl Menu {
    /// Opened over `session`, on what its file shows; the offer is asked under `id`.
    pub fn open(session: SessionId, shows: Option<SubtitleSelection>, id: FindId) -> Menu {
        Menu {
            session,
            focus: match shows {
                None | Some(SubtitleSelection::Off) => Row::Off,
                Some(SubtitleSelection::Forced(_)) => Row::Forced,
                Some(SubtitleSelection::Track(t)) => Row::Track(t),
            },
            languages: None,
            content: Content::Full,
            asked: id,
            offer: None,
            finding: None,
            said: None,
        }
    }

    /// The search that runs, to be stopped as the list closes.
    pub fn stop(&self) -> Option<Request> {
        self.finding
            .as_ref()
            .map(|f| SubtitlesRequest::Cancel { id: f.id }.into())
    }

    /// A key while the list is open (pressed, or held: moving only); `last` is the last id
    /// minted for a request.
    pub fn key(
        &mut self,
        key: Key,
        pressed: bool,
        tracks: &[SubtitleTrack],
        last: &mut u64,
    ) -> Outcome {
        let page = ROWS_VISIBLE as isize - 1;
        match key {
            Key::Up => self.step(-1, tracks),
            Key::Down => self.step(1, tracks),
            Key::PageUp | Key::ChannelUp => self.step(-page, tracks),
            Key::PageDown | Key::ChannelDown => self.step(page, tracks),
            Key::Select if pressed => return self.choose(tracks, last),
            Key::Back | Key::Left if pressed => {
                if let Some(stop) = self.stop() {
                    return Outcome::ask(stop);
                }
                if self.languages.take().is_none() {
                    return self.closed();
                }
            }
            Key::Blue | Key::Exit if pressed => return self.closed(),
            // the play keys are the playback screen's; the rest do nothing here
            Key::Select
            | Key::Back
            | Key::Left
            | Key::Blue
            | Key::Exit
            | Key::Right
            | Key::Play
            | Key::Pause
            | Key::PlayPause
            | Key::Stop
            | Key::FastForward
            | Key::Rewind
            | Key::SkipForward
            | Key::SkipBackward
            | Key::Number(_)
            | Key::Red
            | Key::Green
            | Key::Yellow
            | Key::Menu
            | Key::Info
            | Key::Subtitle
            | Key::Audio
            | Key::Power => {}
        }
        Outcome::default()
    }

    fn closed(&self) -> Outcome {
        Outcome {
            requests: self.stop().into_iter().collect(),
            close: true,
        }
    }

    fn step(&mut self, by: isize, tracks: &[SubtitleTrack]) {
        if let Some(l) = &mut self.languages {
            let count = 1 + self.offer.as_ref().map_or(0, |o| o.languages.len());
            l.focus = l.focus.saturating_add_signed(by).min(count - 1);
            l.top = scroll_top(l.top, l.focus, count);
            return;
        }
        let rows = rows(tracks);
        let to = self.at(&rows).saturating_add_signed(by).min(rows.len() - 1);
        self.focus = rows[to];
    }

    /// The first list's focused row among `rows`; the first when it is gone.
    pub fn at(&self, rows: &[Row]) -> usize {
        rows.iter().position(|r| *r == self.focus).unwrap_or(0)
    }

    fn choose(&mut self, tracks: &[SubtitleTrack], last: &mut u64) -> Outcome {
        let session = self.session;
        let mut mint = || {
            *last += 1;
            FindId(*last)
        };
        if let Some(l) = self.languages {
            if l.focus == 0 {
                self.content = match self.content {
                    Content::Full => Content::ForcedOnly,
                    Content::ForcedOnly => Content::Full,
                };
                return Outcome::default();
            }
            let picked = self
                .offer
                .as_ref()
                .and_then(|o| o.languages.get(l.focus - 1));
            let Some(language) = picked.cloned() else {
                return Outcome::default();
            };
            let id = mint();
            self.languages = None;
            self.said = None;
            self.finding = Some(Finding {
                id,
                language: language.clone(),
                step: Step::Searching,
            });
            return Outcome::ask(SubtitlesRequest::Find {
                id,
                session,
                language,
                content: self.content,
            });
        }
        let rows = rows(tracks);
        match rows[self.at(&rows)] {
            Row::Off => Outcome::ask(PlaybackRequest::SetSubtitles {
                session,
                mode: SubtitleMode::Off,
            }),
            Row::Forced => Outcome::ask(PlaybackRequest::SetSubtitles {
                session,
                mode: SubtitleMode::ForcedOnly,
            }),
            Row::Track(track) => Outcome::ask(PlaybackRequest::SelectSubtitles { session, track }),
            Row::More => {
                if let Some(stop) = self.stop() {
                    return Outcome::ask(stop);
                }
                match self.offer.as_ref().map(|o| (o.key, o.preferred)) {
                    // its answer was lost
                    None => {
                        self.asked = mint();
                        return Outcome::ask(SubtitlesRequest::Offer { id: self.asked });
                    }
                    Some((KeyState::Missing, _)) => self.said = Some(no_key()),
                    Some((KeyState::Set | KeyState::Refused, _)) => {
                        self.languages = Some(Languages { focus: 1, top: 0 });
                    }
                }
                Outcome::default()
            }
        }
    }

    /// The core's answers; those for a list closed since, or a search ended, are nobody's.
    pub fn event(&mut self, e: SubtitlesEvent) {
        match e {
            SubtitlesEvent::Offer { id, offer } => {
                if id == self.asked {
                    self.offer = Some(offer);
                }
            }
            SubtitlesEvent::Step { id, step } => {
                if let Some(f) = self.finding.as_mut().filter(|f| f.id == id) {
                    f.step = step;
                }
            }
            SubtitlesEvent::Found { id, result, .. } => {
                if let Some(f) = self.finding.take_if(|f| f.id == id) {
                    let account = self.offer.as_ref().map(|o| o.account);
                    self.said = Some(format!(
                        "{}: {}",
                        language_name(&f.language),
                        match &result {
                            Ok(shown) => found(shown),
                            Err(e) => failure(e, account),
                        }
                    ));
                }
            }
            SubtitlesEvent::Refused { request, refusal } => {
                if self.finding.take_if(|f| f.id == request.id()).is_some() {
                    self.said = Some(
                        match refusal {
                            Refusal::NotCurrent => "The film has ended",
                            Refusal::NoSuchLanguage => "Not a language that can be looked for",
                            Refusal::Backlog => "Too much at once: try again",
                        }
                        .to_string(),
                    );
                }
            }
        }
    }

    /// What [`MORE`] says at its right: the search's step, or whether one can be made.
    pub fn more(&self) -> String {
        if let Some(f) = &self.finding {
            let step = match f.step {
                Step::Searching => "looking for one",
                Step::Downloading => "downloading",
                Step::Checking => "checking that it fits",
            };
            return format!("{}: {step}… (OK stops)", language_name(&f.language));
        }
        match self.offer.as_ref().map(|o| o.key) {
            None => String::new(),
            Some(KeyState::Missing) => "Not set up: no OpenSubtitles key".into(),
            Some(KeyState::Set) => "From OpenSubtitles".into(),
            Some(KeyState::Refused) => "OpenSubtitles refused the key".into(),
        }
    }
}

fn no_key() -> String {
    "No OpenSubtitles key is set (Settings › Media › Library)".into()
}

/// How sure the one got is, and what was done to it.
fn found(s: &Shown) -> String {
    let mut out = match s.matched {
        Match::ThisFile => "made for this very file",
        Match::SameRelease => "made for the same release",
        Match::Likely => "the likeliest one",
    }
    .to_string();
    match s.timing {
        Timing::NotCompared => out.push_str(", its timing not checked"),
        Timing::InTime => out.push_str(", in time"),
        Timing::Corrected { shift_millis, rate } => {
            out.push_str(&format!(", moved {:+.1} s", shift_millis as f64 / 1000.0));
            if rate {
                out.push_str(" and its speed corrected");
            }
        }
    }
    if let Some(n) = s.left_today {
        out.push_str(&format!(" · {n} more today"));
    }
    out
}

fn failure(e: &FindError, account: Option<AccountState>) -> String {
    match e {
        FindError::NoKey => no_key(),
        FindError::KeyRefused => "OpenSubtitles refused the key".into(),
        FindError::AccountNeeded => match account {
            Some(AccountState::None) | None => {
                "OpenSubtitles wants an account (Settings › Media › Library)".into()
            }
            Some(AccountState::Set | AccountState::Refused) => {
                "OpenSubtitles refused the account".into()
            }
        },
        FindError::NoNetwork => "OpenSubtitles can't be reached".into(),
        FindError::NothingFound => "none for this film".into(),
        FindError::AllTried => "no other one: all were tried".into(),
        FindError::DailyLimit { resets_in: None } => "no more downloads today".into(),
        FindError::DailyLimit { resets_in: Some(t) } => {
            let minutes = t.as_secs().div_ceil(60);
            format!(
                "no more downloads for {} h {:02} min",
                minutes / 60,
                minutes % 60
            )
        }
        FindError::Service => "OpenSubtitles doesn't work now: try later".into(),
        FindError::NoneFits => "those got don't fit the film: again for the next".into(),
        FindError::Unreadable => "the film can't be read".into(),
        FindError::Failed => "got one, but it can't be shown".into(),
        FindError::Cancelled => "stopped".into(),
        FindError::SessionOver => "the film has ended".into(),
    }
}

#[cfg(test)]
mod tests;
