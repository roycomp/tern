// SPDX-License-Identifier: MIT
// Copyright (C) 2026-present Tern (https://github.com/roycomp/tern)

//! Shots of subtitles got online (ADR-0021): the player's subtitle list and its panel, and
//! Settings' rows, over what the core would tell (no fake core: this module is in the
//! program's library). The tracks and the releases they name are made up.

use std::time::Duration;

use tern_api::input::Key;
use tern_api::playback::tracks::{
    ChosenBy, SubtitleOrigin, SubtitleSelection, SubtitleState, SubtitleTrack, TrackFlags, TrackId,
};
use tern_api::playback::{PlaybackEvent, SessionId};
use tern_api::settings::Value;
use tern_api::subtitles::{
    AccountState, FindError, FindId, KeyState, Match, Offer, Shown, SubtitlesEvent,
    SubtitlesRequest, Timing, languages,
};

use crate::home::{Action, Home, Overlay};

/// What of it `Shot::Subtitles` shows.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SubtitlesShot {
    /// The list: the film's own track, one beside it, one got online, "Get more subs…".
    List,
    /// The list of a film without subtitles.
    Empty,
    /// The languages, two of them the user's, the first focused.
    Languages,
    /// The languages with the switch on, focused.
    Forced,
    Searching,
    /// A subtitle on, only likely the film's.
    Likely,
    /// No key set.
    NoKey,
    /// No more downloads today.
    Limit,
    /// Nothing in that language.
    Nothing,
    /// Settings on the key's row, the key set.
    Settings,
    /// A film with nine tracks, off: the list as it opens, and scrolled partway.
    Many,
    Scrolled,
}

impl SubtitlesShot {
    pub fn parse(s: &str) -> Option<SubtitlesShot> {
        Some(match s.strip_prefix("subs-")? {
            "list" => SubtitlesShot::List,
            "empty" => SubtitlesShot::Empty,
            "languages" => SubtitlesShot::Languages,
            "forced" => SubtitlesShot::Forced,
            "searching" => SubtitlesShot::Searching,
            "likely" => SubtitlesShot::Likely,
            "nokey" => SubtitlesShot::NoKey,
            "limit" => SubtitlesShot::Limit,
            "nothing" => SubtitlesShot::Nothing,
            "settings" => SubtitlesShot::Settings,
            "many" => SubtitlesShot::Many,
            "scrolled" => SubtitlesShot::Scrolled,
            _ => return None,
        })
    }
}

const SESSION: SessionId = SessionId(1);

fn track(
    id: u32,
    language: &str,
    codec: &str,
    origin: SubtitleOrigin,
    title: &str,
) -> SubtitleTrack {
    SubtitleTrack {
        id: TrackId(id),
        codec: codec.to_string(),
        pictures: codec.starts_with("hdmv"),
        forced_pictures: false,
        language: language.to_string(),
        language_code: language.get(..3).map(str::to_string),
        title: title.to_string(),
        flags: TrackFlags::default(),
        origin,
        playable: true,
    }
}

fn tracks(home: &mut Home, tracks: Vec<SubtitleTrack>, on: Option<u32>, now: Duration) {
    let session = SESSION;
    home.on_playback(PlaybackEvent::SubtitleTracks { session, tracks }, now);
    let selection = on.map_or(SubtitleSelection::Off, |id| {
        SubtitleSelection::Track(TrackId(id))
    });
    let subtitles = SubtitleState {
        selection,
        failed: None,
        chosen_by: ChosenBy::Request,
    };
    home.on_playback(PlaybackEvent::Subtitles { session, subtitles }, now);
}

/// The search a key asked for.
fn asked(actions: &[Action]) -> Option<FindId> {
    actions.iter().find_map(|a| {
        if let Action::Subtitles(r @ SubtitlesRequest::Find { .. }) = a {
            Some(r.id())
        } else {
            None
        }
    })
}

/// A key, the core's offer given to whatever it asks.
fn key(home: &mut Home, k: Key, set: KeyState, now: Duration) -> Option<FindId> {
    let actions = home.key(k, false, now);
    for a in &actions {
        if let Action::Subtitles(SubtitlesRequest::Offer { id }) = a {
            let (languages, preferred) = languages(&["eng".to_string(), "por".to_string()]);
            let offer = Offer {
                key: set,
                account: AccountState::None,
                languages,
                preferred,
            };
            home.on_subtitles(SubtitlesEvent::Offer { id: *id, offer }, now);
        }
    }
    asked(&actions)
}

/// The panel as `which` says, over the film paused with its overlay up.
pub fn show(home: &mut Home, which: SubtitlesShot, now: Duration) {
    use SubtitleOrigin::{Beside, Online, Stream};
    let own = vec![
        track(2, "eng", "hdmv_pgs_subtitle", Stream, ""),
        track(3, "spa", "subrip", Beside, ""),
    ];
    let online = track(
        4,
        "por-BR",
        "subrip",
        Online,
        "City.of.Salt.2024.1080p.BluRay.x264-MADEUP",
    );
    match which {
        SubtitlesShot::List => {
            let all = own.into_iter().chain([online]).collect();
            tracks(home, all, Some(4), now);
        }
        SubtitlesShot::Many | SubtitlesShot::Scrolled => {
            let nine = [
                "eng", "eng", "fra", "deu", "spa", "ita", "por-BR", "nld", "swe",
            ];
            let all = nine.iter().zip(2..).map(|(l, id)| {
                let codec = if id % 2 == 0 {
                    "hdmv_pgs_subtitle"
                } else {
                    "subrip"
                };
                track(id, l, codec, Stream, "")
            });
            tracks(home, all.collect(), None, now);
        }
        SubtitlesShot::Empty
        | SubtitlesShot::Languages
        | SubtitlesShot::Forced
        | SubtitlesShot::Searching
        | SubtitlesShot::Likely
        | SubtitlesShot::NoKey
        | SubtitlesShot::Limit
        | SubtitlesShot::Nothing
        | SubtitlesShot::Settings => tracks(home, Vec::new(), None, now),
    }
    let set = if which == SubtitlesShot::NoKey {
        KeyState::Missing
    } else {
        KeyState::Set
    };
    key(home, Key::Right, set, now);
    key(home, Key::Select, set, now);
    match which {
        SubtitlesShot::Scrolled => {
            for _ in 0..7 {
                key(home, Key::Down, set, now);
            }
        }
        SubtitlesShot::List
        | SubtitlesShot::Many
        | SubtitlesShot::Empty
        | SubtitlesShot::Settings => {}
        SubtitlesShot::Languages | SubtitlesShot::NoKey => {
            key(home, Key::Select, set, now);
        }
        SubtitlesShot::Forced => {
            for k in [Key::Select, Key::Up, Key::Select] {
                key(home, k, set, now);
            }
        }
        SubtitlesShot::Searching
        | SubtitlesShot::Likely
        | SubtitlesShot::Limit
        | SubtitlesShot::Nothing => {
            key(home, Key::Select, set, now);
            if let Some(id) = key(home, Key::Select, set, now) {
                ends(home, which, id, now);
            }
        }
    }
}

/// The search over, as `which` says; running still for the others.
fn ends(home: &mut Home, which: SubtitlesShot, id: FindId, now: Duration) {
    let result = match which {
        SubtitlesShot::Likely => {
            let got = track(1, "eng", "subrip", SubtitleOrigin::Online, "City.of.Salt");
            tracks(home, vec![got], Some(1), now);
            Ok(Shown {
                track: TrackId(1),
                matched: Match::Likely,
                timing: Timing::NotCompared,
                left_today: Some(3),
            })
        }
        SubtitlesShot::Limit => Err(FindError::DailyLimit {
            resets_in: Some(Duration::from_secs(3 * 3600 + 20 * 60)),
        }),
        SubtitlesShot::Nothing => Err(FindError::NothingFound),
        SubtitlesShot::List
        | SubtitlesShot::Many
        | SubtitlesShot::Scrolled
        | SubtitlesShot::Empty
        | SubtitlesShot::Languages
        | SubtitlesShot::Forced
        | SubtitlesShot::Searching
        | SubtitlesShot::NoKey
        | SubtitlesShot::Settings => return,
    };
    let session = SESSION;
    home.on_subtitles(
        SubtitlesEvent::Found {
            id,
            session,
            result,
        },
        now,
    );
}

/// Settings on the key's row, a made-up key set, no account.
pub fn settings(home: &mut Home) {
    let key = "library.opensubtitles_key";
    let mut snap = home.settings.snap.clone();
    for s in &mut snap.settings {
        if s.key.as_str() == key {
            s.value = Value::Secret {
                set: true,
                last4: "c0de".to_string(),
            };
        }
    }
    home.follow_settings(snap, None);
    super::settings_row(home, key);
    home.overlay = Some(Overlay::Settings);
}
