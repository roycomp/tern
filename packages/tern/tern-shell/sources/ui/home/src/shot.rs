// SPDX-License-Identifier: MIT
// Copyright (C) 2026-present Tern (https://github.com/roycomp/tern)

//! A frame of Home as a PNG, on the build machine (its own GL, through the same bindings and
//! renderer as the box), for a person to look at the look: `examples/shot.rs`. Stand-in
//! titles, made up; nothing of anyone's media; the library's pictures from the caller (the
//! example gives the API's fake's generated ones). Not part of the program's path: the front
//! end never calls it.

use std::ffi::OsStr;
use std::path::Path;
use std::time::Duration;

use tern_api::Request;
use tern_api::browse::{Entry, EntryKind, Listing};
use tern_api::input::Key;
use tern_api::library::{
    self as lib, Artwork, Date, Details, Image, Item, ItemId, LibraryError, LibraryEvent,
    LibraryRequest, MatchState, PictureId, ScanCounts, Season, ShowId, Title, UserState,
};
use tern_api::plane::Transfer;
use tern_api::playback::status::{Counters, Monotonic, PlayState, Progress};
use tern_api::playback::{PlaybackEvent, SessionId};
use tern_api::settings::Snapshot;
use tern_api::setup::SetupSession;
use tern_api::sources::{
    SourceInfo, SourceKind, SourceName, SourceState, SourcesEvent, SourcesRequest,
};

use crate::busy::Ring;
use crate::home::{Action, Home};
use crate::layout;
use crate::paint::Painter;
use crate::pictures::Pictures;
use crate::render::Renderer;
use crate::scene::{Backdrop, Kind, Layer, Scene, Shape, VIEW_H, VIEW_W};
use crate::text::{Face, Fonts, Icon, IconSize};
use crate::view::View;

pub use hero::TALL_LOGO;

/// Made-up titles for the stand-in rows.
const TITLES: [&str; 18] = [
    "The Glass Harbour",
    "Northern Lights",
    "A Quiet Orchard",
    "The Cartographer",
    "City of Salt",
    "Paper Moons",
    "Low Tide",
    "Lanterns at Dusk",
    "The Last Lighthouse",
    "Morning Ferry",
    "Distant Signals",
    "Ember and Ash",
    "Winter Garden",
    "The Long Field",
    "Saltwater Hymn",
    "Echoes of the Valley",
    "Kites over Kyoto",
    "Small Hours",
];

/// Settings, open, in the rows of the section `key` is in, on its row.
fn settings_row(home: &mut Home, key: &str) {
    let place = crate::settings::words::place(key).0;
    if let Some(i) = home
        .settings
        .sections()
        .iter()
        .position(|s| s.name == place)
    {
        home.settings.section = i;
    }
    home.settings.pane = crate::settings::Pane::Rows;
    let live = home.frost_now();
    if let Some(i) = home
        .settings
        .rows(live)
        .iter()
        .position(|r| r.id == crate::settings::RowId::Setting(key.to_string()))
    {
        home.settings.row = i;
    }
}

/// Settings on Radarr and Sonarr: a made-up Radarr set up (a documentation address, a
/// made-up key's end) and connected, its entry as `hook` says; Sonarr off.
fn arr_connected(home: &mut Home, now: Duration, hook: lib::HookState) {
    use tern_api::settings::Value;
    let mut snap = home.settings.snap.clone();
    for s in &mut snap.settings {
        match s.key.as_str() {
            "radarr.url" => s.value = Value::Text("http://192.0.2.10:7878".to_string()),
            "radarr.api_key" => {
                s.value = Value::Secret {
                    set: true,
                    last4: "c0de".to_string(),
                }
            }
            _ => {}
        }
    }
    home.follow_settings(snap, None);
    settings_row(home, "radarr.url");
    home.overlay = Some(crate::home::Overlay::Settings);
    let (_, asked) = home.tick(now);
    if asked.contains(&Action::ArrStatus) {
        home.arr_status(Some(crate::requests::Statuses {
            radarr: lib::ArrState::Connected {
                version: "5.14.0.9383".to_string(),
            },
            sonarr: lib::ArrState::Off,
            radarr_hook: Some(hook),
            sonarr_hook: None,
        }));
    }
}

/// What the picture shows.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Shot {
    /// The Movies tab, the focus on the first row's second tile.
    Row,
    /// The Movies tab, the focus on the bar's Movies (its word shown).
    Bar,
    /// The Power menu open.
    Power,
    /// A file paused: the player's overlay, over a stand-in picture (bright on the left,
    /// dark on the right).
    Playing,
    /// The overlay with the audio list open.
    PlayerAudio,
    /// A skip while playing: only the thin bar.
    PlayerSkip,
    /// An episode paused: its show's logo at the top left, its name in the overlay.
    PlayerEpisode,
    /// A film paused, its facts shown (Info on): its logo at the top left.
    PlayerInfo,
    /// The folder browser in a folder of a folder, opened from a media source's Browse.
    Browser,
    /// The Movies tab on the library's rows: Resume (with its progress bars), Recently added
    /// (a watched mark), the focus on a tile.
    LibraryRow,
    /// The full list of films, sorted by title, the focus in its second row.
    LibraryAll,
    /// The library's first scan running, nothing found yet.
    LibraryScanning,
    /// Settings open on Player: its active rows, the inactive ones under them.
    Settings,
    /// Settings with the subtitles' choice open.
    SettingsChoice,
    /// Settings on System: the Auto groups, switches and numbers.
    SettingsSystem,
    /// Settings on Interface, the glass frost being adjusted (OK on it, Right once).
    SettingsAdjust,
    /// Settings on the TMDB key, the keyboard open and a made-up key part typed (its last
    /// character in the clear).
    SettingsKeyboard,
    /// Settings on the time zone, its list open on Europe's zones.
    SettingsZones,
    /// Settings on Media, Library: Explore's switch and country, the focus on Reset artwork
    /// (its line under the rows).
    SettingsLibrary,
    /// The same, the focus on the library's database: its check, or found damaged, its repair.
    SettingsStore(bool),
    /// Settings on "Suspend with CEC", the switch on (`true`), or on a box that can't sleep.
    SettingsSuspend(bool),
    /// Settings on the picture cache's size: so many MB held of so many, its slider adjusted.
    SettingsCache(u32, u32, bool),
    /// Settings on Requests: a made-up Radarr set up and connected, Sonarr off, the focus on
    /// Radarr's URL (its line under the rows).
    SettingsRequests,
    /// The same, Radarr's entry: its dialog, the entry on, or a failure.
    SettingsHook(HookShot),
    /// The same, Radarr's quality profile's pick list: loaded, or Radarr not answering.
    SettingsPick(bool),
    /// Settings on Media sources: made-up sources in each state, the focus on the invalid
    /// one (the line under the rows says why).
    Sources,
    /// A media source's editor over the list: an SMB source with its password set, its host
    /// edited into one Tern refuses (the refusal's line), the focus on its path.
    SourcesEditor,
    /// Not Home: the glass's reference set-up (`glass_reference`), to hold beside the look
    /// it is drawn after.
    GlassRef,
    /// Not Home: the second set-up (`glass_reference_2`).
    GlassRef2,
    /// The library with its artwork: the Movies tab's rows of posters, the focus on one
    /// (`RowAt` says which).
    ArtRow(RowAt),
    /// The hero: its backdrop behind Home, its logo, facts and overview, Play focused.
    ArtHero,
    /// The TV tab's Resume as wide stills, the focus on one.
    ArtTv,
    /// A show's seasons and episodes, opened from the TV's full list.
    ArtShow,
    /// The same, the focus on the series' Options bubble.
    ArtShowBubble,
    /// The same, an episode's options open (Left on it).
    ArtShowEpisode,
    /// The same, the episode's row that far aside (percent).
    ArtShowAside(u8),
    /// Home's Movies, the clock bar's circles there: how full the scan's and the downloads'
    /// are (percent; 255: not there).
    Busy(u8, u8),
    /// The show's screen, Sonarr having seasons of it not all there: Request more at the
    /// bar's right (`true`: OK on it, the seasons listed).
    ArtShowMore(bool),
    /// A film's own screen, its Options menu open.
    ArtDetail,
    /// The arrival notice: on Home's hero, or over a file playing (its overlay up when the
    /// title wasn't asked for); a title asked for through Tern ("Downloaded: …") or not.
    Notice { player: bool, requested: bool },
    /// A film's screen from the hero's Details, its file read (Dolby Vision over HDR10 with
    /// HDR10+, TrueHD Atmos and more): [`InfoShot`] says which film and where.
    DetailInfo(InfoShot),
    /// The hero's card with Details focused (0), the film's screen it opens (100), or the
    /// change between them that far (percent of the morph: its Details becoming Options).
    HeroMorph(u8),
    /// A title's details sliding in from a hero's Details, or back out on Back
    /// ([`SlideShot`]): the frame `pct` percent through the change (going back: the
    /// opening's frame as far open, `pct` percent through going back).
    Slide(SlideShot, u8, bool),
    /// A film's versions and collections ([`versions::VersionsShot`]).
    Versions(versions::VersionsShot),
    /// Its artwork to choose from.
    ArtChoose,
    /// The full list of films as posters.
    ArtAll,
    /// The Movies tab's hero moved quickly over titles whose backdrops come late: the frame
    /// at that step of [`late_backdrops`] (0 to 5).
    LateBackdrop(u8),
    /// The Explore tab's Movies half: its switch, the hero's buttons, Popular and Top rated,
    /// the focus on a film the library has.
    Explore,
    /// The Explore tab with the ratings' icons all white (`ui.ratings.icons` mono).
    ExploreMono,
    /// The Explore tab, the focus on Top rated's window chooser moved to a window not
    /// answered yet (its stand-ins).
    ExploreWindow,
    /// The Explore tab without a TMDB key: each row says what to do.
    ExploreNoKey,
    /// An Explore film not in the library, on its own screen, its details come.
    ExploreDetail,
    /// The same film requested: Radarr added it (the button says so, inactive).
    ExploreRequested,
    /// A title's state on its instance: the film downloading, or the show downloaded.
    ExploreState(StateShot),
    /// The Explore tab's TV half, the focus on its switch; the hero a show the library
    /// hasn't (its Play dimmed).
    ExploreTv,
    /// An Explore show not in the library, on its own screen, its details come (seasons,
    /// years, creators).
    ExploreDetailShow,
    /// The Search tab: a word typed, the library's titles and TMDB's (made up), the focus on
    /// a result.
    Search,
    /// The Search tab without a TMDB key: the library's titles alone, the line saying so,
    /// the focus on the keyboard.
    SearchNoKey,
    /// The first-start wizard, or Settings' SSH rows (`SetupShot`).
    Setup(SetupShot),
    /// Subtitles got online ([`subtitles::SubtitlesShot`]).
    Subtitles(subtitles::SubtitlesShot),
    /// A list's scroll bar, over the scene that has the list.
    Bars(bars::BarsShot),
    /// The chapters' marks on the seek bars, and Settings on the skip without any.
    Chapters(chapters::ChaptersShot),
    /// What an episode offers over the video: the skip button, the next one's card.
    Offers(upnext::OffersShot),
    /// Explore's hero, over the scene that has its half.
    Hero(hero::HeroShot),
}

/// Where `Shot::ArtRow` has the focus.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RowAt {
    /// The last row ("Top rated"), a few posters in: more above.
    Last,
    /// "Top rated"'s window chooser at its title, focused.
    TopWindow,
    /// The first row, its third tile: Top waits below unseen, more below.
    First,
    /// As `First` with both of the corner's carets shown (no shelf has three rows now: the
    /// view is set so, to show the two together).
    Both,
}

/// What of the setup `Shot::Setup` shows.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SetupShot {
    /// The wizard's Welcome.
    Welcome,
    /// The wizard on its way from one step to another, this far (percent).
    Turn(WizardTurn, u8),
    /// "How would you like to set up Tern?", the phone focused.
    Choice,
    /// The phone's screen: the QR code (the API's fake's made-up address), the code, the time
    /// left, three sections the phone saved (TMDB's checked, Radarr's not answering,
    /// WireGuard's connecting).
    Phone,
    /// A part on the TV: the media sources, Settings' rows scoped, Next last.
    Tv,
    /// SSH: Off or On (on now, with the image's password).
    Ssh,
    /// SSH on: change the password or keep the default.
    Change,
    /// The new password typed (as dots) on the keyboard.
    Password,
    /// The summary: what is set and skipped, SSH on with the default password, warned.
    Summary,
    /// Settings > Network, WireGuard connected, SSH on with the default password and its
    /// warning: the focus on "Change SSH password".
    NetworkSsh,
    /// The same, on the section's last row: the wait for the network at start.
    NetworkEnd,
    /// Settings > Network with nothing set up: no config, SSH off.
    NetworkNone,
    /// One of LibreELEC's old sections, by its name: inactive rows only.
    Old(&'static str),
    /// Settings > Network: WireGuard's rows, or its config's phone screen.
    WireGuard(WireGuardShot),
    /// Settings > System: the weekly backups.
    Backup(backup::BackupShot),
}

/// WireGuard's shots (a made-up server's documentation name).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WireGuardShot {
    /// No config: "Not set up", the focus on the switch.
    None,
    Connecting,
    Connected,
    /// No answer from the server: why and what it means, in the warm red.
    Failed,
    /// Connected, two of the config's lines not used, named.
    Ignored,
    /// Remove chosen once: "Press OK again to remove".
    Remove,
    /// The phone's screen alone, the page open.
    Phone,
    /// The same, the phone's config saved.
    PhoneSaved,
    /// The same, the phone's config refused.
    PhoneRefused,
    /// The same for a box with a config, its page closed after its time.
    PhoneClosed,
}

/// A turn of the wizard's, for [`SetupShot::Turn`]: onto its first part on the TV (Continue
/// on the TV), back from it, and on to the next part.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WizardTurn {
    Tv,
    Back,
    Part,
}

/// Where a title's details are opened from, for [`Shot::Slide`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SlideShot {
    /// The Movies tab's hero: a film's details.
    Movies,
    /// A film's tile on Top rated: the title's hero first, then its Details.
    Tile,
    /// A film's tile on Recently added: its hero brought down as Up does, the rows going
    /// down out of the frame (OK), and back (Back).
    Recent,
    /// A series' tile on TV's Continue: the same.
    Series,
    /// A film from the Search tab's results: its hero, then its Details.
    Search,
    /// Explore's hero, a film not in the library.
    ExploreHero,
    /// An Explore poster not in the library: its hero, then its Details.
    ExploreTitle,
    /// Explore's TV hero on a show the library has: its seasons and episodes.
    Show,
    /// An Explore poster not in the library: its hero brought down as Up does, the rows
    /// going down out of the frame (OK), and back (Back).
    Poster,
    /// A collection's card on Recently added: the cross-fade into its view, and back.
    Collection,
    /// A film in a collection's view: as `Recent`.
    Member,
    /// As `Recent`, the film's overview so many characters long; its Details from its hero
    /// (`true`).
    Story(usize, bool),
}

impl SlideShot {
    fn parse(s: &str) -> Option<SlideShot> {
        Some(match s {
            "movies" => SlideShot::Movies,
            "tile" => SlideShot::Tile,
            "recent" => SlideShot::Recent,
            "series" => SlideShot::Series,
            "search" => SlideShot::Search,
            "explore" => SlideShot::ExploreHero,
            "title" => SlideShot::ExploreTitle,
            "show" => SlideShot::Show,
            "poster" => SlideShot::Poster,
            "collection" => SlideShot::Collection,
            "member" => SlideShot::Member,
            // six lines, about as long as TMDB's get, longer than the hero has room for
            "six" => SlideShot::Story(500, false),
            "long" => SlideShot::Story(1000, false),
            "endless" => SlideShot::Story(1800, false),
            "sixdetails" => SlideShot::Story(500, true),
            "longdetails" => SlideShot::Story(1000, true),
            _ => return None,
        })
    }
}

impl Shot {
    pub fn parse(s: &str) -> Option<Shot> {
        if let Some(v) = versions::VersionsShot::parse(s) {
            return Some(Shot::Versions(v));
        }
        if let Some(v) = subtitles::SubtitlesShot::parse(s) {
            return Some(Shot::Subtitles(v));
        }
        if let Some(v) = bars::BarsShot::parse(s) {
            return Some(Shot::Bars(v));
        }
        if let Some(v) = chapters::ChaptersShot::parse(s) {
            return Some(Shot::Chapters(v));
        }
        if let Some(v) = backup::BackupShot::parse(s) {
            return Some(Shot::Setup(SetupShot::Backup(v)));
        }
        if let Some(v) = upnext::OffersShot::parse(s) {
            return Some(Shot::Offers(v));
        }
        if let Some(v) = hero::HeroShot::parse(s) {
            return Some(Shot::Hero(v));
        }
        // wizard-turn-<tv|back|part>-<percent>
        if let Some(rest) = s.strip_prefix("wizard-turn-") {
            let (way, pct) = rest.split_once('-')?;
            let way = match way {
                "tv" => WizardTurn::Tv,
                "back" => WizardTurn::Back,
                "part" => WizardTurn::Part,
                _ => return None,
            };
            let pct: u8 = pct.parse().ok()?;
            return Some(Shot::Setup(SetupShot::Turn(way, pct.min(100))));
        }
        // slide-<place>-<open|close>-<percent>
        if let Some(percent) = s.strip_prefix("art-show-aside-") {
            return Some(Shot::ArtShowAside(percent.parse().ok()?));
        }
        if let Some(rest) = s.strip_prefix("settings-cache-") {
            let mut it = rest.split('-');
            let (held, of) = (it.next()?.parse().ok()?, it.next()?.parse().ok()?);
            return Some(Shot::SettingsCache(held, of, it.next() == Some("adjust")));
        }
        if let Some(rest) = s.strip_prefix("busy-") {
            let (scan, fetch) = rest.split_once('-')?;
            return Some(Shot::Busy(scan.parse().ok()?, fetch.parse().ok()?));
        }
        if let Some(rest) = s.strip_prefix("slide-") {
            let mut it = rest.split('-');
            let place = SlideShot::parse(it.next()?)?;
            let back = match it.next()? {
                "open" => false,
                "close" => true,
                _ => return None,
            };
            let pct: u8 = it.next()?.parse().ok()?;
            return Some(Shot::Slide(place, pct.min(100), back));
        }
        match s {
            "row" => Some(Shot::Row),
            "bar" => Some(Shot::Bar),
            "power" => Some(Shot::Power),
            "playing" | "player-overlay" => Some(Shot::Playing),
            "player-audio" => Some(Shot::PlayerAudio),
            "player-skip" => Some(Shot::PlayerSkip),
            "player-episode" => Some(Shot::PlayerEpisode),
            "player-info" => Some(Shot::PlayerInfo),
            "browser" => Some(Shot::Browser),
            "library-row" => Some(Shot::LibraryRow),
            "library-all" => Some(Shot::LibraryAll),
            "library-scanning" => Some(Shot::LibraryScanning),
            "settings" => Some(Shot::Settings),
            "settings-choice" => Some(Shot::SettingsChoice),
            "settings-system" => Some(Shot::SettingsSystem),
            "settings-adjust" => Some(Shot::SettingsAdjust),
            "settings-keyboard" => Some(Shot::SettingsKeyboard),
            "settings-zones" => Some(Shot::SettingsZones),
            "settings-library" => Some(Shot::SettingsLibrary),
            "settings-store" => Some(Shot::SettingsStore(false)),
            "settings-store-damaged" => Some(Shot::SettingsStore(true)),
            "settings-suspend" => Some(Shot::SettingsSuspend(true)),
            "settings-suspend-none" => Some(Shot::SettingsSuspend(false)),
            "settings-requests" => Some(Shot::SettingsRequests),
            "settings-hook" => Some(Shot::SettingsHook(HookShot::Confirm)),
            "settings-hook-on" => Some(Shot::SettingsHook(HookShot::On)),
            "settings-hook-failed" => Some(Shot::SettingsHook(HookShot::Failed)),
            "sources" => Some(Shot::Sources),
            "sources-editor" => Some(Shot::SourcesEditor),
            "glass-ref" => Some(Shot::GlassRef),
            "glass-ref2" => Some(Shot::GlassRef2),
            "art-row" => Some(Shot::ArtRow(RowAt::Last)),
            "art-row-first" => Some(Shot::ArtRow(RowAt::First)),
            "art-carets-both" => Some(Shot::ArtRow(RowAt::Both)),
            "art-top" => Some(Shot::ArtRow(RowAt::TopWindow)),
            "art-hero" => Some(Shot::ArtHero),
            "backdrop-late-0" => Some(Shot::LateBackdrop(0)),
            "backdrop-late-1" => Some(Shot::LateBackdrop(1)),
            "backdrop-late-2" => Some(Shot::LateBackdrop(2)),
            "backdrop-late-3" => Some(Shot::LateBackdrop(3)),
            "backdrop-late-4" => Some(Shot::LateBackdrop(4)),
            "backdrop-late-5" => Some(Shot::LateBackdrop(5)),
            "art-tv" => Some(Shot::ArtTv),
            "art-show" => Some(Shot::ArtShow),
            "art-show-bubble" => Some(Shot::ArtShowBubble),
            "art-show-episode" => Some(Shot::ArtShowEpisode),
            "seasons-tv" => Some(Shot::ArtShowMore(false)),
            "seasons-tv-open" => Some(Shot::ArtShowMore(true)),
            "art-detail" => Some(Shot::ArtDetail),
            "art-detail-info" => Some(Shot::DetailInfo(InfoShot::Rest)),
            "art-detail-info-short" => Some(Shot::DetailInfo(InfoShot::ShortPlot)),
            "art-detail-info-plot" => Some(Shot::DetailInfo(InfoShot::LongPlot)),
            "art-detail-info-file" => Some(Shot::DetailInfo(InfoShot::LongFile(0))),
            "art-detail-info-file-under" => Some(Shot::DetailInfo(InfoShot::LongFile(1))),
            "art-detail-info-file-past" => Some(Shot::DetailInfo(InfoShot::LongFile(2))),
            "notice-home" => Some(Shot::Notice {
                player: false,
                requested: false,
            }),
            "notice-home-requested" => Some(Shot::Notice {
                player: false,
                requested: true,
            }),
            "notice-player" => Some(Shot::Notice {
                player: true,
                requested: false,
            }),
            "notice-player-requested" => Some(Shot::Notice {
                player: true,
                requested: true,
            }),
            "hero-card" => Some(Shot::HeroMorph(0)),
            "hero-details" => Some(Shot::HeroMorph(100)),
            "hero-morph-25" => Some(Shot::HeroMorph(25)),
            "hero-morph-50" => Some(Shot::HeroMorph(50)),
            "hero-morph-75" => Some(Shot::HeroMorph(75)),
            "art-choose" => Some(Shot::ArtChoose),
            "art-all" => Some(Shot::ArtAll),
            "explore" => Some(Shot::Explore),
            "explore-mono" => Some(Shot::ExploreMono),
            "explore-window" => Some(Shot::ExploreWindow),
            "explore-nokey" => Some(Shot::ExploreNoKey),
            "explore-detail" => Some(Shot::ExploreDetail),
            "explore-requested" => Some(Shot::ExploreRequested),
            "explore-downloading" => Some(Shot::ExploreState(StateShot::FilmDownloading)),
            "explore-downloaded-show" => Some(Shot::ExploreState(StateShot::ShowDownloaded)),
            "seasons-new" => Some(Shot::ExploreState(StateShot::ShowNew)),
            "seasons-explore" => Some(Shot::ExploreState(StateShot::ShowPartly(false))),
            "seasons-explore-open" => Some(Shot::ExploreState(StateShot::ShowPartly(true))),
            "settings-pick" => Some(Shot::SettingsPick(true)),
            "settings-pick-failed" => Some(Shot::SettingsPick(false)),
            "explore-tv" => Some(Shot::ExploreTv),
            "explore-detail-show" => Some(Shot::ExploreDetailShow),
            "search" => Some(Shot::Search),
            "search-nokey" => Some(Shot::SearchNoKey),
            "wizard-welcome" => Some(Shot::Setup(SetupShot::Welcome)),
            "wizard-choice" => Some(Shot::Setup(SetupShot::Choice)),
            "wizard-phone" => Some(Shot::Setup(SetupShot::Phone)),
            "wizard-tv" => Some(Shot::Setup(SetupShot::Tv)),
            "wizard-ssh" => Some(Shot::Setup(SetupShot::Ssh)),
            "wizard-change" => Some(Shot::Setup(SetupShot::Change)),
            "wizard-password" => Some(Shot::Setup(SetupShot::Password)),
            "wizard-summary" => Some(Shot::Setup(SetupShot::Summary)),
            "settings-ssh" => Some(Shot::Setup(SetupShot::NetworkSsh)),
            "settings-network-end" => Some(Shot::Setup(SetupShot::NetworkEnd)),
            "settings-network-none" => Some(Shot::Setup(SetupShot::NetworkNone)),
            "settings-old-network" => Some(Shot::Setup(SetupShot::Old("LibreELEC: Network"))),
            "settings-old-services" => Some(Shot::Setup(SetupShot::Old("LibreELEC: Services"))),
            "wireguard-none" => Some(Shot::Setup(SetupShot::WireGuard(WireGuardShot::None))),
            "wireguard-connecting" => {
                Some(Shot::Setup(SetupShot::WireGuard(WireGuardShot::Connecting)))
            }
            "wireguard-connected" => {
                Some(Shot::Setup(SetupShot::WireGuard(WireGuardShot::Connected)))
            }
            "wireguard-failed" => Some(Shot::Setup(SetupShot::WireGuard(WireGuardShot::Failed))),
            "wireguard-ignored" => Some(Shot::Setup(SetupShot::WireGuard(WireGuardShot::Ignored))),
            "wireguard-remove" => Some(Shot::Setup(SetupShot::WireGuard(WireGuardShot::Remove))),
            "wireguard-phone" => Some(Shot::Setup(SetupShot::WireGuard(WireGuardShot::Phone))),
            "wireguard-phone-saved" => {
                Some(Shot::Setup(SetupShot::WireGuard(WireGuardShot::PhoneSaved)))
            }
            "wireguard-phone-refused" => Some(Shot::Setup(SetupShot::WireGuard(
                WireGuardShot::PhoneRefused,
            ))),
            "wireguard-phone-closed" => Some(Shot::Setup(SetupShot::WireGuard(
                WireGuardShot::PhoneClosed,
            ))),
            _ => None,
        }
    }
}

/// The title on screen's state, as its instance would answer it (made-up progress).
fn title_state(home: &mut Home, which: StateShot, now: Duration) {
    let (seasons, open) = match which {
        StateShot::ShowNew => (
            vec![
                arr_season(0, 0, 2, 0, false, 0),
                arr_season(1, 0, 8, 0, false, 0),
                arr_season(2, 0, 10, 0, false, 0),
                arr_season(3, 0, 10, 0, false, 0),
            ],
            true,
        ),
        StateShot::ShowPartly(open) => (partly_seasons(), open),
        StateShot::FilmDownloading | StateShot::ShowDownloaded => (Vec::new(), false),
    };
    let state = match which {
        StateShot::ShowNew => lib::TitleState::NotThere,
        StateShot::ShowPartly(_) => lib::TitleState::Downloading {
            percent: 30,
            eta: Some(Duration::from_secs(10 * 60)),
            episodes: Some(lib::EpisodeCount {
                files: 14,
                episodes: 18,
            }),
        },
        StateShot::FilmDownloading => lib::TitleState::Downloading {
            percent: 45,
            eta: Some(Duration::from_secs(12 * 60)),
            episodes: None,
        },
        StateShot::ShowDownloaded => lib::TitleState::Downloaded {
            episodes: Some(lib::EpisodeCount {
                files: 8,
                episodes: 10,
            }),
        },
    };
    // asked afresh (an earlier tick of the scene may have asked already)
    home.requests.close();
    let (_, asked) = home.tick(now);
    for a in asked {
        if let Action::ArrTitleState(kind, tmdb) = a {
            home.arr_title_state(kind, tmdb, Ok(state.clone()), seasons.clone(), now);
        }
    }
    if open {
        home.key(Key::Select, false, now);
    }
}

/// A season as Sonarr counts it (made up).
fn arr_season(
    number: u16,
    episodes: u32,
    total: u32,
    files: u32,
    monitored: bool,
    downloading: u32,
) -> lib::ArrSeason {
    lib::ArrSeason {
        number,
        special: number == 0,
        episodes,
        total,
        files,
        monitored,
        downloading,
        complete: if monitored {
            files >= episodes
        } else {
            files >= total
        },
    }
}

/// A show's seasons, some there, one downloading, some not asked for.
fn partly_seasons() -> Vec<lib::ArrSeason> {
    vec![
        arr_season(0, 0, 3, 0, false, 0),
        arr_season(1, 10, 10, 10, true, 0),
        arr_season(2, 8, 8, 4, true, 2),
        arr_season(3, 0, 10, 0, false, 0),
        arr_season(4, 0, 10, 0, false, 0),
    ]
}

/// The show's screen open: Sonarr's answer of it (made up), Request more focused from the
/// bar, and opened (`open`).
fn show_more(home: &mut Home, open: bool, now: Duration) {
    if let Some(d) = home.show.as_mut().and_then(|v| v.item.details.as_mut()) {
        d.tmdb_id = Some(950_001);
    }
    let (_, asked) = home.tick(now);
    for a in asked {
        if let Action::ArrTitleState(kind, tmdb) = a {
            let state = lib::TitleState::Downloaded {
                episodes: Some(lib::EpisodeCount {
                    files: 10,
                    episodes: 18,
                }),
            };
            home.arr_title_state(kind, tmdb, Ok(state), partly_seasons(), now);
        }
    }
    // up to the bar, Right past its seasons
    for _ in 0..12 {
        if home.show.as_ref().is_none_or(|v| v.chooser) {
            break;
        }
        home.key(Key::Up, false, now);
    }
    for _ in 0..12 {
        if home.show.as_ref().is_none_or(|v| v.more) {
            break;
        }
        home.key(Key::Right, false, now);
    }
    if open {
        home.key(Key::Select, false, now);
    }
}

/// What `Shot::ExploreState` shows.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum StateShot {
    /// The film on its screen, Radarr downloading it (made-up progress and time left).
    FilmDownloading,
    /// The show on its screen, Sonarr having some of its episodes.
    ShowDownloaded,
    /// The show, not on Sonarr: OK on Request, its seasons (TMDB's) listed.
    ShowNew,
    /// The show, Sonarr having some seasons of it: Request more (`true`: OK on it, the
    /// seasons not all there listed).
    ShowPartly(bool),
}

/// What of Radarr's entry `Shot::SettingsHook` shows.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum HookShot {
    /// OK on the row: the confirmation, filled from a made-up preview.
    Confirm,
    /// The entry on (the row's value), the focus on it.
    On,
    /// Add pressed, and Radarr's test call failed.
    Failed,
}

/// The made-up library's films: each title with a year; some in progress, some watched.
fn films() -> Vec<Item> {
    let min = |m: u64| Duration::from_secs(m * 60);
    TITLES
        .iter()
        .enumerate()
        .map(|(i, t)| {
            let n = i as u64;
            let resume = match i {
                1 => Some(min(38)),
                4 => Some(min(92)),
                9 => Some(min(12)),
                _ => None,
            };
            let watched = matches!(i, 2 | 6 | 13);
            Item {
                id: ItemId(n + 1),
                title: Title::Film {
                    title: (*t).to_string(),
                    edition: None,
                    part: None,
                },
                year: Some(1988 + (n * 7 % 37) as u16),
                state: UserState {
                    resume,
                    duration: (resume.is_some() || watched).then_some(min(104 + n % 5 * 9)),
                    watched,
                },
                artwork: None,
                show: None,
                matched: MatchState::NotAsked,
                details: None,
                show_details: None,
            }
        })
        .collect()
}

/// The made-up library's episodes: a show's first season.
fn episodes() -> Vec<Item> {
    const HINTS: [&str; 8] = [
        "Arrival",
        "Paper Cranes",
        "The Night Market",
        "",
        "Rain on the River",
        "Two Bridges",
        "",
        "Departure",
    ];
    HINTS
        .iter()
        .enumerate()
        .map(|(i, h)| {
            let e = i as u16 + 1;
            Item {
                id: ItemId(100 + u64::from(e)),
                title: Title::Episode {
                    show: "Kites over Kyoto".to_string(),
                    season: Some(1),
                    episodes: vec![e],
                    hint: (!h.is_empty()).then(|| (*h).to_string()),
                    aired: None,
                },
                year: Some(2021),
                state: UserState {
                    resume: (e == 3).then_some(Duration::from_secs(14 * 60)),
                    duration: (e <= 3).then_some(Duration::from_secs(48 * 60)),
                    watched: e < 3,
                },
                artwork: None,
                show: None,
                matched: MatchState::NotAsked,
                details: None,
                show_details: None,
            }
        })
        .collect()
}

/// What the made-up films are about (made up).
const ABOUT: [&str; 3] = [
    "A harbour town's last glassblower teaches an apprentice who would rather leave, until \
     the winter storms shut the only road out and the furnace must be kept alight.",
    "Two lighthouse keepers on opposite shores signal to each other for thirty years and \
     never meet.",
    "A mapmaker is asked to draw a city that doesn't exist yet, and finds it on the old \
     charts.",
];

/// The made-up films with what TMDB would say of them and the API's fake's pictures (its
/// posters 11, 21, 31; backdrops 12, 22, 32; logos 13 and 33): every sixth unmatched, so
/// the generated pattern shows where there is no picture.
fn art_films() -> Vec<Item> {
    let mut items = films();
    for (i, item) in items.iter_mut().enumerate() {
        if i % 6 == 5 {
            item.matched = MatchState::Unmatched;
            continue;
        }
        let k = (i % 3) as u64;
        item.matched = MatchState::Matched;
        item.artwork = Some(Box::new(Artwork {
            poster: Some(PictureId(11 + 10 * k)),
            backdrop: Some(PictureId(12 + 10 * k)),
            logo: [
                Some(PictureId(13)),
                Some(PictureId(33)),
                Some(PictureId(13)),
            ][k as usize],
            still: None,
        }));
        let (title, _) = crate::library::words::tile_lines(item);
        item.details = Some(Box::new(Details {
            title,
            year: item.year,
            overview: Some(ABOUT[i % ABOUT.len()].to_string()),
            runtime: Some(Duration::from_secs((92 + i as u64 * 7 % 40) * 60)),
            genres: [
                ["Drama", "Romance"],
                ["Mystery", "Drama"],
                ["Adventure", "Family"],
            ][k as usize]
                .iter()
                .map(|g| g.to_string())
                .collect(),
            certification: Some(["12", "PG-13", "U"][k as usize].to_string()),
            ratings: made_up_ratings(i),
            ..Details::default()
        }));
    }
    items
}

/// Made-up ratings: every source, some under Rotten Tomatoes' line, some missing.
fn made_up_ratings(i: usize) -> lib::Ratings {
    let s = |value: u8| Some(lib::Score { value, votes: None });
    match i % 4 {
        0 => lib::Ratings {
            imdb: s(78),
            rt_critics: s(92),
            rt_audience: s(86),
        },
        1 => lib::Ratings {
            imdb: s(61),
            rt_critics: s(41),
            rt_audience: s(55),
        },
        2 => lib::Ratings {
            imdb: s(70),
            rt_critics: None,
            rt_audience: s(73),
        },
        _ => lib::Ratings::default(),
    }
}

/// Made-up Explore films (none real): `n` of them from `from`, each with ratings; with
/// `library`, the second, third and sixth are the library's films of these ids (one in
/// progress, two watched, as `films` has them); the fourth has no pictures.
fn explore_films(from: u64, n: usize, library: Option<&[Item]>) -> Vec<lib::ExploreItem> {
    const NAMES: [&str; 10] = [
        "Harbour of Small Lights",
        "The Quiet Cartographer",
        "Copper Lanterns at Dusk",
        "A Map of Rain",
        "Sixteen Bridges",
        "The Salt Garden",
        "The Gulls of Low Tide",
        "Lantern Season",
        "Glass Meridian",
        "The Last Ferry Home",
    ];
    (0..n)
        .map(|i| {
            let k = (i % 4) as u64;
            let (poster, backdrop) = match k {
                0 => (Some(61), Some(62)),
                3 if i == 3 => (None, None),
                k => (Some(11 + 10 * (k - 1)), Some(12 + 10 * (k - 1))),
            };
            let own = library.and_then(|l| {
                let id = match i {
                    1 => 2,
                    2 => 3,
                    5 => 7,
                    _ => return None,
                };
                l.iter().find(|it| it.id == ItemId(id))
            });
            lib::ExploreItem {
                kind: lib::Kind::Films,
                tmdb_id: from + i as u64,
                title: own.map_or_else(
                    || NAMES[(i + from as usize) % NAMES.len()].to_string(),
                    |it| crate::library::words::tile_lines(it).0,
                ),
                year: Some(2026 - (i as u16 % 3)),
                overview: Some(ABOUT[i % ABOUT.len()].to_string()),
                poster: poster.map(PictureId),
                backdrop: backdrop.map(PictureId),
                ratings: made_up_ratings(i),
                rank: i as u16 + 1,
                in_library: own.map(|it| it.id),
            }
        })
        .collect()
}

/// The Explore tab as the core would answer it for a shot (the library films behind the
/// list's own answered from `library`), the focus moved by `keys`.
fn explore(home: &mut Home, library: &[Item], keys: &[Key], now: Duration) {
    let list = |items| {
        Ok(lib::Explore {
            items,
            by: Some(lib::RatingSource::Imdb),
            refreshing: false,
        })
    };
    for k in [Key::Up, Key::Right, Key::Right] {
        home.key(k, false, now);
    }
    let asked = home.explore_answered(
        lib::ExploreList::Popular,
        list(explore_films(700, 10, Some(library))),
    );
    home.explore_answered(
        lib::ExploreList::TopRated(lib::Window::Year),
        list(explore_films(800, 10, None)),
    );
    for a in asked {
        if let Action::AskItem(id) = a
            && let Some(item) = library.iter().find(|i| i.id == id)
        {
            home.item_answered(item, now);
        }
    }
    for k in keys {
        home.key(*k, false, now);
    }
    // the hero follows the film the focus rests on
    home.tick(now);
    home.tick(now + crate::home::HERO_FOLLOWS_AFTER);
}

/// The Search tab as the core would answer a word typed (made-up titles, none real): three
/// of the library's (one in progress, one watched), then TMDB's four, or (`no_key`) the
/// library's alone with no TMDB key; the focus on the second result, or on the keyboard.
fn search(home: &mut Home, no_key: bool, now: Duration) {
    use lib::{SearchEntry, SearchResults, SearchTitle, TmdbSearch, TmdbUnavailable};
    for k in [Key::Up, Key::Left, Key::Select] {
        home.key(k, false, now);
    }
    // the word typed key by key on the grid
    for ch in "harbour".chars() {
        let at = crate::keyboard::SEARCH
            .rows
            .iter()
            .enumerate()
            .find_map(|(r, row)| {
                row.iter()
                    .position(|(c, _)| *c == crate::keyboard::Cap::Char(ch))
                    .map(|a| (r, a))
            });
        if let Some((r, a)) = at {
            home.search.kb.row = r;
            home.search.kb.at = a;
            home.key(Key::Select, false, now);
        }
    }
    let names = [
        "The Harbour Keeper",
        "Harbour Lights at Noon",
        "Winter Harbour",
    ];
    let mut entries: Vec<SearchEntry> = art_films()
        .into_iter()
        .take(3)
        .zip(names)
        .map(|(mut item, name)| {
            item.title = Title::Film {
                title: name.to_string(),
                edition: None,
                part: None,
            };
            if let Some(d) = item.details.as_mut() {
                d.title = name.to_string();
            }
            SearchEntry::Local(item)
        })
        .collect();
    let remote = [
        ("Harbour Nights", Some(61), Some(74)),
        ("Glass Harbour", Some(21), Some(68)),
        ("A Harbour in Rain", None, None),
        ("Harbour Song", Some(31), Some(81)),
    ];
    if !no_key {
        entries.extend(remote.iter().enumerate().map(|(i, (title, poster, vote))| {
            SearchEntry::Remote(SearchTitle {
                kind: lib::Kind::Films,
                tmdb_id: 900 + i as u64,
                title: (*title).to_string(),
                original_title: None,
                year: Some(2024 - i as u16),
                overview: None,
                poster: poster.map(PictureId),
                backdrop: None,
                ratings: lib::Ratings::default(),
                tmdb_vote: vote.map(|value| lib::Score { value, votes: None }),
            })
        }));
    }
    let tmdb = if no_key {
        TmdbSearch::Unavailable(TmdbUnavailable::NoKey)
    } else {
        TmdbSearch::Done
    };
    home.search_answered(Ok(SearchResults { entries, tmdb }));
    if !no_key {
        // over to the results, on the second
        home.search.kb.at = 5;
        home.key(Key::Right, false, now);
        home.key(Key::Right, false, now);
    }
}

/// Made-up Explore shows (none real): `n` of them from `from`, each with ratings; the second
/// the library's show (`art_show`); the fourth with no pictures.
fn explore_shows(from: u64, n: usize) -> Vec<lib::ExploreItem> {
    const NAMES: [&str; 8] = [
        "Tidewater Station",
        "Kites over Kyoto",
        "The Long Ledger",
        "Copper Valley",
        "Night Ferry Diaries",
        "Five Small Kingdoms",
        "The Orchard Keepers",
        "Lamplight Lane",
    ];
    let own = art_show();
    (0..n)
        .map(|i| {
            let (poster, backdrop) = match i % 4 {
                0 => (Some(63), Some(64)),
                1 => (Some(51), Some(52)),
                3 if i == 3 => (None, None),
                k => (Some(11 + 10 * (k as u64)), Some(12 + 10 * (k as u64))),
            };
            let ours = i == 1;
            lib::ExploreItem {
                kind: lib::Kind::Shows,
                tmdb_id: from + i as u64,
                title: NAMES[i % NAMES.len()].to_string(),
                year: Some(2019 + (i as u16 % 6)),
                overview: Some(ABOUT[(i + 1) % ABOUT.len()].to_string()),
                poster: poster.map(PictureId),
                backdrop: backdrop.map(PictureId),
                ratings: made_up_ratings(i),
                rank: i as u16 + 1,
                in_library: ours.then_some(own.id),
            }
        })
        .collect()
}

/// The Explore tab's TV half as the core would answer it for a shot: the Movies half first
/// (`explore`), then the switch turned to TV, its lists and the library's show answered; the
/// focus (on the switch) moved by `keys`.
fn explore_tv(home: &mut Home, keys: &[Key], now: Duration) {
    // Down from the quad-bar: the switch; Right: TV
    explore(home, &art_films(), &[Key::Down, Key::Right], now);
    let list = |items| {
        Ok(lib::Explore {
            items,
            by: Some(lib::RatingSource::Imdb),
            refreshing: false,
        })
    };
    let asked = home.explore_answered(lib::ExploreList::PopularShows, list(explore_shows(900, 8)));
    home.explore_answered(
        lib::ExploreList::TopRatedShows(lib::Window::Year),
        list(explore_shows(950, 8)),
    );
    for a in asked {
        if let Action::AskItem(id) = a
            && id == art_show().id
        {
            home.item_answered(&art_show(), now);
        }
    }
    for k in keys {
        home.key(*k, false, now);
    }
    let later = now + Duration::from_secs(1);
    home.tick(later);
    home.tick(later + crate::home::HERO_FOLLOWS_AFTER);
}

/// The made-up show: its id, what TMDB would say of it, the fake's pictures (poster 51,
/// backdrop 52, logo 53).
const SHOW: ShowId = ShowId(1);

fn show_details() -> Details {
    Details {
        title: "Kites over Kyoto".to_string(),
        year: Some(2021),
        overview: Some(
            "A kite maker's daughter comes home to run the family workshop for one last \
             festival season."
                .to_string(),
        ),
        runtime: Some(Duration::from_secs(48 * 60)),
        genres: vec!["Drama".to_string(), "Comedy".to_string()],
        certification: Some("12".to_string()),
        creators: vec!["Petra Vale".to_string(), "Anselm Rook".to_string()],
        cast: [
            "Marguerite Okonkwo-Hale",
            "Tomas Lindqvist-Arai",
            "Ines Calder",
            "Joon Whitlock",
        ]
        .map(|name| lib::CastMember {
            name: name.to_string(),
            character: None,
            profile: None,
        })
        .to_vec(),
        date: Some(Date {
            year: 2021,
            month: 4,
            day: 1,
        }),
        ..Details::default()
    }
}

fn show_art(still: Option<u64>) -> Option<Box<Artwork>> {
    Some(Box::new(Artwork {
        poster: Some(PictureId(51)),
        backdrop: Some(PictureId(52)),
        logo: Some(PictureId(53)),
        still: still.map(PictureId),
    }))
}

/// The made-up episodes, matched: each with its still (the fake's 54 and 55) and its own
/// details, the show's beside them; `from` its first id, `season` its season.
fn art_episodes(from: u64, season: u16) -> Vec<Item> {
    let mut items = episodes();
    for (i, item) in items.iter_mut().enumerate() {
        item.id = ItemId(from + i as u64);
        if let Title::Episode { season: s, .. } = &mut item.title {
            *s = Some(season);
        }
        if season > 1 {
            item.state = UserState::default();
        }
        item.show = Some(SHOW);
        item.matched = MatchState::Matched;
        item.artwork = show_art(Some(54 + i as u64 % 2));
        let name = match &item.title {
            Title::Episode { hint, .. } => {
                hint.clone().unwrap_or_else(|| format!("Chapter {}", i + 1))
            }
            Title::Film { .. } | Title::Show { .. } | Title::Unknown { .. } => String::new(),
        };
        item.details = Some(Box::new(Details {
            title: name,
            overview: Some(ABOUT[i % ABOUT.len()].to_string()),
            runtime: Some(Duration::from_secs((44 + i as u64 % 4) * 60)),
            date: Some(Date {
                year: 2021,
                month: 4,
                day: 1 + 7 * (i as u8 % 4),
            }),
            ..Details::default()
        }));
        item.show_details = Some(Box::new(show_details()));
    }
    items
}

/// The show as the TV's full list has it.
fn art_show() -> Item {
    Item {
        id: ItemId(5000),
        title: Title::Show {
            name: "Kites over Kyoto".to_string(),
            episodes: 16,
            seasons: 2,
        },
        year: Some(2021),
        state: UserState::default(),
        artwork: show_art(None),
        show: Some(SHOW),
        matched: MatchState::Matched,
        details: Some(Box::new(show_details())),
        show_details: None,
    }
}

/// The show open answered with its own item and its seasons, as the core answers `Episodes`.
fn answer_show(home: &mut Home) {
    let open = home.show.as_ref();
    let page = home.detail.as_ref().and_then(|d| d.series.as_deref());
    let item = open
        .or(page)
        .and_then(|v| v.own().cloned())
        .unwrap_or_else(art_show);
    let seasons = art_seasons();
    let answer = Ok(Box::new(lib::ShowEpisodes { item, seasons }));
    home.episodes_answered(SHOW, answer, Duration::ZERO);
}

/// Its seasons, as the core would answer `Episodes`.
fn art_seasons() -> Vec<Season> {
    [1u16, 2]
        .into_iter()
        .map(|n| Season {
            number: Some(n),
            name: Some(format!("Season {n}")),
            poster: Some(PictureId(51)),
            episodes: art_episodes(100 * u64::from(n) + 1000, n),
        })
        .collect()
}

/// The library's rows as the core would answer them for `items`: those in progress, then
/// the last added first; the year's best by IMDb users' score (all made up as of the year),
/// those without one left out.
fn stock(home: &mut Home, kind: lib::Kind, items: Vec<Item>) {
    let mut top: Vec<Item> = items
        .iter()
        .filter(|i| i.ratings().and_then(lib::Ratings::audience).is_some())
        .cloned()
        .collect();
    top.sort_by_key(|i| {
        std::cmp::Reverse(
            i.ratings()
                .and_then(lib::Ratings::audience)
                .map(|s| s.value),
        )
    });
    let resume: Vec<Item> = items
        .iter()
        .filter(|i| i.state.resume.is_some() && !i.state.watched)
        .cloned()
        .collect();
    // TV's recently added: one per series, as the core answers
    let mut seen = std::collections::HashSet::new();
    let recent: Vec<Item> = items
        .into_iter()
        .rev()
        .filter(|i| match &i.title {
            lib::Title::Episode { show, .. } if kind == lib::Kind::Shows => {
                seen.insert(show.clone())
            }
            lib::Title::Film { .. }
            | lib::Title::Episode { .. }
            | lib::Title::Show { .. }
            | lib::Title::Unknown { .. } => true,
        })
        .collect();
    home.rows_answered(
        kind,
        crate::library::row_order(kind, crate::library::DEFAULT_TOP)[0],
        Ok(resume),
    );
    home.rows_answered(kind, lib::Row::RecentlyAdded, Ok(recent));
    home.rows_answered(
        kind,
        lib::Row::TopRated(crate::library::DEFAULT_TOP),
        Ok(top),
    );
}

/// The full list of films by title, as the core would answer it.
fn all_films() -> lib::List {
    let mut items = films();
    items.sort_by_key(|i| crate::library::words::tile_lines(i).0.to_lowercase());
    lib::List {
        items,
        truncated: false,
    }
}

/// Made-up media sources, one in each state, from the image.
fn made_sources() -> Vec<SourceInfo> {
    let one = |name: &str, kind, host: &str, path: &str, user: Option<&str>, state| {
        Some(SourceInfo {
            name: SourceName::new(name).ok()?,
            kind,
            host: host.to_string(),
            path: path.to_string(),
            user: user.map(String::from),
            password_set: user.is_some(),
            state,
            from_image: true,
        })
    };
    [
        one(
            "films",
            SourceKind::Nfs,
            "nas.example.test",
            "/srv/media/films",
            None,
            SourceState::Mounted,
        ),
        one(
            "shows",
            SourceKind::Smb,
            "192.0.2.20",
            "media/shows",
            Some("viewer"),
            SourceState::Waiting,
        ),
        one(
            "music",
            SourceKind::Smb,
            "files.example.test",
            "music",
            None,
            SourceState::Offline,
        ),
        one(
            "old",
            SourceKind::Nfs,
            "2001:db8::5",
            "/srv/media/old",
            None,
            SourceState::Invalid("the host can't be reached".to_string()),
        ),
    ]
    .into_iter()
    .flatten()
    .collect()
}

/// Settings open on Media sources, its rows focused, the made-up sources listed (asked as
/// the section asks them, answered at once).
fn open_sources(home: &mut Home, now: Duration) {
    home.overlay = Some(crate::home::Overlay::Settings);
    home.settings.open();
    if let Some(i) = home
        .settings
        .sections()
        .iter()
        .position(|s| s.name == crate::sources::SECTION)
    {
        home.settings.section = i;
    }
    let (_, asked) = home.tick(now);
    for a in asked {
        if let Action::Sources(SourcesRequest::List { id }) = a {
            home.on_sources(
                SourcesEvent::Sources {
                    id,
                    sources: Ok(made_sources()),
                },
                now,
            );
        }
    }
    home.key(Key::Right, false, now);
}

fn named(dir: &str, names: &[(&str, EntryKind)]) -> Vec<Entry> {
    names
        .iter()
        .map(|(n, k)| Entry::new(Path::new(dir), OsStr::new(n), *k))
        .collect()
}

/// The player's shots: `playback` (what the core told of the file, the example's fake's)
/// given for the session Home opened, the progress `at` into the file, and the keys of the
/// shot after.
fn play(
    home: &mut Home,
    shot: Shot,
    playback: &[PlaybackEvent],
    at: Duration,
    now: Duration,
) -> Duration {
    home.key(Key::Select, false, now);
    for e in playback {
        home.on_playback(e.clone(), now);
    }
    let progress = |state| PlaybackEvent::Progress {
        session: SessionId(1),
        progress: Progress {
            state,
            position: at,
            at: Monotonic::from_duration(now),
            advancing: false,
            chapter: Some(4),
            counters: Counters {
                shown: 59_318,
                dropped: 2,
                repeated: 1,
                ..Counters::default()
            },
            av_offset_micros: 1_300,
        },
    };
    home.on_playback(progress(PlayState::Playing), now);
    // the opening's overlay gone
    let later = now + Duration::from_secs(10);
    home.tick(later);
    let keys: &[Key] = match shot {
        Shot::PlayerSkip => &[Key::Right, Key::Right],
        // Play/Pause pauses; then along to Info, which shows the facts
        Shot::PlayerInfo => &[Key::Select, Key::Right, Key::Right, Key::Select],
        Shot::PlayerAudio => &[Key::Select, Key::Right, Key::Select],
        Shot::Playing
        | Shot::PlayerEpisode
        | Shot::LibraryRow
        | Shot::LibraryAll
        | Shot::LibraryScanning
        | Shot::ArtRow(_)
        | Shot::Busy(..)
        | Shot::ArtHero
        | Shot::LateBackdrop(_)
        | Shot::ArtTv
        | Shot::ArtShow
        | Shot::ArtShowBubble
        | Shot::ArtShowEpisode
        | Shot::ArtShowAside(_)
        | Shot::ArtShowMore(_)
        | Shot::ArtDetail
        | Shot::Notice { .. }
        | Shot::DetailInfo(_)
        | Shot::HeroMorph(_)
        | Shot::Slide(..)
        | Shot::Versions(_)
        | Shot::ArtChoose
        | Shot::ArtAll
        | Shot::Row
        | Shot::Bar
        | Shot::Power
        | Shot::Settings
        | Shot::SettingsChoice
        | Shot::SettingsSystem
        | Shot::SettingsAdjust
        | Shot::SettingsKeyboard
        | Shot::SettingsZones
        | Shot::SettingsLibrary
        | Shot::SettingsStore(_)
        | Shot::SettingsSuspend(_)
        | Shot::SettingsCache(..)
        | Shot::SettingsRequests
        | Shot::SettingsHook(_)
        | Shot::SettingsPick(_)
        | Shot::Sources
        | Shot::SourcesEditor
        | Shot::GlassRef
        | Shot::GlassRef2
        | Shot::Explore
        | Shot::ExploreMono
        | Shot::ExploreWindow
        | Shot::ExploreNoKey
        | Shot::ExploreDetail
        | Shot::ExploreRequested
        | Shot::ExploreState(_)
        | Shot::ExploreTv
        | Shot::ExploreDetailShow
        | Shot::Search
        | Shot::SearchNoKey
        | Shot::Setup(_)
        | Shot::Subtitles(_)
        | Shot::Bars(_)
        | Shot::Chapters(_)
        | Shot::Offers(_)
        | Shot::Hero(_)
        | Shot::Browser => &[Key::Select],
    };
    for k in keys {
        home.key(*k, false, later);
    }
    if shot != Shot::PlayerSkip {
        home.on_playback(
            PlaybackEvent::Paused {
                session: SessionId(1),
            },
            later,
        );
        home.on_playback(progress(PlayState::Paused), later);
    }
    later
}

/// Settings on the section named, its rows entered.
fn on_section(home: &mut Home, name: &str, now: Duration) {
    open_sources(home, now);
    home.key(Key::Back, false, now);
    let at = home.settings.sections().iter().position(|s| s.name == name);
    if let Some(i) = at {
        home.settings.section = i;
    }
    home.key(Key::Right, false, now);
}

/// The focus on the row `id` of the section shown.
fn on_setting(home: &mut Home, id: &crate::settings::RowId) {
    let rows = home.settings.rows(home.frost_now());
    if let Some(i) = rows.iter().position(|r| r.id == *id) {
        home.settings.row = i;
    }
}

/// SSH's state as the core answers it: on with the image's password, or off.
fn ssh_state(on: bool) -> tern_api::setup::SetupEvent {
    use tern_api::setup::{SetupEvent, SetupId, SshPassword, SshSharing, SshStatus};
    SetupEvent::Ssh {
        id: SetupId(900),
        status: Ok(SshStatus {
            on,
            password: SshPassword::Default,
            sharing: SshSharing::Ready,
        }),
    }
}

/// Settings on WireGuard's rows in a state, SSH off below them, or its config's phone screen
/// (`session` open).
fn wireguard(home: &mut Home, which: WireGuardShot, session: Option<&SetupSession>, now: Duration) {
    use crate::settings::RowId;
    use tern_api::setup::{
        EndReason, Section, SectionRefusal, SectionResult, SetupEvent, SetupId, SetupRequest,
        WireGuardConfig, WireGuardError, WireGuardProblem, WireGuardState, WireGuardStatus,
        WireGuardTrouble,
    };
    let state = |state, trouble| WireGuardStatus {
        config: WireGuardConfig::Ok,
        enabled: true,
        state,
        trouble,
        endpoint: Some("vpn.example.com:51820".to_string()),
        handshake: None,
        ignored: Vec::new(),
    };
    let connected = state(WireGuardState::Connected, None);
    let status = match which {
        WireGuardShot::None
        | WireGuardShot::Phone
        | WireGuardShot::PhoneSaved
        | WireGuardShot::PhoneRefused => WireGuardStatus::none(),
        WireGuardShot::Connecting => state(WireGuardState::Connecting, None),
        WireGuardShot::Connected | WireGuardShot::Remove | WireGuardShot::PhoneClosed => connected,
        WireGuardShot::Failed => state(WireGuardState::Failed, Some(WireGuardTrouble::NoHandshake)),
        WireGuardShot::Ignored => WireGuardStatus {
            ignored: vec!["PostUp".to_string(), "PostDown".to_string()],
            ..connected
        },
    };
    on_section(home, crate::wireguard::SECTION, now);
    home.on_wireguard(SetupId(900), &Ok(status), now);
    home.on_setup(&ssh_state(false), now);
    let saved = match which {
        WireGuardShot::None
        | WireGuardShot::Connecting
        | WireGuardShot::Connected
        | WireGuardShot::Failed
        | WireGuardShot::Ignored => {
            on_setting(home, &RowId::WireGuard);
            return;
        }
        WireGuardShot::Remove => {
            on_setting(home, &RowId::WireGuardRemove);
            home.key(Key::Select, false, now);
            return;
        }
        WireGuardShot::Phone | WireGuardShot::PhoneClosed => None,
        WireGuardShot::PhoneSaved => Some(SectionResult::SavedUnchecked),
        WireGuardShot::PhoneRefused => Some(SectionResult::Refused(SectionRefusal::WireGuard(
            WireGuardError::Refused(WireGuardProblem::BadPrivateKey),
        ))),
    };
    on_setting(home, &RowId::WireGuardAdd);
    let asked = home.key(Key::Select, false, now);
    let start = asked.iter().find_map(|a| {
        if let Action::Setup(SetupRequest::Start { id }) = a {
            Some(*id)
        } else {
            None
        }
    });
    if let (Some(id), Some(session)) = (start, session) {
        let session = session.clone();
        home.on_setup(
            &SetupEvent::Started { id, session },
            now - Duration::from_secs(19),
        );
    }
    if let Some(result) = saved {
        let section = Section::WireGuard;
        home.on_setup(&SetupEvent::Section { section, result }, now);
    }
    if which == WireGuardShot::PhoneClosed {
        let (by, reason) = (None, EndReason::Expired);
        home.on_setup(&SetupEvent::Ended { by, reason }, now);
    }
}

/// The setup's shots: the wizard at a step (the phone's with `session` open), or Settings'
/// SSH or WireGuard rows; SSH on with the image's password, as on a new box.
fn setup(home: &mut Home, which: SetupShot, session: Option<&SetupSession>, now: Duration) {
    use crate::settings::RowId;
    use crate::wizard::Step;
    use tern_api::setup::{CheckFailure, Section, SectionResult, SetupEvent, SetupRequest};
    let ssh = ssh_state(true);
    match which {
        SetupShot::NetworkSsh | SetupShot::NetworkEnd => {
            wireguard(home, WireGuardShot::Connected, session, now);
            home.on_setup(&ssh, now);
            let last = RowId::Setting("network.wait_at_boot".to_string());
            let end = which == SetupShot::NetworkEnd;
            on_setting(home, if end { &last } else { &RowId::SshPassword });
            return;
        }
        SetupShot::NetworkNone => return wireguard(home, WireGuardShot::None, session, now),
        SetupShot::WireGuard(which) => return wireguard(home, which, session, now),
        SetupShot::Backup(which) => return which.show(home, now),
        SetupShot::Old(name) => return on_section(home, name, now),
        SetupShot::Welcome
        | SetupShot::Turn(..)
        | SetupShot::Choice
        | SetupShot::Phone
        | SetupShot::Tv
        | SetupShot::Ssh
        | SetupShot::Change
        | SetupShot::Password
        | SetupShot::Summary => {}
    }
    // the sources listed (the summary and the TV's part say them)
    open_sources(home, now);
    home.overlay = None;
    home.open_wizard(false);
    let to = |home: &mut Home, step: Step| {
        if let Some(w) = home.wizard.as_mut() {
            w.step = step;
            w.focus = 0;
        }
    };
    match which {
        // Settings' own are done above
        SetupShot::Welcome
        | SetupShot::NetworkSsh
        | SetupShot::NetworkEnd
        | SetupShot::NetworkNone
        | SetupShot::Old(_)
        | SetupShot::Backup(_)
        | SetupShot::WireGuard(_) => {}
        SetupShot::Choice => {
            home.key(Key::Select, false, now);
        }
        SetupShot::Phone => {
            home.key(Key::Select, false, now);
            let asked = home.key(Key::Select, false, now);
            let start = asked.iter().find_map(|a| {
                if let Action::Setup(SetupRequest::Start { id }) = a {
                    Some(*id)
                } else {
                    None
                }
            });
            if let (Some(id), Some(session)) = (start, session) {
                home.on_setup(
                    &SetupEvent::Started {
                        id,
                        session: session.clone(),
                    },
                    now - Duration::from_secs(19),
                );
                for (section, result) in [
                    (Section::Tmdb, SectionResult::Saved),
                    (
                        Section::Radarr,
                        SectionResult::CheckFailed(CheckFailure::Unreachable),
                    ),
                    (Section::WireGuard, SectionResult::SavedUnchecked),
                ] {
                    home.on_setup(&SetupEvent::Section { section, result }, now);
                }
            }
        }
        // (the turn itself: `wizard_turn`)
        SetupShot::Turn(WizardTurn::Tv, _) => {
            home.key(Key::Select, false, now);
            home.key(Key::Down, false, now);
        }
        SetupShot::Tv | SetupShot::Turn(WizardTurn::Back | WizardTurn::Part, _) => {
            home.key(Key::Select, false, now);
            home.key(Key::Down, false, now);
            home.key(Key::Select, false, now);
        }
        SetupShot::Ssh => {
            to(home, Step::Ssh);
            home.on_setup(&ssh, now);
        }
        SetupShot::Change => {
            to(home, Step::SshChange);
            home.on_setup(&ssh, now);
        }
        SetupShot::Password => {
            to(home, Step::SshChange);
            home.key(Key::Select, false, now);
            for d in [3, 1, 4, 1, 5, 9] {
                if let Some(k) = Key::number(d) {
                    home.key(k, false, now);
                }
            }
            home.key(Key::Down, false, now);
            home.key(Key::Right, false, now);
        }
        SetupShot::Summary => {
            to(home, Step::Summary);
            home.on_setup(&ssh, now);
        }
    }
}

/// The wizard's step turned `way`, its springs run until the new step's content is `pct`
/// percent in.
fn wizard_turn(home: &mut Home, view: &mut View, (way, pct): (WizardTurn, u8), at: Duration) {
    view.step(at);
    match way {
        WizardTurn::Tv => {
            home.key(Key::Select, false, at);
        }
        WizardTurn::Back => {
            home.key(Key::Back, false, at);
        }
        WizardTurn::Part => {
            // Next, the rows' last
            for _ in 0..12 {
                home.key(Key::Down, false, at);
            }
            view.sync(home, at);
            view.settle();
            home.key(Key::Select, false, at);
        }
    }
    view.sync(home, at);
    let mut t = at;
    while view.wiz.step_in.value < f32::from(pct) / 100.0 && view.animating() {
        t += Duration::from_millis(1);
        view.step(t);
    }
}

/// The browser's shot: from a media source's Browse, its folder, a series' folder, then its
/// first season.
fn browse(home: &mut Home, now: Duration) {
    let root = "/storage/network/films";
    let series = "/storage/network/films/Kites over Kyoto";
    let answer = |home: &mut Home, actions: Vec<Action>, listing: Vec<Entry>| {
        for a in actions {
            if let Action::Browse(dir) = a {
                home.browser_listed(&dir, Ok(Listing::new(listing.clone(), false)));
            }
        }
    };
    open_sources(home, now);
    // films' editor (NFS: Type, Host, Path, Save, Browse, Remove): Browse
    home.key(Key::Select, false, now);
    for _ in 0..4 {
        home.key(Key::Down, false, now);
    }
    let a = home.key(Key::Select, false, now);
    let shares = named(root, &[("Kites over Kyoto", EntryKind::Folder)]);
    answer(home, a, shares);
    let a = home.key(Key::Select, false, now);
    let mut seasons = named(
        series,
        &[
            ("Season 1", EntryKind::Folder),
            ("Season 2", EntryKind::Folder),
            ("Extras", EntryKind::Folder),
        ],
    );
    seasons.extend(named(series, &[("Trailer.mkv", EntryKind::Video)]));
    answer(home, a, seasons);
    let a = home.key(Key::Select, false, now);
    let episodes: Vec<Entry> = (1..=10)
        .map(|i| {
            Entry::new(
                Path::new(series),
                OsStr::new(&format!("Episode {i} - {}.mkv", TITLES[i % TITLES.len()])),
                EntryKind::Video,
            )
        })
        .collect();
    answer(home, a, episodes);
    for k in [Key::Right, Key::Down] {
        home.key(k, false, now);
    }
}

/// A stand-in for the video under the player: a bright left half, a dark right half.
fn picture() -> Layer {
    let mut l = Layer::new();
    l.shapes.push(
        Shape::new(Kind::Art, 0.0, 0.0, VIEW_W, VIEW_H, 0.0)
            .params(0.12, 0.4)
            .color([0.10, 0.12, 0.20, 1.0]),
    );
    // its left half light, so the overlay is seen over a bright picture and a dark one;
    // all dark or all light when asked (`TERN_SHOT_VIDEO=dark`, `=light`)
    let light = match std::env::var("TERN_SHOT_VIDEO").as_deref() {
        Ok("dark") => 0.0,
        Ok("light") => VIEW_W,
        Ok(_) | Err(_) => VIEW_W * 0.5,
    };
    if light > 0.0 {
        l.shapes.push(
            Shape::new(Kind::Fill, 0.0, 0.0, light, VIEW_H, 0.0).color([0.92, 0.90, 0.84, 1.0]),
        );
    }
    l
}

/// The library's pictures for a shot: picture, largest width and height (as
/// `LibraryRequest::Picture` asks), the decoded picture or none.
pub type PictureSource<'a> = &'a dyn Fn(PictureId, u16, u16) -> Option<Image>;

/// Home as `shot` says, with the core's `settings`, its glass `frost` percent frosted (the
/// default when `None`), for the player's shots `playback`, what the core tells of the file
/// Home opens (session 1), and the library's pictures from `pictures`, drawn at 1920x1080:
/// a PNG file's bytes (the example writes them; the library writes no file) and a line on
/// the pictures uploaded (how many, each one's time, the textures' memory).
pub fn png(
    shot: Shot,
    frost: Option<u8>,
    settings: Snapshot,
    playback: &[PlaybackEvent],
    setup_session: Option<&SetupSession>,
    pictures: PictureSource,
) -> Result<(Vec<u8>, String), String> {
    let fonts = Fonts::load()?;
    // a list's bar, the chapters' marks: over the scene that has the list, the player
    let (shot, over) = if let Shot::Bars(b) = shot {
        (b.scene(), Some(Over::Bars(b)))
    } else if let Shot::Chapters(c) = shot {
        (c.scene(), Some(Over::Chapters(c)))
    } else if let Shot::Offers(o) = shot {
        (o.scene(), Some(Over::Offers(o)))
    } else if let Shot::Hero(h) = shot {
        (h.scene(), Some(Over::Hero(h)))
    } else {
        (shot, None)
    };
    let reference = match shot {
        Shot::GlassRef => Some(glass_reference as fn(&Fonts, f32, Transfer) -> Scene),
        Shot::GlassRef2 => Some(glass_reference_2 as fn(&Fonts, f32, Transfer) -> Scene),
        Shot::Versions(_) => None,
        Shot::Row
        | Shot::LibraryRow
        | Shot::LibraryAll
        | Shot::LibraryScanning
        | Shot::Bar
        | Shot::Power
        | Shot::Playing
        | Shot::PlayerAudio
        | Shot::PlayerSkip
        | Shot::PlayerEpisode
        | Shot::PlayerInfo
        | Shot::Browser
        | Shot::Settings
        | Shot::SettingsChoice
        | Shot::SettingsSystem
        | Shot::SettingsAdjust
        | Shot::SettingsKeyboard
        | Shot::SettingsZones
        | Shot::SettingsLibrary
        | Shot::SettingsStore(_)
        | Shot::SettingsSuspend(_)
        | Shot::SettingsCache(..)
        | Shot::SettingsRequests
        | Shot::SettingsHook(_)
        | Shot::SettingsPick(_)
        | Shot::Sources
        | Shot::SourcesEditor
        | Shot::ArtRow(_)
        | Shot::Busy(..)
        | Shot::ArtHero
        | Shot::LateBackdrop(_)
        | Shot::ArtTv
        | Shot::ArtShow
        | Shot::ArtShowBubble
        | Shot::ArtShowEpisode
        | Shot::ArtShowAside(_)
        | Shot::ArtShowMore(_)
        | Shot::ArtDetail
        | Shot::Notice { .. }
        | Shot::DetailInfo(_)
        | Shot::HeroMorph(_)
        | Shot::Slide(..)
        | Shot::ArtChoose
        | Shot::ArtAll
        | Shot::Explore
        | Shot::ExploreMono
        | Shot::ExploreWindow
        | Shot::ExploreNoKey
        | Shot::ExploreDetail
        | Shot::ExploreRequested
        | Shot::ExploreState(_)
        | Shot::ExploreTv
        | Shot::ExploreDetailShow
        | Shot::Search
        | Shot::SearchNoKey
        | Shot::Setup(_)
        | Shot::Subtitles(_)
        | Shot::Bars(_)
        | Shot::Chapters(_)
        | Shot::Offers(_)
        | Shot::Hero(_) => None,
    };
    if let Some(make) = reference {
        let p = frost.unwrap_or(crate::frost::DEFAULT_PERCENT);
        return draw(&fonts, &make(&fonts, f32::from(p) / 100.0, Transfer::Sdr))
            .map(|b| (b, String::new()));
    }
    let (mut home, now) = posed(shot, over, frost, settings, playback, setup_session);
    if let Shot::Versions(v) = shot {
        return versions::png(home, v, &fonts, pictures);
    }
    let mut view = View::new(&home);
    view.sync(&home, now);
    view.settle();
    if let Shot::ArtShowAside(p) = shot {
        view.aside.snap(f32::from(p.min(100)) / 100.0);
    }
    if let Shot::Busy(scan, fetch) = shot {
        for (ring, part) in [(Ring::Scan, scan), (Ring::Fetch, fetch)] {
            if part <= 100 {
                view.busy[ring.index()].snap(1.0);
                view.busy_done[ring.index()].snap(f32::from(part) / 100.0);
            }
        }
    }
    if shot == Shot::ArtRow(RowAt::Both) {
        view.more = [crate::motion::Spring::new(1.0, 1.0); 2];
    }
    let (mut r, _) = Renderer::new(&fonts)?;
    let mut pics = Pictures::new();
    fetch(&mut pics, &home, &view, &fonts, now, pictures, &mut r)?;
    // the pictures' fades over
    let at = if pics.textures() > 0 {
        now + Duration::from_secs(5)
    } else {
        now
    };
    let mut scene = layout::scene_with(&home, &view, &fonts, &pics, at, Transfer::Sdr);
    pics.resolve(&mut scene);
    if let Shot::HeroMorph(p) = shot
        && p > 0
    {
        // the card as shown, then Details chosen: the film's screen comes over it, the
        // view's clock stepped a millisecond at a time to the morph's `p` percent
        view.step(at);
        home.key(Key::Select, false, at);
        read_file(&mut home);
        if let Some(details) = home.detail.as_mut().and_then(|d| d.item.details.as_mut()) {
            people(details);
            // an overview that opens over several lines (the card shows its first two)
            details.overview = Some(MEDIUM_PLOT.to_string());
        }
        view.sync(&home, at);
        fetch(&mut pics, &home, &view, &fonts, at, pictures, &mut r)?;
        view.leave(Some(scene));
        let want = f32::from(p.min(100)) / 100.0;
        let mut t = at;
        for _ in 0..5000 {
            if want < 1.0 && view.morphing(crate::view::Morph::ToDetail) >= want {
                break;
            }
            t += Duration::from_millis(1);
            view.step(t);
        }
        scene = view.blend(layout::scene_with(
            &home,
            &view,
            &fonts,
            &pics,
            at,
            Transfer::Sdr,
        ));
        pics.resolve(&mut scene);
    }
    if let Shot::Slide(place, pct, back) = shot {
        scene = slide(
            &mut home,
            &mut view,
            &fonts,
            &mut pics,
            at,
            scene,
            (place, pct, back),
            (pictures, &mut r),
        )?;
    }
    if let Shot::Setup(SetupShot::Turn(way, pct)) = shot {
        wizard_turn(&mut home, &mut view, (way, pct), at);
        scene = layout::scene_with(&home, &view, &fonts, &pics, at, Transfer::Sdr);
        pics.resolve(&mut scene);
    }
    if let Shot::LateBackdrop(n) = shot {
        let (late, s) = late_backdrops(&mut home, &fonts, pictures, &mut r, n, at)?;
        pics = late;
        scene = s;
    }
    if home.playing.is_some() {
        scene.layers.insert(0, picture());
    }
    // at 2160p when asked (`TERN_SHOT_SCALE=2`): the same scene, every 1080p pixel two
    let k = match std::env::var("TERN_SHOT_SCALE").as_deref() {
        Ok("2") => 2,
        _ => 1,
    };
    let size = (VIEW_W as u32 * k, VIEW_H as u32 * k);
    let px = r.offscreen(&scene, size)?;
    let stats = pics.take_stats();
    let mut ms = stats.upload_ms.clone();
    ms.sort_by(f64::total_cmp);
    let line = format!(
        "pictures: {} uploaded, cpu ms each min {:.2} median {:.2} max {:.2}; {:.1} MB in {} \
         textures",
        stats.uploads,
        ms.first().copied().unwrap_or(0.0),
        ms.get(ms.len() / 2).copied().unwrap_or(0.0),
        ms.last().copied().unwrap_or(0.0),
        pics.bytes() as f64 / (1024.0 * 1024.0),
        pics.textures(),
    );
    Ok((crate::png::encode(size.0, size.1, &px)?, line))
}

/// What is shown over another scene.
#[derive(Clone, Copy, Debug)]
enum Over {
    Bars(bars::BarsShot),
    Chapters(chapters::ChaptersShot),
    Offers(upnext::OffersShot),
    Hero(hero::HeroShot),
}

/// Home as the scene shows it, and the time it is then: its rows stocked, its answers and
/// keys in, and what is shown `over` it.
fn posed(
    shot: Shot,
    over: Option<Over>,
    frost: Option<u8>,
    settings: Snapshot,
    playback: &[PlaybackEvent],
    setup_session: Option<&SetupSession>,
) -> (Home, Duration) {
    let mut settings = settings;
    if shot == Shot::ExploreMono {
        for s in &mut settings.settings {
            if s.key.as_str() == crate::ratings::ICONS_KEY {
                s.value = tern_api::settings::Value::Choice("mono".to_string());
            }
        }
    }
    let mut home = Home::with_settings(settings);
    // a fixed time of day, so a picture is the same from one run to the next
    home.wall = Some(21 * 3600 + 5 * 60);
    if let Some(p) = frost {
        home.take_frost(crate::frost::Frost {
            percent: p,
            fixed: false,
        });
    }
    let mut now = Duration::from_secs(100);
    // how far the file playing is
    let at = if let Some(Over::Chapters(c)) = over {
        c.position()
    } else {
        Duration::from_secs(41 * 60 + 12)
    };
    // these stock their own (`versions`)
    if matches!(shot, Shot::Versions(_)) {
        return (home, now);
    }
    if shot == Shot::LibraryScanning {
        for kind in crate::library::KINDS {
            stock(&mut home, kind, Vec::new());
        }
        let counts = ScanCounts {
            places: 2,
            places_done: 1,
            folders: 37,
            files: 412,
            new: 412,
            ..ScanCounts::default()
        };
        home.scanning(counts, now);
    } else if matches!(
        shot,
        Shot::PlayerEpisode
            | Shot::PlayerInfo
            | Shot::ArtRow(_)
            | Shot::Busy(..)
            | Shot::ArtHero
            | Shot::LateBackdrop(_)
            | Shot::ArtTv
            | Shot::ArtShow
            | Shot::ArtShowBubble
            | Shot::ArtShowEpisode
            | Shot::ArtShowAside(_)
            | Shot::ArtShowMore(_)
            | Shot::ArtDetail
            | Shot::Notice { .. }
            | Shot::DetailInfo(_)
            | Shot::HeroMorph(_)
            | Shot::Slide(..)
            | Shot::ArtChoose
            | Shot::ArtAll
            | Shot::Explore
            | Shot::ExploreMono
            | Shot::ExploreWindow
            | Shot::ExploreNoKey
            | Shot::ExploreDetail
            | Shot::ExploreRequested
            | Shot::ExploreState(_)
            | Shot::ExploreTv
            | Shot::ExploreDetailShow
            | Shot::Search
            | Shot::SearchNoKey
    ) {
        stock(&mut home, lib::Kind::Films, art_films());
        stock(&mut home, lib::Kind::Shows, art_episodes(100, 1));
    } else {
        stock(&mut home, lib::Kind::Films, films());
        stock(&mut home, lib::Kind::Shows, episodes());
    }
    // the scenes' keys start from the hero (one Down from where Home starts)
    if shot != Shot::ArtHero
        && home.focus == crate::home::Focus::Bar(crate::home::Item::Movies)
        && home.hero().is_some()
    {
        home.focus = crate::home::Focus::Hero(crate::home::HeroButton::Play);
    }
    let keys: &[Key] = match shot {
        Shot::Row => &[Key::Down, Key::Right],
        Shot::LibraryRow => &[Key::Down, Key::Down, Key::Right, Key::Right],
        Shot::LibraryAll | Shot::ArtAll => &[Key::Up, Key::Select],
        Shot::LibraryScanning
        | Shot::ArtHero
        | Shot::LateBackdrop(_)
        | Shot::Explore
        | Shot::ExploreMono
        | Shot::ExploreWindow
        | Shot::ExploreNoKey
        | Shot::ExploreDetail
        | Shot::ExploreRequested
        | Shot::ExploreState(_)
        | Shot::ExploreTv
        | Shot::ExploreDetailShow
        | Shot::Search
        | Shot::SearchNoKey
        | Shot::Setup(_)
        | Shot::Subtitles(_)
        | Shot::Bars(_)
        | Shot::Chapters(_)
        | Shot::Offers(_)
        | Shot::Hero(_) => &[],
        Shot::ArtRow(RowAt::Last) => &[Key::Down, Key::Down, Key::Right, Key::Right],
        Shot::ArtRow(RowAt::First | RowAt::Both) | Shot::Busy(..) => {
            &[Key::Down, Key::Right, Key::Right]
        }
        Shot::ArtRow(RowAt::TopWindow) => &[Key::Down, Key::Down, Key::Right, Key::Up],
        Shot::ArtTv => &[Key::Up, Key::Right, Key::Down, Key::Down, Key::Right],
        Shot::ArtShow
        | Shot::ArtShowBubble
        | Shot::ArtShowEpisode
        | Shot::ArtShowAside(_)
        | Shot::ArtShowMore(_) => &[Key::Up, Key::Right, Key::Select],
        Shot::ArtDetail => &[Key::Right, Key::Select, Key::Right, Key::Select],
        Shot::Notice { .. } | Shot::Versions(_) => &[],
        Shot::DetailInfo(_) => &[Key::Right, Key::Select],
        Shot::HeroMorph(_) | Shot::Slide(SlideShot::Movies, ..) => &[Key::Right],
        Shot::Slide(
            SlideShot::Tile
            | SlideShot::Recent
            | SlideShot::Series
            | SlideShot::Search
            | SlideShot::ExploreHero
            | SlideShot::ExploreTitle
            | SlideShot::Show
            | SlideShot::Poster
            | SlideShot::Collection
            | SlideShot::Member
            | SlideShot::Story(..),
            ..,
        ) => &[],
        Shot::ArtChoose => &[
            Key::Right,
            Key::Select,
            Key::Right,
            Key::Select,
            Key::Down,
            Key::Select,
        ],
        Shot::Bar => &[Key::Up],
        Shot::Power => &[
            Key::Up,
            Key::Right,
            Key::Right,
            Key::Right,
            Key::Right,
            Key::Select,
        ],
        Shot::Playing
        | Shot::PlayerAudio
        | Shot::PlayerSkip
        | Shot::PlayerEpisode
        | Shot::PlayerInfo
        | Shot::Browser
        | Shot::GlassRef
        | Shot::GlassRef2 => &[],
        // Player's rows, the focus on the subtitles (Media sources second in the column)
        Shot::Settings => &[
            Key::Up,
            Key::Right,
            Key::Right,
            Key::Right,
            Key::Select,
            Key::Right,
            Key::Down,
        ],
        Shot::SettingsChoice => &[
            Key::Up,
            Key::Right,
            Key::Right,
            Key::Right,
            Key::Select,
            Key::Right,
            Key::Down,
            Key::Select,
        ],
        Shot::SettingsAdjust => &[
            Key::Up,
            Key::Right,
            Key::Right,
            Key::Right,
            Key::Select,
            Key::Down,
            Key::Down,
            Key::Down,
            Key::Down,
            Key::Down,
            Key::Right,
            Key::Select,
            Key::Right,
        ],
        Shot::Sources | Shot::SourcesEditor => &[],
        Shot::SettingsKeyboard
        | Shot::SettingsZones
        | Shot::SettingsLibrary
        | Shot::SettingsStore(_)
        | Shot::SettingsSuspend(_)
        | Shot::SettingsCache(..)
        | Shot::SettingsRequests
        | Shot::SettingsHook(_)
        | Shot::SettingsPick(_) => &[Key::Up, Key::Right, Key::Right, Key::Right, Key::Select],
        Shot::SettingsSystem => &[
            Key::Up,
            Key::Right,
            Key::Right,
            Key::Right,
            Key::Select,
            Key::Down,
            Key::Down,
            Key::Down,
            Key::Down,
            Key::Down,
            Key::Down,
            Key::Right,
            Key::Down,
            Key::Down,
            Key::Down,
            Key::Down,
            Key::Down,
            Key::Down,
            Key::Down,
        ],
    };
    for k in keys {
        home.key(*k, false, now);
    }
    match shot {
        Shot::Playing | Shot::PlayerAudio | Shot::PlayerSkip | Shot::PlayerInfo => {
            now = play(&mut home, shot, playback, at, now);
        }
        Shot::PlayerEpisode => {
            now = play(&mut home, shot, playback, at, now);
            // an episode playing (as the library hands it): its show's logo, its own name
            if let (Some(p), Some(ep)) = (home.playing.as_mut(), art_episodes(100, 1).get(1)) {
                p.heading = crate::player::Heading::of(ep);
            }
        }
        Shot::Subtitles(subtitles::SubtitlesShot::Settings) => subtitles::settings(&mut home),
        Shot::Subtitles(which) => {
            now = play(&mut home, Shot::Playing, playback, at, now);
            subtitles::show(&mut home, which, now);
        }
        Shot::Browser => browse(&mut home, now),
        Shot::Setup(which) => setup(&mut home, which, setup_session, now),
        Shot::Sources => {
            open_sources(&mut home, now);
            for _ in 0..3 {
                home.key(Key::Down, false, now);
            }
        }
        Shot::SourcesEditor => {
            open_sources(&mut home, now);
            // the SMB source with a user: its editor, its host edited, then Save refused
            home.key(Key::Down, false, now);
            home.key(Key::Select, false, now);
            if let Some(ed) = home.settings.sources.editor.as_mut() {
                ed.host = "nas_box.example.test".to_string();
            }
            for _ in 0..6 {
                home.key(Key::Down, false, now);
            }
            home.key(Key::Select, false, now);
            for _ in 0..4 {
                home.key(Key::Up, false, now);
            }
        }
        Shot::LibraryAll | Shot::ArtAll => {
            let list = if shot == Shot::ArtAll {
                let mut items = art_films();
                items.sort_by_key(|i| crate::library::words::tile_lines(i).0.to_lowercase());
                lib::List {
                    items,
                    truncated: false,
                }
            } else {
                all_films()
            };
            home.all_answered(lib::Kind::Films, lib::Sort::Title, Ok(list));
            for k in [Key::Down, Key::Right, Key::Right] {
                home.key(k, false, now);
            }
        }
        Shot::ArtShow
        | Shot::ArtShowBubble
        | Shot::ArtShowEpisode
        | Shot::ArtShowAside(_)
        | Shot::ArtShowMore(_) => {
            let mut items = vec![art_show()];
            items.extend(art_films().into_iter().take(4).map(|mut i| {
                // others on the shelf: not matched as shows
                i.artwork = None;
                i
            }));
            home.all_answered(
                lib::Kind::Shows,
                lib::Sort::Title,
                Ok(lib::List {
                    items,
                    truncated: false,
                }),
            );
            home.key(Key::Select, false, now);
            answer_show(&mut home);
            // up to the bar, then Left off its first season; Left on an episode
            let keys: &[Key] = if shot == Shot::ArtShowBubble {
                &[Key::Up, Key::Up, Key::Up, Key::Left]
            } else if matches!(shot, Shot::ArtShowEpisode | Shot::ArtShowAside(_)) {
                if shot == Shot::ArtShowAside(0) {
                    &[Key::Down, Key::Down]
                } else {
                    &[Key::Down, Key::Down, Key::Left]
                }
            } else {
                &[Key::Down, Key::Down]
            };
            for k in keys {
                home.key(*k, false, now);
            }
            if let Shot::ArtShowMore(open) = shot {
                show_more(&mut home, open, now);
            }
        }
        Shot::ArtRow(_)
        | Shot::Busy(..)
        | Shot::Versions(_)
        | Shot::ArtHero
        | Shot::LateBackdrop(_)
        | Shot::ArtTv
        | Shot::ArtDetail
        | Shot::HeroMorph(_) => {}
        Shot::Slide(place, ..) => slide_from(&mut home, place, now),
        Shot::DetailInfo(which) => {
            if let Some(details) = home.detail.as_mut().and_then(|d| d.item.details.as_mut()) {
                people(details);
                match which {
                    InfoShot::ShortPlot => details.overview = Some(SHORT_PLOT.to_string()),
                    InfoShot::LongPlot => details.overview = Some(LONG_PLOT.to_string()),
                    InfoShot::Rest | InfoShot::LongFile(_) => {}
                }
            }
            read_file(&mut home);
            if let InfoShot::LongFile(n) = which {
                long_name(&mut home, LONG_NAMES[n.min(LONG_NAMES.len() - 1)]);
            }
        }
        Shot::Notice { player, requested } => {
            if player {
                now = play(&mut home, Shot::Playing, playback, at, now);
                if !requested {
                    // paused: the overlay up under it
                    home.key(Key::Select, false, now);
                }
            }
            // made-up titles
            let arrival = match (player, requested) {
                (false, false) => lib::Arrival {
                    kind: lib::Kind::Films,
                    tmdb_id: 9001,
                    title: "The Glass Harbour".to_string(),
                    year: Some(2024),
                    episode: None,
                    count: 1,
                    item: ItemId(1),
                    requested: false,
                },
                (true, false) => lib::Arrival {
                    kind: lib::Kind::Shows,
                    tmdb_id: 9002,
                    title: "Tidewater Station".to_string(),
                    year: Some(2019),
                    episode: Some((2, 5)),
                    count: 1,
                    item: ItemId(2),
                    requested: false,
                },
                (_, true) => lib::Arrival {
                    kind: lib::Kind::Films,
                    tmdb_id: 9003,
                    title: "Harbour of Small Lights".to_string(),
                    year: Some(2026),
                    episode: None,
                    count: 1,
                    item: ItemId(3),
                    requested: true,
                },
            };
            home.arrived(&arrival, now);
        }
        Shot::Explore => {
            explore(
                &mut home,
                &art_films(),
                // past the switch and the hero to Popular's second film
                &[Key::Down, Key::Down, Key::Down, Key::Right],
                now,
            );
        }
        Shot::ExploreMono => explore(
            &mut home,
            &art_films(),
            &[Key::Down, Key::Down, Key::Down],
            now,
        ),
        Shot::ExploreWindow => {
            explore(
                &mut home,
                &art_films(),
                &[
                    Key::Down,
                    Key::Down,
                    Key::Down,
                    Key::Right,
                    Key::Down,
                    Key::Up,
                    Key::Right,
                ],
                now,
            );
        }
        Shot::ExploreTv => explore_tv(&mut home, &[], now),
        Shot::Search => search(&mut home, false, now),
        Shot::SearchNoKey => search(&mut home, true, now),
        Shot::ExploreDetailShow
        | Shot::ExploreState(
            StateShot::ShowDownloaded | StateShot::ShowNew | StateShot::ShowPartly(_),
        ) => {
            explore_tv(&mut home, &[Key::Down, Key::Down, Key::Select], now);
            if let Some(tmdb) = home.explore_detail.as_ref().map(|d| d.item.tmdb_id) {
                let details = Details {
                    title: "Tidewater Station".to_string(),
                    year: Some(2019),
                    overview: Some(format!(
                        "{} The night shift of a small coastal radio station, one storm \
                         season at a time.",
                        ABOUT[1]
                    )),
                    runtime: Some(Duration::from_secs(52 * 60)),
                    genres: vec!["Drama".into(), "Mystery".into()],
                    certification: Some("12".into()),
                    cast: ["Ines Marlow", "Kofi Adeyemi", "Rosa Lind"]
                        .iter()
                        .map(|n| lib::CastMember {
                            name: (*n).to_string(),
                            character: None,
                            profile: None,
                        })
                        .collect(),
                    directors: vec!["Hanne Sorensen".into()],
                    ratings: made_up_ratings(0),
                    seasons: Some(4),
                    last_year: Some(2023),
                    ..Details::default()
                };
                home.explore_details_answered(lib::Kind::Shows, tmdb, Ok(Box::new(details)));
                if let Shot::ExploreState(which) = shot {
                    title_state(&mut home, which, now);
                }
            }
        }
        Shot::ExploreNoKey => {
            for k in [Key::Up, Key::Right, Key::Right] {
                home.key(k, false, now);
            }
            home.explore_answered(lib::ExploreList::Popular, Err(lib::ExploreError::NoKey));
            home.explore_answered(
                lib::ExploreList::TopRated(lib::Window::Year),
                Err(lib::ExploreError::NoKey),
            );
            // past the switch (no hero: no title to show) to the window chooser
            home.key(Key::Down, false, now);
            home.key(Key::Down, false, now);
        }
        Shot::ExploreDetail
        | Shot::ExploreRequested
        | Shot::ExploreState(StateShot::FilmDownloading) => {
            explore(
                &mut home,
                &art_films(),
                &[Key::Down, Key::Down, Key::Down, Key::Select],
                now,
            );
            if let Some(tmdb) = home.explore_detail.as_ref().map(|d| d.item.tmdb_id) {
                let details = Details {
                    title: "Harbour of Small Lights".to_string(),
                    year: Some(2026),
                    overview: Some(format!(
                        "{} A lighthouse keeper's last winter, told in the letters she never \
                         sent.",
                        ABOUT[0]
                    )),
                    runtime: Some(Duration::from_secs(118 * 60)),
                    genres: vec!["Drama".into(), "Mystery".into(), "Romance".into()],
                    certification: Some("12".into()),
                    cast: ["Ana Lindqvist", "Tomas Reyes", "Mira Okafor", "Jon Hale"]
                        .iter()
                        .map(|n| lib::CastMember {
                            name: (*n).to_string(),
                            character: None,
                            profile: None,
                        })
                        .collect(),
                    directors: vec!["Petra Vale".into()],
                    ratings: made_up_ratings(0),
                    ..Details::default()
                };
                home.explore_details_answered(lib::Kind::Films, tmdb, Ok(Box::new(details)));
                if let Shot::ExploreState(which) = shot {
                    title_state(&mut home, which, now);
                }
                if shot == Shot::ExploreRequested {
                    // OK on Request, Radarr's answer
                    for a in home.key(Key::Select, false, now) {
                        if let Action::RequestTitle(kind, t) = a {
                            home.title_requested(kind, t, Ok(lib::RequestOutcome::Added));
                        }
                    }
                }
            }
        }
        Shot::ArtChoose => {
            if let Some(id) = home.detail.as_ref().map(|d| d.item.id) {
                let ids = |of: &[u64]| {
                    of.iter()
                        .map(|p| lib::ArtworkChoice {
                            picture: lib::PictureId(*p),
                            preview: lib::PictureId(*p),
                        })
                        .collect()
                };
                home.artwork_answered(
                    id,
                    Ok(lib::ArtworkChoices {
                        posters: ids(&[11, 21, 31, 11, 21, 31, 11, 21, 31]),
                        backdrops: ids(&[12, 22, 32, 12, 22]),
                    }),
                );
                home.key(Key::Right, false, now);
            }
        }
        Shot::LibraryRow
        | Shot::LibraryScanning
        | Shot::Row
        | Shot::Bar
        | Shot::Power
        | Shot::Settings
        | Shot::SettingsChoice
        | Shot::SettingsSystem
        | Shot::SettingsAdjust
        | Shot::GlassRef
        | Shot::GlassRef2
        | Shot::Bars(_)
        | Shot::Chapters(_)
        | Shot::Offers(_)
        | Shot::Hero(_) => {}
        Shot::SettingsKeyboard => {
            settings_row(&mut home, "library.tmdb_key");
            home.key(Key::Select, false, now);
            // a made-up key's start: digits by the number keys, letters by the grid
            for d in [4, 2] {
                if let Some(k) = Key::number(d) {
                    home.key(k, false, now);
                }
            }
            for k in [
                Key::Down,
                Key::Right,
                Key::Right,
                Key::Select,
                Key::Down,
                Key::Right,
                Key::Select,
                Key::Right,
                Key::Right,
                Key::Right,
                Key::Select,
            ] {
                home.key(k, false, now);
            }
        }
        Shot::SettingsRequests => {
            arr_connected(&mut home, now, lib::HookState::NotInstalled);
            settings_row(&mut home, "radarr.url");
        }
        Shot::SettingsPick(loaded) => {
            arr_connected(&mut home, now, lib::HookState::Installed);
            settings_row(&mut home, "radarr.quality_profile");
            home.key(Key::Select, false, now);
            let (_, asked) = home.tick(now);
            if asked.contains(&Action::ArrChoices(crate::requests::Arr::Radarr)) {
                // made-up profiles and folders
                let profile = |id, name: &str| lib::QualityProfile {
                    id,
                    name: name.to_string(),
                };
                let choices = if loaded {
                    Ok(lib::InstanceChoices {
                        profiles: vec![
                            profile(1, "Any"),
                            profile(4, "HD-1080p"),
                            profile(5, "Ultra-HD"),
                            profile(7, "HD - 720p/1080p"),
                        ],
                        folders: Vec::new(),
                    })
                } else {
                    Err(lib::RequestError::Unreachable)
                };
                home.arr_choices(lib::ArrApp::Radarr, choices, now);
            }
            if loaded {
                home.key(Key::Down, false, now);
                home.key(Key::Down, false, now);
            }
        }
        Shot::SettingsHook(which) => {
            let state = match which {
                HookShot::On => lib::HookState::Installed,
                HookShot::Confirm | HookShot::Failed => lib::HookState::NotInstalled,
            };
            arr_connected(&mut home, now, state);
            let live = home.frost_now();
            let hook = crate::settings::RowId::Hook(crate::requests::Arr::Radarr);
            if let Some(i) = home.settings.rows(live).iter().position(|r| r.id == hook) {
                home.settings.row = i;
            }
            if which != HookShot::On {
                home.key(Key::Select, false, now);
                // a made-up box (a documentation address, a made-up id)
                home.hook_preview(
                    lib::ArrApp::Radarr,
                    Ok(lib::HookPreview {
                        app: lib::ArrApp::Radarr,
                        instance_name: "Radarr".to_string(),
                        version: "5.14.0.9383".to_string(),
                        name: "Tern (tern-box)".to_string(),
                        url: "http://192.0.2.20:8376/tern/0123456789abcdef0123456789abcdef/radarr"
                            .to_string(),
                        events: vec![
                            lib::HookEvent::Import,
                            lib::HookEvent::Upgrade,
                            lib::HookEvent::Rename,
                            lib::HookEvent::FileDeleted,
                            lib::HookEvent::TitleDeleted,
                        ],
                        update: false,
                    }),
                );
            }
            if which == HookShot::Failed {
                home.key(Key::Right, false, now);
                home.key(Key::Select, false, now);
                home.hook_done(
                    lib::ArrApp::Radarr,
                    lib::HookAction::Install,
                    Err(lib::HookFailure::TestFailed),
                );
            }
        }
        Shot::SettingsLibrary => {
            settings_row(&mut home, "explore.region");
            let live = home.frost_now();
            if let Some(i) = home
                .settings
                .rows(live)
                .iter()
                .position(|r| r.id == crate::settings::RowId::ResetArtwork)
            {
                home.settings.row = i;
            }
        }
        Shot::SettingsCache(held, of, adjust) => {
            let mut snap = home.settings.snap.clone();
            for s in &mut snap.settings {
                if s.key.as_str() == crate::settings::CACHE_KEY {
                    s.value = tern_api::settings::Value::Number(i64::from(of));
                }
            }
            home.follow_settings(snap, None);
            home.settings.cache_used(u64::from(held) << 20);
            settings_row(&mut home, crate::settings::CACHE_KEY);
            home.settings.adjust = adjust;
        }
        Shot::SettingsSuspend(can) => {
            let key = "power.suspend_with_cec";
            if !can {
                let mut snap = home.settings.snap.clone();
                for s in &mut snap.settings {
                    if s.key.as_str() == key {
                        s.value = tern_api::settings::Value::Switch(false);
                        s.lock = tern_api::settings::Lock::ReadOnly;
                    }
                }
                home.follow_settings(snap, None);
            }
            settings_row(&mut home, key);
        }
        Shot::SettingsStore(damaged) => {
            settings_row(&mut home, "explore.region");
            if damaged {
                let health = lib::StoreHealth::Damaged { marks: true };
                home.settings.store.checked(health);
            }
            let live = home.frost_now();
            if let Some(i) = home
                .settings
                .rows(live)
                .iter()
                .position(|r| r.id == crate::settings::RowId::Store)
            {
                home.settings.row = i;
            }
        }
        Shot::SettingsZones => {
            settings_row(&mut home, "interface.time_zone");
            home.key(Key::Select, false, now);
            // Europe (after Automatic, UTC and six regions), then a few zones down
            for _ in 0..7 {
                home.key(Key::Down, false, now);
            }
            home.key(Key::Select, false, now);
            for _ in 0..3 {
                home.key(Key::Down, false, now);
            }
        }
    }
    match over {
        Some(Over::Bars(b)) => b.show(&mut home, now),
        Some(Over::Chapters(c)) => c.show(&mut home, now),
        Some(Over::Offers(o)) => now = o.show(&mut home, now),
        Some(Over::Hero(h)) => h.show(&mut home, now),
        None => {}
    }
    (home, now)
}

/// The hero whose Details a [`Shot::Slide`] chooses, the focus on its Details: Explore's
/// (a film not in the library; a show the library has), an Explore poster's or a search
/// result's own hero, a tile's (the Movies tab's own needs only its keys).
fn slide_from(home: &mut Home, place: SlideShot, now: Duration) {
    match place {
        SlideShot::Movies => {}
        SlideShot::Tile => {
            on_row(home, |r| crate::home::is_top(r.which), now);
            home.key(Key::Select, false, now);
            home.key(Key::Right, false, now);
        }
        SlideShot::Recent => {
            on_row(home, |r| r.which == lib::Row::RecentlyAdded, now);
            // on to one with a backdrop (the hero's, the film's)
            for _ in 0..12 {
                let crate::home::Focus::Row { row, col } = home.focus else {
                    break;
                };
                let art = home
                    .shown()
                    .and_then(|c| c.rows.get(row)?.items.get(col))
                    .and_then(|i| i.artwork.as_deref()?.backdrop);
                if art.is_some() {
                    break;
                }
                home.key(Key::Right, false, now);
            }
            // the hero follows the tile the focus rests on
            home.tick(now);
            home.tick(now + Duration::from_millis(500));
        }
        SlideShot::Story(long, details) => {
            let story: String = ABOUT.join(" ").chars().cycle().take(long).collect();
            let rows = home.content.iter_mut().flat_map(|c| &mut c.rows);
            for i in rows.flat_map(|r| &mut r.items) {
                if let Some(d) = i.details.as_mut() {
                    d.overview = Some(story.clone());
                }
            }
            slide_from(home, SlideShot::Recent, now);
            if details {
                home.key(Key::Select, false, now);
                home.key(Key::Right, false, now);
            }
        }
        SlideShot::Series => hero::on_tv_tile(home, false, now),
        SlideShot::Search => {
            search(home, false, now);
            // the first result, the library's film
            home.key(Key::Left, false, now);
            home.key(Key::Select, false, now);
            home.key(Key::Right, false, now);
        }
        SlideShot::ExploreHero => {
            explore(home, &art_films(), &[Key::Down, Key::Down, Key::Right], now);
            explored_details(home);
        }
        SlideShot::ExploreTitle => {
            explore(home, &art_films(), &[Key::Down, Key::Down, Key::Down], now);
            home.key(Key::Select, false, now);
            home.key(Key::Right, false, now);
            explored_details(home);
        }
        SlideShot::Poster => {
            hero::poster(home, now);
        }
        SlideShot::Collection => {
            versions::on_collection_card(home, now);
        }
        SlideShot::Member => {
            versions::on_collection_card(home, now);
            versions::open_collection(home, now);
        }
        SlideShot::Show => {
            // Popular's second show, the library's: the hero follows it; then its Details
            explore_tv(home, &[Key::Down, Key::Down, Key::Right], now);
            home.key(Key::Up, false, now);
            home.key(Key::Right, false, now);
        }
    }
}

/// The focus moved by the keys to the first film of the row `which` says, past what is in
/// progress (one OK opens its hero).
fn on_row(home: &mut Home, which: impl Fn(&crate::home::Row) -> bool, now: Duration) {
    for _ in 0..60 {
        if let crate::home::Focus::Row { row, col } = home.focus
            && let Some(r) = home.shown().and_then(|c| c.rows.get(row))
        {
            let here = which(r)
                && r.items
                    .get(col)
                    .is_some_and(|i| !crate::home::in_progress(i) && col >= r.lead);
            if here {
                return;
            }
            let k = if which(r) { Key::Right } else { Key::Down };
            home.key(k, false, now);
        } else {
            home.key(Key::Down, false, now);
        }
    }
}

/// Made-up fuller details of the Explore film shown (its screen's or its hero's), as TMDB
/// would give them.
fn explored_details(home: &mut Home) {
    let e = match (&home.explore_detail, home.explore.hero_item()) {
        (Some(d), _) => d.item.clone(),
        (None, Some(h)) => h.clone(),
        (None, None) => return,
    };
    let mut d = Details {
        title: e.title.clone(),
        year: e.year,
        overview: e.overview.clone(),
        runtime: Some(Duration::from_secs(112 * 60)),
        genres: vec!["Drama".into(), "Mystery".into()],
        certification: Some("12A".into()),
        ratings: e.ratings,
        ..Details::default()
    };
    people(&mut d);
    home.explore_details_answered(e.kind, e.tmdb_id, Ok(Box::new(d)));
}

/// How far open the title's screen shown (or going) is.
fn openness(home: &Home, view: &View, place: SlideShot) -> f32 {
    if matches!(
        place,
        SlideShot::Recent
            | SlideShot::Series
            | SlideShot::Poster
            | SlideShot::Member
            | SlideShot::Story(_, false)
    ) {
        // how far in its hero has slid
        return view.slid();
    }
    if place == SlideShot::Collection {
        let t = view.turn.value.clamp(0.0, 1.0);
        return if home.collection.is_some() {
            t
        } else {
            1.0 - t
        };
    }
    if let Some((_, p)) = view.closing() {
        return p;
    }
    let open = home.detail.as_ref().map(|d| d.open).unwrap_or(false)
        || home.explore_detail.as_ref().is_some_and(|d| d.open);
    view.openness(open)
}

/// [`Shot::Slide`]: from the hero shown (`first`, its frame at rest), Details chosen and the
/// view's clock stepped a millisecond a frame, as the front draws, to `pct` percent of the
/// way open; or (`back`) open at rest, then Back, to `pct` percent of the way back.
#[allow(clippy::too_many_arguments)]
fn slide(
    home: &mut Home,
    view: &mut View,
    fonts: &Fonts,
    pics: &mut Pictures,
    at: Duration,
    first: Scene,
    (place, pct, back): (SlideShot, u8, bool),
    (source, r): (PictureSource, &mut Renderer),
) -> Result<Scene, String> {
    let mut last = first;
    let mut t = at;
    view.restart(t);
    let frame =
        |home: &Home, view: &mut View, pics: &mut Pictures, last: &mut Scene, t: Duration| {
            view.sync(home, t);
            if view.leaving() {
                view.leave(Some(last.clone()));
            }
            view.step(t);
            let mut s = view.blend(layout::scene_with(
                home,
                view,
                fonts,
                pics,
                at,
                Transfer::Sdr,
            ));
            pics.resolve(&mut s);
            *last = s;
        };
    home.key(Key::Select, false, t);
    // who made it (the pane's; the cluster's words stay the hero's own)
    if let Some(details) = home.detail.as_mut().and_then(|d| d.item.details.as_mut()) {
        people(details);
    }
    read_file(home);
    if home.show_open().is_some() {
        answer_show(home);
    }
    if place == SlideShot::Collection {
        versions::collection_told(home, t);
    }
    // the pictures of what opens (a tile's hero's backdrop), as the front would have them
    fetch(pics, home, view, fonts, at, source, r)?;
    let want = f32::from(pct) / 100.0;
    let goal = if back { 1.0 } else { want };
    for _ in 0..5000 {
        t += Duration::from_millis(1);
        frame(home, view, pics, &mut last, t);
        let p = openness(home, view, place);
        if (goal < 1.0 && p >= goal) || !view.animating() {
            break;
        }
    }
    if back {
        home.key(Key::Back, false, t);
        for _ in 0..5000 {
            t += Duration::from_millis(1);
            frame(home, view, pics, &mut last, t);
            let p = openness(home, view, place);
            if (want < 1.0 && p <= 1.0 - want) || !view.animating() {
                break;
            }
        }
    }
    Ok(last)
}

/// The Movies tab's hero moved on quickly over three titles whose backdrops come late, as
/// the front would draw it a frame at a time (`step`, 0 to 5): the first title's backdrop
/// whole; the second focused, its backdrop not come; the third focused at once, neither
/// come; the second's come late (not shown); the third's come, part way in over the first;
/// the third's whole. Its own store of pictures, so none is there ahead.
fn late_backdrops(
    home: &mut Home,
    fonts: &Fonts,
    source: PictureSource,
    r: &mut Renderer,
    step: u8,
    from: Duration,
) -> Result<(Pictures, Scene), String> {
    let k = home.tab.shelf().unwrap_or(0);
    // three titles with three backdrops
    let mut titles: Vec<(ItemId, PictureId)> = Vec::new();
    for i in home.content[k].rows.iter().flat_map(|r| &r.items) {
        if let Some(b) = i.artwork.as_deref().and_then(|a| a.backdrop)
            && !titles.iter().any(|(_, x)| *x == b)
        {
            titles.push((i.id, b));
        }
    }
    let [(a, pa), (b, pb), (c, pc)] = titles[..] else {
        return Err("three titles with backdrops".to_string());
    };
    let mut pics = Pictures::new();
    let mut pending = Vec::new();
    let mut view = View::new(home);
    let mut t = from;
    let plan: [(ItemId, &[PictureId], u64); 6] = [
        (a, &[pa], 1500),
        (b, &[pa], 250),
        (c, &[pa], 250),
        (c, &[pa, pb], 300),
        (c, &[pa, pb, pc], 70),
        (c, &[pa, pb, pc], 1000),
    ];
    for (hero, allow, ms) in plan.iter().take(usize::from(step.min(5)) + 1) {
        home.content[k].hero = Some(*hero);
        for _ in 0..ms / 16 {
            t += Duration::from_millis(16);
            view.sync(home, t);
            view.step(t);
            let only = |p: PictureId| allow.contains(&p);
            fetch_only(
                &mut pics,
                home,
                &view,
                fonts,
                t,
                source,
                r,
                &only,
                &mut pending,
            )?;
        }
    }
    let mut scene = layout::scene_with(home, &view, fonts, &pics, t, Transfer::Sdr);
    pics.resolve(&mut scene);
    Ok((pics, scene))
}

/// The pictures the frame shows asked as the front asks them, answered from `source` and
/// uploaded into `r`, until every one is there (or has none).
fn fetch(
    pics: &mut Pictures,
    home: &Home,
    view: &View,
    fonts: &Fonts,
    now: Duration,
    source: PictureSource,
    r: &mut Renderer,
) -> Result<(), String> {
    fetch_only(
        pics,
        home,
        view,
        fonts,
        now,
        source,
        r,
        &|_| true,
        &mut Vec::new(),
    )
}

/// As [`fetch`], answering only the pictures `only` lets through (the others kept in
/// `pending`, answered once it does).
#[allow(clippy::too_many_arguments)]
fn fetch_only(
    pics: &mut Pictures,
    home: &Home,
    view: &View,
    fonts: &Fonts,
    now: Duration,
    source: PictureSource,
    r: &mut Renderer,
    only: &dyn Fn(PictureId) -> bool,
    pending: &mut Vec<Request>,
) -> Result<(), String> {
    for _ in 0..16 {
        let mut scene = layout::scene_with(home, view, fonts, pics, now, Transfer::Sdr);
        pics.resolve(&mut scene);
        pics.pump(now);
        pending.extend(pics.take_requests());
        let asked: Vec<Request> = std::mem::take(pending);
        let mut answered = false;
        for q in asked {
            if let Request::Library(LibraryRequest::Picture {
                id,
                picture,
                max_width,
                max_height,
            }) = q
            {
                if only(picture) {
                    let image =
                        source(picture, max_width, max_height).ok_or(LibraryError::NoPicture);
                    pics.on_event(&LibraryEvent::Picture { id, picture, image }, now);
                    answered = true;
                } else {
                    pending.push(q);
                }
            }
        }
        if !answered && !pics.has_uploads() {
            break;
        }
        let mut failed = None;
        while pics.has_uploads() {
            pics.upload(now, |tex, image, prepared| {
                let t0 = std::time::Instant::now();
                match r.upload(tex, image, prepared) {
                    // the upload's time on the CPU, as the front measures it
                    Ok(()) => Ok(t0.elapsed().as_secs_f64() * 1000.0),
                    Err(e) => {
                        failed = Some(e.clone());
                        Err(e)
                    }
                }
            });
        }
        if let Some(e) = failed {
            return Err(format!("uploading a picture: {e}"));
        }
    }
    Ok(())
}

/// A scene drawn at 1920x1080, as a PNG file's bytes.
fn draw(fonts: &Fonts, scene: &Scene) -> Result<Vec<u8>, String> {
    let (mut r, _) = Renderer::new(fonts)?;
    let size = (VIEW_W as u32, VIEW_H as u32);
    let px = r.offscreen(scene, size)?;
    crate::png::encode(size.0, size.1, &px)
}

/// The first reference set-up's places, pixels of the 1080p frame: where the black band
/// ends and the blue begins; the dark panel of glass (x, y, w, h, corner); the capsule.
pub const REF_SPLIT: f32 = 512.0;
pub const REF_PANEL: [f32; 5] = [520.0, 390.0, 728.0, 158.0, 158.0 / 3.0];
pub const REF_PILL: [f32; 4] = [1250.0, 452.0, 300.0, 80.0];
/// The blue band's colour, the black's is black.
pub const REF_BLUE: [f32; 4] = [0.21, 0.40, 0.67, 1.0];
/// The second's: the panel; the disc under its left end (centre x, y, diameter); the capsule
/// and the disc under its left end; the discs' orange.
pub const REF2_PANEL: [f32; 5] = [409.0, 330.0, 726.0, 159.0, 159.0 / 3.0];
pub const REF2_DISC: [f32; 3] = [485.0, 414.0, 72.0];
pub const REF2_PILL: [f32; 4] = [1250.0, 640.0, 300.0, 80.0];
pub const REF2_PILL_DISC: [f32; 3] = [1290.0, 680.0, 56.0];
pub const REF2_ORANGE: [f32; 4] = [0.93, 0.43, 0.27, 1.0];

fn grey(v: f32, a: f32) -> [f32; 4] {
    [v * a, v * a, v * a, a]
}

/// A disc of `color`, centre `cx`, `cy`, `size` across.
fn disc(cx: f32, cy: f32, size: f32, color: [f32; 4]) -> Shape {
    Shape::new(
        Kind::Fill,
        cx - size * 0.5,
        cy - size * 0.5,
        size,
        size,
        size * 0.5,
    )
    .color(color)
}

/// The references' dark panel of glass (`[x, y, w, h, corner]`) with its soft shadow, a name
/// and a slider on it.
fn ref_panel(layer: &mut Layer, fonts: &Fonts, rect: [f32; 5]) {
    let [x, y, w, h, r] = rect;
    layer.shapes.push(
        Shape::new(Kind::Shadow, x - 24.0, y - 18.0, w + 48.0, h + 48.0, r)
            .params(24.0, 0.0)
            .color(grey(0.0, 0.18)),
    );
    layer.shapes.push(
        Shape::new(Kind::Glass, x, y, w, h, r)
            .params(0.0, 0.0)
            .color([0.55, 0.55, 0.56, 0.40]),
    );
    let (sx, sy, sw) = (x + 76.0, y + h - 66.0, w - 160.0);
    layer
        .shapes
        .push(Shape::new(Kind::Fill, sx, sy, sw, 9.0, 4.5).color(grey(1.0, 0.16)));
    layer
        .shapes
        .push(Shape::new(Kind::Fill, sx, sy, sw * 0.44, 9.0, 4.5).color(grey(1.0, 1.0)));
    layout::text(
        layer,
        fonts,
        Face::Heading,
        "Desktop Speakers",
        x + 40.0,
        y + 58.0,
        grey(1.0, 1.0),
    );
}

/// A capsule of Home's own glass (`[x, y, w, h]`) with its shadow.
fn ref_pill(layer: &mut Layer, rect: [f32; 4]) {
    let [px, py, pw, ph] = rect;
    layer.shapes.push(
        Shape::new(
            Kind::Shadow,
            px - 20.0,
            py - 12.0,
            pw + 40.0,
            ph + 40.0,
            ph * 0.5,
        )
        .params(20.0, 0.0)
        .color(grey(0.0, 0.30)),
    );
    layer.shapes.push(
        Shape::new(Kind::Glass, px, py, pw, ph, ph * 0.5)
            .params(0.0, 0.0)
            .color([0.86, 0.91, 1.0, 0.10]),
    );
}

/// The first look the glass is drawn after (a reference the user gave, 2026-12-15): a black
/// band over a blue one, a dark search field with its words on the black, a dark panel of
/// glass lying over the field and the bands' meeting, its words and a slider on it; and, to
/// the right, a capsule of Home's own glass over the meeting and a line of words. Nothing of
/// Home's: a set-up to compare the glass with the reference.
pub fn glass_reference(fonts: &Fonts, frost: f32, transfer: Transfer) -> Scene {
    let mut ground = Layer::new();
    ground
        .shapes
        .push(Shape::new(Kind::Fill, 0.0, 0.0, VIEW_W, REF_SPLIT, 0.0).color(grey(0.0, 1.0)));
    ground.shapes.push(
        Shape::new(Kind::Fill, 0.0, REF_SPLIT, VIEW_W, VIEW_H - REF_SPLIT, 0.0).color(REF_BLUE),
    );
    // the search field and the round button before it, as in the reference
    let (fy, fh) = (384.0, 108.0);
    ground
        .shapes
        .push(Shape::new(Kind::Fill, 280.0, fy, fh, fh, fh * 0.5).color(grey(0.125, 1.0)));
    ground
        .shapes
        .push(Shape::new(Kind::Fill, 408.0, fy, 1080.0, fh, fh * 0.5).color(grey(0.125, 1.0)));
    let words = grey(0.72, 1.0);
    layout::icon(
        &mut ground,
        fonts,
        Icon::Search,
        false,
        IconSize::Pill,
        462.0,
        fy + fh * 0.5,
        words,
    );
    layout::text(
        &mut ground,
        fonts,
        Face::Title,
        "What do you want to play?",
        510.0,
        fy + fh * 0.5 + 19.0,
        words,
    );
    layout::text(
        &mut ground,
        fonts,
        Face::Heading,
        "Kites over Kyoto",
        1290.0,
        REF_SPLIT + 10.0,
        grey(0.9, 1.0),
    );
    let mut top = Layer::new();
    ref_panel(&mut top, fonts, REF_PANEL);
    ref_pill(&mut top, REF_PILL);
    Scene {
        backdrop: Backdrop::Background,
        background: Vec::new(),
        shade: crate::scene::Shade::NONE,
        layers: vec![ground, top],
        transfer,
        frost,
        blur: true,
        turn: None,
    }
}

/// The second (the user's, 2026-12-15): on a dark page, a black header with a round orange
/// avatar (a dark ring round it, a letter on it); the dark panel's left end lies over the
/// avatar, so the rim wraps its orange round the end. And a capsule of Home's glass with an
/// orange disc under its left end.
pub fn glass_reference_2(fonts: &Fonts, frost: f32, transfer: Transfer) -> Scene {
    let mut ground = Layer::new();
    ground.shapes.push(
        Shape::new(Kind::Fill, 0.0, 0.0, VIEW_W, VIEW_H, 0.0).color([0.08, 0.075, 0.06, 1.0]),
    );
    ground
        .shapes
        .push(Shape::new(Kind::Fill, 0.0, 0.0, 540.0, 488.0, 0.0).color(grey(0.0, 1.0)));
    ground
        .shapes
        .push(Shape::new(Kind::Fill, 0.0, 488.0, 524.0, 592.0, 0.0).color(grey(0.07, 1.0)));
    let [cx, cy, size] = REF2_DISC;
    ground.shapes.push(disc(cx, cy, 110.0, grey(0.125, 1.0)));
    ground.shapes.push(disc(cx, cy, size, REF2_ORANGE));
    let a = fonts.measure(Face::Heading, "A");
    layout::text(
        &mut ground,
        fonts,
        Face::Heading,
        "A",
        (cx - a * 0.5).round(),
        cy + 11.0,
        grey(0.0, 1.0),
    );
    let [dx, dy, dsize] = REF2_PILL_DISC;
    ground.shapes.push(disc(dx, dy, dsize, REF2_ORANGE));
    let mut top = Layer::new();
    ref_panel(&mut top, fonts, REF2_PANEL);
    ref_pill(&mut top, REF2_PILL);
    Scene {
        backdrop: Backdrop::Background,
        background: Vec::new(),
        shade: crate::scene::Shade::NONE,
        layers: vec![ground, top],
        transfer,
        frost,
        blur: true,
        turn: None,
    }
}

mod backup;
pub(crate) mod bars;
mod chapters;
mod hero;
mod subtitles;
#[cfg(test)]
mod tests;
mod upnext;
mod versions;

/// Which film's screen [`Shot::DetailInfo`] shows, and where on it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum InfoShot {
    /// The made-up film.
    Rest,
    /// An overview of one line.
    ShortPlot,
    /// An overview longer than the page shows whole (cut with a fade).
    LongPlot,
    /// A file's name over three lines ([`LONG_NAMES`]` [0]`), or one past four
    /// ([`LONG_NAMES`]` [2]`: its middle left out).
    LongFile(usize),
}

/// Made-up release names as a library's files have them: dotted and over three lines of
/// the file's column; underscored; one no one could read in one look (past four lines).
pub const LONG_NAMES: [&str; 3] = [
    "The.Harbour.Keeper.2016.Directors.Cut.Remastered.2160p.UHD.BluRay.REMUX.DV.HDR10Plus.\
     HEVC.TrueHD.Atmos.7.1.DTS-X.MA.7.1-KESTREL.mkv",
    "the_harbour_keeper_2016_directors_cut_remastered_2160p_uhd_bluray_remux_dv_hdr10plus_\
     hevc_truehd_atmos_7_1-kestrel.mkv",
    "The Harbour Keeper (2016) [Directors Cut, Remastered] {imdb-tt0000000} {tmdb-000000} \
     [Bluray-2160p Remux][DV HDR10Plus][TrueHD Atmos 7.1][DTS-X 7.1][Commentary x3][Subs \
     English, French, German, Spanish, Italian, Dutch][Extras][Proper][Repack2]-KESTREL.mkv",
];

/// A made-up overview of six lines or so.
const MEDIUM_PLOT: &str = "Two lighthouse keepers on opposite shores signal to each other for \
    thirty years and never meet. Ellis keeps the northern light on a rock that the sea \
    covers twice a day; Maren keeps the southern one above a town that has forgotten why \
    it needs her. Their lamps were built to answer one another, and in the long winter \
    nights they begin to.";

/// A made-up overview of one line.
const SHORT_PLOT: &str = "Two lighthouse keepers signal across the water for thirty years.";

/// A made-up overview longer than a film's screen shows whole.
const LONG_PLOT: &str = "Two lighthouse keepers on opposite shores signal to each other for \
    thirty years and never meet. Ellis keeps the northern light on a rock that the sea \
    covers twice a day; Maren keeps the southern one above a town that has forgotten \
    why it needs her. Their lamps were built to answer one another, and in the long \
    winter nights they begin to: a pause held a beat too long, a flash out of turn, a \
    pattern that is not in any book. Over the years the code grows into a language and \
    the language into a life, with its quarrels and jokes and a silence of a whole \
    season when one of the lamps goes dark. When the harbour board decides that one \
    light is enough and sends an engineer to choose which, both keepers must decide \
    what they are willing to give up for someone they have only ever seen as a point \
    of light across the water. The engineer, who came to measure and to leave, finds \
    himself carrying letters between the two shores, and learning that some distances \
    are kept on purpose. Told across three decades, through storms, a shipwreck, a war \
    that takes the town's young men and a peace that brings the tourists, it is a story \
    of patience, of the strange intimacy of strangers, and of what it costs to keep a \
    promise no one else remembers was ever made. Filmed on two coasts over four \
    winters, with the lamps' code worked out by the keepers' own descendants.";

/// The made-up file answered to the film screen's ask, as the core would.
fn read_file(home: &mut Home) {
    if let Some(d) = home.detail.as_ref() {
        let id = d.item.id;
        let name = crate::library::words::hero_title(&d.item);
        home.file_answered(id, Ok(Box::new(dolby_vision_file(&name))));
    }
}

/// The film's screen's file named `name`, its four audio tracks and three subtitles kept.
fn long_name(home: &mut Home, name: &str) {
    if let Some(crate::detail::FileState::Ready(f)) =
        home.detail.as_mut().and_then(|d| d.file.as_mut())
    {
        f.name = name.to_string();
    }
}

/// A film's made-up people: two directors, writers and a release date.
fn people(d: &mut Details) {
    d.directors = vec!["Petra Vale".into(), "Anselm Rook".into()];
    d.writers = vec!["Petra Vale".into(), "Marguerite Okonkwo-Hale".into()];
    d.date = Some(Date {
        year: 2016,
        month: 3,
        day: 11,
    });
}

/// A made-up 4K file: Dolby Vision 8.1 over HDR10 with HDR10+, TrueHD Atmos 7.1, E-AC-3
/// Atmos, AC-3 and DTS:X tracks, three subtitles.
pub(crate) fn dolby_vision_file(title: &str) -> lib::FileInfo {
    use tern_api::playback::status::{Dynamic, Rational};
    use tern_api::playback::tracks::{Bitstream, Layout, TrackFlags, TrackId};
    let track = |id, codec: &str, b, atmos, dts_x, (main, lfe), lang: &str| lib::AudioInfo {
        id: TrackId(id),
        codec: codec.into(),
        format: Some(b),
        atmos,
        dts_x,
        channels: main + lfe,
        layout: Some(Layout { main, lfe }),
        rate: Some(48_000),
        language: lang.into(),
        language_code: Some(lang.into()),
        title: String::new(),
        flags: TrackFlags::default(),
    };
    let sub = |id, lang: &str, forced| lib::SubtitleInfo {
        id: TrackId(id),
        codec: "hdmv_pgs_subtitle".into(),
        pictures: true,
        language: lang.into(),
        language_code: Some(lang.into()),
        title: String::new(),
        flags: TrackFlags {
            forced,
            ..TrackFlags::default()
        },
    };
    lib::FileInfo {
        name: format!("{title} (2016) [2160p UHD BluRay REMUX DV HDR10+ TrueHD Atmos 7.1].mkv"),
        container: "matroska,webm".into(),
        size: 58_412_903_118,
        duration: Some(Duration::from_secs(112 * 60)),
        video: Some(lib::VideoInfo {
            codec: "hevc".into(),
            profile: Some("Main 10".into()),
            width: 3840,
            height: 2160,
            frame_rate: Rational::new(24_000, 1001),
            bit_depth: 10,
            dynamic: Dynamic::Hdr10,
            dolby_vision: Some(lib::DolbyVisionInfo {
                profile: 8,
                level: Some(6),
                compatibility: 1,
                base: lib::DolbyVisionInfo::base_of(1),
            }),
            hdr10_plus: true,
            max_luminance: Some(1000),
            max_cll: Some(1100),
            max_fall: Some(380),
        }),
        audio: vec![
            track(1, "truehd", Bitstream::TrueHd, true, false, (7, 1), "eng"),
            track(2, "dts", Bitstream::DtsHdMa, false, true, (7, 1), "eng"),
            track(3, "eac3", Bitstream::Eac3, true, false, (5, 1), "eng"),
            track(4, "ac3", Bitstream::Ac3, false, false, (5, 1), "fra"),
        ],
        subtitles: vec![
            sub(5, "eng", false),
            sub(6, "eng", true),
            sub(7, "fra", false),
        ],
    }
}
