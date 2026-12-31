// SPDX-License-Identifier: MIT
// Copyright (C) 2026-present Tern (https://github.com/roycomp/tern)

//! Playback as decisions, no drawing: a file's session (opened under an id of Home's), what
//! its events said of the file, where it stands, and what each key means over the video. The
//! behaviour is the text UI's (`core/tern-text-ui`, the keys the user arranged on
//! 2026-12-13), in glass, with the overlay's controls Home adds:
//!
//! - **Skips**, whatever shows but a list: Left and Right back and on by the settings' steps
//!   while nothing or only the thin bar shows, rewind and fast forward the same whatever shows
//!   ([`steps`]: the presses add up, and the skip waits a moment for the next); Up the next
//!   chapter and Down this one's start (or the one before, in its first 5 s; from the first
//!   one's start the file's), in a file without chapters as far each way as the setting "Skip
//!   without chapters" says (the core's rule: [`Media::step_without_chapters`]); Up does nothing
//!   in the last chapter, or with less than that left; skip forward and back 60 s, at every
//!   press. A held key skips at most every [`SEEK_REPEAT`]. A skip brings up only the thin bar,
//!   never the overlay, for [`BAR_FOR`] after the last; the position it shows is where the skips
//!   go, at once, until the core's progress shows them landed.
//! - **The overlay** (the user, 2026-12-17: the title's logo at the top left, and at the
//!   bottom an episode's name, the progress and the controls, nothing more): OK or
//!   Play/Pause while playing pauses and brings it up; it stays while paused, while a list is
//!   open or while the file's facts show, and goes [`OVERLAY_FOR`] after the last key while
//!   playing. Its controls are Audio, Play/Pause and Subtitles (those the file has; Play/Pause
//!   in the middle) and Info at the row's end, reached with Left and Right; OK acts:
//!   Play/Pause toggles, Audio and Subtitles open a list above the button (Up and Down move,
//!   OK chooses, Back closes it, Right goes onto a long one's scroll bar,
//!   `crate::scrollbar`), Info shows or hides the file's facts (its video, audio,
//!   subtitles, the TV's mode, the decoder, the frames) in a panel of their own. The remote's
//!   Info or Menu shows or hides the overlay without pausing; the subtitle and audio keys (or
//!   yellow and green) step the tracks and show it on the button they changed. Opening a file
//!   shows it ("Opening…").
//! - **Back** closes a list, then the facts, then the overlay; with nothing up (the bar or
//!   not) it stops the file and Home is back where it was. Stop stops at once.
//! - **An episode's offers** ([`upnext`]): the button that skips its title sequence and the
//!   card of the episode after it. OK and Back are theirs while one shows (OK only once it has
//!   been up for a second); an episode played to its end goes on to the next one, unless the
//!   card was put away.
//!
//! Choosing applies through the core (`tern_api::playback`), and what shows follows its
//! events: a track's state, the chapter, the position. The core's own stops (the TV's
//! standby, another input, a mode the TV no longer takes) and failures end the session with
//! a message ([`words::end_message`]); Home goes back to where it was.

use std::time::Duration;

use tern_api::input::Key;
use tern_api::library::{Item as LibItem, ItemId, MatchState, PictureId, Title};
use tern_api::playback::status::{
    Chapter, Decoding, Media, Monotonic, Output, POSITION_GRAIN, PlayState, Progress,
};
use tern_api::playback::tracks::{
    AudioState, Playable, SubtitleMode, SubtitleSelection, SubtitleState, TrackId,
};
use tern_api::playback::{ChapterStep, End, PlaybackEvent, PlaybackRequest, SessionId};
use tern_api::subtitles::{
    FindError, KeyState, Language, Match, Shown, SubtitlesEvent, SubtitlesRequest,
};

pub mod online;
pub mod steps;
pub mod upnext;
pub mod words;

use online::{Ended, Online, Page, Trouble};
pub use steps::Steps;
pub use upnext::Offer;
use upnext::Offers;

/// The overlay stays this long after the last key while the file plays.
pub const OVERLAY_FOR: Duration = Duration::from_secs(5);
/// The thin bar stays this long after the last skip, or after its seek landed.
pub const BAR_FOR: Duration = Duration::from_secs(3);
/// Skip forward and back go this far.
pub const SEEK_BIG_MS: i64 = 60_000;
/// A held skip key seeks at most this often, so the player isn't flooded.
pub const SEEK_REPEAT: Duration = Duration::from_millis(300);
/// The progress is asked for this often while the overlay or the bar shows the file playing.
pub const SAMPLE_EVERY: Duration = Duration::from_secs(1);
/// After an event that moved the clock, the progress is asked once more this much later: the
/// answer right after may predate it by up to the player's grain.
pub const SETTLE: Duration = POSITION_GRAIN.saturating_add(Duration::from_millis(50));
/// Skips whose seeks haven't all been answered this long after the last are given up on.
pub const SKIP_TRUST: Duration = Duration::from_secs(12);
/// The core's chapter rule (shown only; the core carries it out): a step back within this
/// much of a chapter's start goes to the one before; a position this much short of a
/// chapter's start counts as in it; a step in a file with fewer than two chapters, until the
/// core has read it and says how far.
const CHAPTER_RESTART: Duration = Duration::from_secs(5);
const CHAPTER_SLACK: Duration = Duration::from_millis(500);
const STEP_BEFORE_MEDIA: Duration = Duration::from_secs(5 * 60);

/// What the session's events said of the file, each the last told.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Facts {
    pub media: Option<Box<Media>>,
    pub decoding: Option<Decoding>,
    pub output: Option<Box<Output>>,
    pub audio: Option<AudioState>,
    pub subtitles: Option<SubtitleState>,
}

/// What the overlay says of the title playing: its logo at the top left (a film's, an
/// episode's show's), else its name there in large type, and the bottom panel's line (an
/// episode's number and name, TMDB's once matched; none for a film).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Heading {
    /// The library's item, when one plays (none for a file from a folder).
    pub item: Option<ItemId>,
    pub logo: Option<PictureId>,
    pub name: String,
    pub line: Option<String>,
}

impl Heading {
    /// A file's: its name only.
    pub fn file(name: &str) -> Heading {
        Heading {
            name: name.to_string(),
            ..Heading::default()
        }
    }

    /// A library item's, as the library has it now. A show's item plays its next episode,
    /// which the core doesn't name: the show's logo and name, and no line.
    pub fn of(item: &LibItem) -> Heading {
        let (name, line) = crate::library::words::tile_lines(item);
        let line = match item.title {
            Title::Episode { .. } => line,
            Title::Film { .. } | Title::Show { .. } | Title::Unknown { .. } => None,
        };
        Heading {
            item: Some(item.id),
            logo: item.artwork.as_deref().and_then(|a| a.logo),
            name,
            line,
        }
    }

    /// Whether the library may know more than this (a matched item that came without its
    /// pictures, or an episode without its name): asked for again as the player opens.
    pub fn wants_more(item: &LibItem) -> bool {
        item.matched == MatchState::Matched
            && (item.artwork.is_none()
                || (matches!(item.title, Title::Episode { .. }) && item.details.is_none()))
    }
}

/// The overlay's controls, left to right: Audio, Play/Pause (in the middle), Subtitles, and
/// Info at the row's end.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Control {
    Audio,
    PlayPause,
    Subtitles,
    Info,
}

impl Control {
    pub const ALL: [Control; 4] = [
        Control::Audio,
        Control::PlayPause,
        Control::Subtitles,
        Control::Info,
    ];

    pub fn index(self) -> usize {
        match self {
            Control::Audio => 0,
            Control::PlayPause => 1,
            Control::Subtitles => 2,
            Control::Info => 3,
        }
    }
}

/// A list over the overlay.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum ListKind {
    Audio,
    Subtitles,
    /// The languages subtitles are got online in, opened from the subtitles' third row.
    Languages,
    /// How getting one goes, or went, and what can be done about it.
    Getting,
}

impl ListKind {
    pub fn control(self) -> Control {
        match self {
            ListKind::Audio => Control::Audio,
            ListKind::Subtitles | ListKind::Languages | ListKind::Getting => Control::Subtitles,
        }
    }
}

/// An open list and its focused item.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Popup {
    pub kind: ListKind,
    pub focus: usize,
}

/// What an item of a list does when chosen.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Pick {
    Audio(TrackId),
    SubtitlesOff,
    SubtitlesForced,
    Subtitles(TrackId),
    /// "Get more subs…": the languages.
    GetMore,
    /// The languages' switch: the forced ones only, or every line.
    ForcedSwitch,
    /// A language (its place in the languages): one is got.
    Language(usize),
    /// The last search again: the next best one.
    Again,
    /// Back to the languages.
    Languages,
    /// The panel goes, what plays as it is.
    Close,
}

/// An item of a list, as shown.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Item {
    pub label: String,
    pub detail: String,
    /// What plays (or the chapter the position is in).
    pub current: bool,
    /// It can be chosen.
    pub enabled: bool,
    /// Why not, when it can't.
    pub why_not: Option<String>,
    /// A switch at its right end, on or off.
    pub switch: Option<bool>,
    pub pick: Pick,
}

impl Item {
    /// One that can be chosen, with its name alone.
    pub fn plain(label: &str, pick: Pick) -> Item {
        Item {
            label: label.to_string(),
            detail: String::new(),
            current: false,
            enabled: true,
            why_not: None,
            switch: None,
            pick,
        }
    }
}

/// A skip asked at its press: a seek's distance, or a chapter step.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Skip {
    By(i64),
    Chapter(ChapterStep),
}

/// Skips asked whose seeks the core hasn't shown landed yet: where they go, so the bar and
/// the overlay show it at once, and the next skip goes on from there.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Skips {
    target: Duration,
    in_flight: u32,
    asked: Duration,
    /// Once all have landed: a progress from this time on shows where they went.
    trusted_from: Option<Duration>,
}

/// What a key or an event asks of Home: requests for the core, a message, the end.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Out {
    pub requests: Vec<PlaybackRequest>,
    /// Asked of the search for subtitles online.
    pub subtitles: Vec<SubtitlesRequest>,
    pub toast: Option<String>,
    /// The session is over (Home shows again).
    pub ended: bool,
    /// The episode to play now, in this one's place.
    pub next: Option<Box<LibItem>>,
}

impl Out {
    fn ask(r: PlaybackRequest) -> Out {
        Out {
            requests: vec![r],
            ..Out::default()
        }
    }

    fn ask_online(r: SubtitlesRequest) -> Out {
        Out {
            subtitles: vec![r],
            ..Out::default()
        }
    }

    fn say(text: impl Into<String>) -> Out {
        Out {
            toast: Some(text.into()),
            ..Out::default()
        }
    }
}

/// A file playing (or opening), and the overlay over it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Player {
    pub session: SessionId,
    /// Its name in messages.
    pub title: String,
    /// What the overlay says of it.
    pub heading: Heading,
    /// Where it stands, as its events said (opening until `Started`).
    pub phase: PlayState,
    pub facts: Facts,
    /// The last progress and when it came.
    sampled: Option<(Progress, Duration)>,
    /// The overlay is up (it shows while [`Player::overlay_visible`]).
    overlay_open: bool,
    overlay_from: Duration,
    /// The overlay's focused control.
    pub control: Control,
    pub popup: Option<Popup>,
    /// Subtitles got online for this file.
    pub online: Online,
    /// The file's facts show over the overlay (Info toggles them).
    pub info: bool,
    bar_from: Option<Duration>,
    /// The last skip was a chapter step: the bar says the chapter.
    pub bar_chapter: bool,
    skips: Option<Skips>,
    /// The step keys' steps and delay, the core's settings as they are now.
    pub steps: Steps,
    /// Their presses counted, and the skip that waits to be asked.
    count: Option<steps::Count>,
    last_seek: Option<Duration>,
    resample: bool,
    settle: Option<Duration>,
    /// What the episode offers over the video.
    offers: Offers,
}

impl Player {
    /// A file asked to open at `now`: the overlay shows it opening.
    pub fn open(session: SessionId, title: String, now: Duration) -> Player {
        Player {
            session,
            heading: Heading::file(&title),
            title,
            phase: PlayState::Opening,
            facts: Facts::default(),
            sampled: None,
            overlay_open: true,
            overlay_from: now,
            control: Control::PlayPause,
            popup: None,
            online: Online::new(session),
            info: false,
            bar_from: None,
            bar_chapter: false,
            skips: None,
            steps: Steps::default(),
            count: None,
            last_seek: None,
            resample: false,
            settle: None,
            offers: Offers::default(),
        }
    }

    // --- what shows ---

    /// Whether the overlay shows at `now`: brought up in the last [`OVERLAY_FOR`], or while
    /// opening, paused, a list is open or the facts show.
    pub fn overlay_visible(&self, now: Duration) -> bool {
        self.overlay_open
            && (self.phase != PlayState::Playing
                || self.popup.is_some()
                || self.info
                || now.saturating_sub(self.overlay_from) < OVERLAY_FOR)
    }

    /// Whether the file's facts show at `now` (over the overlay, while it shows).
    pub fn info_visible(&self, now: Duration) -> bool {
        self.info && self.overlay_visible(now)
    }

    /// What the library says of the item playing now (an answer, or a change): the
    /// overlay's heading follows it. Whether it changed.
    pub fn item_changed(&mut self, item: &LibItem) -> bool {
        if self.heading.item != Some(item.id) {
            return false;
        }
        let h = Heading::of(item);
        let changed = h != self.heading;
        self.heading = h;
        changed
    }

    /// Whether the thin bar is up at `now` (the overlay, when it shows too, has it instead): for
    /// its while, and as long as a skip waits.
    pub fn bar_visible(&self, now: Duration) -> bool {
        self.bar_from
            .is_some_and(|t| now.saturating_sub(t) < BAR_FOR)
            || (self.waiting().is_some() && !self.overlay_visible(now))
    }

    /// Whether the overlay or the thin bar shows.
    fn panel_shows(&self, now: Duration) -> bool {
        self.overlay_visible(now) || self.bar_visible(now)
    }

    /// Whether anything shows over the video.
    pub fn shows(&self, now: Duration) -> bool {
        self.panel_shows(now) || self.offer(now).is_some()
    }

    /// The file's duration, once the core said it.
    pub fn duration(&self) -> Option<Duration> {
        self.facts.media.as_deref().and_then(|m| m.duration)
    }

    pub fn chapters(&self) -> &[Chapter] {
        self.facts
            .media
            .as_deref()
            .map_or(&[], |m| m.chapters.as_slice())
    }

    /// How far a chapter step goes in this file, should it have fewer than two chapters.
    fn step_without_chapters(&self) -> Duration {
        self.facts
            .media
            .as_deref()
            .map_or(STEP_BEFORE_MEDIA, |m| m.step_without_chapters)
    }

    /// The last progress the core gave.
    pub fn progress(&self) -> Option<&Progress> {
        self.sampled.as_ref().map(|(p, _)| p)
    }

    /// Where playback is at `now`, as it shows: where the skip that waits will land, else where
    /// it is ([`Player::reached`]).
    pub fn position(&self, now: Duration) -> Option<Duration> {
        let at = self.reached(now);
        match self.waiting() {
            Some(millis) => Some(moved_by(at.unwrap_or_default(), millis, self.duration())),
            None => at,
        }
    }

    /// Where playback is at `now`: where the skips asked go, until the core shows them landed;
    /// else the core's last progress, moved on while it plays (the link's clock is the
    /// player's). None before the first answer.
    fn reached(&self, now: Duration) -> Option<Duration> {
        if let Some(s) = self.skips {
            return Some(s.target);
        }
        let (p, _) = self.sampled.as_ref()?;
        Some(p.position_at(Monotonic::from_duration(now), self.duration()))
    }

    /// The chapter the position shown is in (an index into the file's chapters).
    pub fn chapter(&self, now: Duration) -> Option<u32> {
        match self.position(now) {
            Some(at) => chapter_index(self.chapters(), at).and_then(|i| u32::try_from(i).ok()),
            None => self.progress().and_then(|p| p.chapter),
        }
    }

    /// The overlay's controls for this file: Audio when it has any, Subtitles once the core
    /// has read it (a file without any can still get one online).
    pub fn controls(&self) -> Vec<Control> {
        let m = self.facts.media.as_deref();
        Control::ALL
            .into_iter()
            .filter(|c| match c {
                Control::PlayPause | Control::Info => true,
                Control::Audio => m.is_some_and(|m| !m.audio.is_empty()),
                Control::Subtitles => m.is_some(),
            })
            .collect()
    }

    /// A list's items, as the core's facts are now.
    pub fn items(&self, kind: ListKind) -> Vec<Item> {
        let Some(m) = self.facts.media.as_deref() else {
            return Vec::new();
        };
        match kind {
            ListKind::Audio => {
                let playing = self.facts.audio.and_then(|a| a.track);
                m.audio
                    .iter()
                    .map(|t| {
                        let (label, detail) = words::audio_item(t);
                        let why_not = words::unplayable(t);
                        Item {
                            label,
                            detail,
                            current: playing == Some(t.id),
                            enabled: !matches!(t.playable, Playable::No { .. }),
                            why_not,
                            switch: None,
                            pick: Pick::Audio(t.id),
                        }
                    })
                    .collect()
            }
            ListKind::Subtitles => {
                let sel = self.facts.subtitles.map(|s| s.selection);
                let mut out = vec![
                    Item {
                        current: sel == Some(SubtitleSelection::Off),
                        ..Item::plain("Off", Pick::SubtitlesOff)
                    },
                    Item {
                        detail: "Signs and foreign parts, in the audio's language".to_string(),
                        current: matches!(sel, Some(SubtitleSelection::Forced(_))),
                        ..Item::plain("Forced only", Pick::SubtitlesForced)
                    },
                    // before the tracks: in sight however many there are
                    self.online.row(),
                ];
                out.extend(m.subtitles.iter().map(|t| {
                    let (label, detail) = words::subtitle_item(t);
                    Item {
                        label,
                        detail,
                        current: sel == Some(SubtitleSelection::Track(t.id)),
                        enabled: t.playable,
                        why_not: (!t.playable)
                            .then(|| "Tern can't show this subtitle format".to_string()),
                        switch: None,
                        pick: Pick::Subtitles(t.id),
                    }
                }));
                out
            }
            ListKind::Languages => self.online.languages_items(&m.subtitles),
            ListKind::Getting => self.online.page_items(),
        }
    }

    /// An open list's title.
    pub fn list_title(&self, kind: ListKind) -> String {
        match kind {
            ListKind::Audio => "Audio".to_string(),
            ListKind::Subtitles => "Subtitles".to_string(),
            ListKind::Languages => online::words::GET_MORE_TITLE.to_string(),
            ListKind::Getting => self.online.page_title(),
        }
    }

    /// What a list says over its items: how getting a subtitle goes or went (a line, and
    /// more under it); none for a plain list.
    pub fn list_words(&self, kind: ListKind) -> Option<(String, String)> {
        match kind {
            ListKind::Getting => Some(self.online.page_words(self.heading.line.is_some())),
            ListKind::Audio | ListKind::Subtitles | ListKind::Languages => None,
        }
    }

    // --- keys ---

    /// A key pressed (`repeat`: a held key's repeat) at `now`.
    pub fn key(&mut self, key: Key, repeat: bool, now: Duration) -> Out {
        // show what the key did at once
        self.resample = true;
        if let Some(p) = self.popup {
            return self.key_list(key, repeat, p, now);
        }
        let panel = self.overlay_visible(now);
        if !panel && self.overlay_open {
            // timed out: gone, its list and facts with it
            self.close_overlay();
        }
        // only the moves and the skips act on a held key's repeats
        if repeat && !held_acts(key) {
            return Out::default();
        }
        // what is offered over the video has the focus: OK (once it has been up for a
        // moment) and Back are its own
        if let Some(offer) = self.offer(now) {
            if key == Key::Select && self.takes_ok(offer, now) {
                return self.take_offer(offer, now);
            }
            if matches!(key, Key::Back | Key::Exit) {
                self.put_away(offer);
                return Out::default();
            }
        }
        match key {
            Key::Left if panel => {
                self.overlay_from = now;
                self.step_control(-1);
                Out::default()
            }
            Key::Right if panel => {
                self.overlay_from = now;
                self.step_control(1);
                Out::default()
            }
            Key::Left | Key::Rewind => self.step(-1, repeat, now),
            Key::Right | Key::FastForward => self.step(1, repeat, now),
            Key::SkipBackward => self.skip(Skip::By(-SEEK_BIG_MS), repeat, now),
            Key::SkipForward => self.skip(Skip::By(SEEK_BIG_MS), repeat, now),
            Key::Up => self.skip(Skip::Chapter(ChapterStep::Next), repeat, now),
            Key::Down => self.skip(Skip::Chapter(ChapterStep::Previous), repeat, now),
            Key::Select if panel => {
                self.overlay_from = now;
                self.act(self.control)
            }
            // OK pauses or resumes, the overlay up on Play/Pause
            Key::Select | Key::PlayPause => {
                self.show(Control::PlayPause, now);
                self.toggle()
            }
            Key::Pause => {
                self.show(Control::PlayPause, now);
                Out::ask(PlaybackRequest::Pause {
                    session: self.session,
                })
            }
            Key::Play => {
                if self.phase != PlayState::Playing {
                    self.show(Control::PlayPause, now);
                }
                Out::ask(PlaybackRequest::Play {
                    session: self.session,
                })
            }
            Key::Stop => self.stop(),
            Key::Back | Key::Exit => {
                if panel && self.info {
                    self.overlay_from = now;
                    self.info = false;
                    Out::default()
                } else if panel {
                    self.close_overlay();
                    Out::default()
                } else {
                    self.stop()
                }
            }
            Key::Info | Key::Menu => {
                if panel {
                    self.close_overlay();
                } else {
                    self.show(Control::PlayPause, now);
                }
                Out::default()
            }
            Key::Subtitle | Key::Yellow => {
                self.show(Control::Subtitles, now);
                Out::ask(PlaybackRequest::CycleSubtitles {
                    session: self.session,
                })
            }
            Key::Audio | Key::Green => {
                self.show(Control::Audio, now);
                Out::ask(PlaybackRequest::CycleAudio {
                    session: self.session,
                })
            }
            Key::Number(_)
            | Key::Red
            | Key::Blue
            | Key::ChannelUp
            | Key::ChannelDown
            | Key::PageUp
            | Key::PageDown
            | Key::Power => Out::default(),
        }
    }

    /// A key came with a list open (on its scroll bar too): it stays up.
    pub fn list_key(&mut self, now: Duration) {
        self.overlay_from = now;
        if let Some(t) = &mut self.online.until {
            *t = now + online::LIKELY_FOR;
        }
    }

    /// A key with a list open: Up and Down move, OK chooses, Back closes it (the languages go
    /// back to the subtitles, how a search goes or went to the languages); the transport keys
    /// keep their meaning.
    fn key_list(&mut self, key: Key, repeat: bool, p: Popup, now: Duration) -> Out {
        self.list_key(now);
        if repeat && !held_acts(key) {
            return Out::default();
        }
        let n = self.items(p.kind).len();
        match key {
            Key::Up => {
                self.popup = Some(Popup {
                    focus: p.focus.saturating_sub(1),
                    ..p
                });
                Out::default()
            }
            Key::Down => {
                self.popup = Some(Popup {
                    focus: (p.focus + 1).min(n.saturating_sub(1)),
                    ..p
                });
                Out::default()
            }
            Key::Rewind => self.step(-1, repeat, now),
            Key::FastForward => self.step(1, repeat, now),
            Key::SkipBackward => self.skip(Skip::By(-SEEK_BIG_MS), repeat, now),
            Key::SkipForward => self.skip(Skip::By(SEEK_BIG_MS), repeat, now),
            Key::Select => self.choose(p),
            Key::Back | Key::Exit | Key::Left | Key::Right => match p.kind {
                ListKind::Audio | ListKind::Subtitles => {
                    self.popup = None;
                    Out::default()
                }
                // Right leads nowhere from them
                ListKind::Languages | ListKind::Getting if key == Key::Right => Out::default(),
                ListKind::Languages => {
                    self.open_tracks(true);
                    Out::default()
                }
                ListKind::Getting => self.back_from_page(key),
            },
            Key::PlayPause => self.toggle(),
            Key::Pause => Out::ask(PlaybackRequest::Pause {
                session: self.session,
            }),
            Key::Play => Out::ask(PlaybackRequest::Play {
                session: self.session,
            }),
            Key::Stop => self.stop(),
            Key::Info
            | Key::Menu
            | Key::Subtitle
            | Key::Yellow
            | Key::Audio
            | Key::Green
            | Key::Number(_)
            | Key::Red
            | Key::Blue
            | Key::ChannelUp
            | Key::ChannelDown
            | Key::PageUp
            | Key::PageDown
            | Key::Power => Out::default(),
        }
    }

    /// The overlay gone, its list and facts with it.
    fn close_overlay(&mut self) {
        self.overlay_open = false;
        self.popup = None;
        self.info = false;
    }

    /// The overlay up (or kept up) on `control`.
    fn show(&mut self, control: Control, now: Duration) {
        if !self.overlay_open {
            self.popup = None;
            self.info = false;
        }
        self.overlay_open = true;
        self.overlay_from = now;
        if self.controls().contains(&control) {
            self.control = control;
        }
    }

    fn step_control(&mut self, by: isize) {
        let cs = self.controls();
        let at = cs.iter().position(|c| *c == self.control).unwrap_or(0);
        let to = (at as isize + by).clamp(0, cs.len() as isize - 1) as usize;
        if let Some(c) = cs.get(to) {
            self.control = *c;
        }
    }

    /// OK on a control.
    fn act(&mut self, c: Control) -> Out {
        match c {
            Control::PlayPause => self.toggle(),
            Control::Info => {
                self.info = !self.info;
                Out::default()
            }
            Control::Audio => {
                let items = self.items(ListKind::Audio);
                let focus = items.iter().position(|i| i.current).unwrap_or(0);
                self.open_list(ListKind::Audio, focus);
                Out::default()
            }
            Control::Subtitles => {
                self.open_tracks(false);
                Out::ask_online(self.online.ask_offer())
            }
        }
    }

    fn open_list(&mut self, kind: ListKind, focus: usize) {
        self.popup = Some(Popup { kind, focus });
    }

    /// The subtitles' list, on what shows; on "Get more subs…" when the file has none, or
    /// `on_more`.
    fn open_tracks(&mut self, on_more: bool) {
        let items = self.items(ListKind::Subtitles);
        let none = self
            .facts
            .media
            .as_deref()
            .is_some_and(|m| m.subtitles.is_empty());
        let on = |i: &Item| {
            if on_more || none {
                i.pick == Pick::GetMore
            } else {
                i.current
            }
        };
        let focus = items.iter().position(on).unwrap_or(0);
        self.open_list(ListKind::Subtitles, focus);
    }

    // --- subtitles online ---

    /// "Get more subs…": the languages, on the likeliest; without a key, what is missing.
    /// Before the core's offer came (it is asked as the list opens), they open with it.
    fn get_more(&mut self) -> Out {
        match self.online.key() {
            None => {
                self.online.waiting = true;
                Out::ask_online(self.online.ask_offer())
            }
            Some(KeyState::Missing) => {
                self.say_page(Page::Trouble(Trouble::Find(FindError::NoKey)));
                Out::default()
            }
            Some(KeyState::Set | KeyState::Refused) => {
                self.online.list_languages();
                self.open_list(ListKind::Languages, self.online.likeliest_item());
                Out::default()
            }
        }
    }

    /// The panel says how a search went.
    fn say_page(&mut self, page: Page) {
        self.online.page = page;
        self.open_list(ListKind::Getting, 0);
    }

    fn get(&mut self, language: Language) -> Out {
        let ask = self.online.find(language);
        self.open_list(ListKind::Getting, 0);
        Out::ask_online(ask)
    }

    /// The languages again, on the one last searched in.
    fn languages_again(&mut self) {
        self.online.until = None;
        self.online.list_languages();
        self.open_list(ListKind::Languages, self.online.searched_item());
    }

    /// Back (or Left) where the panel says how a search goes or went: a running one is given
    /// up (Back's only), then the languages; from a likely match the panel goes, and from a
    /// missing key the subtitles' list shows again.
    fn back_from_page(&mut self, key: Key) -> Out {
        match self.online.page {
            Page::Working(_) if key == Key::Left => Out::default(),
            Page::Working(_) => {
                let cancel = self.online.cancel();
                self.languages_again();
                Out {
                    subtitles: cancel.into_iter().collect(),
                    ..Out::default()
                }
            }
            Page::Likely { .. } => {
                self.close_page();
                Out::default()
            }
            Page::Trouble(Trouble::Find(FindError::NoKey)) => {
                self.open_tracks(true);
                Out::default()
            }
            Page::Trouble(_) => {
                self.languages_again();
                Out::default()
            }
        }
    }

    /// The panel goes from what it said of a search.
    fn close_page(&mut self) {
        self.online.until = None;
        self.popup = None;
    }

    /// Whether the panel shows how a search goes or went.
    fn on_page(&self) -> bool {
        self.popup.is_some_and(|p| p.kind == ListKind::Getting)
    }

    /// What the core tells of subtitles online (the caller checks that it is this file's).
    pub fn on_subtitles(&mut self, e: SubtitlesEvent, now: Duration) -> Out {
        match e {
            SubtitlesEvent::Offer { id, offer } => {
                if self.online.offered(id, offer) && std::mem::take(&mut self.online.waiting) {
                    let on_tracks = self.popup.is_some_and(|p| p.kind == ListKind::Subtitles);
                    if on_tracks {
                        return self.get_more();
                    }
                }
                Out::default()
            }
            SubtitlesEvent::Step { id, step } => {
                self.online.step(id, step);
                Out::default()
            }
            SubtitlesEvent::Found { id, result, .. } => match (self.online.ended(id), result) {
                (Ended::Old, _) | (Ended::GivenUp, Err(_)) => Out::default(),
                // found before the cancel came: it is on
                (Ended::GivenUp, Ok(s)) => {
                    self.online.got();
                    Out::say(online::words::shown(s.matched, s.timing))
                }
                (Ended::Shown, Ok(s)) => self.got(s, now),
                (Ended::Shown, Err(e)) => self.not_got(Trouble::Find(e)),
            },
            SubtitlesEvent::Refused { request, refusal } => match request {
                SubtitlesRequest::Offer { id } => {
                    if self.online.offer_refused(id) && std::mem::take(&mut self.online.waiting) {
                        return Out::say("Tern is busy: try again in a moment");
                    }
                    Out::default()
                }
                SubtitlesRequest::Find { id, .. } => match self.online.ended(id) {
                    Ended::Old | Ended::GivenUp => Out::default(),
                    Ended::Shown => match online::refused(refusal) {
                        Some(t) => self.not_got(t),
                        None => {
                            self.close_page();
                            Out::default()
                        }
                    },
                },
                // the search goes on, and its end shows nothing
                SubtitlesRequest::Cancel { .. } => Out::default(),
            },
        }
    }

    /// A subtitle got and on the screen: surely this file's, the panel goes and a message
    /// says so; only likely, the panel says it, for a while.
    fn got(&mut self, s: Shown, now: Duration) -> Out {
        self.online.got();
        self.overlay_from = now;
        match s.matched {
            Match::Likely => {
                self.say_page(Page::Likely {
                    timing: s.timing,
                    left_today: s.left_today,
                });
                self.online.until = Some(now + online::LIKELY_FOR);
                Out::default()
            }
            Match::SameRelease | Match::ThisFile => {
                self.close_page();
                Out::say(online::words::shown(s.matched, s.timing))
            }
        }
    }

    /// No subtitle: why. The offer is asked again, which then says whether it was the key or
    /// the account.
    fn not_got(&mut self, t: Trouble) -> Out {
        match t {
            Trouble::Find(FindError::Cancelled | FindError::SessionOver) => {
                self.close_page();
                Out::default()
            }
            Trouble::Find(_) | Trouble::Busy | Trouble::NoSuchLanguage => {
                self.say_page(Page::Trouble(t));
                Out::ask_online(self.online.ask_offer())
            }
        }
    }

    /// OK on a list's item: chosen through the core; the list closes, the overlay stays. A
    /// subtitle online goes on in the same panel.
    fn choose(&mut self, p: Popup) -> Out {
        let items = self.items(p.kind);
        let Some(item) = items.get(p.focus) else {
            return Out::default();
        };
        if !item.enabled {
            return Out::say(
                item.why_not
                    .clone()
                    .unwrap_or_else(|| "That can't be chosen here".to_string()),
            );
        }
        match item.pick {
            Pick::GetMore => return self.get_more(),
            Pick::ForcedSwitch => {
                self.online.toggle_forced();
                return Out::default();
            }
            Pick::Language(i) => {
                return match self.online.language(i) {
                    Some(l) => self.get(l),
                    None => Out::default(),
                };
            }
            Pick::Again => {
                return match self.online.again() {
                    Some(ask) => {
                        self.open_list(ListKind::Getting, 0);
                        Out::ask_online(ask)
                    }
                    None => Out::default(),
                };
            }
            Pick::Languages => {
                self.languages_again();
                return Out::default();
            }
            Pick::Close => {
                self.close_page();
                return Out::default();
            }
            Pick::Audio(_) | Pick::Subtitles(_) | Pick::SubtitlesOff | Pick::SubtitlesForced => {}
        }
        self.popup = None;
        let session = self.session;
        if item.current {
            return Out::default();
        }
        match item.pick {
            Pick::Audio(track) => Out::ask(PlaybackRequest::SelectAudio { session, track }),
            Pick::Subtitles(track) => Out::ask(PlaybackRequest::SelectSubtitles { session, track }),
            Pick::SubtitlesOff => Out::ask(PlaybackRequest::SetSubtitles {
                session,
                mode: SubtitleMode::Off,
            }),
            Pick::SubtitlesForced => Out::ask(PlaybackRequest::SetSubtitles {
                session,
                mode: SubtitleMode::ForcedOnly,
            }),
            Pick::GetMore
            | Pick::ForcedSwitch
            | Pick::Language(_)
            | Pick::Again
            | Pick::Languages
            | Pick::Close => Out::default(),
        }
    }

    /// Play or pause, by what the session's events said.
    fn toggle(&self) -> Out {
        let session = self.session;
        Out::ask(if self.phase == PlayState::Playing {
            PlaybackRequest::Pause { session }
        } else {
            PlaybackRequest::Play { session }
        })
    }

    /// Stop: Home shows again at once; the core ends the session (its end is not shown). A skip
    /// that waits is dropped.
    fn stop(&mut self) -> Out {
        self.count = None;
        Out {
            requests: vec![PlaybackRequest::Stop {
                session: self.session,
            }],
            ended: true,
            ..Out::default()
        }
    }

    /// A skip: asked of the core (a held key at most every [`SEEK_REPEAT`]), the thin bar up
    /// (unless the overlay shows: it has the bar), and where it goes shown at once. A skip of the
    /// step keys that waits is asked before it.
    fn skip(&mut self, skip: Skip, repeat: bool, now: Duration) -> Out {
        if !self.overlay_visible(now) {
            self.bar_from = Some(now);
        }
        self.bar_chapter = matches!(skip, Skip::Chapter(_));
        if repeat && self.held_too_soon(now) {
            return Out::default();
        }
        self.last_seek = Some(now);
        let mut out = Out {
            requests: self.ask_waiting(now).into_iter().collect(),
            ..Out::default()
        };
        let from = self.skip_from(now);
        let end = self.duration();
        let target = match skip {
            Skip::By(m) => moved_by(from, m, end),
            Skip::Chapter(step) => {
                let without = self.step_without_chapters();
                chapter_target(self.chapters(), without, from, step, end)
            }
        };
        self.offers.sought();
        self.aim(target, now);
        let session = self.session;
        out.requests.push(match skip {
            Skip::By(millis) => PlaybackRequest::SeekBy { session, millis },
            Skip::Chapter(step) => PlaybackRequest::Chapter { session, step },
        });
        out
    }

    /// A seek asked at `now` goes to `target`: shown there at once.
    fn aim(&mut self, target: Duration, now: Duration) {
        let s = self.skips.get_or_insert(Skips {
            target,
            in_flight: 0,
            asked: now,
            trusted_from: None,
        });
        s.target = target;
        s.in_flight += 1;
        s.asked = now;
        s.trusted_from = None;
    }

    /// Where a skip asked now goes from: where the skips on their way go, else where
    /// playback is (one that waits left out).
    fn skip_from(&mut self, now: Duration) -> Duration {
        if let Some(s) = self.skips {
            if now.saturating_sub(s.asked) < SKIP_TRUST {
                return s.target;
            }
            self.skips = None;
        }
        self.reached(now).unwrap_or(Duration::ZERO)
    }

    /// A skip the core refused: one less on its way, a seek's distance taken back.
    fn skip_refused(&mut self, millis: Option<i64>, now: Duration) {
        let end = self.duration();
        self.offers.sought();
        if let Some(s) = &mut self.skips {
            s.in_flight = s.in_flight.saturating_sub(1);
            if let Some(m) = millis {
                s.target = moved_by(s.target, -m, end);
            }
            if s.in_flight == 0 {
                s.trusted_from = Some(now);
            }
        }
        self.resample = true;
    }

    fn clock_moved(&mut self, now: Duration) {
        self.resample = true;
        self.settle = Some(now + SETTLE);
    }

    // --- the core's events ---

    /// An event of this session's (the caller checks the id).
    pub fn on_event(&mut self, e: PlaybackEvent, now: Duration) -> Out {
        match e {
            PlaybackEvent::Started { .. } | PlaybackEvent::Resumed { .. } => {
                self.phase = PlayState::Playing;
                self.clock_moved(now);
            }
            PlaybackEvent::Paused { .. } => {
                // a pause (a key, or a TV policy that pauses) brings the overlay up
                if !self.overlay_open {
                    self.control = Control::PlayPause;
                }
                self.phase = PlayState::Paused;
                self.overlay_open = true;
                self.overlay_from = now;
                self.clock_moved(now);
            }
            PlaybackEvent::Seeked { .. } => {
                if let Some(s) = &mut self.skips {
                    s.in_flight = s.in_flight.saturating_sub(1);
                    if s.in_flight == 0 {
                        s.trusted_from = Some(now + SETTLE);
                    }
                }
                if self.bar_visible(now) {
                    self.bar_from = Some(now);
                }
                self.clock_moved(now);
            }
            PlaybackEvent::Ended { end, .. } => {
                self.count = None;
                // played to its end: the next episode, unless it was put away
                if end == End::Finished
                    && let Some(next) = self.up_next().cloned()
                {
                    return Out {
                        next: Some(Box::new(next)),
                        ..Out::default()
                    };
                }
                return Out {
                    toast: words::end_message(&self.title, end),
                    ended: true,
                    ..Out::default()
                };
            }
            PlaybackEvent::Refused { request, refusal } => match request {
                PlaybackRequest::Open { .. } => {
                    return Out {
                        toast: Some(format!(
                            "Couldn't play {}: {}",
                            self.title,
                            words::refusal(refusal)
                        )),
                        ended: true,
                        ..Out::default()
                    };
                }
                PlaybackRequest::SeekBy { millis, .. } => self.skip_refused(Some(millis), now),
                PlaybackRequest::Chapter { .. } => self.skip_refused(None, now),
                PlaybackRequest::SelectAudio { .. } | PlaybackRequest::SelectSubtitles { .. } => {
                    return Out::say(words::track_refused(refusal));
                }
                // a refused transport or cycle changes nothing on screen; a refused progress
                // is asked again at its time
                PlaybackRequest::Play { .. }
                | PlaybackRequest::Pause { .. }
                | PlaybackRequest::Stop { .. }
                | PlaybackRequest::CycleSubtitles { .. }
                | PlaybackRequest::CycleAudio { .. }
                | PlaybackRequest::SetSubtitles { .. }
                | PlaybackRequest::Progress { .. } => {}
            },
            PlaybackEvent::Fallback { fallback, .. } => {
                return Out::say(words::fallback(fallback));
            }
            PlaybackEvent::Opening { .. } | PlaybackEvent::Seeking { .. } => {}
            PlaybackEvent::Media { media, .. } => self.facts.media = Some(media),
            PlaybackEvent::Decoding { decoding, .. } => self.facts.decoding = Some(decoding),
            PlaybackEvent::Output { output, .. } => self.facts.output = Some(output),
            PlaybackEvent::Audio { audio, .. } => self.facts.audio = Some(audio),
            PlaybackEvent::Subtitles { subtitles, .. } => self.facts.subtitles = Some(subtitles),
            PlaybackEvent::SubtitleTracks { tracks, .. } => {
                if let Some(m) = &mut self.facts.media {
                    m.subtitles = tracks;
                }
            }
            PlaybackEvent::Progress { progress, .. } => {
                if progress.state != PlayState::Opening && self.phase != PlayState::Opening {
                    self.phase = progress.state;
                }
                self.sampled = Some((progress, now));
                self.resample = false;
                if self
                    .skips
                    .is_some_and(|s| s.in_flight == 0 && s.trusted_from.is_some_and(|t| now >= t))
                {
                    self.skips = None;
                }
            }
        }
        // a list whose control went (the facts changed) closes
        if let Some(p) = self.popup
            && !self.controls().contains(&p.kind.control())
        {
            self.popup = None;
        }
        if !self.controls().contains(&self.control) {
            self.control = Control::PlayPause;
        }
        Out::default()
    }

    // --- time ---

    /// The time moved on: what timed out goes (whether anything did), the skip that waited long
    /// enough is asked, and the progress is asked when a key or an event made it stale, once more
    /// [`SETTLE`] after an event that moved the clock, every [`SAMPLE_EVERY`] while the overlay
    /// or the bar shows the file playing, and as the offers want it ([`upnext`]).
    pub fn tick(&mut self, now: Duration) -> (bool, Vec<PlaybackRequest>) {
        let mut changed = false;
        let mut asks = Vec::new();
        if self.waits_until().is_some_and(|t| now >= t) {
            // the bar stays its while from here, as after a press
            if !self.overlay_visible(now) {
                self.bar_from = Some(now);
            }
            asks.extend(self.ask_waiting(now));
        }
        if self.online.until.is_some_and(|t| now >= t) {
            // said long enough: the panel goes, the overlay as after a key
            if self.on_page() {
                self.popup = None;
                self.overlay_from = now;
                changed = true;
            }
            self.online.until = None;
        }
        if self.overlay_open && !self.overlay_visible(now) {
            self.close_overlay();
            changed = true;
        }
        if self.bar_from.is_some() && !self.bar_visible(now) {
            self.bar_from = None;
            changed = true;
        }
        if self
            .skips
            .is_some_and(|s| now.saturating_sub(s.asked) >= SKIP_TRUST)
        {
            self.skips = None;
            changed = true;
        }
        let (offers, look) = self.tick_offers(now);
        changed |= offers;
        let showing = self.panel_shows(now);
        let ticking = showing && self.phase == PlayState::Playing;
        let settled = self.settle.is_some_and(|t| now >= t);
        if settled {
            self.settle = None;
        }
        let due = self.resample
            || settled
            || look
            || match &self.sampled {
                Some((_, at)) => ticking && (now >= *at + SAMPLE_EVERY || now < *at),
                None => showing,
            };
        if due {
            self.resample = false;
            self.offers.asked = Some(now);
            asks.push(PlaybackRequest::Progress {
                session: self.session,
            });
        }
        (changed, asks)
    }

    /// When to look again with nothing coming: the overlay or the bar timing out, the skip that
    /// waits, the next progress to ask.
    pub fn next_deadline(&self, now: Duration) -> Option<Duration> {
        let mut next: Option<Duration> = None;
        let mut consider = |t: Duration| next = Some(next.map_or(t, |n: Duration| n.min(t)));
        if let Some(t) = self.settle {
            consider(t.max(now));
        }
        if let Some(t) = self.online.until {
            consider(t.max(now));
        }
        let overlay = self.overlay_visible(now);
        if overlay && self.phase == PlayState::Playing && self.popup.is_none() && !self.info {
            consider(self.overlay_from + OVERLAY_FOR);
        }
        if let Some(t) = self.bar_from.map(|t| t + BAR_FOR).filter(|t| *t > now) {
            consider(t);
        }
        if let Some(t) = self.waits_until() {
            consider(t.max(now));
        }
        if let Some(s) = self.skips {
            consider(s.asked + SKIP_TRUST);
        }
        if self.panel_shows(now) && self.phase == PlayState::Playing {
            let at = self
                .sampled
                .as_ref()
                .map_or(now, |(_, at)| *at + SAMPLE_EVERY);
            consider(at.max(now));
        }
        if let Some(t) = self.offers_deadline(now) {
            consider(t);
        }
        next
    }
}

/// Whether a held key's repeats act: the moves and the skips; the rest act at a press only.
fn held_acts(key: Key) -> bool {
    matches!(
        key,
        Key::Up
            | Key::Down
            | Key::Left
            | Key::Right
            | Key::Rewind
            | Key::FastForward
            | Key::SkipBackward
            | Key::SkipForward
    )
}

/// `from` moved by `millis` (back when negative), within the file.
fn moved_by(from: Duration, millis: i64, end: Option<Duration>) -> Duration {
    let by = Duration::from_millis(millis.unsigned_abs());
    moved(from, by, millis < 0, end)
}

/// `from` moved `by` this much, on or `back`, within the file.
fn moved(from: Duration, by: Duration, back: bool, end: Option<Duration>) -> Duration {
    let to = if back {
        from.saturating_sub(by)
    } else {
        from.saturating_add(by)
    };
    end.map_or(to, |e| to.min(e))
}

/// The chapter `at` is in, by the core's rule: none with fewer than two chapters, or before
/// the first; a position just short of a chapter's start counts as in it.
fn chapter_index(chapters: &[Chapter], at: Duration) -> Option<usize> {
    if chapters.len() < 2 {
        return None;
    }
    let at = at.saturating_add(CHAPTER_SLACK);
    chapters.iter().rposition(|c| c.start <= at)
}

/// Where a chapter step from `at` goes, by the core's rule (shown only): the next chapter's
/// start; this one's, or the one before's in this one's first 5 s; the file's start before the
/// first and from its start; nowhere from the last; `without` each way with fewer than two
/// chapters, on only while a whole step is left.
fn chapter_target(
    chapters: &[Chapter],
    without: Duration,
    at: Duration,
    step: ChapterStep,
    end: Option<Duration>,
) -> Duration {
    if chapters.len() < 2 {
        if step == ChapterStep::Next && end.is_some_and(|e| at + without > e) {
            return at;
        }
        return moved(at, without, step == ChapterStep::Previous, end);
    }
    let start = |i: usize| chapters.get(i).map(|c| c.start);
    let to = match (step, chapter_index(chapters, at)) {
        (ChapterStep::Next, None) => start(0),
        (ChapterStep::Next, Some(c)) => start(c + 1),
        (ChapterStep::Previous, None) => Some(Duration::ZERO),
        (ChapterStep::Previous, Some(c)) => start(c).map(|s| {
            if at.saturating_sub(s) >= CHAPTER_RESTART {
                s
            } else if c > 0 {
                start(c - 1).unwrap_or(s)
            } else {
                Duration::ZERO
            }
        }),
    };
    to.filter(|t| end.is_none_or(|e| *t <= e)).unwrap_or(at)
}

#[cfg(test)]
mod tests;
