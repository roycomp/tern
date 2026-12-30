// SPDX-License-Identifier: MIT
// Copyright (C) 2026-present Tern (https://github.com/roycomp/tern)

//! The fake library, for a UI's tests (`crate::fake::FakeCore` carries one): a small made-up
//! library of films, a show's episodes and a file not recognised, answered by the core's rules
//! (`crate::library`'s comment): rows and lists at once, by kind and order; `Play` opens the
//! item's file as a session of the fake player at its resume point less
//! [`RESUME_BACK`](super::RESUME_BACK) (a seek after the open, as the core does); the marks
//! answered with the item and the rows they change; a scan answered at once with its counts.
//! As the fake player plays an item's file (through the library or by its path), its position
//! is recorded at a pause, every [`SAVE_EVERY`](super::SAVE_EVERY), and at its end, by
//! [`Recording::at`]; a resume point recorded takes the watched mark away. An episode played
//! through the library has its [`Marks`] right after its session's `Media`: an intro
//! ([`INTRO`]), credits [`CREDITS`] before the end (well past where the file counts as
//! watched already) and the show's following episode, less what `player.up_next` and
//! `player.skip_intro` switch off.
//!
//! Step 2's (TMDB): three films and the show matched, with made-up details and small
//! generated pictures (each a gradient in a colour of its own; a logo with alpha), one film
//! unmatched, the file not recognised not asked; the show grouped in `All` of shows
//! ([`SHOW`], its item [`show_item`], which `Episodes` answers with its seasons);
//! `Episodes`, `Details` and `Picture` answered at once (a picture decoded to fit the size
//! asked, as the core does); the show's item's marks, artwork and removal and a season's marks
//! and removal (`SetSeasonWatched`, `RemoveSeason`) answered as the core answers them: an
//! episode's item stands for that episode alone, but for its artwork, which is its show's.
//! [`FakeLibrary::hold_picture`] makes a picture "being fetched" until
//! [`FakeLibrary::release_picture`].
//!
//! Step 3's (ratings, Explore: `explore`): the matched films and the show carry made-up
//! ratings (some sources missing, some under [`FRESH`](super::FRESH), some at or over it);
//! Explore's lists answered at once from small made-up catalogues of films (two of them in
//! the library) and of shows (the library's show among them), "Top rated" ordered by the score [`FakeLibrary::set_top_rated_by`] names
//! (`crate::fake::FakeCore` follows `explore.top_rated_by`); [`FakeLibrary::hold_explore`]
//! makes a list "loading" until [`FakeLibrary::release_explore`]. "Top of the year" and the
//! full list by rating follow the core's rules ([`Ratings::audience`](super::Ratings::audience)),
//! "today" the fake's [`TODAY`] (none of its titles came out in the 12 months before it, so
//! the row is empty) until [`FakeLibrary::set_today`] moves it;
//! [`FakeLibrary::set_rated`]`(false)` makes them "not yet", as before any ratings came.
//!
//! Requests to Radarr and Sonarr, answered at once: a film's [`REQUEST_THERE`] (an Explore
//! film's) and a library film's are [`RequestOutcome::AlreadyThere`], any other film is
//! [`RequestOutcome::Added`], a show is [`RequestError::NotConfigured`] (no Sonarr set up);
//! `ArrStatus` says Radarr is connected ([`RADARR_VERSION`]) and Sonarr off. Radarr's
//! notification entry: not installed until an `ArrHookInstall` of it (then installed until
//! an `ArrHookRemove`); its preview is [`hook_preview`]; Sonarr's hook requests are
//! [`HookFailure::NotConfigured`]. A title's state there ([`FakeLibrary::arr_state`]): a
//! library film's [`TitleState::Downloaded`], [`REQUEST_THERE`]'s
//! [`TitleState::Downloading`] ([`DOWNLOADING`]), a film requested `Added` this run
//! [`TitleState::Wanted`], any other film [`TitleState::NotThere`], a show
//! [`RequestError::NotConfigured`] until the fake Sonarr is set up
//! ([`FakeLibrary::set_sonarr`]: two shows with invented seasons, [`SEASONS_PARTLY`] one,
//! `RequestSeasons` and a show's seasons with its state; `sonarr`'s comment); a test sets
//! another ([`FakeLibrary::set_arr_state`]) or
//! makes one change as the instance would, with the news the core sends
//! ([`FakeLibrary::arr_news`]). `ArrChoices`: Radarr's [`radarr_choices`]; Sonarr's
//! [`RequestError::NotConfigured`].
//!
//! Search (`search`): the library's films and show by their titles, TMDB's half from the
//! Explore catalogues, one of them a title of the library's (given as the library's entry).
//!
//! Credits, file information and arrivals (`news`): "Ten Lanterns" has a long cast
//! ([`MAX_CAST`](super::MAX_CAST)) with pictures for most ([`CastMember::profile`], small
//! generated portraits), directors and writers; the show has creators. `FileInfo` answers
//! made-up files at once: a Dolby Vision 8.1 film with HDR10+ and TrueHD Atmos, an SDR one
//! with DTS-HD MA, an HDR10 one with DTS:X, an HLG one; the episodes in SDR with E-AC-3 Atmos;
//! the file not recognised as plain H.264 ([`FakeLibrary::set_file_info`] sets another
//! answer). Arrivals as an instance's import would make them: [`FakeLibrary::arrive_film`]
//! adds an Explore film to the library and says [`LibraryEvent::Arrived`] (requested when a
//! `RequestTitle` of it was answered `Added` or `AlreadyThere` this run);
//! [`FakeLibrary::arrive_episodes`] adds the show's next episodes as one arrival.

mod explore;
mod films;
mod news;
mod search;
mod sonarr;

pub use films::{HARBOUR_SAGA, LANTERN_BAY, LOFT, loft_item};
pub use sonarr::{SEASONS_PARTLY, SONARR_VERSION};

use std::path::{Path, PathBuf};
use std::time::Duration;

use std::sync::Arc;

use super::{
    ArrApp, ArrState, Artwork, ArtworkChoice, ArtworkChoices, Awaited, CastMember, Date, Details,
    ExploreList, HookAction, HookEvent, HookFailure, HookPreview, HookState, Image,
    InstanceChoices, Item, ItemId, ItemKind, Kind, LibraryError, LibraryEvent, LibraryRequest,
    List, MAX_ITEMS, MAX_ROW, MAX_TOP_OF_YEAR, Marks, MarksLost, MatchState, NotYet, PictureId,
    PlaceId, PlaceInfo, PlaceSetting, QualityProfile, RatingSource, Ratings, Recording,
    RequestError, RequestOutcome, RootFolder, Row, SAVE_EVERY, ScanCounts, Score, Season,
    ShowEpisodes, ShowId, Sort, StoreHealth, StoreRepair, Title, TitleState, UserState, Window,
    start_at,
};
use crate::CoreEvent;
use crate::playback::fake::FakeSessions;
use crate::playback::{End, PlaybackEvent, PlaybackRequest, SessionId};

/// An item of the fake library, and what the core keeps beside it.
#[derive(Clone, Debug)]
struct Entry {
    item: Item,
    kind: Kind,
    path: PathBuf,
    /// The order the scans found them in (higher: later).
    added: u64,
    /// The order they were last played in (higher: later); 0 never.
    played: u64,
}

/// The item a session plays, and what was seen of it.
#[derive(Clone, Copy, Debug)]
struct Playing {
    session: SessionId,
    item: ItemId,
    /// The seek to the resume point hasn't landed yet: nothing is recorded until it has.
    seeking: bool,
    started: bool,
    duration: Option<Duration>,
    last_saved: Duration,
    /// Recorded once already in this session.
    saved: bool,
    watched: bool,
    /// Opened by a library `Play` (not by its path): an episode's marks are said.
    marked: bool,
}

/// An episode's season, as [`Season::number`] has it.
fn season_of(e: &Entry) -> Option<u16> {
    match &e.item.title {
        Title::Episode { season, .. } => *season,
        Title::Film { .. } | Title::Show { .. } | Title::Unknown { .. } => None,
    }
}

/// An item marked watched (its resume point goes) or not.
fn set_watched(state: &mut UserState, watched: bool) {
    state.watched = watched;
    if watched {
        state.resume = None;
    }
}

/// Items of `kind` taken out: its rows and its full list said changed.
fn removed(kind: Kind) -> Vec<CoreEvent> {
    let mut out: Vec<CoreEvent> = [Row::Resume, Row::Continue, Row::RecentlyAdded]
        .into_iter()
        .map(|row| LibraryEvent::RowChanged { row, kind }.into())
        .collect();
    out.push(LibraryEvent::ListChanged { kind }.into());
    out
}

/// A generated picture as one to choose: its own preview.
fn choice(p: u64) -> ArtworkChoice {
    ArtworkChoice {
        picture: PictureId(p),
        preview: PictureId(p),
    }
}

/// The fake library: see the module's comment.
#[derive(Clone, Debug)]
pub struct FakeLibrary {
    entries: Vec<Entry>,
    plays: u64,
    playing: Option<Playing>,
    scans: u32,
    places: Vec<PlaceInfo>,
    /// Pictures "being fetched": answered `NotYet` until released.
    held: Vec<PictureId>,
    /// The score "Top rated" is ordered by (`explore.top_rated_by`).
    top_rated_by: RatingSource,
    /// Explore lists "loading": answered so until released.
    held_lists: Vec<ExploreList>,
    /// "Today", for "Top of the year".
    today: Date,
    /// The episode the show waits for once all of it is watched
    /// ([`FakeLibrary::set_awaited`]).
    awaited: Option<Awaited>,
    /// Ratings were fetched (else "Top of the year" and the order by rating are "not yet").
    rated: bool,
    /// TMDB's half of searches held pending (`search`).
    search_held: bool,
    /// The search held, to answer when released.
    searching: Option<(super::QueryId, super::SearchQuery)>,
    /// TMDB unavailable to searches, and why.
    search_tmdb: Option<super::TmdbUnavailable>,
    /// Radarr's notification entry is installed.
    radarr_hook: bool,
    /// Titles' states on their instances set apart from the defaults (the module's comment).
    arr_states: Vec<((Kind, u64), Result<TitleState, RequestError>)>,
    /// Titles asked for through `RequestTitle` and answered `Added` or `AlreadyThere`.
    requested: Vec<(Kind, u64)>,
    /// The fake Sonarr's shows and their seasons; none while it isn't set up (`sonarr`).
    sonarr: Option<Vec<(u64, Vec<super::ArrSeason>)>>,
    /// `FileInfo` answers set apart from the made-up ones.
    file_infos: Vec<(ItemId, Result<Box<super::FileInfo>, LibraryError>)>,
    /// The collections (`films`; none until added).
    collections: Vec<films::FakeCollection>,
    /// `player.up_next` and `player.skip_intro`: what an episode's marks have
    /// ([`FakeLibrary::set_marked`]).
    marked: (bool, bool),
    /// What `CheckStore` finds ([`FakeLibrary::set_store_health`]).
    health: StoreHealth,
}

/// The title sequence of every fake episode, from its start to its end.
pub const INTRO: (Duration, Duration) = (Duration::from_secs(95), Duration::from_secs(150));
/// How long the end credits of every fake episode are.
pub const CREDITS: Duration = Duration::from_secs(40);

/// What the fake Radarr says of [`REQUEST_THERE`]: downloading.
pub const DOWNLOADING: TitleState = TitleState::Downloading {
    percent: 42,
    eta: Some(Duration::from_secs(25 * 60)),
    episodes: None,
};

/// The fake Radarr's quality profiles and root folders (`ArrChoices`).
pub fn radarr_choices() -> InstanceChoices {
    let profile = |id, name: &str| QualityProfile {
        id,
        name: name.to_string(),
    };
    InstanceChoices {
        profiles: vec![
            profile(1, "Any"),
            profile(4, "HD-1080p"),
            profile(5, "Ultra-HD"),
        ],
        folders: vec![
            RootFolder {
                path: "/movies".into(),
                free_bytes: Some(2_000_000_000_000),
            },
            RootFolder {
                path: "/movies-uhd".into(),
                free_bytes: None,
            },
        ],
    }
}

/// What the fake's preview of Radarr's notification entry says (a made-up box, the box's
/// address `.invalid`).
pub fn hook_preview(update: bool) -> HookPreview {
    HookPreview {
        app: ArrApp::Radarr,
        instance_name: "Radarr".into(),
        version: RADARR_VERSION.into(),
        name: "Tern (tern-box)".into(),
        url: "http://tern-box.invalid:8376/tern/0123456789abcdef0123456789abcdef/radarr".into(),
        events: vec![
            HookEvent::Import,
            HookEvent::Upgrade,
            HookEvent::Rename,
            HookEvent::FileDeleted,
            HookEvent::TitleDeleted,
        ],
        update,
    }
}

/// The fake's "today" unless set ([`FakeLibrary::set_today`]): none of its titles came out in
/// the 12 months before it.
pub const TODAY: Date = Date {
    year: 2026,
    month: 6,
    day: 1,
};

/// How an item ranks by rating, as the core ranks it: those with a score
/// ([`Ratings::audience`]) first, the best first, more votes first among equals.
fn rank(item: &Item) -> (bool, std::cmp::Reverse<u8>, std::cmp::Reverse<u32>) {
    let s = item.ratings().and_then(Ratings::audience);
    (
        s.is_none(),
        std::cmp::Reverse(s.map_or(0, |s| s.value)),
        std::cmp::Reverse(s.and_then(|s| s.votes).unwrap_or(0)),
    )
}

/// Whether a title came out (a show first aired) in the 12 months up to `today`, both days
/// counted: by its date; one with a year only, when that is `today`'s.
fn of_the_year(d: &Details, today: Date) -> bool {
    let since = Date {
        year: today.year.saturating_sub(1),
        ..today
    };
    match d.date {
        Some(date) => date >= since && date <= today,
        None => d.year == Some(today.year),
    }
}

/// The days since 1970-01-01 of a date (the proleptic Gregorian calendar).
fn day_number(d: Date) -> i64 {
    let (m, day) = (i64::from(d.month), i64::from(d.day));
    let y = i64::from(d.year) - i64::from(m <= 2);
    let era = y.div_euclid(400);
    let yoe = y - era * 400;
    let doy = (153 * (m + if m > 2 { -3 } else { 9 }) + 2) / 5 + day - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe - 719_468
}

/// Whether a title came out (a show first aired) in `w` up to `today`, as
/// [`Row::TopRated`] has it: by its date; one with a year only in a year's window when that
/// is `today`'s, in no shorter one; any in all time.
fn in_window(d: &Details, w: Window, today: Date) -> bool {
    let Some(days) = w.days() else {
        return true;
    };
    match d.date {
        Some(date) => {
            let (n, t) = (day_number(date), day_number(today));
            n <= t && n >= t - i64::from(days)
        }
        None => w == Window::Year && d.year == Some(today.year),
    }
}

/// A title's rank by `by`'s score: those with one first, the best, then more votes.
fn rank_by(item: &Item, by: RatingSource) -> (bool, std::cmp::Reverse<u8>, std::cmp::Reverse<u32>) {
    let s = item.ratings().and_then(|r| r.get(by));
    (
        s.is_none(),
        std::cmp::Reverse(s.map_or(0, |s| s.value)),
        std::cmp::Reverse(s.and_then(|s| s.votes).unwrap_or(0)),
    )
}

/// The fake's one show.
pub const SHOW: ShowId = ShowId(1);

/// A film Radarr has already (an Explore film not in the library): `RequestTitle` answers
/// [`RequestOutcome::AlreadyThere`].
pub const REQUEST_THERE: u64 = 910_003;
/// The fake Radarr's version, as `ArrStatus` gives it.
pub const RADARR_VERSION: &str = "5.0.0.1";
/// Its item's id in `All` of shows ([`show_item`]).
const SHOW_ITEM: u64 = 1001;
/// Its item in `All` of shows.
pub fn show_item() -> ItemId {
    ItemId(SHOW_ITEM)
}

/// A generated picture: its id, its full size as "fetched", its colour, whether it is a
/// logo (alpha).
const PICTURES: &[(u64, u32, u32, [u8; 3], bool)] = &[
    (11, 342, 513, [180, 90, 40], false),
    (12, 1280, 720, [140, 70, 30], false),
    (13, 500, 150, [250, 230, 200], true),
    (21, 342, 513, [60, 140, 80], false),
    (22, 1280, 720, [40, 110, 60], false),
    (31, 342, 513, [40, 90, 170], false),
    (32, 1280, 720, [30, 60, 130], false),
    (33, 500, 160, [220, 235, 255], true),
    (51, 342, 513, [20, 60, 90], false),
    (52, 1280, 720, [10, 40, 70], false),
    (53, 500, 200, [240, 250, 255], true),
    (54, 300, 169, [30, 80, 110], false),
    (55, 300, 169, [35, 85, 120], false),
    // Explore's films not in the library
    (61, 342, 513, [150, 40, 120], false),
    (62, 1280, 720, [110, 30, 90], false),
    // Explore's shows not in the library
    (63, 342, 513, [40, 120, 150], false),
    (64, 1280, 720, [30, 90, 110], false),
    // the cast's portraits (`news::PROFILES`)
    (71, 185, 278, [170, 120, 100], false),
    (72, 185, 278, [120, 100, 90], false),
    (73, 185, 278, [150, 130, 110], false),
    (74, 185, 278, [100, 80, 70], false),
    (75, 185, 278, [160, 110, 120], false),
    (76, 185, 278, [90, 110, 130], false),
    (77, 185, 278, [130, 140, 100], false),
    (78, 185, 278, [110, 90, 120], false),
    (79, 185, 278, [140, 100, 80], false),
    (80, 185, 278, [100, 120, 110], false),
    (81, 185, 278, [150, 140, 130], false),
    (82, 185, 278, [120, 110, 140], false),
    (83, 185, 278, [160, 150, 120], false),
    (84, 185, 278, [90, 100, 80], false),
    (85, 185, 278, [140, 120, 140], false),
    (86, 185, 278, [110, 130, 120], false),
    (87, 185, 278, [130, 100, 100], false),
    // the versions' and collections' films (`films`)
    (91, 342, 513, [120, 100, 60], false),
    (92, 1280, 720, [90, 70, 40], false),
    (93, 342, 513, [160, 60, 60], false),
    (94, 1280, 720, [120, 40, 40], false),
    (95, 342, 513, [60, 60, 160], false),
    (96, 1280, 720, [40, 40, 120], false),
    (97, 342, 513, [60, 150, 150], false),
    (98, 1280, 720, [40, 110, 110], false),
    // "The Loft Trilogy"'s poster, backdrop and logo
    (99, 342, 513, [140, 50, 90], false),
    (100, 1280, 720, [100, 30, 60], false),
    (101, 500, 180, [250, 220, 235], true),
];

fn art(poster: u64, backdrop: u64, logo: Option<u64>, still: Option<u64>) -> Option<Box<Artwork>> {
    Some(Box::new(Artwork {
        poster: Some(PictureId(poster)),
        backdrop: Some(PictureId(backdrop)),
        logo: logo.map(PictureId),
        still: still.map(PictureId),
    }))
}

fn cast(names: &[(&str, &str)]) -> Vec<CastMember> {
    names
        .iter()
        .map(|(n, c)| CastMember {
            name: n.to_string(),
            character: Some(c.to_string()),
            profile: None,
        })
        .collect()
}

/// A score on the scale of 100, with its votes.
fn score(value: u8, votes: Option<u32>) -> Option<Score> {
    Some(Score { value, votes })
}

/// The made-up ratings of the fake's titles by TMDB id: some sources missing, some under 60,
/// some 60 or over.
pub(crate) fn ratings_of(tmdb: u64) -> Ratings {
    match tmdb {
        // Ten Lanterns: every source, all fresh
        900_101 => Ratings {
            imdb: score(78, Some(48_210)),
            rt_critics: score(92, Some(61)),
            rt_audience: score(88, Some(2_500)),
        },
        // Quiet Meadow: rotten with the critics, no audience score
        900_102 => Ratings {
            imdb: score(64, Some(9_120)),
            rt_critics: score(55, Some(23)),
            rt_audience: None,
        },
        // Paper Boat: IMDb's only, and a spilled audience
        900_103 => Ratings {
            imdb: score(71, Some(15_400)),
            rt_critics: None,
            rt_audience: score(59, Some(310)),
        },
        // Harbour Lights (the show)
        900_001 => Ratings {
            imdb: score(82, Some(30_870)),
            rt_critics: score(100, Some(12)),
            rt_audience: score(61, None),
        },
        other => explore::ratings(other),
    }
}

/// A made-up title's details.
fn about(title: &str, year: u16, overview: &str, minutes: u64, genres: &[&str]) -> Details {
    Details {
        title: title.to_string(),
        year: Some(year),
        overview: Some(overview.to_string()),
        runtime: Some(Duration::from_secs(minutes * 60)),
        genres: genres.iter().map(|g| g.to_string()).collect(),
        certification: Some("12".to_string()),
        ..Details::default()
    }
}

/// The show's details, as its episodes and its item carry them.
fn show_details() -> Details {
    Details {
        cast: cast(&[
            ("Ada Brightwater", "Mara Quay"),
            ("Tom Fenwick", "Harbourmaster"),
        ]),
        creators: vec!["Lena Osk".into()],
        tmdb_id: Some(900_001),
        ratings: ratings_of(900_001),
        date: Some(Date {
            year: 2015,
            month: 3,
            day: 2,
        }),
        ..about(
            "Harbour Lights",
            2015,
            "A small port, its lighthouse and the people who keep it.",
            45,
            &["Drama"],
        )
    }
}

/// An episode's own details.
fn episode_details(e: u16) -> Details {
    let names = ["Low Tide", "The Keeper", "Fog Bank"];
    Details {
        title: names
            .get(usize::from(e.saturating_sub(1)))
            .unwrap_or(&"Episode")
            .to_string(),
        overview: Some("Made up for the fake library.".into()),
        runtime: Some(Duration::from_secs(45 * 60)),
        date: Some(Date {
            year: 2015,
            month: 3,
            day: u8::try_from(e).unwrap_or(1).saturating_mul(7),
        }),
        ..Details::default()
    }
}

impl Default for FakeLibrary {
    fn default() -> FakeLibrary {
        FakeLibrary::new()
    }
}

/// The fake's places.
pub const FILMS_PLACE: &str = "/storage/network/films";
pub const SHOWS_PLACE: &str = "/storage/network/shows";

fn film(title: &str, year: u16) -> (Title, Option<u16>) {
    (
        Title::Film {
            title: title.to_string(),
            edition: None,
            part: None,
        },
        Some(year),
    )
}

fn episode(e: u16) -> (Title, Option<u16>) {
    (
        Title::Episode {
            show: "Harbour Lights".to_string(),
            season: Some(1),
            episodes: vec![e],
            hint: None,
            aired: None,
        },
        Some(2015),
    )
}

/// A made-up file: its path below the places' folder, its title and year, its kind, its
/// resume point, whether it was watched, and when it was last played (0: never).
type Made = (
    &'static str,
    (Title, Option<u16>),
    Kind,
    Option<Duration>,
    bool,
    u64,
);

impl FakeLibrary {
    /// The made-up library: four films (one in progress, one watched), a show's three
    /// episodes (one watched, one in progress), a file not recognised.
    pub fn new() -> FakeLibrary {
        let min = |m: u64| Some(Duration::from_secs(m * 60));
        let rows: [Made; 8] = [
            (
                "films/Ten Lanterns (1999).mkv",
                film("Ten Lanterns", 1999),
                Kind::Films,
                min(40),
                false,
                3,
            ),
            (
                "films/Quiet Meadow (2004).mkv",
                film("Quiet Meadow", 2004),
                Kind::Films,
                None,
                true,
                1,
            ),
            (
                "films/Paper Boat (2009).mkv",
                film("Paper Boat", 2009),
                Kind::Films,
                None,
                false,
                0,
            ),
            (
                "films/Orbit Station 2049 (2019).mkv",
                film("Orbit Station 2049", 2019),
                Kind::Films,
                min(10),
                false,
                5,
            ),
            (
                "shows/Harbour Lights/Season 1/Harbour Lights S01E01.mkv",
                episode(1),
                Kind::Shows,
                None,
                true,
                2,
            ),
            (
                "shows/Harbour Lights/Season 1/Harbour Lights S01E02.mkv",
                episode(2),
                Kind::Shows,
                min(12),
                false,
                4,
            ),
            (
                "shows/Harbour Lights/Season 1/Harbour Lights S01E03.mkv",
                episode(3),
                Kind::Shows,
                None,
                false,
                0,
            ),
            (
                "films/[Grp] [1080p].mkv",
                (
                    Title::Unknown {
                        name: "[Grp] [1080p]".to_string(),
                    },
                    None,
                ),
                Kind::Films,
                None,
                false,
                0,
            ),
        ];
        let entries = rows
            .into_iter()
            .enumerate()
            .map(
                |(i, (rel, (title, year), kind, resume, watched, played))| Entry {
                    item: Item {
                        id: ItemId(i as u64 + 1),
                        year,
                        state: UserState {
                            resume,
                            duration: (resume.is_some() || watched)
                                .then_some(crate::playback::fake::DEFAULT_DURATION),
                            watched,
                        },
                        ..Self::matched(i, title)
                    },
                    kind,
                    path: Path::new("/storage/network").join(rel),
                    added: i as u64 + 1,
                    played,
                },
            )
            .collect();
        let place = |id: u64, root: &str, holds: Kind, files: u64| PlaceInfo {
            id: PlaceId(id),
            root: PathBuf::from(root),
            setting: PlaceSetting::Auto,
            holds: Some(holds),
            files,
        };
        FakeLibrary {
            entries,
            plays: 5,
            playing: None,
            scans: 0,
            held: Vec::new(),
            top_rated_by: RatingSource::default(),
            held_lists: Vec::new(),
            today: TODAY,
            awaited: None,
            health: StoreHealth::Sound,
            rated: true,
            search_held: false,
            searching: None,
            search_tmdb: None,
            radarr_hook: false,
            arr_states: Vec::new(),
            requested: Vec::new(),
            sonarr: None,
            file_infos: Vec::new(),
            collections: Vec::new(),
            marked: (true, true),
            places: vec![
                place(1, FILMS_PLACE, Kind::Films, 5),
                place(2, SHOWS_PLACE, Kind::Shows, 3),
            ],
        }
    }

    /// The made-up item `i` (0-based) with what TMDB said of it.
    fn matched(i: usize, title: Title) -> Item {
        let mut item = Item {
            id: ItemId(i as u64 + 1),
            title,
            year: None,
            state: UserState::default(),
            artwork: None,
            show: None,
            matched: MatchState::Matched,
            details: None,
            show_details: None,
        };
        let film = |d: Details| Some(Box::new(d));
        match i {
            0 => {
                item.artwork = art(11, 12, Some(13), None);
                item.details = film(Details {
                    cast: news::long_cast(),
                    directors: vec!["Lena Osk".into()],
                    writers: vec!["Lena Osk".into(), "Pim Arlow".into()],
                    tmdb_id: Some(900_101),
                    imdb_id: Some("tt9900101".into()),
                    ratings: ratings_of(900_101),
                    ..about(
                        "Ten Lanterns",
                        1999,
                        "A lamplighter's last winter in a town that no longer needs him.",
                        112,
                        &["Drama", "Romance"],
                    )
                });
            }
            1 => {
                item.artwork = art(21, 22, None, None);
                item.details = film(Details {
                    tmdb_id: Some(900_102),
                    ratings: ratings_of(900_102),
                    ..about(
                        "Quiet Meadow",
                        2004,
                        "Two sisters spend a summer at their grandmother's farm.",
                        98,
                        &["Family"],
                    )
                });
            }
            2 => {
                item.artwork = art(31, 32, Some(33), None);
                item.details = film(Details {
                    tmdb_id: Some(900_103),
                    ratings: ratings_of(900_103),
                    ..about(
                        "Paper Boat",
                        2009,
                        "A boy follows his paper boat down the river to the sea.",
                        87,
                        &["Adventure", "Family"],
                    )
                });
            }
            3 => item.matched = MatchState::Unmatched,
            4..=6 => {
                let e = (i - 3) as u16;
                item.show = Some(SHOW);
                item.artwork = art(51, 52, Some(53), Some(if e == 1 { 54 } else { 55 }));
                item.details = film(episode_details(e));
                item.show_details = film(show_details());
            }
            _ => item.matched = MatchState::NotAsked,
        }
        item
    }

    /// `ResetArtwork` answered: [`LibraryEvent::ArtworkReset`], each item whose artwork was
    /// chosen as it is again (the show's item too), every row and full list of each kind and
    /// every Explore list changed.
    fn reset_artwork(&mut self) -> Vec<CoreEvent> {
        let mut items: Vec<CoreEvent> = Vec::new();
        let mut show = false;
        for e in &mut self.entries {
            let i = usize::try_from(e.item.id.0.saturating_sub(1)).unwrap_or(0);
            let default = Self::matched(i, e.item.title.clone()).artwork;
            if e.item.artwork != default {
                e.item.artwork = default;
                show |= e.kind == Kind::Shows;
                items.push(
                    LibraryEvent::ItemChanged {
                        item: e.item.clone(),
                    }
                    .into(),
                );
            }
        }
        if show && self.has_show() {
            items.push(LibraryEvent::ItemChanged { item: self.show() }.into());
        }
        let films = self
            .of_kind(Kind::Films)
            .filter(|e| e.item.matched == MatchState::Matched)
            .count();
        let titles = films + usize::from(self.has_show());
        let mut out: Vec<CoreEvent> = vec![
            LibraryEvent::ArtworkReset {
                titles: u32::try_from(titles).unwrap_or(u32::MAX),
                pictures: 0,
            }
            .into(),
        ];
        out.append(&mut items);
        for kind in [Kind::Films, Kind::Shows] {
            out.extend(removed(kind));
            out.extend(
                Row::ALL
                    .into_iter()
                    .filter(|r| matches!(r, Row::TopOfYear | Row::TopRated(_)))
                    .map(|row| LibraryEvent::RowChanged { row, kind }.into()),
            );
        }
        out.extend(
            ExploreList::ALL
                .into_iter()
                .map(|list| LibraryEvent::ExploreChanged { list, error: None }.into()),
        );
        out
    }

    /// The show as one item (`All` of shows).
    pub fn show(&self) -> Item {
        let episodes = self.of_kind(Kind::Shows).count();
        let mut seasons: Vec<Option<u16>> = self.of_kind(Kind::Shows).map(season_of).collect();
        seasons.dedup();
        // the show's poster and backdrop are its episodes' (a choice is made for them all)
        let mut artwork = art(51, 52, Some(53), None);
        if let (Some(a), Some(e)) = (
            artwork.as_mut(),
            self.of_kind(Kind::Shows)
                .find_map(|e| e.item.artwork.as_ref()),
        ) {
            a.poster = e.poster;
            a.backdrop = e.backdrop;
        }
        Item {
            id: show_item(),
            title: Title::Show {
                name: "Harbour Lights".into(),
                episodes: u32::try_from(episodes).unwrap_or(0),
                seasons: u16::try_from(seasons.len()).unwrap_or(0),
            },
            year: Some(2015),
            state: UserState::default(),
            artwork,
            show: Some(SHOW),
            matched: MatchState::Matched,
            details: Some(Box::new(show_details())),
            show_details: None,
        }
    }

    /// The show's next episode: the one in progress, else the first not watched, else the
    /// first.
    fn next_episode(&self) -> Option<ItemId> {
        let eps: Vec<&Entry> = self.of_kind(Kind::Shows).collect();
        eps.iter()
            .filter(|e| e.item.state.resume.is_some() && !e.item.state.watched)
            .max_by_key(|e| e.played)
            .or_else(|| eps.iter().find(|e| !e.item.state.watched))
            .or_else(|| eps.first())
            .map(|e| e.item.id)
    }

    /// The episode after `e` in the show's order: the season's next, else the next season's
    /// first.
    fn following(&self, e: &Entry) -> Option<Item> {
        let numbered = |e: &Entry| match &e.item.title {
            Title::Episode {
                season: Some(s),
                episodes,
                ..
            } => Some((*s, *episodes.first()?, *episodes.last()?)),
            Title::Episode { .. }
            | Title::Film { .. }
            | Title::Show { .. }
            | Title::Unknown { .. } => None,
        };
        let (season, _, last) = numbered(e)?;
        let at = |s: u16, n: u16| {
            self.of_kind(Kind::Shows)
                .find(|e| numbered(e).is_some_and(|(season, first, _)| (season, first) == (s, n)))
        };
        at(season, last.checked_add(1)?)
            .or_else(|| at(season.checked_add(1)?, 1))
            .map(|e| self.film_item(e))
    }

    /// The marks of the episode whose session `e` says is open (its `Media`), as the core
    /// says them; none for a film or a file opened by its path.
    pub fn marks(&self, e: &PlaybackEvent) -> Option<CoreEvent> {
        let PlaybackEvent::Media { session, media } = e else {
            return None;
        };
        let p = self.playing.filter(|p| p.session == *session && p.marked)?;
        let entry = self.entry(p.item).filter(|e| e.kind == Kind::Shows)?;
        let (up_next, skip_intro) = self.marked;
        let marks = Marks {
            intro: skip_intro.then_some(INTRO),
            credits: media.duration.map(|d| d.saturating_sub(CREDITS)),
            next: self.following(entry).filter(|_| up_next),
        };
        Some(
            LibraryEvent::Marks {
                session: *session,
                marks: Box::new(marks),
            }
            .into(),
        )
    }

    /// `player.up_next` and `player.skip_intro`, from the next file on: off, the marks have
    /// no next episode, or no intro.
    pub fn set_marked(&mut self, up_next: bool, skip_intro: bool) {
        self.marked = (up_next, skip_intro);
    }

    /// "Today", for "Top of the year" (the core's is its clock).
    pub fn set_today(&mut self, today: Date) {
        self.today = today;
    }

    /// The episode the show waits for, once its episodes are all watched: Continue then has
    /// the one watched last, saying so ([`Details::awaited`]).
    pub fn set_awaited(&mut self, awaited: Option<Awaited>) {
        self.awaited = awaited;
    }

    /// What a check of the database finds from now on (sound at first; a repair makes it so).
    pub fn set_store_health(&mut self, health: StoreHealth) {
        self.health = health;
    }

    /// `RepairStore` answered as the core does, the program's restart between the two left
    /// out: [`LibraryEvent::StoreRepairing`], then [`LibraryEvent::StoreRepaired`].
    fn repair_store(&mut self) -> Vec<CoreEvent> {
        let repair = match std::mem::replace(&mut self.health, StoreHealth::Sound) {
            StoreHealth::Sound => StoreRepair::default(),
            StoreHealth::Damaged { marks } => StoreRepair {
                refetched: 41,
                marks_lost: MarksLost::Files(if marks { 0 } else { 2 }),
            },
        };
        vec![
            LibraryEvent::StoreRepairing.into(),
            LibraryEvent::StoreRepaired {
                repair: Some(repair),
            }
            .into(),
        ]
    }

    /// Whether ratings were fetched: if not (as with no MDBList key), "Top of the year" and
    /// the order by rating answer [`NotYet::Ratings`], as the core's do.
    pub fn set_rated(&mut self, rated: bool) {
        self.rated = rated;
    }

    /// A picture answers `NotYet` until [`FakeLibrary::release_picture`].
    pub fn hold_picture(&mut self, p: PictureId) {
        self.held.push(p);
    }

    /// A held picture is there: the event the core sends.
    pub fn release_picture(&mut self, p: PictureId) -> Vec<CoreEvent> {
        self.held.retain(|h| *h != p);
        vec![LibraryEvent::PictureReady { picture: p }.into()]
    }

    /// The generated picture `p` decoded to fit `max_w` by `max_h` (0: no limit), as the core
    /// answers it: premultiplied RGBA.
    pub fn picture(&self, p: PictureId, max_w: u16, max_h: u16) -> Result<Image, LibraryError> {
        if self.held.contains(&p) {
            return Err(LibraryError::NotYet(NotYet::Picture));
        }
        let &(_, w, h, rgb, logo) = PICTURES
            .iter()
            .find(|(id, ..)| *id == p.0)
            .ok_or(LibraryError::NoPicture)?;
        let (width, height) = fit(w, h, u32::from(max_w), u32::from(max_h));
        let mut rgba = Vec::with_capacity(width as usize * height as usize * 4);
        for y in 0..height {
            for x in 0..width {
                // a gradient top to bottom; a logo: opaque bars on clear
                let shade = 155 + 100 * (height - y) / height.max(1);
                let a: u32 = if logo {
                    if (x * 8 / width.max(1)) % 2 == 0 {
                        255
                    } else {
                        0
                    }
                } else {
                    255
                };
                for c in rgb {
                    let v = u32::from(c) * shade / 255;
                    rgba.push(u8::try_from(v * a / 255).unwrap_or(255));
                }
                rgba.push(u8::try_from(a).unwrap_or(255));
            }
        }
        Ok(Image {
            width,
            height,
            rgba: Arc::new(rgba),
        })
    }

    /// Every item, in the order they were found.
    pub fn items(&self) -> Vec<Item> {
        self.entries.iter().map(|e| e.item.clone()).collect()
    }

    /// The item `id`, as the library has it now (the show's too).
    pub fn item(&self, id: ItemId) -> Option<Item> {
        if id == show_item() {
            return self.has_show().then(|| self.show());
        }
        if let Some(c) = self.shown_collection(id) {
            return Some(self.collection_item(c, true));
        }
        self.entry(id).map(|e| self.film_item(e))
    }

    /// The file an item plays (what the fake player is given).
    pub fn path(&self, id: ItemId) -> Option<PathBuf> {
        self.entry(id).map(|e| e.path.clone())
    }

    /// Scans answered so far.
    pub fn scans(&self) -> u32 {
        self.scans
    }

    fn entry(&self, id: ItemId) -> Option<&Entry> {
        self.entries.iter().find(|e| e.item.id == id)
    }

    fn entry_mut(&mut self, id: ItemId) -> Option<&mut Entry> {
        self.entries.iter_mut().find(|e| e.item.id == id)
    }

    fn of_kind(&self, kind: Kind) -> impl Iterator<Item = &Entry> {
        self.entries.iter().filter(move |e| e.kind == kind)
    }

    /// The show has an episode left (else it is gone, as the core's is).
    fn has_show(&self) -> bool {
        self.of_kind(Kind::Shows).next().is_some()
    }

    /// The show's episodes of `season` (as [`Season::number`] has it), if `show` is the show.
    fn season_ids(&self, show: ShowId, season: Option<u16>) -> Vec<ItemId> {
        if show != SHOW {
            return Vec::new();
        }
        self.of_kind(Kind::Shows)
            .filter(|e| season_of(e) == season)
            .map(|e| e.item.id)
            .collect()
    }

    /// Episodes of the show marked by `mark`: each as it is then, then the show's item, its
    /// resume row and its episodes said changed, as the core says them.
    fn show_marked(&mut self, ids: &[ItemId], mark: impl Fn(&mut UserState)) -> Vec<CoreEvent> {
        let mut out: Vec<CoreEvent> = Vec::new();
        for e in self.entries.iter_mut().filter(|e| ids.contains(&e.item.id)) {
            mark(&mut e.item.state);
            let item = e.item.clone();
            out.push(LibraryEvent::Item { item }.into());
        }
        out.push(LibraryEvent::ItemChanged { item: self.show() }.into());
        out.push(
            LibraryEvent::RowChanged {
                row: Row::Resume,
                kind: Kind::Shows,
            }
            .into(),
        );
        out.push(LibraryEvent::EpisodesChanged { show: SHOW }.into());
        out
    }

    fn row(&self, row: Row, kind: Kind, limit: u16) -> Result<Vec<Item>, LibraryError> {
        let limit = usize::from(limit.min(MAX_ROW));
        let in_progress = |e: &&Entry| e.item.state.resume.is_some() && !e.item.state.watched;
        let picked: Vec<&Entry> = match (row, kind) {
            // films have no "next": theirs is the films in progress
            (Row::Resume, _) | (Row::Continue, Kind::Films) => {
                let mut v: Vec<&Entry> = self.of_kind(kind).filter(in_progress).collect();
                v.sort_by_key(|a| std::cmp::Reverse(a.played));
                v
            }
            // one per show, as the core: its file added last
            (Row::RecentlyAdded, Kind::Shows) => {
                let mut v: Vec<&Entry> = self.of_kind(kind).collect();
                v.sort_by_key(|a| std::cmp::Reverse(a.added));
                let mut seen = Vec::new();
                v.retain(|e| match e.item.show {
                    Some(show) if seen.contains(&show) => false,
                    Some(show) => {
                        seen.push(show);
                        true
                    }
                    None => true,
                });
                v
            }
            (Row::RecentlyAdded, Kind::Films) => {
                let mut v: Vec<&Entry> = self.of_kind(kind).collect();
                v.sort_by_key(|a| std::cmp::Reverse(a.added));
                v
            }
            (Row::TopOfYear | Row::TopRated(_), _) if !self.rated => {
                return Err(LibraryError::NotYet(NotYet::Ratings));
            }
            // as the year's best, in the window and by the setting's score
            (Row::TopRated(w), Kind::Shows) => {
                let show = self.show();
                let top = !rank_by(&show, self.top_rated_by).0
                    && show
                        .details
                        .as_deref()
                        .is_some_and(|d| in_window(d, w, self.today));
                return Ok(if top && limit > 0 {
                    vec![show]
                } else {
                    Vec::new()
                });
            }
            (Row::TopRated(w), Kind::Films) => {
                let by = self.top_rated_by;
                let mut v: Vec<&Entry> = self
                    .of_kind(kind)
                    .filter(|e| {
                        e.item.kind() == ItemKind::Film
                            && e.item.matched == MatchState::Matched
                            && !rank_by(&e.item, by).0
                            && e.item
                                .details
                                .as_deref()
                                .is_some_and(|d| in_window(d, w, self.today))
                    })
                    .collect();
                v.sort_by_key(|e| {
                    (
                        rank_by(&e.item, by),
                        e.item.details.as_ref().map(|d| d.title.to_lowercase()),
                    )
                });
                v.truncate(usize::from(MAX_TOP_OF_YEAR));
                v
            }
            // the show as one item, when it is of the year and rated
            (Row::TopOfYear, Kind::Shows) => {
                let show = self.show();
                let top = show.ratings().and_then(Ratings::audience).is_some()
                    && show
                        .details
                        .as_deref()
                        .is_some_and(|d| of_the_year(d, self.today));
                return Ok(if top && limit > 0 {
                    vec![show]
                } else {
                    Vec::new()
                });
            }
            // the matched films of the year with a score, the best first, then by title
            (Row::TopOfYear, Kind::Films) => {
                let mut v: Vec<&Entry> = self
                    .of_kind(kind)
                    .filter(|e| {
                        e.item.kind() == ItemKind::Film
                            && e.item.matched == MatchState::Matched
                            && !rank(&e.item).0
                            && e.item
                                .details
                                .as_deref()
                                .is_some_and(|d| of_the_year(d, self.today))
                    })
                    .collect();
                v.sort_by_key(|e| {
                    (
                        rank(&e.item),
                        e.item.details.as_ref().map(|d| d.title.to_lowercase()),
                    )
                });
                v.truncate(usize::from(MAX_TOP_OF_YEAR));
                v
            }
            // one per show played, the last played first: its episode in progress or only
            // begun, else the next after the one watched (episodes in the order of their ids)
            (Row::Continue, Kind::Shows) => {
                let mut played: Vec<&Entry> = self.of_kind(kind).filter(|e| e.played > 0).collect();
                played.sort_by_key(|a| std::cmp::Reverse(a.played));
                let mut seen = Vec::new();
                let mut v = Vec::new();
                for last in played {
                    let Some(show) = last.item.show else {
                        if !last.item.state.watched {
                            v.push(last);
                        }
                        continue;
                    };
                    if seen.contains(&show) {
                        continue;
                    }
                    seen.push(show);
                    if !last.item.state.watched {
                        v.push(last);
                        continue;
                    }
                    let mut episodes: Vec<&Entry> = self
                        .of_kind(kind)
                        .filter(|e| e.item.show == Some(show))
                        .collect();
                    episodes.sort_by_key(|e| e.item.id.0);
                    if let Some(next) = episodes
                        .into_iter()
                        .find(|e| e.item.id.0 > last.item.id.0 && !e.item.state.watched)
                    {
                        v.push(next);
                    } else if self.awaited.is_some() {
                        v.push(last);
                    }
                }
                v
            }
        };
        let mut items = match (row, kind) {
            (Row::Resume | Row::Continue, Kind::Films) => self.films_in_progress(picked),
            (_, Kind::Films) => self.shelf(picked, false),
            (Row::Continue, Kind::Shows) => picked
                .into_iter()
                .map(|e| {
                    let mut item = e.item.clone();
                    // a watched one stands there for the episode waited for
                    if item.state.watched
                        && let Some(d) = item.show_details.as_deref_mut()
                    {
                        d.awaited = self.awaited.clone().map(Box::new);
                    }
                    item
                })
                .collect(),
            (_, Kind::Shows) => picked.into_iter().map(|e| e.item.clone()).collect(),
        };
        items.truncate(limit);
        Ok(items)
    }

    fn list(&self, kind: Kind, sort: Sort) -> Result<List, LibraryError> {
        if sort == Sort::Rating && !self.rated {
            return Err(LibraryError::NotYet(NotYet::Ratings));
        }
        if kind == Kind::Shows {
            return match sort {
                Sort::Title | Sort::Year | Sort::DateAdded | Sort::Rating | Sort::Runtime => {
                    Ok(List {
                        items: self.item(show_item()).into_iter().collect(),
                        truncated: false,
                    })
                }
            };
        }
        let mut picked: Vec<&Entry> = self.of_kind(kind).collect();
        let title = |e: &Entry| match &e.item.title {
            Title::Film { title, .. } => title.to_lowercase(),
            Title::Episode { show, .. } => show.to_lowercase(),
            Title::Show { name, .. } | Title::Unknown { name } => name.to_lowercase(),
        };
        let number = |e: &Entry| match &e.item.title {
            Title::Episode {
                season, episodes, ..
            } => (*season, episodes.first().copied()),
            Title::Film { .. } | Title::Show { .. } | Title::Unknown { .. } => (None, None),
        };
        let runtime = |e: &Entry| {
            e.item
                .details
                .as_ref()
                .and_then(|d| d.runtime)
                .map(std::cmp::Reverse)
        };
        match sort {
            Sort::Title => picked.sort_by(|a, b| {
                (title(a), a.item.year, number(a)).cmp(&(title(b), b.item.year, number(b)))
            }),
            Sort::Year => picked.sort_by(|a, b| {
                (
                    a.item.year.is_none(),
                    std::cmp::Reverse(a.item.year),
                    title(a),
                    number(a),
                )
                    .cmp(&(
                        b.item.year.is_none(),
                        std::cmp::Reverse(b.item.year),
                        title(b),
                        number(b),
                    ))
            }),
            Sort::DateAdded => picked.sort_by_key(|a| std::cmp::Reverse(a.added)),
            // the best rated first, those without a score last, then by title
            Sort::Rating => picked.sort_by(|a, b| {
                (rank(&a.item), title(a), number(a)).cmp(&(rank(&b.item), title(b), number(b)))
            }),
            // the longest first, those without a runtime last
            Sort::Runtime => picked.sort_by(|a, b| {
                (runtime(a).is_none(), runtime(a), title(a)).cmp(&(
                    runtime(b).is_none(),
                    runtime(b),
                    title(b),
                ))
            }),
        }
        let mut items = self.shelf(picked, sort == Sort::Title);
        let truncated = items.len() > MAX_ITEMS;
        items.truncate(MAX_ITEMS);
        Ok(List { truncated, items })
    }

    /// A UI's request, answered as the core answers it; a `Play` gives `sessions` its open.
    pub fn request(&mut self, r: &LibraryRequest, sessions: &mut FakeSessions) -> Vec<CoreEvent> {
        let refused = |refusal| {
            vec![
                LibraryEvent::Refused {
                    request: r.clone(),
                    refusal,
                }
                .into(),
            ]
        };
        match r {
            LibraryRequest::Row {
                id,
                row,
                kind,
                limit,
            } => vec![
                LibraryEvent::Row {
                    id: *id,
                    row: *row,
                    kind: *kind,
                    items: self.row(*row, *kind, *limit),
                }
                .into(),
            ],
            LibraryRequest::All { id, kind, sort } => vec![
                LibraryEvent::All {
                    id: *id,
                    kind: *kind,
                    sort: *sort,
                    list: self.list(*kind, *sort),
                }
                .into(),
            ],
            LibraryRequest::Play { session, item } => {
                let item = &if *item == show_item() {
                    self.next_episode().unwrap_or(*item)
                } else if let Some(c) = self.shown_collection(*item) {
                    self.collection_pick(c).unwrap_or(*item)
                } else {
                    *item
                };
                let Some(e) = self.entry(*item) else {
                    return refused(LibraryError::NoSuchItem);
                };
                let (path, resume) = (e.path.clone(), e.item.state.resume);
                let playing = LibraryEvent::Playing {
                    session: *session,
                    item: self.film_item(e),
                };
                let open = PlaybackRequest::Open {
                    session: *session,
                    path,
                };
                let before = sessions.progress().map(|p| p.position);
                let mut out = sessions.request(&open);
                if let [PlaybackEvent::Refused { refusal, .. }] = out.as_slice() {
                    return refused(LibraryError::Playback(*refusal));
                }
                // the file it replaces recorded where it was, before the new one is followed
                let recorded = self.played(&out, before, None);
                let start = resume.map(start_at).filter(|s| !s.is_zero());
                if let Some(start) = start {
                    let millis = i64::try_from(start.as_millis()).unwrap_or(i64::MAX);
                    out.extend(sessions.request(&PlaybackRequest::SeekBy {
                        session: *session,
                        millis,
                    }));
                }
                self.begin(*session, *item, start.is_some(), true);
                let mut out: Vec<CoreEvent> = out.into_iter().map(CoreEvent::from).collect();
                // the item that plays, just before its session's `Opening` (after the end of
                // the session it replaces)
                let opening = CoreEvent::from(PlaybackEvent::Opening { session: *session });
                let at = out.iter().position(|e| *e == opening).unwrap_or(0);
                out.insert(at, playing.into());
                out.extend(recorded);
                out
            }
            // the show's: every episode of it at once
            LibraryRequest::SetWatched { item, watched } if *item == show_item() => {
                let ids: Vec<ItemId> = self.of_kind(Kind::Shows).map(|e| e.item.id).collect();
                if ids.is_empty() {
                    return refused(LibraryError::NoSuchItem);
                }
                // not watched: it starts over, with nothing to continue
                if !*watched {
                    let marked = |e: &&mut Entry| ids.contains(&e.item.id);
                    self.entries
                        .iter_mut()
                        .filter(marked)
                        .for_each(|e| e.played = 0);
                }
                self.show_marked(&ids, |s| set_watched(s, *watched))
            }
            LibraryRequest::ClearResume { item } if *item == show_item() => {
                let ids: Vec<ItemId> = self.of_kind(Kind::Shows).map(|e| e.item.id).collect();
                if ids.is_empty() {
                    return refused(LibraryError::NoSuchItem);
                }
                self.show_marked(&ids, |s| s.resume = None)
            }
            LibraryRequest::SetWatched { item, watched } => {
                let Some(e) = self.entry_mut(*item) else {
                    return refused(LibraryError::NoSuchItem);
                };
                set_watched(&mut e.item.state, *watched);
                let kind = e.kind;
                vec![
                    LibraryEvent::Item {
                        item: e.item.clone(),
                    }
                    .into(),
                    LibraryEvent::RowChanged {
                        row: Row::Resume,
                        kind,
                    }
                    .into(),
                ]
            }
            LibraryRequest::Artwork { item } if *item == show_item() => {
                let choices = if self.has_show() {
                    Ok(ArtworkChoices {
                        posters: [11, 21, 31].map(choice).to_vec(),
                        backdrops: [12, 22, 32].map(choice).to_vec(),
                    })
                } else {
                    Err(LibraryError::NoSuchItem)
                };
                vec![
                    LibraryEvent::Artwork {
                        item: *item,
                        choices,
                    }
                    .into(),
                ]
            }
            LibraryRequest::Artwork { item } => {
                let choices = match self.entry_mut(*item) {
                    None => Err(LibraryError::NoSuchItem),
                    Some(e) if e.item.artwork.is_none() => {
                        Err(LibraryError::NotYet(NotYet::Details))
                    }
                    Some(_) => Ok(ArtworkChoices {
                        posters: [11, 21, 31].map(choice).to_vec(),
                        backdrops: [12, 22, 32].map(choice).to_vec(),
                    }),
                };
                vec![
                    LibraryEvent::Artwork {
                        item: *item,
                        choices,
                    }
                    .into(),
                ]
            }
            LibraryRequest::SetArtwork {
                item,
                poster,
                backdrop,
            } => {
                let known = |p: &Option<PictureId>, of: &[u64]| p.is_none_or(|p| of.contains(&p.0));
                if !known(poster, &[11, 21, 31]) || !known(backdrop, &[12, 22, 32]) {
                    return refused(LibraryError::NoPicture);
                }
                // the show's (an episode's is its show's): every episode of it, then the
                // show's item, as the core says it
                let of_show = self.entry(*item).is_some_and(|e| e.kind == Kind::Shows);
                if *item == show_item() || of_show {
                    if !self.has_show() {
                        return refused(LibraryError::NoSuchItem);
                    }
                    let mut out: Vec<CoreEvent> = Vec::new();
                    for e in self.entries.iter_mut().filter(|e| e.kind == Kind::Shows) {
                        let mut art = e.item.artwork.take().unwrap_or_default();
                        art.poster = poster.or(art.poster);
                        art.backdrop = backdrop.or(art.backdrop);
                        e.item.artwork = Some(art);
                        out.push(
                            LibraryEvent::ItemChanged {
                                item: e.item.clone(),
                            }
                            .into(),
                        );
                    }
                    out.push(LibraryEvent::ItemChanged { item: self.show() }.into());
                    return out;
                }
                let Some(e) = self.entry_mut(*item) else {
                    return refused(LibraryError::NoSuchItem);
                };
                let mut art = e.item.artwork.take().unwrap_or_default();
                art.poster = poster.or(art.poster);
                art.backdrop = backdrop.or(art.backdrop);
                e.item.artwork = Some(art);
                vec![
                    LibraryEvent::ItemChanged {
                        item: e.item.clone(),
                    }
                    .into(),
                ]
            }
            // every item's artwork back to its default at once (the core fetches it again,
            // its items changed as each title comes), then every row and list changed
            LibraryRequest::ResetArtwork => self.reset_artwork(),
            LibraryRequest::CheckStore => vec![
                LibraryEvent::StoreChecked {
                    health: self.health,
                }
                .into(),
            ],
            LibraryRequest::RepairStore => self.repair_store(),
            LibraryRequest::Remove { item } if *item == show_item() => {
                if !self.has_show() {
                    return refused(LibraryError::NoSuchItem);
                }
                self.entries.retain(|e| e.kind != Kind::Shows);
                removed(Kind::Shows)
            }
            LibraryRequest::Remove { item } => {
                let Some(kind) = self.entry_mut(*item).map(|e| e.kind) else {
                    return refused(LibraryError::NoSuchItem);
                };
                self.entries.retain(|e| e.item.id != *item);
                removed(kind)
            }
            LibraryRequest::SetSeasonWatched {
                show,
                season,
                watched,
            } => {
                let ids = self.season_ids(*show, *season);
                if ids.is_empty() {
                    return refused(LibraryError::NoSuchItem);
                }
                self.show_marked(&ids, |s| set_watched(s, *watched))
            }
            LibraryRequest::RemoveSeason { show, season } => {
                let ids = self.season_ids(*show, *season);
                if ids.is_empty() {
                    return refused(LibraryError::NoSuchItem);
                }
                self.entries.retain(|e| !ids.contains(&e.item.id));
                let mut out = removed(Kind::Shows);
                out.push(LibraryEvent::EpisodesChanged { show: *show }.into());
                out
            }
            LibraryRequest::ClearResume { item } => {
                let Some(e) = self.entry_mut(*item) else {
                    return refused(LibraryError::NoSuchItem);
                };
                e.item.state.resume = None;
                let kind = e.kind;
                vec![
                    LibraryEvent::Item {
                        item: e.item.clone(),
                    }
                    .into(),
                    LibraryEvent::RowChanged {
                        row: Row::Resume,
                        kind,
                    }
                    .into(),
                ]
            }
            LibraryRequest::Scan => {
                self.scans += 1;
                let files = self.entries.len() as u64;
                let counts = ScanCounts {
                    places: 2,
                    places_done: 0,
                    ..ScanCounts::default()
                };
                let done = ScanCounts {
                    places: 2,
                    places_done: 2,
                    folders: 6,
                    files,
                    ..ScanCounts::default()
                };
                vec![
                    LibraryEvent::Scanning { counts }.into(),
                    LibraryEvent::Scanned { counts: done }.into(),
                ]
            }
            LibraryRequest::Places { id } => vec![
                LibraryEvent::Places {
                    id: *id,
                    places: Ok(self.places.clone()),
                }
                .into(),
            ],
            LibraryRequest::SetPlace { place, setting } => {
                let Some(p) = self.places.iter_mut().find(|p| p.id == *place) else {
                    return refused(LibraryError::NoSuchItem);
                };
                p.setting = *setting;
                vec![LibraryEvent::Place { place: p.clone() }.into()]
            }
            LibraryRequest::Picture {
                id,
                picture,
                max_width,
                max_height,
            } => vec![
                LibraryEvent::Picture {
                    id: *id,
                    picture: *picture,
                    image: self.picture(*picture, *max_width, *max_height),
                }
                .into(),
            ],
            LibraryRequest::Episodes { id, show } => {
                let episodes = if *show == SHOW && self.has_show() {
                    let mut seasons: Vec<Season> = Vec::new();
                    for e in self.of_kind(Kind::Shows) {
                        let number = season_of(e);
                        if seasons.last().is_none_or(|s| s.number != number) {
                            let first = number == Some(1);
                            seasons.push(Season {
                                number,
                                name: first.then(|| "Season 1".into()),
                                poster: first.then_some(PictureId(51)),
                                episodes: Vec::new(),
                            });
                        }
                        if let Some(s) = seasons.last_mut() {
                            s.episodes.push(e.item.clone());
                        }
                    }
                    Ok(Box::new(ShowEpisodes {
                        item: self.show(),
                        seasons,
                    }))
                } else {
                    Err(LibraryError::NoSuchItem)
                };
                vec![
                    LibraryEvent::Episodes {
                        id: *id,
                        show: *show,
                        episodes,
                    }
                    .into(),
                ]
            }
            LibraryRequest::Details { id, item } => vec![
                LibraryEvent::Details {
                    id: *id,
                    item: *item,
                    details: self.item(*item).ok_or(LibraryError::NoSuchItem),
                }
                .into(),
            ],
            LibraryRequest::FileInfo { id, item } => vec![
                LibraryEvent::FileInfo {
                    id: *id,
                    item: *item,
                    info: self.file_info(*item),
                }
                .into(),
            ],
            LibraryRequest::Explore { id, list } => vec![self.explore(*id, *list).into()],
            LibraryRequest::Search { id, query } => self.search(*id, query),
            LibraryRequest::ExploreDetails { id, kind, tmdb_id } => {
                vec![self.explore_details(*id, *kind, *tmdb_id).into()]
            }
            LibraryRequest::RequestTitle { id, kind, tmdb_id } => {
                let in_library = self.entries.iter().any(|e| {
                    e.kind == *kind
                        && e.item
                            .details
                            .as_ref()
                            .is_some_and(|d| d.tmdb_id == Some(*tmdb_id))
                });
                let result = match kind {
                    Kind::Shows => self.request_show(*tmdb_id, None),
                    Kind::Films if in_library || *tmdb_id == REQUEST_THERE => {
                        Ok(RequestOutcome::AlreadyThere)
                    }
                    Kind::Films => Ok(RequestOutcome::Added),
                };
                if result == Ok(RequestOutcome::Added) && *kind == Kind::Films {
                    self.set_arr_state(*kind, *tmdb_id, Ok(TitleState::Wanted));
                }
                if result.is_ok() && !self.requested.contains(&(*kind, *tmdb_id)) {
                    self.requested.push((*kind, *tmdb_id));
                }
                vec![
                    LibraryEvent::TitleRequested {
                        id: *id,
                        kind: *kind,
                        tmdb_id: *tmdb_id,
                        result,
                    }
                    .into(),
                ]
            }
            LibraryRequest::RequestSeasons {
                id,
                tmdb_id,
                seasons,
            } => vec![
                LibraryEvent::TitleRequested {
                    id: *id,
                    kind: Kind::Shows,
                    tmdb_id: *tmdb_id,
                    result: self.request_show(*tmdb_id, Some(seasons)),
                }
                .into(),
            ],
            LibraryRequest::ArrStatus { id } => vec![
                LibraryEvent::ArrStatus {
                    id: *id,
                    radarr: ArrState::Connected {
                        version: RADARR_VERSION.into(),
                    },
                    sonarr: if self.sonarr_on() {
                        ArrState::Connected {
                            version: SONARR_VERSION.into(),
                        }
                    } else {
                        ArrState::Off
                    },
                    radarr_hook: Some(if self.radarr_hook {
                        HookState::Installed
                    } else {
                        HookState::NotInstalled
                    }),
                    sonarr_hook: self.sonarr_on().then_some(HookState::NotInstalled),
                }
                .into(),
            ],
            LibraryRequest::ArrHookPreview { id, app } => vec![
                LibraryEvent::ArrHookPreview {
                    id: *id,
                    app: *app,
                    result: match app {
                        ArrApp::Radarr => Ok(hook_preview(self.radarr_hook)),
                        ArrApp::Sonarr => Err(HookFailure::NotConfigured),
                    },
                }
                .into(),
            ],
            LibraryRequest::ArrHookInstall { id, app } => {
                let result = match app {
                    ArrApp::Radarr => {
                        self.radarr_hook = true;
                        Ok(())
                    }
                    ArrApp::Sonarr => Err(HookFailure::NotConfigured),
                };
                vec![
                    LibraryEvent::ArrHookDone {
                        id: *id,
                        app: *app,
                        action: HookAction::Install,
                        result,
                    }
                    .into(),
                ]
            }
            LibraryRequest::ArrTitleState { id, kind, tmdb_id } => {
                let state = self.arr_state(*kind, *tmdb_id);
                let seasons = if state.is_ok() {
                    self.arr_seasons(*kind, *tmdb_id)
                } else {
                    Vec::new()
                };
                vec![
                    LibraryEvent::ArrTitleState {
                        id: *id,
                        kind: *kind,
                        tmdb_id: *tmdb_id,
                        state,
                        seasons,
                    }
                    .into(),
                ]
            }
            LibraryRequest::ArrChoices { id, app } => vec![
                LibraryEvent::ArrChoices {
                    id: *id,
                    app: *app,
                    choices: match app {
                        ArrApp::Radarr => Ok(radarr_choices()),
                        ArrApp::Sonarr => Err(RequestError::NotConfigured),
                    },
                }
                .into(),
            ],
            LibraryRequest::ArrHookRemove { id, app } => {
                let result = match app {
                    ArrApp::Radarr if self.radarr_hook => {
                        self.radarr_hook = false;
                        Ok(())
                    }
                    ArrApp::Radarr => Err(HookFailure::NotInstalled),
                    ArrApp::Sonarr => Err(HookFailure::NotConfigured),
                };
                vec![
                    LibraryEvent::ArrHookDone {
                        id: *id,
                        app: *app,
                        action: HookAction::Remove,
                        result,
                    }
                    .into(),
                ]
            }
        }
    }

    /// A title's state on its instance, as `ArrTitleState` answers it (the module's
    /// comment).
    pub fn arr_state(&self, kind: Kind, tmdb_id: u64) -> Result<TitleState, RequestError> {
        if let Some((_, s)) = self.arr_states.iter().find(|(k, _)| *k == (kind, tmdb_id)) {
            return s.clone();
        }
        let in_library = self.entries.iter().any(|e| {
            e.kind == kind
                && e.item
                    .details
                    .as_ref()
                    .is_some_and(|d| d.tmdb_id == Some(tmdb_id))
        });
        match kind {
            Kind::Shows => self.show_state(tmdb_id),
            Kind::Films if in_library => Ok(TitleState::Downloaded { episodes: None }),
            Kind::Films if tmdb_id == REQUEST_THERE => Ok(DOWNLOADING),
            Kind::Films => Ok(TitleState::NotThere),
        }
    }

    /// The state `ArrTitleState` answers for a title from now on, said by no news.
    pub fn set_arr_state(
        &mut self,
        kind: Kind,
        tmdb_id: u64,
        state: Result<TitleState, RequestError>,
    ) {
        self.arr_states.retain(|(k, _)| *k != (kind, tmdb_id));
        self.arr_states.push(((kind, tmdb_id), state));
    }

    /// A title's state changed on its instance, as the core tells it: `NotThere` (taken out)
    /// is [`LibraryEvent::ArrTitleGone`], any other [`LibraryEvent::ArrTitleChanged`].
    pub fn arr_news(&mut self, kind: Kind, tmdb_id: u64, state: TitleState) -> Vec<CoreEvent> {
        let gone = state == TitleState::NotThere;
        self.set_arr_state(kind, tmdb_id, Ok(state));
        vec![
            if gone {
                LibraryEvent::ArrTitleGone { kind, tmdb_id }
            } else {
                LibraryEvent::ArrTitleChanged { kind, tmdb_id }
            }
            .into(),
        ]
    }

    /// A file opened by its path (from the browser): recorded too if it is an item's.
    pub fn opened(&mut self, session: SessionId, path: &Path) {
        match self.entries.iter().find(|e| e.path == path) {
            Some(e) => {
                let item = e.item.id;
                self.begin(session, item, false, false);
            }
            None => self.playing = None,
        }
    }

    fn begin(&mut self, session: SessionId, item: ItemId, seeking: bool, marked: bool) {
        self.playing = Some(Playing {
            session,
            item,
            seeking,
            started: false,
            duration: None,
            last_saved: Duration::ZERO,
            saved: false,
            watched: false,
            marked,
        });
    }

    /// What the fake player said of its sessions, with its position before (`before`) and
    /// after (`after`) what said it: the item it plays recorded at a pause, every
    /// [`SAVE_EVERY`] of play and at its end. The library's events that follow.
    pub fn played(
        &mut self,
        events: &[PlaybackEvent],
        before: Option<Duration>,
        after: Option<Duration>,
    ) -> Vec<CoreEvent> {
        let mut out = Vec::new();
        for e in events {
            let Some(p) = self.playing.as_mut().filter(|p| p.session == e.session()) else {
                continue;
            };
            match e {
                PlaybackEvent::Media { media, .. } => p.duration = media.duration,
                PlaybackEvent::Started { .. } => p.started = true,
                PlaybackEvent::Seeked { .. } => p.seeking = false,
                PlaybackEvent::Paused { .. } => {
                    if let Some(at) = after {
                        out.extend(self.record(at, None));
                    }
                }
                PlaybackEvent::Ended { end, .. } => {
                    let end = *end;
                    let at = before.unwrap_or_default();
                    out.extend(self.record(at, Some(end)));
                    self.playing = None;
                }
                PlaybackEvent::Opening { .. }
                | PlaybackEvent::Resumed { .. }
                | PlaybackEvent::Seeking { .. }
                | PlaybackEvent::Fallback { .. }
                | PlaybackEvent::Decoding { .. }
                | PlaybackEvent::Output { .. }
                | PlaybackEvent::Audio { .. }
                | PlaybackEvent::Subtitles { .. }
                | PlaybackEvent::SubtitleTracks { .. }
                | PlaybackEvent::Progress { .. }
                | PlaybackEvent::Refused { .. } => {}
            }
        }
        // every SAVE_EVERY of play
        if let (Some(p), Some(at)) = (self.playing, after)
            && p.started
            && !p.seeking
            && at >= p.last_saved + SAVE_EVERY
        {
            out.extend(self.record(at, None));
        }
        out
    }

    /// Records the playing item at `at` (or its end): the item as it is then, and the resume
    /// row when it changed.
    fn record(&mut self, at: Duration, end: Option<End>) -> Vec<CoreEvent> {
        let Some(p) = self.playing else {
            return Vec::new();
        };
        if !p.started || p.seeking || p.watched {
            return Vec::new();
        }
        let Some(recording) = Recording::at(end, at, p.duration) else {
            return Vec::new();
        };
        self.plays += 1;
        let plays = self.plays;
        if let Some(p) = self.playing.as_mut() {
            p.last_saved = at;
            p.saved = true;
            p.watched = recording == Recording::Watched;
        }
        let Some(e) = self.entry_mut(p.item) else {
            return Vec::new();
        };
        let was = e.item.state;
        let first = !p.saved;
        e.played = plays;
        e.item.state.duration = p.duration.or(was.duration);
        match recording {
            // watched again: no longer watched
            Recording::Resume(at) => {
                e.item.state.resume = Some(at);
                e.item.state.watched = false;
            }
            Recording::NoResume => e.item.state.resume = None,
            Recording::Watched => {
                e.item.state.resume = None;
                e.item.state.watched = true;
            }
        }
        let kind = e.kind;
        let in_row = |s: &UserState| s.resume.is_some() && !s.watched;
        let row = first || in_row(&was) != in_row(&e.item.state);
        let Some(item) = self.item(p.item) else {
            return Vec::new();
        };
        // a film of several versions: the one played stands for it now
        let versions = first && !item.versions().is_empty();
        let mut out: Vec<CoreEvent> = vec![LibraryEvent::Item { item }.into()];
        // in or out of the row, or to its front
        if row {
            out.push(
                LibraryEvent::RowChanged {
                    row: Row::Resume,
                    kind,
                }
                .into(),
            );
        }
        if versions {
            out.extend(removed(Kind::Films));
        }
        out
    }
}

/// The first id no item of the fake library has.
pub fn unknown_item() -> ItemId {
    ItemId(999)
}

/// `w` by `h` scaled to fit `max_w` by `max_h` (0: no limit), its aspect kept, never larger,
/// at least 1 by 1.
pub fn fit(w: u32, h: u32, max_w: u32, max_h: u32) -> (u32, u32) {
    let (w, h) = (w.max(1), h.max(1));
    let mw = if max_w == 0 { w } else { max_w.min(w) };
    let mh = if max_h == 0 { h } else { max_h.min(h) };
    // the smaller of the two scales, in whole pixels
    let (sw, sh) = if u64::from(mw) * u64::from(h) <= u64::from(mh) * u64::from(w) {
        (mw, (u64::from(h) * u64::from(mw) / u64::from(w)) as u32)
    } else {
        ((u64::from(w) * u64::from(mh) / u64::from(h)) as u32, mh)
    };
    (sw.max(1), sh.max(1))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::library::QueryId;
    use crate::playback::Refusal;

    fn row(lib: &mut FakeLibrary, row: Row, kind: Kind) -> Result<Vec<ItemId>, LibraryError> {
        let mut s = FakeSessions::new();
        let out = lib.request(
            &LibraryRequest::Row {
                id: QueryId(1),
                row,
                kind,
                limit: 50,
            },
            &mut s,
        );
        match out.as_slice() {
            [CoreEvent::Library(LibraryEvent::Row { items, .. })] => items
                .as_ref()
                .map(|i| i.iter().map(|i| i.id).collect())
                .map_err(|e| *e),
            other => panic!("not a row: {other:?}"),
        }
    }

    #[test]
    fn rows_by_kind() {
        let mut lib = FakeLibrary::new();
        assert_eq!(
            row(&mut lib, Row::Resume, Kind::Films),
            Ok(vec![ItemId(4), ItemId(1)])
        );
        assert_eq!(row(&mut lib, Row::Resume, Kind::Shows), Ok(vec![ItemId(6)]));
        assert_eq!(
            row(&mut lib, Row::RecentlyAdded, Kind::Shows),
            Ok(vec![ItemId(7)]),
            "one per show: its newest"
        );
        assert_eq!(
            row(&mut lib, Row::TopOfYear, Kind::Films),
            Ok(vec![]),
            "none of the year at the fake's today"
        );
        assert_eq!(
            row(&mut lib, Row::Continue, Kind::Shows),
            Ok(vec![ItemId(6)]),
            "the show's episode in progress"
        );
        assert_eq!(
            row(&mut lib, Row::Continue, Kind::Films),
            Ok(vec![ItemId(4), ItemId(1)]),
            "films: those in progress"
        );
    }

    /// "Top rated" of the library: by the setting's score, in the window; a change of the
    /// setting says each window's row changed.
    #[test]
    fn top_rated_by_window_and_score() {
        let mut lib = FakeLibrary::new();
        let all = Row::TopRated(Window::AllTime);
        lib.set_rated(false);
        assert_eq!(
            row(&mut lib, all, Kind::Films),
            Err(LibraryError::NotYet(NotYet::Ratings))
        );
        lib.set_rated(true);
        // IMDb's: Ten Lanterns 78, Paper Boat 71, Quiet Meadow 64
        assert_eq!(
            row(&mut lib, all, Kind::Films),
            Ok(vec![ItemId(1), ItemId(3), ItemId(2)])
        );
        let out = lib.set_top_rated_by(RatingSource::RtCritics);
        for kind in [Kind::Films, Kind::Shows] {
            for w in Window::ALL {
                assert!(out.contains(&CoreEvent::Library(LibraryEvent::RowChanged {
                    row: Row::TopRated(w),
                    kind
                })));
            }
        }
        // the critics': Paper Boat has no score, left out
        assert_eq!(
            row(&mut lib, all, Kind::Films),
            Ok(vec![ItemId(1), ItemId(2)])
        );
        // Ten Lanterns has a year only (1999): in that year's window, in no shorter one
        lib.set_today(Date {
            year: 1999,
            month: 12,
            day: 31,
        });
        assert_eq!(
            row(&mut lib, Row::TopRated(Window::Year), Kind::Films),
            Ok(vec![ItemId(1)])
        );
        assert_eq!(
            row(&mut lib, Row::TopRated(Window::Month), Kind::Films),
            Ok(vec![])
        );
        // the show first aired on 2015-03-02: 7 days on in the week's, 8 days on not
        lib.set_today(Date {
            year: 2015,
            month: 3,
            day: 9,
        });
        let week = Row::TopRated(Window::Week);
        assert_eq!(row(&mut lib, week, Kind::Shows), Ok(vec![show_item()]));
        lib.set_today(Date {
            year: 2015,
            month: 3,
            day: 10,
        });
        assert_eq!(row(&mut lib, week, Kind::Shows), Ok(vec![]));
        assert_eq!(
            row(&mut lib, Row::TopRated(Window::Month), Kind::Shows),
            Ok(vec![show_item()])
        );
        assert_eq!(
            day_number(Date {
                year: 1970,
                month: 1,
                day: 1
            }),
            0
        );
        assert_eq!(
            day_number(Date {
                year: 2000,
                month: 3,
                day: 1
            }),
            11_017
        );
    }

    #[test]
    fn the_year_s_best_and_the_order_by_rating() {
        let mut lib = FakeLibrary::new();
        assert_eq!(row(&mut lib, Row::TopOfYear, Kind::Shows), Ok(vec![]));
        // Ten Lanterns has a year only, 1999's
        lib.set_today(Date {
            year: 1999,
            month: 12,
            day: 31,
        });
        assert_eq!(
            row(&mut lib, Row::TopOfYear, Kind::Films),
            Ok(vec![ItemId(1)])
        );
        // the show first aired on 2015-03-02: in the 12 months up to that day a year on
        lib.set_today(Date {
            year: 2016,
            month: 3,
            day: 2,
        });
        assert_eq!(
            row(&mut lib, Row::TopOfYear, Kind::Shows),
            Ok(vec![show_item()])
        );
        assert_eq!(row(&mut lib, Row::TopOfYear, Kind::Films), Ok(vec![]));
        lib.set_today(Date {
            year: 2016,
            month: 3,
            day: 3,
        });
        assert_eq!(row(&mut lib, Row::TopOfYear, Kind::Shows), Ok(vec![]));
        let mut s = FakeSessions::new();
        let mut all = |lib: &mut FakeLibrary, kind| match lib
            .request(
                &LibraryRequest::All {
                    id: QueryId(2),
                    kind,
                    sort: Sort::Rating,
                },
                &mut s,
            )
            .as_slice()
        {
            [CoreEvent::Library(LibraryEvent::All { list, .. })] => list
                .as_ref()
                .map(|l| l.items.iter().map(|i| i.id).collect::<Vec<_>>())
                .map_err(|e| *e),
            other => panic!("not a list: {other:?}"),
        };
        // 78, 71, 64; then those without a score by name
        assert_eq!(
            all(&mut lib, Kind::Films),
            Ok(vec![ItemId(1), ItemId(3), ItemId(2), ItemId(8), ItemId(4)])
        );
        assert_eq!(all(&mut lib, Kind::Shows), Ok(vec![show_item()]));
        lib.set_rated(false);
        assert_eq!(
            all(&mut lib, Kind::Films),
            Err(LibraryError::NotYet(NotYet::Ratings))
        );
        assert_eq!(
            row(&mut lib, Row::TopOfYear, Kind::Shows),
            Err(LibraryError::NotYet(NotYet::Ratings))
        );
    }

    fn one(lib: &mut FakeLibrary, r: LibraryRequest) -> LibraryEvent {
        let mut s = FakeSessions::new();
        match lib.request(&r, &mut s).as_slice() {
            [CoreEvent::Library(e)] => e.clone(),
            other => panic!("not one event: {other:?}"),
        }
    }

    /// Step 2: details, artwork, match states; the show grouped, its episodes; pictures
    /// decoded to the size asked, premultiplied; a held one "being fetched".
    #[test]
    fn details_pictures_and_the_show_grouped() {
        let mut lib = FakeLibrary::new();
        let film = lib.item(ItemId(1)).expect("an item");
        assert_eq!(film.matched, MatchState::Matched);
        assert!(film.details.as_ref().is_some_and(|d| d.runtime.is_some()));
        assert_eq!(
            lib.item(ItemId(4)).map(|i| i.matched),
            Some(MatchState::Unmatched)
        );
        assert_eq!(
            lib.item(ItemId(8)).map(|i| i.matched),
            Some(MatchState::NotAsked)
        );
        let ep = lib.item(ItemId(6)).expect("an episode");
        assert_eq!(ep.show, Some(SHOW));
        assert!(ep.show_details.is_some() && ep.artwork.is_some_and(|a| a.still.is_some()));
        let all = one(
            &mut lib,
            LibraryRequest::All {
                id: QueryId(1),
                kind: Kind::Shows,
                sort: Sort::Title,
            },
        );
        let LibraryEvent::All { list: Ok(list), .. } = all else {
            panic!("{all:?}")
        };
        assert_eq!(list.items.len(), 1);
        assert_eq!(list.items[0].kind(), crate::library::ItemKind::Show);
        assert!(matches!(
            list.items[0].title,
            Title::Show {
                episodes: 3,
                seasons: 1,
                ..
            }
        ));
        let eps = one(
            &mut lib,
            LibraryRequest::Episodes {
                id: QueryId(2),
                show: SHOW,
            },
        );
        let LibraryEvent::Episodes {
            episodes: Ok(show), ..
        } = eps
        else {
            panic!("{eps:?}")
        };
        // with the show's own item, the one the list gives
        assert_eq!(show.item, list.items[0]);
        assert_eq!(show.seasons[0].episodes.len(), 3);
        let pic = lib.picture(PictureId(11), 100, 100).expect("a picture");
        assert_eq!((pic.width, pic.height), (66, 100));
        assert_eq!(pic.rgba.len(), 66 * 100 * 4);
        let logo = lib.picture(PictureId(13), 0, 0).expect("a logo");
        assert_eq!((logo.width, logo.height), (500, 150));
        // premultiplied: a clear pixel is all zero
        assert!(logo.rgba.chunks(4).any(|p| p == [0, 0, 0, 0]));
        assert!(
            logo.rgba
                .chunks(4)
                .all(|p| p[0] <= p[3] && p[1] <= p[3] && p[2] <= p[3])
        );
        assert_eq!(
            lib.picture(PictureId(7), 10, 10),
            Err(LibraryError::NoPicture)
        );
        lib.hold_picture(PictureId(11));
        assert_eq!(
            lib.picture(PictureId(11), 10, 10),
            Err(LibraryError::NotYet(NotYet::Picture))
        );
        assert_eq!(
            lib.release_picture(PictureId(11)),
            [LibraryEvent::PictureReady {
                picture: PictureId(11)
            }
            .into()]
        );
        assert!(lib.picture(PictureId(11), 10, 10).is_ok());
        assert_eq!(fit(1280, 720, 300, 0), (300, 168));
        assert_eq!(fit(10, 10, 300, 300), (10, 10));
        assert_eq!(fit(0, 0, 0, 0), (1, 1));
        // the show's item plays its episode in progress
        let mut s = FakeSessions::new();
        let out = lib.request(
            &LibraryRequest::Play {
                session: SessionId(1),
                item: show_item(),
            },
            &mut s,
        );
        assert_eq!(
            lib.playing.map(|p| p.item),
            Some(ItemId(6)),
            "Harbour Lights S01E02, in progress"
        );
        // and says so, the episode as the lists give it, just before the `Opening`
        let episode = lib.item(ItemId(6)).expect("the episode");
        assert!(matches!(
            &episode.title,
            Title::Episode {
                season: Some(1),
                episodes,
                ..
            } if episodes == &[2]
        ));
        assert_eq!(
            out[..2],
            [
                LibraryEvent::Playing {
                    session: SessionId(1),
                    item: episode
                }
                .into(),
                CoreEvent::from(PlaybackEvent::Opening {
                    session: SessionId(1)
                })
            ]
        );
        let d = one(
            &mut lib,
            LibraryRequest::Details {
                id: QueryId(3),
                item: unknown_item(),
            },
        );
        assert!(matches!(
            d,
            LibraryEvent::Details {
                details: Err(LibraryError::NoSuchItem),
                ..
            }
        ));
    }

    #[test]
    fn a_play_of_an_unknown_item_or_a_refused_open_starts_nothing() {
        let mut lib = FakeLibrary::new();
        let mut s = FakeSessions::new();
        let play = LibraryRequest::Play {
            session: SessionId(1),
            item: unknown_item(),
        };
        assert_eq!(
            lib.request(&play, &mut s),
            [LibraryEvent::Refused {
                request: play.clone(),
                refusal: LibraryError::NoSuchItem
            }
            .into()]
        );
        let play = LibraryRequest::Play {
            session: SessionId(1),
            item: ItemId(3),
        };
        let out = lib.request(&play, &mut s);
        // a film's item says itself
        assert_eq!(
            out,
            [
                LibraryEvent::Playing {
                    session: SessionId(1),
                    item: lib.item(ItemId(3)).expect("Paper Boat")
                }
                .into(),
                CoreEvent::from(PlaybackEvent::Opening {
                    session: SessionId(1)
                })
            ]
        );
        // the same session again: refused as an Open would be, and nothing said playing
        assert_eq!(
            lib.request(&play, &mut s),
            [LibraryEvent::Refused {
                request: play,
                refusal: LibraryError::Playback(Refusal::InUse)
            }
            .into()]
        );
        // an episode's item says itself, after the end of the session it replaces
        let out = lib.request(
            &LibraryRequest::Play {
                session: SessionId(2),
                item: ItemId(5),
            },
            &mut s,
        );
        let playing: Vec<&CoreEvent> = out
            .iter()
            .filter(|e| matches!(e, CoreEvent::Library(LibraryEvent::Playing { .. })))
            .collect();
        let said = CoreEvent::from(LibraryEvent::Playing {
            session: SessionId(2),
            item: lib.item(ItemId(5)).expect("an episode"),
        });
        assert_eq!(playing, [&said]);
        let at = |e: &CoreEvent| out.iter().position(|o| o == e);
        let opening = CoreEvent::from(PlaybackEvent::Opening {
            session: SessionId(2),
        });
        assert_eq!(at(&said).map(|i| i + 1), at(&opening));
    }

    /// The library's events among `events`.
    fn library(events: Vec<CoreEvent>) -> Vec<LibraryEvent> {
        events
            .into_iter()
            .filter_map(|e| match e {
                CoreEvent::Library(e) => Some(e),
                _ => None,
            })
            .collect()
    }

    /// A season's number and its episodes' ids.
    type Numbered = (Option<u16>, Vec<ItemId>);

    /// The show's seasons by number, each with its episodes' ids.
    fn seasons(lib: &mut FakeLibrary) -> Result<Vec<Numbered>, LibraryError> {
        let e = one(
            lib,
            LibraryRequest::Episodes {
                id: QueryId(9),
                show: SHOW,
            },
        );
        let LibraryEvent::Episodes { episodes, .. } = e else {
            panic!("not the episodes: {e:?}");
        };
        episodes.map(|s| {
            s.seasons
                .into_iter()
                .map(|s| (s.number, s.episodes.iter().map(|e| e.id).collect()))
                .collect()
        })
    }

    /// A season marked and removed in one go, with the events the core sends; a season with
    /// no episode or another show's refused; the show's item's artwork listed, chosen for
    /// every episode, and the show removed whole.
    #[test]
    fn the_show_s_seasons_and_its_item() {
        let mut lib = FakeLibrary::new();
        let mut s = FakeSessions::new();
        let eps = vec![ItemId(5), ItemId(6), ItemId(7)];
        assert_eq!(seasons(&mut lib), Ok(vec![(Some(1), eps.clone())]));
        // season 1 watched: each episode (the one in progress without its resume point), the
        // show's item, its resume row and its episodes
        let out = library(lib.request(
            &LibraryRequest::SetSeasonWatched {
                show: SHOW,
                season: Some(1),
                watched: true,
            },
            &mut s,
        ));
        let marked: Vec<&Item> = out
            .iter()
            .filter_map(|e| match e {
                LibraryEvent::Item { item } => Some(item),
                _ => None,
            })
            .collect();
        assert_eq!(marked.iter().map(|i| i.id).collect::<Vec<_>>(), eps);
        assert!(
            marked
                .iter()
                .all(|i| i.state.watched && i.state.resume.is_none())
        );
        assert_eq!(
            out[3..],
            [
                LibraryEvent::ItemChanged { item: lib.show() },
                LibraryEvent::RowChanged {
                    row: Row::Resume,
                    kind: Kind::Shows
                },
                LibraryEvent::EpisodesChanged { show: SHOW },
            ]
        );
        let out = library(lib.request(
            &LibraryRequest::SetSeasonWatched {
                show: SHOW,
                season: Some(1),
                watched: false,
            },
            &mut s,
        ));
        assert!(out.iter().all(|e| match e {
            LibraryEvent::Item { item } => !item.state.watched,
            _ => true,
        }));
        // specials (season 0) the fake has none; nor another show
        for (show, season) in [(SHOW, Some(0)), (SHOW, None), (ShowId(2), Some(1))] {
            for r in [
                LibraryRequest::SetSeasonWatched {
                    show,
                    season,
                    watched: true,
                },
                LibraryRequest::RemoveSeason { show, season },
            ] {
                assert_eq!(
                    one(&mut lib, r.clone()),
                    LibraryEvent::Refused {
                        request: r,
                        refusal: LibraryError::NoSuchItem
                    }
                );
            }
        }

        // the show's item: its artwork listed and chosen for every episode
        let a = one(&mut lib, LibraryRequest::Artwork { item: show_item() });
        assert!(matches!(a, LibraryEvent::Artwork { choices: Ok(_), .. }));
        let out = library(lib.request(
            &LibraryRequest::SetArtwork {
                item: show_item(),
                poster: Some(PictureId(21)),
                backdrop: None,
            },
            &mut s,
        ));
        assert_eq!(out.len(), 4);
        for e in &out {
            let LibraryEvent::ItemChanged { item } = e else {
                panic!("not an item changed: {e:?}");
            };
            let art = item.artwork.as_deref().expect("artwork");
            assert_eq!(
                (art.poster, art.backdrop),
                (Some(PictureId(21)), Some(PictureId(52)))
            );
        }

        // the artwork reset: the choice undone for every episode and the show's item,
        // every row, list and Explore list changed
        let out = library(lib.request(&LibraryRequest::ResetArtwork, &mut s));
        assert_eq!(
            out[0],
            LibraryEvent::ArtworkReset {
                titles: 4,
                pictures: 0
            }
        );
        let changed: Vec<&Item> = out
            .iter()
            .filter_map(|e| match e {
                LibraryEvent::ItemChanged { item } => Some(item),
                _ => None,
            })
            .collect();
        assert_eq!(changed.len(), 4, "three episodes and the show's item");
        for item in changed {
            let art = item.artwork.as_deref().expect("artwork");
            assert_eq!(
                (art.poster, art.backdrop),
                (Some(PictureId(51)), Some(PictureId(52)))
            );
        }
        assert!(out.contains(&LibraryEvent::ListChanged { kind: Kind::Films }));
        assert!(out.contains(&LibraryEvent::RowChanged {
            row: Row::TopOfYear,
            kind: Kind::Shows
        }));
        assert!(out.contains(&LibraryEvent::ExploreChanged {
            list: ExploreList::PopularShows,
            error: None
        }));
        // again: nothing chosen, only the answer and the changes
        let out = library(lib.request(&LibraryRequest::ResetArtwork, &mut s));
        assert!(
            !out.iter()
                .any(|e| matches!(e, LibraryEvent::ItemChanged { .. }))
        );

        // season 1 removed: the rows and list of shows, the show's episodes; the show gone
        let out = library(lib.request(
            &LibraryRequest::RemoveSeason {
                show: SHOW,
                season: Some(1),
            },
            &mut s,
        ));
        assert_eq!(
            out.last(),
            Some(&LibraryEvent::EpisodesChanged { show: SHOW })
        );
        assert!(out.contains(&LibraryEvent::ListChanged { kind: Kind::Shows }));
        assert_eq!(seasons(&mut lib), Err(LibraryError::NoSuchItem));
        assert_eq!(
            lib.list(Kind::Shows, Sort::Title).map(|l| l.items),
            Ok(vec![])
        );
        let r = LibraryRequest::Remove { item: show_item() };
        assert_eq!(
            one(&mut lib, r.clone()),
            LibraryEvent::Refused {
                request: r,
                refusal: LibraryError::NoSuchItem
            }
        );

        // the show's item removed whole
        let mut lib = FakeLibrary::new();
        let out = library(lib.request(&LibraryRequest::Remove { item: show_item() }, &mut s));
        assert_eq!(
            out.last(),
            Some(&LibraryEvent::ListChanged { kind: Kind::Shows })
        );
        assert_eq!(lib.of_kind(Kind::Shows).count(), 0);
        assert_eq!(lib.item(show_item()), None);
        assert_eq!(lib.of_kind(Kind::Films).count(), 5);
    }

    /// A show opened from its item in "Recently added", an episode's: the item its
    /// `Episodes` answer carries is the show's, whose marks are every episode's (its events a
    /// season's), with nothing left to continue; the row's own item marks that episode alone.
    #[test]
    fn a_show_opened_from_a_row_is_marked_whole_by_its_answered_item() {
        let mut lib = FakeLibrary::new();
        let mut s = FakeSessions::new();
        let row = |lib: &FakeLibrary, row| lib.row(row, Kind::Shows, 50).expect("the row");
        let watched = |lib: &FakeLibrary| -> Vec<bool> {
            lib.of_kind(Kind::Shows)
                .map(|e| e.item.state.watched)
                .collect()
        };
        let recent = row(&lib, Row::RecentlyAdded).remove(0);
        assert_eq!(recent.kind(), ItemKind::Episode);
        let e = one(
            &mut lib,
            LibraryRequest::Episodes {
                id: QueryId(1),
                show: recent.show.expect("its show"),
            },
        );
        let LibraryEvent::Episodes {
            episodes: Ok(show), ..
        } = e
        else {
            panic!("not the episodes: {e:?}");
        };
        assert_eq!((show.item.id, show.item.show), (show_item(), recent.show));

        let mark = |item, watched| LibraryRequest::SetWatched { item, watched };
        lib.request(&mark(recent.id, true), &mut s);
        // the first was watched already, the one in progress still isn't
        assert_eq!(watched(&lib), [true, false, true]);
        for on in [true, false] {
            let out = library(lib.request(&mark(show.item.id, on), &mut s));
            assert_eq!(watched(&lib), [on; 3]);
            assert!(out[..3].iter().all(|e| matches!(
                e,
                LibraryEvent::Item { item } if item.state.watched == on
                    && item.state.resume.is_none()
            )));
            assert_eq!(
                out[3..],
                [
                    LibraryEvent::ItemChanged { item: lib.show() },
                    LibraryEvent::RowChanged {
                        row: Row::Resume,
                        kind: Kind::Shows
                    },
                    LibraryEvent::EpisodesChanged { show: SHOW },
                ]
            );
            assert_eq!(row(&lib, Row::Resume), []);
            assert_eq!(row(&lib, Row::Continue), []);
            // all watched and one to come: the show stays, saying which
            let next = Awaited {
                season: 1,
                episode: 4,
                name: None,
                date: TODAY,
                at: None,
            };
            lib.set_awaited(Some(next.clone()));
            let waits = row(&lib, Row::Continue);
            assert_eq!(waits.len(), usize::from(on));
            for item in &waits {
                let d = item.show_details.as_deref().expect("its show's");
                assert_eq!(d.awaited.as_deref(), Some(&next));
            }
            lib.set_awaited(None);
            // the first again, with none in progress
            assert_eq!(lib.next_episode(), Some(ItemId(5)));
        }

        // the resume points of all of it
        let mut lib = FakeLibrary::new();
        assert_eq!(row(&lib, Row::Resume).len(), 1);
        let clear = LibraryRequest::ClearResume { item: show.item.id };
        let out = library(lib.request(&clear, &mut s));
        assert_eq!(
            out.last(),
            Some(&LibraryEvent::EpisodesChanged { show: SHOW })
        );
        assert_eq!(row(&lib, Row::Resume), []);

        // artwork chosen on the row's item is the show's
        let choose = LibraryRequest::SetArtwork {
            item: recent.id,
            poster: Some(PictureId(21)),
            backdrop: None,
        };
        assert_eq!(lib.request(&choose, &mut s).len(), 4);
        let poster = lib.show().artwork.expect("artwork").poster;
        assert_eq!(poster, Some(PictureId(21)));

        // removed: all of it, and nothing left to mark
        lib.request(&LibraryRequest::Remove { item: show.item.id }, &mut s);
        assert_eq!(row(&lib, Row::RecentlyAdded), []);
        for r in [mark(show.item.id, true), clear] {
            assert_eq!(
                one(&mut lib, r.clone()),
                LibraryEvent::Refused {
                    request: r,
                    refusal: LibraryError::NoSuchItem
                }
            );
        }
    }

    fn items(events: &[CoreEvent]) -> Vec<Item> {
        events
            .iter()
            .filter_map(|e| match e {
                CoreEvent::Library(LibraryEvent::Item { item }) => Some(item.clone()),
                _ => None,
            })
            .collect()
    }

    /// The fake core plays an item from its resume point and records it as the core does.
    #[test]
    fn an_item_plays_from_its_resume_point_and_is_recorded() {
        use crate::Request;
        use crate::fake::{FakeCore, OPEN_TIME};
        let mut core = FakeCore::new();
        let session = SessionId(1);
        core.send(Request::Library(LibraryRequest::Play {
            session,
            item: ItemId(1),
        }));
        core.send(PlaybackRequest::Play { session }.into());
        assert_eq!(
            core.take_ready(),
            [
                LibraryEvent::Playing {
                    session,
                    item: core.library().item(ItemId(1)).expect("Ten Lanterns")
                }
                .into(),
                CoreEvent::from(PlaybackEvent::Opening { session })
            ]
        );
        let started = core.advance(OPEN_TIME);
        assert!(started.contains(&PlaybackEvent::Seeked { session }.into()));
        // 40 min less 5 s
        let at = |core: &FakeCore| core.progress().map(|p| p.position);
        assert_eq!(at(&core), Some(Duration::from_secs(2395)));
        // 30 s of play: recorded
        let saved = items(&core.advance(Duration::from_secs(31)));
        assert_eq!(saved.len(), 1);
        assert_eq!(saved[0].state.resume, Some(Duration::from_secs(2426)));
        // a pause: recorded where it stopped
        core.send(PlaybackRequest::Pause { session }.into());
        let paused = items(&core.take_ready());
        assert_eq!(paused[0].state.resume, Some(Duration::from_secs(2426)));
        // to its end: watched, no resume point
        core.send(PlaybackRequest::Play { session }.into());
        core.take_ready();
        let end = core.advance(Duration::from_secs(4 * 3600));
        let last = items(&end);
        assert!(
            last.iter()
                .any(|i| i.state.watched && i.state.resume.is_none())
        );
        assert!(
            end.contains(
                &LibraryEvent::RowChanged {
                    row: Row::Resume,
                    kind: Kind::Films
                }
                .into()
            )
        );
        // a file opened by its path is an item too; stopped in its first minute: no point
        let path = core.library().path(ItemId(3)).expect("a file");
        let session = SessionId(2);
        core.send(PlaybackRequest::Open { session, path }.into());
        core.take_ready();
        core.advance(OPEN_TIME);
        core.advance(Duration::from_secs(20));
        core.send(PlaybackRequest::Stop { session }.into());
        let stopped = items(&core.take_ready());
        assert_eq!(stopped.len(), 1);
        assert_eq!(stopped[0].state.resume, None);
        assert!(!stopped[0].state.watched);
    }

    /// An episode played through the library has its marks once, right after its `Media`;
    /// a film, and an episode opened by its path, have none.
    #[test]
    fn an_episode_s_marks_follow_its_media() {
        use crate::Request;
        use crate::fake::{FakeCore, OPEN_TIME};
        use crate::settings::{SettingKey, SettingsId, SettingsRequest, Value};
        let mut core = FakeCore::new();
        let marks = |events: Vec<CoreEvent>| -> Vec<(SessionId, Marks)> {
            let media =
                |e: &CoreEvent| matches!(e, CoreEvent::Playback(PlaybackEvent::Media { .. }));
            if let Some(at) = events
                .iter()
                .position(|e| matches!(e, CoreEvent::Library(LibraryEvent::Marks { .. })))
            {
                assert!(at > 0 && media(&events[at - 1]), "{events:?}");
            }
            library(events)
                .into_iter()
                .filter_map(|e| match e {
                    LibraryEvent::Marks { session, marks } => Some((session, *marks)),
                    _ => None,
                })
                .collect()
        };
        let play = |core: &mut FakeCore, session: u64, item: u64| {
            let session = SessionId(session);
            core.send(Request::Library(LibraryRequest::Play {
                session,
                item: ItemId(item),
            }));
            core.send(PlaybackRequest::Play { session }.into());
            let mut events = core.take_ready();
            events.extend(core.advance(OPEN_TIME));
            events.extend(core.advance(Duration::from_secs(60)));
            marks(events)
        };
        let credits = crate::fake::DEFAULT_DURATION - CREDITS;
        // the first episode: the second follows
        let [(session, first)] = play(&mut core, 1, 5).try_into().expect("once");
        assert_eq!(session, SessionId(1));
        assert_eq!(
            (first.intro, first.credits),
            (Some(INTRO), Some(credits)),
            "inside the file"
        );
        assert_eq!(first.next, core.library().item(ItemId(6)));
        // the last one: none follows
        let [(_, last)] = play(&mut core, 2, 7).try_into().expect("once");
        assert_eq!((last.next, last.credits), (None, Some(credits)));
        // a film: none
        assert_eq!(play(&mut core, 3, 3), []);
        // an episode opened by its path: none
        let path = core.library().path(ItemId(5)).expect("a file");
        let session = SessionId(4);
        core.send(PlaybackRequest::Open { session, path }.into());
        core.take_ready();
        assert_eq!(library(core.advance(OPEN_TIME)), []);
        // switched off: left out, the credits still said
        for (id, key) in [(1, "player.up_next"), (2, "player.skip_intro")] {
            core.send(
                SettingsRequest::Set {
                    id: SettingsId(id),
                    key: SettingKey::new(key),
                    value: Value::Switch(false),
                }
                .into(),
            );
        }
        let [(_, off)] = play(&mut core, 5, 5).try_into().expect("once");
        assert_eq!(
            off,
            Marks {
                credits: Some(credits),
                ..Marks::default()
            }
        );
    }

    /// The core's rules in the fake too: a watched film played again and stopped part of the
    /// way has a resume point and is no longer watched; a file that fails in its first minute
    /// keeps the point it had; a film another item's `Play` replaces is recorded where it was.
    #[test]
    fn a_rewatch_a_failure_and_a_replaced_film_are_recorded_as_the_core_does() {
        use crate::Request;
        use crate::fake::{FakeCore, OPEN_TIME};
        use crate::playback::{Failure, FailureKind};
        let mut core = FakeCore::new();
        let play = |core: &mut FakeCore, session, item| {
            core.send(Request::Library(LibraryRequest::Play { session, item }));
            core.send(PlaybackRequest::Play { session }.into());
            core.take_ready();
            core.advance(OPEN_TIME);
        };
        // Quiet Meadow, watched, played again for 20 minutes and stopped
        let meadow = ItemId(2);
        assert!(core.library().item(meadow).is_some_and(|i| i.state.watched));
        play(&mut core, SessionId(1), meadow);
        let mut told = core.advance(Duration::from_secs(20 * 60));
        core.send(
            PlaybackRequest::Stop {
                session: SessionId(1),
            }
            .into(),
        );
        told.extend(core.take_ready());
        let state = core.library().item(meadow).map(|i| i.state);
        assert!(
            state.is_some_and(|s| !s.watched && s.resume >= Some(Duration::from_secs(1200))),
            "{state:?}"
        );
        assert!(
            told.contains(
                &LibraryEvent::RowChanged {
                    row: Row::Resume,
                    kind: Kind::Films
                }
                .into()
            )
        );

        // Ten Lanterns, resumable at 40 min, opened from the browser (from its start) and
        // failing 20 s in: its point stays
        let lanterns = ItemId(1);
        let path = core.library().path(lanterns).expect("a file");
        let session = SessionId(2);
        core.send(PlaybackRequest::Open { session, path }.into());
        core.send(PlaybackRequest::Play { session }.into());
        core.take_ready();
        core.advance(OPEN_TIME);
        core.advance(Duration::from_secs(20));
        core.failed(Failure {
            kind: FailureKind::Unreadable,
            errno: Some(5),
        });
        assert_eq!(
            core.library().item(lanterns).and_then(|i| i.state.resume),
            Some(Duration::from_secs(40 * 60))
        );

        // Orbit Station 2049 played, then Paper Boat's Play replaces it: recorded where it
        // was, not only at its last timed record
        let orbit = ItemId(4);
        play(&mut core, SessionId(3), orbit);
        core.advance(Duration::from_secs(60));
        core.advance(Duration::from_secs(10));
        let at = core.progress().map(|p| p.position).expect("playing");
        core.send(Request::Library(LibraryRequest::Play {
            session: SessionId(4),
            item: ItemId(3),
        }));
        assert_eq!(
            core.library().item(orbit).and_then(|i| i.state.resume),
            Some(at)
        );
    }

    #[test]
    fn a_title_asked_of_radarr_or_sonarr_and_their_states() {
        let mut lib = FakeLibrary::new();
        let mut s = FakeSessions::new();
        let mut ask = |kind, tmdb_id| {
            let out = lib.request(
                &LibraryRequest::RequestTitle {
                    id: QueryId(5),
                    kind,
                    tmdb_id,
                },
                &mut s,
            );
            match out.as_slice() {
                [
                    CoreEvent::Library(LibraryEvent::TitleRequested {
                        id: QueryId(5),
                        kind: k,
                        tmdb_id: t,
                        result,
                    }),
                ] if *k == kind && *t == tmdb_id => result.clone(),
                other => panic!("not the answer: {other:?}"),
            }
        };
        assert_eq!(ask(Kind::Films, 910_001), Ok(RequestOutcome::Added));
        assert_eq!(
            ask(Kind::Films, REQUEST_THERE),
            Ok(RequestOutcome::AlreadyThere)
        );
        assert_eq!(
            ask(Kind::Films, 900_101),
            Ok(RequestOutcome::AlreadyThere),
            "a library film"
        );
        assert_eq!(ask(Kind::Shows, 920_001), Err(RequestError::NotConfigured));
        let out = lib.request(&LibraryRequest::ArrStatus { id: QueryId(6) }, &mut s);
        assert_eq!(
            out,
            vec![CoreEvent::Library(LibraryEvent::ArrStatus {
                id: QueryId(6),
                radarr: ArrState::Connected {
                    version: RADARR_VERSION.into()
                },
                sonarr: ArrState::Off,
                radarr_hook: Some(HookState::NotInstalled),
                sonarr_hook: None,
            })]
        );
        // Radarr's entry previewed, installed, said installed, removed
        let hook =
            |lib: &mut FakeLibrary, s: &mut FakeSessions, r: LibraryRequest| lib.request(&r, s);
        let out = hook(
            &mut lib,
            &mut s,
            LibraryRequest::ArrHookPreview {
                id: QueryId(7),
                app: ArrApp::Radarr,
            },
        );
        assert_eq!(
            out,
            vec![CoreEvent::Library(LibraryEvent::ArrHookPreview {
                id: QueryId(7),
                app: ArrApp::Radarr,
                result: Ok(hook_preview(false)),
            })]
        );
        let done = |out: Vec<CoreEvent>| match out.as_slice() {
            [CoreEvent::Library(LibraryEvent::ArrHookDone { result, .. })] => result.clone(),
            other => panic!("not the answer: {other:?}"),
        };
        assert_eq!(
            done(hook(
                &mut lib,
                &mut s,
                LibraryRequest::ArrHookRemove {
                    id: QueryId(8),
                    app: ArrApp::Radarr
                }
            )),
            Err(HookFailure::NotInstalled)
        );
        assert_eq!(
            done(hook(
                &mut lib,
                &mut s,
                LibraryRequest::ArrHookInstall {
                    id: QueryId(9),
                    app: ArrApp::Radarr
                }
            )),
            Ok(())
        );
        let out = lib.request(&LibraryRequest::ArrStatus { id: QueryId(10) }, &mut s);
        assert!(matches!(
            out.as_slice(),
            [CoreEvent::Library(LibraryEvent::ArrStatus {
                radarr_hook: Some(HookState::Installed),
                ..
            })]
        ));
        assert_eq!(
            done(hook(
                &mut lib,
                &mut s,
                LibraryRequest::ArrHookRemove {
                    id: QueryId(11),
                    app: ArrApp::Radarr
                }
            )),
            Ok(())
        );
        assert_eq!(
            done(hook(
                &mut lib,
                &mut s,
                LibraryRequest::ArrHookInstall {
                    id: QueryId(12),
                    app: ArrApp::Sonarr
                }
            )),
            Err(HookFailure::NotConfigured)
        );
    }

    #[test]
    fn a_title_s_state_on_its_instance_the_news_and_the_choices() {
        let mut lib = FakeLibrary::new();
        let mut s = FakeSessions::new();
        let mut state = |lib: &mut FakeLibrary, kind, tmdb_id| match lib
            .request(
                &LibraryRequest::ArrTitleState {
                    id: QueryId(7),
                    kind,
                    tmdb_id,
                },
                &mut s,
            )
            .as_slice()
        {
            [
                CoreEvent::Library(LibraryEvent::ArrTitleState {
                    id: QueryId(7),
                    kind: k,
                    tmdb_id: t,
                    state,
                    ..
                }),
            ] if *k == kind && *t == tmdb_id => state.clone(),
            other => panic!("not the answer: {other:?}"),
        };
        assert_eq!(
            state(&mut lib, Kind::Films, 900_101),
            Ok(TitleState::Downloaded { episodes: None }),
            "a library film"
        );
        assert_eq!(state(&mut lib, Kind::Films, REQUEST_THERE), Ok(DOWNLOADING));
        assert_eq!(
            state(&mut lib, Kind::Films, 910_001),
            Ok(TitleState::NotThere)
        );
        assert_eq!(
            state(&mut lib, Kind::Shows, 920_001),
            Err(RequestError::NotConfigured)
        );
        // requested: wanted
        lib.request(
            &LibraryRequest::RequestTitle {
                id: QueryId(8),
                kind: Kind::Films,
                tmdb_id: 910_001,
            },
            &mut FakeSessions::new(),
        );
        assert_eq!(
            state(&mut lib, Kind::Films, 910_001),
            Ok(TitleState::Wanted)
        );
        // taken out of Radarr: the news, then the state
        assert_eq!(
            lib.arr_news(Kind::Films, 910_001, TitleState::NotThere),
            vec![CoreEvent::Library(LibraryEvent::ArrTitleGone {
                kind: Kind::Films,
                tmdb_id: 910_001
            })]
        );
        assert_eq!(
            state(&mut lib, Kind::Films, 910_001),
            Ok(TitleState::NotThere)
        );
        let done = TitleState::Downloaded { episodes: None };
        assert_eq!(
            lib.arr_news(Kind::Films, REQUEST_THERE, done.clone()),
            vec![CoreEvent::Library(LibraryEvent::ArrTitleChanged {
                kind: Kind::Films,
                tmdb_id: REQUEST_THERE
            })]
        );
        assert_eq!(state(&mut lib, Kind::Films, REQUEST_THERE), Ok(done));
        lib.set_arr_state(Kind::Shows, 920_001, Err(RequestError::Unreachable));
        assert_eq!(
            state(&mut lib, Kind::Shows, 920_001),
            Err(RequestError::Unreachable)
        );
        let mut choices = |app| match lib
            .request(
                &LibraryRequest::ArrChoices {
                    id: QueryId(9),
                    app,
                },
                &mut s,
            )
            .as_slice()
        {
            [
                CoreEvent::Library(LibraryEvent::ArrChoices {
                    id: QueryId(9),
                    app: a,
                    choices,
                }),
            ] if *a == app => choices.clone(),
            other => panic!("not the answer: {other:?}"),
        };
        assert_eq!(choices(ArrApp::Radarr), Ok(radarr_choices()));
        assert_eq!(choices(ArrApp::Sonarr), Err(RequestError::NotConfigured));
    }
}
