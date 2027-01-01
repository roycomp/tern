// SPDX-License-Identifier: MIT
// Copyright (C) 2026-present Tern (https://github.com/roycomp/tern)

//! Home as decisions, no drawing (docs/ui/design.md, "Home"): the tab shown, where the focus
//! is, what each key means there, what plays, and the messages. The front carries out what
//! it asks ([`Action`]); the view draws it (`crate::view`, `crate::layout`).
//!
//! Focus, remote first: the top bar (Search, Movies, TV, Explore; Settings, Power); on the
//! Movies and TV tabs the hero's two buttons, then the library's rows of tiles (Resume when
//! something is in progress, Recently added, Top of the last 12 months once the core can
//! rank). Left and Right move along, Up and Down between them, the focus keeping its column on
//! screen from row to row (each row remembers which of its tiles shows first); Up from the
//! hero reaches the bar, Down from the bar returns to where the focus was. Moving along the
//! bar changes the tab. Back goes one step out everywhere (a menu, Settings, the full list,
//! the tab's content, playback), and from the bar to the Movies tab. Settings has keys of its
//! own (`crate::settings`), the full list too (`crate::all`). Every key a screen doesn't use
//! does nothing.
//!
//! The rows follow the core's library (`crate::library`): asked again when it says they
//! changed, the focus kept on its row and its item when a row comes or goes (Resume, after a
//! file is started or finished). A row of posters keeps [`VISIBLE`] columns on screen; the
//! TV's Resume shows its episodes as wide tiles two columns each ([`Row::span`]), the focus
//! keeping its place on screen from row to row in columns. Play on a tile or the hero's
//! Play plays the item by its id: the core opens its file from where it stopped. OK on a film,
//! or on any series of TV's, brings its own hero (`crate::detail`), the tab's coming down to
//! its place where it shows that title already. A title in progress stands in Continue alone,
//! not among the recently added too.
//!
//! A collection's view (`crate::collection`) is one more page of the same kind: its films in one
//! row, its hero the film's the focus rests on, the keys the shelves' own; with no bar, Up from
//! the hero goes nowhere, Back from it returns to the row and Back from the row to where the
//! view was opened.
//!
//! The hero shows one of the recently added, a new one picked at random every [`Home::hero_every`]
//! while the focus isn't on it (and Home shows the tab, nothing over it); while Play or
//! Details has the focus it holds, and Left on Play and Right on Details step back and on
//! through the last [`crate::rotation::HISTORY`] shown (on from the last: a new one).
//!
//! **A series waiting for its next episode** (the user, 2026-12-29) stays in Continue: the
//! core gives the episode watched last, saying which comes and when
//! ([`tern_api::library::Details::awaited`]). There is nothing of it to play: wherever the
//! series stands (its tiles, the hero on TV and on Explore, its own screen) Play is greyed
//! and never has the focus, and the Play key says when the next comes ([`Home::waits`]).
//!
//! OK on the Movies or TV icon opens
//! the shelf's full list; on TV, OK on a show there opens its seasons and episodes
//! (`crate::show`).
//!
//! The Explore tab works as Movies and TV do (`crate::explore`): a switch just under the
//! quad-bar (the top-left bar) chooses its half, Movies or TV (Left and Right on it; Down
//! from the quad-bar reaches it, Down from it the half's focus where it was, else the hero;
//! Up from the hero reaches it, Up from it the quad-bar); each half has a hero with Play and Details, then Popular and Top rated
//! (Top rated's window chooser at its title, reached by Up from its row), the focus keeping
//! its column from row to row, the hero following the title the focus rests on. Play plays
//! a title the library has (a film from where it stopped, a show its next episode) and is
//! dimmed for one it hasn't (OK on it says so); Details opens the library's film's or
//! series' screen, OK on a poster the film's screen or the series' episodes, or a screen of
//! the title's own when the library hasn't it. Each half keeps its own focus, scroll and
//! window. A title's screen of its own (not in the library: from Explore or from a search)
//! has a Request button where Play would be: OK asks the user's Radarr (a film) or Sonarr (a
//! show) for it (`crate::requests`).
//!
//! The folder browser (`crate::browser`) opens on a media source's folder from its editor in
//! Settings (Browse, `crate::sources`), so every file is still reached as in the text UI;
//! Back from its first folder returns to the editor.
//!
//! The Search tab (`crate::search`): OK on its icon, or Down, puts the focus on its keyboard;
//! what is typed is searched as it is typed, the results beside it. OK on a result opens its
//! screen (a library film's own, a show's seasons, a TMDB title's "Not in your library"),
//! and Back from that screen returns to the tab as it was; Back from the tab returns to the
//! tab shown before it, the query cleared. A file plays under
//! the player's keys (`crate::player`); when it ends Home is back where it was, the full list
//! or the browser included.
//!
//! The first-start wizard (`crate::wizard`) lies over everything while it shows and takes
//! the keys (its parts on the TV are Settings' rows, scoped); Home carries out what it asks
//! (`home/setup.rs`).

use std::path::PathBuf;
use std::time::Duration;

use tern_api::browse::{Entry, EntryKind, ListError, ListErrorKind, Listing};
use tern_api::input::Key;
use tern_api::library::{
    self as lib, ItemId, Kind, LibraryError, LibraryRequest, List, ScanCounts, SearchEntry,
    SearchQuery, SearchResults, Sort,
};
use tern_api::playback::{PlaybackEvent, PlaybackRequest, SessionId};
use tern_api::power::{PowerEvent, PowerRefusal, PowerRequest};
use tern_api::settings::{Detection, Refusal, Snapshot};

use crate::all::AllView;
use crate::browser::{Browser, Step};
use crate::collection::CollectionView;
use crate::explore::{self, ExploreDetail, ExploreView, Open, Pending};
use crate::keyboard::Press;
use crate::library::{ROW_ORDER, row_order, shelf_of, words};
use crate::player::Player;
use crate::rotation::{Rotation, mix};
use crate::search::SearchView;
use crate::settings::{Ask, Nav, SettingsView};
use crate::show::ShowView;
use crate::store::{self, StoreCheck};
use crate::versions::{PickerAt, VersionPicker};

/// The items of the top bar, left to right.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Item {
    Search,
    Movies,
    Tv,
    Explore,
    Settings,
    Power,
}

impl Item {
    pub const ALL: [Item; 6] = [
        Item::Search,
        Item::Movies,
        Item::Tv,
        Item::Explore,
        Item::Settings,
        Item::Power,
    ];

    /// The word shown when it is focused.
    pub fn word(self) -> &'static str {
        match self {
            Item::Search => "Search",
            Item::Movies => "Movies",
            Item::Tv => "TV",
            Item::Explore => "Explore",
            Item::Settings => "Settings",
            Item::Power => "Power",
        }
    }

    /// The tab moving onto it shows (Settings and Power have none).
    pub fn tab(self) -> Option<Tab> {
        match self {
            Item::Search => Some(Tab::Search),
            Item::Movies => Some(Tab::Movies),
            Item::Tv => Some(Tab::Tv),
            Item::Explore => Some(Tab::Explore),
            Item::Settings | Item::Power => None,
        }
    }

    pub fn index(self) -> usize {
        match self {
            Item::Search => 0,
            Item::Movies => 1,
            Item::Tv => 2,
            Item::Explore => 3,
            Item::Settings => 4,
            Item::Power => 5,
        }
    }

    /// Whether it sits in the right-hand group.
    pub fn right(self) -> bool {
        matches!(self, Item::Settings | Item::Power)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Tab {
    Search,
    Movies,
    Tv,
    Explore,
    /// A collection's view ([`Home::collection`] holds it while it shows): a page like Movies'
    /// but no tab of the bar's, which isn't there.
    Collection,
}

impl Tab {
    /// Its item in the bar (a collection's films are Movies').
    pub fn item(self) -> Item {
        match self {
            Tab::Search => Item::Search,
            Tab::Movies | Tab::Collection => Item::Movies,
            Tab::Tv => Item::Tv,
            Tab::Explore => Item::Explore,
        }
    }

    /// The page it shows (Movies 0, TV 1, a collection's view [`COLLECTION`]), for the tabs
    /// with rows ([`Home::page`]).
    pub fn shelf(self) -> Option<usize> {
        match self {
            Tab::Movies => Some(0),
            Tab::Tv => Some(1),
            Tab::Collection => Some(COLLECTION),
            Tab::Search | Tab::Explore => None,
        }
    }
}

/// The way the focus last moved, by the key that moved it: what lies that way is prepared
/// first ([`Home::near`]).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum Travel {
    #[default]
    None,
    Left,
    Right,
    Up,
    Down,
}

impl Travel {
    /// The way a key moves the focus; none for a key that moves nothing.
    pub fn of(key: Key) -> Option<Travel> {
        [
            (Key::Left, Travel::Left),
            (Key::Right, Travel::Right),
            (Key::Up, Travel::Up),
            (Key::Down, Travel::Down),
        ]
        .into_iter()
        .find_map(|(k, way)| (k == key).then_some(way))
    }
}

/// How a title the focus is likely to reach next would show ([`Home::near`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NearAs {
    /// The focus is on it already: the hero follows once it has rested there (its backdrop
    /// and logo; its tile shows).
    Focused,
    /// A tile of a row whose tiles take this many columns, a key or two away: its tile's
    /// picture as it scrolls in, and the hero's once the focus rests on it.
    Tile(usize),
    /// A tile of the full list, a row or two away: its poster alone, as it scrolls in.
    Poster,
}

/// The tiles beyond the focused one that are prepared the way the focus travels, and
/// behind it.
const NEAR_ON: usize = 3;
const NEAR_BACK: usize = 1;
/// The rows of the full list beyond the focused one whose posters are prepared, the way the
/// focus travels: the next one shows in part already, the one after comes in with a key.
const NEAR_ROWS: usize = 2;

/// The hero's Play button's words.
pub const PLAY: &str = "Play";
pub const RESUME: &str = "Resume";
pub const CONTINUE: &str = "Continue";

/// Whether an item stopped part way: it has a resume point and isn't watched.
pub fn in_progress(item: &lib::Item) -> bool {
    item.state.resume.is_some() && !item.state.watched
}

/// A row's title (docs/ui/design.md).
pub fn row_title(row: lib::Row) -> &'static str {
    match row {
        lib::Row::Resume => "Resume",
        lib::Row::RecentlyAdded => "Recently added",
        lib::Row::TopOfYear => "Top of the last 12 months",
        lib::Row::Continue => "Continue",
        lib::Row::TopRated(_) => "Top rated",
    }
}

/// Whether a row is a shelf's "Top rated" (whatever its window).
pub fn is_top(row: lib::Row) -> bool {
    matches!(row, lib::Row::TopRated(_))
}

/// Whether `item` is the item `id`, or the same film by another of its versions.
fn is_film(item: &lib::Item, id: ItemId) -> bool {
    item.id == id || crate::versions::has_version(item, id)
}

/// Whether `a` and `b` stand for the same title: the same film, by whichever of its versions,
/// or the same series, by whichever of its episodes.
fn same_title(a: &lib::Item, b: &lib::Item) -> bool {
    crate::versions::same_film(a, b) || (a.show.is_some() && a.show == b.show)
}

/// Whether two rows are the same row of a shelf ("Top rated" in any window is one row).
fn same_row(a: lib::Row, b: lib::Row) -> bool {
    a == b || (is_top(a) && is_top(b))
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum HeroButton {
    /// Play (Resume); on Explore, for a title not in the library, Request.
    Play,
    /// Request more, on Explore for a show with seasons not all there.
    More,
    Details,
}

impl HeroButton {
    /// Its place among them (`crate::view::View::hero`).
    pub fn index(self) -> usize {
        match self {
            HeroButton::Play => 0,
            HeroButton::More => 1,
            HeroButton::Details => 2,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Focus {
    Bar(Item),
    Hero(HeroButton),
    Row {
        row: usize,
        col: usize,
    },
    /// The window chooser at the title of the "Top rated" row of the shelf shown (Movies,
    /// TV).
    Window,
    /// The Explore tab's switch, rows of titles or window chooser (its hero's buttons are
    /// [`Focus::Hero`], as on Movies and TV).
    Explore(ExploreAt),
    /// The Search tab's keyboard or results (where: [`SearchView::at`]).
    Search,
}

/// Where the focus is on the Explore tab, apart from its hero (`crate::explore`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum ExploreAt {
    /// A title: its row (Popular 0, Top rated 1) and its place in it.
    Tile { row: usize, col: usize },
    /// The window chooser at Top rated's title.
    Window,
    /// The switch between the halves, Movies and TV, at the page's top.
    Switch,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum PowerItem {
    UpdateLibrary,
    Reboot,
    ShutDown,
}

impl PowerItem {
    pub const ALL: [PowerItem; 3] = [
        PowerItem::UpdateLibrary,
        PowerItem::Reboot,
        PowerItem::ShutDown,
    ];

    pub fn word(self) -> &'static str {
        match self {
            PowerItem::UpdateLibrary => "Update library",
            PowerItem::Reboot => "Reboot",
            PowerItem::ShutDown => "Shut down",
        }
    }

    /// What it asks of the core.
    pub fn action(self) -> Action {
        match self {
            PowerItem::UpdateLibrary => Action::Library(LibraryRequest::Scan),
            PowerItem::Reboot => Action::Power(PowerRequest::Reboot),
            PowerItem::ShutDown => Action::Power(PowerRequest::ShutDown),
        }
    }

    /// The state shown once the core has taken it.
    pub fn going(self) -> &'static str {
        match self {
            PowerItem::UpdateLibrary => "Updating the library\u{2026}",
            PowerItem::Reboot => "Rebooting\u{2026}",
            PowerItem::ShutDown => "Shutting down\u{2026}",
        }
    }

    /// Whether it can be chosen (all can, now the library is there).
    pub fn enabled(self) -> bool {
        match self {
            PowerItem::UpdateLibrary | PowerItem::Reboot | PowerItem::ShutDown => true,
        }
    }
}

/// What lies over Home and takes the keys.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Overlay {
    /// The Power menu, its focused item.
    Power(PowerItem),
    /// Settings, a view of its own: every setting the core has (`crate::settings`).
    Settings,
}

/// The pages with rows of the library's titles under a hero: Movies' and TV's shelves, and a
/// collection's view ([`Home::page`]).
pub const PAGES: usize = 3;
/// The page of a collection's view.
pub const COLLECTION: usize = 2;
/// Rows a shelf shows at most, and tiles a row at most.
pub const ROWS: usize = ROW_ORDER.len();
pub const ROW_TILES: usize = crate::library::ROW_LIMIT as usize;
/// Whole posters a row shows at once (columns): the focus moves across them before the row
/// scrolls.
pub const VISIBLE: usize = 7;
/// The hero shows the tile under the focus once the focus has rested on it this long
/// (moving along a row doesn't fetch and fade a backdrop per tile passed).
pub const HERO_FOLLOWS_AFTER: Duration = Duration::from_millis(250);
/// Explore's hero has settled on a title not in the library once it has shown it this long:
/// only then is the title's state asked of Radarr or Sonarr.
pub const ASKS_AFTER: Duration = Duration::from_millis(400);

/// The title not in the library Explore's hero shows, and whether it has settled on it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct HeroRest {
    title: (Kind, u64),
    since: Duration,
    settled: bool,
}

/// How many columns a tile of a shelf's row takes: the TV's Resume shows its episodes wide
/// (16:9, two columns), every other row posters (one).
pub fn span(kind: Kind, which: lib::Row) -> usize {
    match (kind, which) {
        (Kind::Shows, lib::Row::Resume) => 2,
        (Kind::Films, _)
        | (
            Kind::Shows,
            lib::Row::RecentlyAdded
            | lib::Row::TopOfYear
            | lib::Row::Continue
            | lib::Row::TopRated(_),
        ) => 1,
    }
}

/// A row of tiles.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Row {
    /// Which of the library's rows it is.
    pub which: lib::Row,
    pub title: &'static str,
    pub items: Vec<lib::Item>,
    /// The tile shown first (the row scrolls to it).
    pub first: usize,
    /// The tile the focus was on last.
    pub col: usize,
    /// The columns each tile takes ([`span`]).
    pub span: usize,
    /// How many of its first items are what is in progress (Continue), ahead of its own.
    pub lead: usize,
}

/// The tiles of what is in progress a row shows beside its own: the third one faded.
pub const LEAD_WINDOW: usize = 3;

impl Row {
    /// Whole tiles it shows at once.
    pub fn visible(&self) -> usize {
        (VISIBLE / self.span.max(1)).max(1)
    }

    /// Whether it shows its own items alone, what is in progress scrolled away to the left.
    pub fn past_lead(&self) -> bool {
        self.lead > 0 && self.first >= self.lead
    }

    /// The tile the focus lands on coming into this row from tile `col` of the row `from`:
    /// the column on screen is kept from row to row (a wide tile takes two).
    pub fn landing(&self, from: &Row, col: usize) -> usize {
        let on_screen = col.saturating_sub(from.first) * from.span.max(1);
        let col = self.first + on_screen / self.span.max(1);
        // beside what is in progress, the focus lands among it
        let end = if self.lead > 0 && !self.past_lead() {
            self.lead
        } else {
            self.items.len()
        };
        col.min(end.saturating_sub(1))
    }

    /// The first tile of the window on what is in progress, at most.
    fn lead_last_first(&self) -> usize {
        self.lead.saturating_sub(LEAD_WINDOW)
    }

    /// The titles the hero picks from: the row's own, or what is in progress when that is all
    /// there is (every one of them begun).
    fn picks(&self) -> Vec<ItemId> {
        let from = if self.items.len() > self.lead {
            self.lead
        } else {
            0
        };
        self.items.iter().skip(from).map(|i| i.id).collect()
    }

    /// The tile of the title `item` stands for among what is in progress.
    fn lead_of(&self, item: &lib::Item) -> Option<usize> {
        self.items
            .iter()
            .take(self.lead)
            .position(|i| same_title(i, item))
    }

    /// Scrolled so that tile `col` shows. Among what is in progress the window is
    /// [`LEAD_WINDOW`] tiles, the focus kept off its faded third unless that is the last;
    /// among its own the whole width.
    pub fn show(&mut self, col: usize) {
        if col < self.lead {
            let room = if col + 1 == self.lead {
                LEAD_WINDOW
            } else {
                LEAD_WINDOW - 1
            };
            self.first = self
                .first
                .min(col)
                .max((col + 1).saturating_sub(room))
                .min(self.lead_last_first());
        } else {
            let visible = self.visible();
            self.first = self
                .first
                .max(self.lead)
                .min(col)
                .max((col + 1).saturating_sub(visible))
                .max(self.lead);
        }
    }
}

/// What the core answered for one of a shelf's rows.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Answer {
    Waiting,
    Items(Vec<lib::Item>),
    Failed(LibraryError),
}

/// What a shelf has to show.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ShelfState<'a> {
    /// Rows of tiles.
    Rows,
    /// Nothing answered yet.
    Loading,
    /// Nothing in it yet, and a scan runs: its counts so far.
    Scanning(&'a ScanCounts),
    /// Nothing in it.
    Empty,
    /// Nothing could be asked of the library.
    Failed(LibraryError),
}

/// A tab's content: the core's answers for its rows, the rows shown (the empty ones and the
/// ones it can't answer yet left out), and the hero's item.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Content {
    pub kind: Kind,
    /// The answers, in [`ROW_ORDER`].
    pub answers: [Answer; ROWS],
    pub rows: Vec<Row>,
    pub hero: Option<ItemId>,
    /// The heroes shown last and when it last changed (`crate::rotation`).
    pub rot: Rotation<ItemId>,
}

impl Content {
    pub(crate) fn new(kind: Kind) -> Content {
        Content {
            kind,
            answers: [Answer::Waiting, Answer::Waiting, Answer::Waiting],
            rows: Vec::new(),
            hero: None,
            rot: Rotation::default(),
        }
    }

    /// What it has to show while a scan's counts are `scan` (none: no scan runs).
    pub fn state<'a>(&self, scan: Option<&'a ScanCounts>) -> ShelfState<'a> {
        if !self.rows.is_empty() {
            return ShelfState::Rows;
        }
        if self.answers.iter().all(|a| *a == Answer::Waiting) {
            return ShelfState::Loading;
        }
        if let Some(c) = scan {
            return ShelfState::Scanning(c);
        }
        // a failure other than "not yet" says why; the rest is an empty library
        let failed = self.answers.iter().find_map(|a| match a {
            Answer::Failed(LibraryError::NotYet(_)) | Answer::Waiting | Answer::Items(_) => None,
            Answer::Failed(e) => Some(*e),
        });
        failed.map_or(ShelfState::Empty, ShelfState::Failed)
    }
}

/// A message at the bottom, for a few seconds.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Toast {
    pub text: String,
    pub until: Duration,
}

/// What Home asks of the front.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Action {
    /// A playback request, as it goes to the core.
    Playback(PlaybackRequest),
    /// Asked of the search for subtitles online (the player's "Get more subs…").
    Subtitles(tern_api::subtitles::SubtitlesRequest),
    /// A power request asked of the core (the Power menu's Reboot or Shut down).
    Power(PowerRequest),
    /// A library request, as it goes to the core (a play, a scan).
    Library(LibraryRequest),
    /// Ask the full list of a shelf, in an order (its id is the front's to mint).
    AskAll { kind: Kind, sort: Sort },
    /// The full list closed: nothing more is asked for it.
    CloseAll,
    /// Ask a show's seasons and episodes.
    AskEpisodes(lib::ShowId),
    /// Ask an Explore list (again).
    AskExplore(lib::ExploreList),
    /// A shelf's "Top rated" row in another window: asked (the library's bookkeeping keeps
    /// the window, `crate::library::Library::set_top`).
    AskTop(Kind, lib::Window),
    /// Ask an Explore title's fuller details, by its kind and TMDB id.
    AskExploreDetails(Kind, u64),
    /// Ask a library item as it is now (an Explore title's in the library).
    AskItem(ItemId),
    /// Ask what a library item's file is (a film's screen's information).
    AskFileInfo(ItemId),
    /// Search this (a new search, the earlier ones' answers dropped); none: nothing typed,
    /// nothing searched.
    Search(Option<SearchQuery>),
    /// The show's episodes closed.
    CloseEpisodes,
    /// The glass's frost set in Settings, percent: asked of the core (`ui.glass_frost`).
    Frost(u8),
    /// Another change in Settings, asked of the core.
    Setting(Ask),
    /// List this folder for the browser.
    Browse(PathBuf),
    /// A media sources' request, as it goes to the core (Settings' Media sources).
    Sources(tern_api::sources::SourcesRequest),
    /// Ask Radarr (a film) or Sonarr (a show) for a title, by its kind and TMDB id (its id is
    /// the front's to mint).
    RequestTitle(Kind, u64),
    /// Ask Sonarr for some seasons of a show, by its TMDB id.
    RequestSeasons(u64, lib::SeasonPick),
    /// Ask whether Radarr and Sonarr answer (Settings › Radarr and Sonarr).
    ArrStatus,
    /// Ask a title's state on Radarr (a film) or Sonarr (a show), by its kind and TMDB id
    /// (its "Not in your library" screen showing).
    ArrTitleState(Kind, u64),
    /// Ask an instance's quality profiles and root folders (a pick list open in Settings).
    ArrChoices(crate::requests::Arr),
    /// Tern's entry on an instance: what an install would add, or the user's Add, Update or
    /// Remove (`crate::requests::HookDialog`).
    Hook(crate::requests::Arr, crate::requests::HookAsk),
    /// A setup request, as it goes to the core (the wizard's, Settings' SSH, WireGuard and
    /// "Setup wizard"); never logged with its password.
    Setup(tern_api::setup::SetupRequest),
    /// A backups' request, as it goes to the core (Settings' Backup).
    Backup(tern_api::backup::BackupRequest),
}

/// What was asked removed from the library: items (a film, a show's item, an episode), or a
/// show's season.
#[derive(Clone, Debug, PartialEq, Eq)]
enum Removal {
    Items(Vec<ItemId>),
    Season {
        show: lib::ShowId,
        season: Option<u16>,
    },
}

/// Play pressed for a whole series known only by one of its episodes: what waits for its
/// show's own item, to play that ([`Home::play_show`]).
#[derive(Clone, Debug, PartialEq, Eq)]
struct PlayWaits {
    show: lib::ShowId,
    /// The show's name, should it not play.
    title: String,
}

/// How long a message shows.
pub const TOAST_FOR: Duration = Duration::from_millis(3500);
/// How long the message on a repair of the library's database shows: two sentences at most,
/// that nobody waits for as the program starts.
pub const REPAIRED_FOR: Duration = Duration::from_secs(8);

pub struct Home {
    pub tab: Tab,
    pub focus: Focus,
    /// The tile focus the hero is to follow, and since when it rests there.
    follow: Option<(Focus, Duration)>,
    /// Explore's hero settling on a title not in the library ([`ASKS_AFTER`]).
    hero_rest: Option<HeroRest>,
    /// The title Explore's hero shows (its half and TMDB id) and from when it has settled:
    /// its fuller details, and the next one's, are asked then ([`Home::ask_told`]).
    told_rest: Option<((usize, u64), Duration)>,
    /// The second of the day where the box is (`crate::clock`), for the bar's clock and the
    /// player's "ends at"; none while the system's clock isn't set.
    pub wall: Option<u32>,
    /// The day it is there, and its zone: when a series' next episode comes is said by it.
    pub today: Option<crate::clock::Today>,
    pub overlay: Option<Overlay>,
    pub content: [Content; 2],
    /// The folder browser, when open: it takes the keys and shows instead of the tab.
    pub browser: Option<Browser>,
    /// The browser was opened from Settings (a media source's Browse): Settings shows again
    /// when it closes.
    settings_behind: bool,
    /// A shelf's full list, when open: it takes the keys and shows instead of the tab.
    pub all: Option<AllView>,
    /// A show's seasons and episodes, opened from the TV's full list: it takes the keys and
    /// shows instead of the list.
    pub show: Option<ShowView>,
    /// A film's own screen, or a series' (`crate::detail`), over whatever it was opened from.
    pub detail: Option<crate::detail::DetailView>,
    /// The series' screen its episodes (`show`) were opened from, without them: Back from
    /// them returns to it.
    page: Option<Box<crate::detail::DetailView>>,
    /// A collection's view (`crate::collection`), while it is the page shown
    /// ([`Tab::Collection`]): it holds what it was opened from (a film of it opens over it).
    pub collection: Option<CollectionView>,
    /// A film's versions to choose from, unfolded from the Play capsule it was played by
    /// (`crate::versions`): it takes the keys while it shows.
    pub versions: Option<VersionPicker>,
    /// The lists' scroll bars (`crate::scrollbar`): the one with the focus, where the lists
    /// are that remember it.
    pub bars: crate::scrollbar::Bars,
    /// The Explore tab's halves and titles (`crate::explore`).
    pub explore: ExploreView,
    /// An Explore title not in the library, on its own screen (a TMDB search result's too).
    pub explore_detail: Option<ExploreDetail>,
    /// The Search tab: its keyboard, what it typed, the results (`crate::search`).
    pub search: SearchView,
    /// The tab shown before Search: Back from Search returns to it.
    search_from: Tab,
    /// The ratings' icons are drawn all white (`ui.ratings.icons`).
    pub ratings_mono: bool,
    /// The order each shelf's full list was last shown in.
    all_sort: [Sort; 2],
    /// Each shelf's orders shown reversed, as remembered (`crate::all::Order`).
    all_reversed: [[bool; crate::all::SORTS.len()]; 2],
    /// A scan runs: its counts so far.
    pub scan: Option<ScanCounts>,
    /// The clock bar's circles: a scan, what TMDB is asked for.
    pub busy: crate::busy::Busy,
    /// Update library was chosen: its end is said.
    scan_asked: bool,
    /// The last thing asked removed from the library (a film, a show, a season, an
    /// episode), and what it is (a refusal names it).
    removing: Option<(Removal, String)>,
    /// The one series whose Play waits for its show's own item.
    play_waits: Option<PlayWaits>,
    /// Picks the hero among the recently added (`Home::seed`).
    seed: u64,

    pub playing: Option<Player>,
    /// The language a subtitle was last got online in, since Tern started: the next file's
    /// likeliest (an episode after another).
    subs_language: Option<tern_api::subtitles::Language>,
    pub toast: Option<Toast>,
    /// The arrival notices: the one showing, those waiting (`crate::arrivals`).
    pub notices: crate::arrivals::Notices,
    /// The glass's frost, percent (0 nearly clear, 100 the full look): `crate::frost`.
    pub frost_percent: u8,
    /// The frost is fixed by the box's configuration: the control shows it, unchangeable.
    pub frost_fixed: bool,
    /// The glass blurs what is beneath it (`ui.glass_blur`; on without the setting).
    pub blur: bool,
    /// The debug overlay shows (`ui.debug_overlay`; off without the setting).
    pub debug_overlay: bool,
    /// Settings' view: the core's settings, its focus, the changes on their way.
    pub settings: SettingsView,
    /// The titles asked of Radarr and Sonarr this session, as their Request buttons show.
    pub requests: crate::requests::Requests,
    /// How long the hero stays (`interface.hero_seconds`, followed as it changes).
    hero_every: Duration,
    /// The core took a reboot or a shutdown: Home says so and takes no more keys.
    pub going_down: Option<PowerItem>,
    /// Where the focus was in each shelf's content, for Down from the bar.
    last_content: [Option<Focus>; 2],
    /// The window each shelf's "Top rated" row shows: chosen at its title, kept for the
    /// session (as Explore's are).
    pub top: [lib::Window; 2],
    next_session: u64,
    /// The first-start wizard, while it shows (`crate::wizard`).
    pub wizard: Option<crate::wizard::Wizard>,
    /// The setup's request ids.
    setup_ids: crate::ssh::SetupIds,
}

impl Default for Home {
    fn default() -> Home {
        Home::new()
    }
}

/// The name to show for an entry: a video's without its extension.
pub fn title_of(e: &Entry) -> String {
    match e.kind {
        EntryKind::Folder => e.name.clone(),
        EntryKind::Video => match e.name.rsplit_once('.') {
            Some((stem, ext)) if !stem.is_empty() && ext.len() <= 5 => stem.to_string(),
            Some(_) | None => e.name.clone(),
        },
    }
}

/// Why a folder can't be shown, in words.
pub fn list_error_text(kind: ListErrorKind) -> &'static str {
    match kind {
        ListErrorKind::NoShares => "No network share is set up",
        ListErrorKind::NotFound => "This place isn't there",
        ListErrorKind::NotMounted => "The share couldn't be connected",
        ListErrorKind::Unreachable { .. } => "The server can't be reached",
        ListErrorKind::Permission { .. } => "Tern isn't allowed to read this place",
        ListErrorKind::NotADirectory => "This place isn't a folder",
        ListErrorKind::Other { .. } => "This place can't be read",
        ListErrorKind::TimedOut { .. } | ListErrorKind::StillWaiting => {
            "This place is taking too long to answer"
        }
        ListErrorKind::Busy { .. } | ListErrorKind::NoThread { .. } | ListErrorKind::Backlog => {
            "Tern is busy: try again in a moment"
        }
    }
}

/// What a key means to Home: the keys it uses, the rest as one.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Cmd {
    Up,
    Down,
    Left,
    Right,
    Ok,
    Back,
    PlayPause,
    Play,
    Pause,
    Stop,
    Forward,
    Rewind,
    Other,
}

impl Cmd {
    fn of(key: Key) -> Cmd {
        match key {
            Key::Up => Cmd::Up,
            Key::Down => Cmd::Down,
            Key::Left => Cmd::Left,
            Key::Right => Cmd::Right,
            Key::Select => Cmd::Ok,
            Key::Back | Key::Exit => Cmd::Back,
            Key::PlayPause => Cmd::PlayPause,
            Key::Play => Cmd::Play,
            Key::Pause => Cmd::Pause,
            Key::Stop => Cmd::Stop,
            Key::FastForward => Cmd::Forward,
            Key::Rewind => Cmd::Rewind,
            Key::SkipForward
            | Key::SkipBackward
            | Key::Number(_)
            | Key::Red
            | Key::Green
            | Key::Yellow
            | Key::Blue
            | Key::ChannelUp
            | Key::ChannelDown
            | Key::PageUp
            | Key::PageDown
            | Key::Menu
            | Key::Info
            | Key::Subtitle
            | Key::Audio
            | Key::Power => Cmd::Other,
        }
    }

    /// Whether a held key's repeats act (moving and seeking), or only its press.
    fn repeats(self) -> bool {
        match self {
            Cmd::Up | Cmd::Down | Cmd::Left | Cmd::Right | Cmd::Forward | Cmd::Rewind => true,
            Cmd::Ok
            | Cmd::Back
            | Cmd::PlayPause
            | Cmd::Play
            | Cmd::Pause
            | Cmd::Stop
            | Cmd::Other => false,
        }
    }
}

/// The full list's titles near its focused one ([`Home::near`]): that one, then the posters of
/// the next [`NEAR_ROWS`] rows the way the focus travels (down, before it moved up).
fn near_in_grid(
    items: &[lib::Item],
    focus: usize,
    travel: Travel,
    visit: &mut dyn FnMut(&lib::Item, NearAs),
) {
    let columns = crate::all::COLUMNS;
    if let Some(i) = items.get(focus) {
        visit(i, NearAs::Focused);
    }
    let row = focus / columns;
    for d in 1..=NEAR_ROWS {
        let to = match travel {
            Travel::Up => row.checked_sub(d),
            Travel::Down | Travel::Left | Travel::Right | Travel::None => row.checked_add(d),
        };
        let Some(first) = to.map(|r| r * columns) else {
            return;
        };
        for i in items.iter().skip(first).take(columns) {
            visit(i, NearAs::Poster);
        }
    }
}

impl Home {
    /// Tern boots into Home with the Movies tab open, the focus on its hero.
    pub fn new() -> Home {
        Home::with_settings(Snapshot {
            settings: Vec::new(),
            groups: Vec::new(),
            detection: Detection::Nothing,
            ui_mode: None,
            ui_mode_outcome: None,
        })
    }

    /// Home with the core's settings as they are at the start.
    pub fn with_settings(settings: Snapshot) -> Home {
        use crate::frost::{BLUR_KEY, OVERLAY_KEY, switch};
        let blur = switch(&settings, BLUR_KEY).unwrap_or(true);
        let debug_overlay = switch(&settings, OVERLAY_KEY).unwrap_or(false);
        Home {
            tab: Tab::Movies,
            focus: Focus::Bar(Item::Movies),
            follow: None,
            hero_rest: None,
            told_rest: None,
            wall: None,
            today: None,
            overlay: None,
            content: [Content::new(Kind::Films), Content::new(Kind::Shows)],
            settings_behind: false,
            browser: None,
            all: None,
            show: None,
            detail: None,
            page: None,
            collection: None,
            versions: None,
            explore: ExploreView::new(crate::ratings::top_rated_by(&settings)),
            explore_detail: None,
            search: SearchView::new(),
            search_from: Tab::Movies,
            ratings_mono: crate::ratings::mono(&settings),
            all_sort: [Sort::Title; 2],
            all_reversed: [[false; crate::all::SORTS.len()]; 2],
            scan: None,
            busy: crate::busy::Busy::default(),
            scan_asked: false,
            removing: None,
            play_waits: None,
            seed: 0,
            playing: None,
            subs_language: None,
            toast: None,
            frost_percent: crate::frost::DEFAULT_PERCENT,
            frost_fixed: false,
            blur,
            debug_overlay,
            hero_every: crate::frost::hero_every(&settings),
            settings: SettingsView::new(settings),
            bars: crate::scrollbar::Bars::default(),
            requests: crate::requests::Requests::default(),
            going_down: None,
            last_content: [None; 2],
            top: [crate::library::DEFAULT_TOP; 2],
            notices: crate::arrivals::Notices::default(),
            next_session: 1,
            wizard: None,
            setup_ids: crate::ssh::SetupIds::default(),
        }
    }

    /// The hero's pick among the recently added changes with this (the front sets it from the
    /// clock at the start; the tests keep 0).
    pub fn set_seed(&mut self, seed: u64) {
        self.seed = seed;
    }

    /// One of a shelf's rows answered: the rows made again, the focus kept on its row and its
    /// item (or the same column) where it still fits; whether anything changed.
    pub fn rows_answered(
        &mut self,
        kind: Kind,
        row: lib::Row,
        items: Result<Vec<lib::Item>, LibraryError>,
    ) -> bool {
        let k = shelf_of(kind);
        // an answer for a window no longer shown is dropped
        let Some(at) = row_order(kind, self.top[k]).iter().position(|r| *r == row) else {
            return false;
        };
        let answer = match items {
            Ok(i) => Answer::Items(i),
            Err(e) => Answer::Failed(e),
        };
        let c = &mut self.content[k];
        if c.answers[at] == answer {
            return false;
        }
        c.answers[at] = answer;
        self.make_rows(k);
        if self.tab.shelf() == Some(k) {
            self.fold_versions();
        }
        true
    }

    /// A film's versions offered from the hero of a page that shows another title now:
    /// folded.
    fn fold_versions(&mut self) {
        if let Some(p) = &self.versions
            && p.at == PickerAt::Hero
            && !self
                .hero()
                .is_some_and(|h| crate::versions::same_film(h, &p.film))
        {
            self.versions = None;
        }
    }

    /// Where the focus `f` (on shelf `k`'s rows as they were, `old`) goes in its rows as they
    /// are now: the same row and item, else the same row at the same column, else the hero.
    fn remap(&self, k: usize, old: &[Row], f: Focus) -> Focus {
        let rows = &self.content[k].rows;
        let top = rows.iter().position(|r| is_top(r.which));
        let bar = Focus::Bar(if k == shelf_of(Kind::Films) {
            Item::Movies
        } else {
            Item::Tv
        });
        let Focus::Row { row, col } = f else {
            // the chooser goes with its row: else the row above it, the hero, the bar
            return match (f, top) {
                (Focus::Window, None) => match rows.len() {
                    0 if self.content[k].hero.is_some() => Focus::Hero(HeroButton::Play),
                    0 => bar,
                    n => Focus::Row {
                        row: n - 1,
                        col: rows[n - 1]
                            .col
                            .min(rows[n - 1].items.len().saturating_sub(1)),
                    },
                },
                _ => f,
            };
        };
        let Some(was) = old.get(row) else {
            return f;
        };
        // the "Top rated" row emptied (another window): its chooser
        if is_top(was.which)
            && let Some(t) = top
            && rows[t].items.is_empty()
        {
            return Focus::Window;
        }
        let item = was.items.get(col);
        let Some(r) = rows.iter().position(|r| same_row(r.which, was.which)) else {
            // its row went (Resume, emptied): the row now in its place, else the one above
            return match rows.len() {
                0 if self.content[k].hero.is_some() => Focus::Hero(HeroButton::Play),
                0 => bar,
                n => {
                    let r = row.min(n - 1);
                    Focus::Row {
                        row: r,
                        col: rows[r].col.min(rows[r].items.len().saturating_sub(1)),
                    }
                }
            };
        };
        let to = &rows[r];
        if to.items.is_empty() {
            return Focus::Window;
        }
        let c = item
            .and_then(|w| to.items.iter().position(|i| is_film(i, w.id)))
            // a title played since: in progress now, or a series at another episode
            .or_else(|| to.lead_of(item?))
            .unwrap_or(col)
            .min(to.items.len().saturating_sub(1));
        Focus::Row { row: r, col: c }
    }

    /// Shelf `k`'s rows made again from its answers: each row keeps where it was scrolled to
    /// and its focus; the hero kept if it is still among the recently added.
    fn make_rows(&mut self, k: usize) {
        let c = &self.content[k];
        let old = c.rows.clone();
        let order = row_order(c.kind, self.top[k]);
        // "Top rated" shows, its chooser at its title, even with nothing in its window, while
        // the shelf has anything else to show (left out while the core can't rank yet)
        let others = c
            .answers
            .iter()
            .take(2)
            .any(|a| matches!(a, Answer::Items(i) if !i.is_empty()));
        // what is in progress leads the recently added, in one row
        let lead: Vec<lib::Item> = match &c.answers[0] {
            Answer::Items(items) => items.iter().take(ROW_TILES).cloned().collect(),
            Answer::Waiting | Answer::Failed(_) => Vec::new(),
        };
        let rows: Vec<Row> = order
            .iter()
            .zip(&c.answers)
            .skip(1)
            .filter_map(|(which, a)| {
                let lead = if *which == lib::Row::RecentlyAdded {
                    lead.as_slice()
                } else {
                    &[]
                };
                // a title in progress shows once, in Continue: a series (the user, 2026-12-30),
                // a film (2026-12-31). A collection's card stays: it stands for its other films
                // too, and Continue has the film itself
                let twice = |i: &&lib::Item| lead.iter().any(|l| same_title(l, i));
                let own: Vec<lib::Item> = match a {
                    Answer::Items(items) => items
                        .iter()
                        .filter(|i| !twice(i))
                        .take(ROW_TILES)
                        .cloned()
                        .collect(),
                    Answer::Waiting | Answer::Failed(_) => Vec::new(),
                };
                let keep = is_top(*which) && others && matches!(a, Answer::Items(_));
                if lead.is_empty() && own.is_empty() && !keep {
                    return None;
                }
                let items: Vec<lib::Item> = lead.iter().chain(&own).cloned().collect();
                let n = lead.len();
                let was = old.iter().find(|r| r.which == *which);
                if items.is_empty() {
                    return Some(Row {
                        which: *which,
                        title: row_title(*which),
                        items,
                        first: 0,
                        col: 0,
                        span: span(c.kind, *which),
                        lead: 0,
                    });
                }
                // the focus on its item, in the part of the row it was in
                let col = was.map_or(0, |w| {
                    let on = w.items.get(w.col);
                    // a title played since: in progress now, or a series at another episode
                    let led = || on.and_then(|o| lead.iter().position(|i| same_title(i, o)));
                    let at = |from: usize, to: usize| {
                        on.and_then(|o| {
                            items[from..to]
                                .iter()
                                .position(|i| is_film(i, o.id))
                                .map(|p| p + from)
                        })
                    };
                    if w.col >= w.lead {
                        at(n, items.len())
                            .or_else(led)
                            .unwrap_or(w.col - w.lead + n)
                    } else {
                        // (watched to its end since: back among the row's own)
                        at(0, n)
                            .or_else(led)
                            .or_else(|| at(n, items.len()))
                            .unwrap_or(w.col)
                    }
                });
                let col = col.min(items.len() - 1);
                let mut row = Row {
                    which: *which,
                    title: row_title(*which),
                    items,
                    first: was.map_or(0, |w| w.first),
                    col,
                    span: span(c.kind, *which),
                    lead: n,
                };
                row.show(col);
                Some(row)
            })
            .collect();
        // (from what is in progress only when all the recently added are)
        let known = order.iter().zip(&c.answers).any(|(w, a)| {
            *w == lib::Row::RecentlyAdded && matches!(a, Answer::Items(i) if !i.is_empty())
        });
        let recent: Vec<ItemId> = rows
            .iter()
            .find(|r| r.which == lib::Row::RecentlyAdded && known)
            .map(Row::picks)
            .unwrap_or_default();
        let shown = |h: ItemId| rows.iter().any(|r| r.items.iter().any(|i| i.id == h));
        // a film shown by another of its versions now (one played since): the same film; a
        // title begun since: its item in Continue
        let moved = c.hero.and_then(|h| {
            let was = old.iter().flat_map(|r| &r.items).find(|i| i.id == h);
            rows.iter()
                .flat_map(|r| &r.items)
                .find(|i| crate::versions::has_version(i, h))
                .or_else(|| {
                    rows.iter()
                        .find_map(|r| was.and_then(|w| r.lead_of(w)).and_then(|n| r.items.get(n)))
                })
                .map(|i| i.id)
        });
        let hero = match c.hero {
            Some(h) if shown(h) => Some(h),
            Some(_) if moved.is_some() => moved,
            Some(_) | None if recent.is_empty() => None,
            Some(_) | None => {
                let pick = mix(self.seed ^ (k as u64 + 1)) % recent.len() as u64;
                recent.get(pick as usize).copied()
            }
        };
        let c = &mut self.content[k];
        c.rows = rows;
        // the heroes shown that are still there; the one shown last among them
        c.rot.follow(&recent, c.hero, hero);
        c.hero = hero;
        // the focus where it was, as far as it still is
        if self.tab.shelf() == Some(k) {
            self.focus = self.remap(k, &old, self.focus);
        }
        // (and where a collection's view returns to)
        if let Some(b) = self.collection.as_ref().map(|v| &v.behind)
            && b.tab.shelf() == Some(k)
        {
            let to = self.remap(k, &old, b.focus);
            if let Some(v) = self.collection.as_mut() {
                v.behind.focus = to;
            }
        }
        if let Some(f) = self.last_content[k] {
            let to = self.remap(k, &old, f);
            self.last_content[k] = Some(to).filter(|f| !matches!(f, Focus::Bar(_)));
        }
        // at the start the focus stays on the bar's Movies: the hero cycles freely
        self.settle_focus();
    }

    /// The focus somewhere it can be on the page shown: a button that went leaves it on the
    /// hero's first, anything else on the bar (a collection's view, without one, on its row).
    fn settle_focus(&mut self) {
        if self.focus_valid(self.focus) {
            return;
        }
        self.focus = match self.focus {
            // a button that went (the series has nothing to play until its next episode)
            Focus::Hero(_) if self.has_hero() => Focus::Hero(self.hero_first()),
            Focus::Hero(_)
            | Focus::Bar(_)
            | Focus::Row { .. }
            | Focus::Window
            | Focus::Explore(_)
            | Focus::Search => match &self.collection {
                Some(v) => Focus::Row {
                    row: 0,
                    col: v.page.rows.first().map_or(0, |r| r.col),
                },
                None => Focus::Bar(self.tab.item()),
            },
        };
    }

    /// The full list open, on screen or under a collection's view opened from it.
    fn full_list(&mut self) -> Option<&mut AllView> {
        let behind = self.collection.as_mut().and_then(|v| v.behind.all.as_mut());
        self.all.as_mut().or(behind)
    }

    /// An item as it is now (a mark, a play recorded): changed in place wherever it shows.
    pub fn item_changed(&mut self, item: &lib::Item) -> bool {
        let mut changed = false;
        for c in &mut self.content {
            let rows = c.rows.iter_mut().map(|r| &mut r.items);
            let answers = c.answers.iter_mut().filter_map(|a| match a {
                Answer::Items(i) => Some(i),
                Answer::Waiting | Answer::Failed(_) => None,
            });
            for items in rows.chain(answers) {
                for i in items.iter_mut().filter(|i| i.id == item.id) {
                    let mut now = item.clone();
                    // only the row says which episode a series waits for: kept until it is
                    // answered again, while the item still stands for it
                    if item.state.watched
                        && let Some(a) = i.show_details.as_deref().and_then(|d| d.awaited.clone())
                        && let Some(d) = now.show_details.as_mut()
                    {
                        d.awaited.get_or_insert(a);
                    }
                    if *i != now {
                        *i = now;
                        changed = true;
                    }
                }
            }
        }
        if let Some(a) = self.full_list() {
            changed |= a.item_changed(item);
        }
        if let Some(v) = self.show.as_mut() {
            changed |= v.item_changed(item);
        }
        if let Some(v) = self.detail.as_mut() {
            changed |= v.item_changed(item);
        }
        if let Some(v) = self.collection.as_mut() {
            changed |= v.item_changed(item);
        }
        if let Some(p) = self.versions.as_mut() {
            changed |= p.item_changed(item);
        }
        if let Some(p) = self.playing.as_mut() {
            changed |= p.item_changed(item);
        }
        changed |= self.explore.item(item);
        changed |= self.search.item_changed(item);
        changed
    }

    /// The full list's answer: kept if it is for the list open as it is now.
    pub fn all_answered(&mut self, kind: Kind, sort: Sort, list: Result<List, LibraryError>) {
        if let Some(a) = self.full_list() {
            a.answered(kind, sort, list);
        }
    }

    /// The full list of a shelf is open (under a collection's view too), in this order.
    pub fn all_open(&self) -> Option<(Kind, Sort)> {
        let behind = self.collection.as_ref().and_then(|v| v.behind.all.as_ref());
        self.all.as_ref().or(behind).map(|a| (a.kind, a.sort))
    }

    /// A scan runs: its counts so far; whether they show (on a shelf that waits for it, or in
    /// the clock bar).
    pub fn scanning(&mut self, counts: ScanCounts, now: Duration) -> bool {
        self.scan = Some(counts);
        let ring = self.busy.scanning(&counts, now);
        ring || self
            .shown()
            .is_some_and(|c| matches!(c.state(self.scan.as_ref()), ShelfState::Scanning(_)))
    }

    /// Where matching with TMDB stands; whether what shows of it changed: the clock bar's
    /// circle, and on Settings how full the picture cache is.
    pub fn matching(&mut self, progress: &lib::MatchProgress, now: Duration) -> bool {
        let used = self.settings.cache_used(progress.picture_bytes)
            && self.overlay == Some(Overlay::Settings);
        self.busy.matching(progress, now) || used
    }

    /// A scan has ended: after Update library, its counts said.
    pub fn scanned(&mut self, counts: ScanCounts, now: Duration) {
        self.scan = None;
        self.busy.scanned(&counts, now);
        if std::mem::take(&mut self.scan_asked) {
            self.toast(&words::scanned(&counts), now);
        }
    }

    /// The program started after a repair of the library's database: how it went, said long
    /// enough to be read.
    pub fn store_repaired(&mut self, repair: Option<lib::StoreRepair>, now: Duration) {
        self.settings.store = StoreCheck::default();
        self.settings.backup.after_repair(store::restorable(repair));
        self.toast_for(&store::repaired(repair), REPAIRED_FOR, now);
    }

    /// The artwork was reset (Settings' Reset artwork): said for a moment, the row as before.
    /// The rows and lists come again as the core says they changed; the items open on a
    /// screen (a film's, a series', an Explore title's, the one playing) are asked again, for
    /// their new pictures.
    pub fn artwork_reset(&mut self, titles: u32, now: Duration) -> Vec<Action> {
        self.settings.reset_done();
        self.busy.over();
        self.toast(&words::artwork_reset(titles), now);
        let mut out = Vec::new();
        let items = [
            self.detail.as_ref().and_then(|d| d.own()),
            self.show.as_ref().map(|v| v.item.id),
            self.playing.as_ref().and_then(|p| p.heading.item),
        ];
        for id in items.into_iter().flatten() {
            if !out.contains(&Action::AskItem(id)) {
                out.push(Action::AskItem(id));
            }
        }
        // a title's logo kept may be gone: its details again
        self.explore.told.forget();
        if let Some(d) = &self.explore_detail {
            let title = (d.item.kind, d.item.tmdb_id);
            self.explore.told.ask(title);
            out.push(Action::AskExploreDetails(title.0, title.1));
        }
        out
    }

    /// The core says which item a library Play plays: for a show's item, the episode it
    /// chose, whose number, name and show's logo the overlay then says (asked again when the
    /// library may know more of it). An item the overlay knows already keeps its heading.
    /// Whether what shows changed, and what to ask.
    pub fn library_playing(&mut self, session: SessionId, item: &lib::Item) -> (bool, Vec<Action>) {
        let Some(p) = self.playing.as_mut().filter(|p| p.session == session) else {
            return (false, Vec::new());
        };
        if p.heading.item == Some(item.id) {
            return (false, Vec::new());
        }
        let h = crate::player::Heading::of(item);
        let changed = h != p.heading;
        p.heading = h;
        let ask = crate::player::Heading::wants_more(item).then_some(Action::AskItem(item.id));
        (changed, ask.into_iter().collect())
    }

    /// The core says what the episode playing has to skip and which one follows it; whether
    /// it is the one playing here.
    pub fn library_marks(&mut self, session: SessionId, marks: Box<lib::Marks>) -> bool {
        match self.playing.as_mut().filter(|p| p.session == session) {
            Some(p) => {
                p.set_marks(marks);
                true
            }
            None => false,
        }
    }

    /// A library request of Home's the core didn't carry out: a play ends with why; a scan,
    /// a removal and a choice of artwork say why; the artwork chooser shows it.
    pub fn library_refused(
        &mut self,
        request: &LibraryRequest,
        refusal: LibraryError,
        now: Duration,
    ) {
        match request {
            LibraryRequest::Play { session, .. } => {
                let Some(p) = self.playing.as_ref().filter(|p| p.session == *session) else {
                    return;
                };
                let text = format!("Couldn't play {}: {}", p.title, words::refusal(refusal));
                self.playing = None;
                self.toast(&text, now);
            }
            LibraryRequest::Scan => {
                self.scan_asked = false;
                let text = format!(
                    "The library couldn't be updated: {}",
                    words::refusal(refusal)
                );
                self.toast(&text, now);
            }
            LibraryRequest::Remove { item } => {
                let title = self
                    .removing
                    .take()
                    .filter(|(r, _)| matches!(r, Removal::Items(ids) if ids.contains(item)))
                    .map_or_else(|| "it".to_string(), |(_, title)| title);
                let text = format!(
                    "Couldn't remove {title} from the library: {}",
                    words::refusal(refusal)
                );
                self.toast(&text, now);
            }
            LibraryRequest::RemoveSeason { show, season } => {
                let asked = Removal::Season {
                    show: *show,
                    season: *season,
                };
                let title = self
                    .removing
                    .take()
                    .filter(|(r, _)| *r == asked)
                    .map_or_else(|| "the season".to_string(), |(_, title)| title);
                let text = format!(
                    "Couldn't remove {title} from the library: {}",
                    words::refusal(refusal)
                );
                self.toast(&text, now);
            }
            LibraryRequest::SetSeasonWatched { watched, .. } => {
                let how = if *watched { "watched" } else { "unwatched" };
                let text = format!(
                    "The season couldn't be marked {how}: {}",
                    words::refusal(refusal)
                );
                self.toast(&text, now);
            }
            LibraryRequest::SetArtwork { .. } => {
                let text = format!(
                    "The artwork chosen couldn't be kept: {}",
                    words::refusal(refusal)
                );
                self.toast(&text, now);
            }
            LibraryRequest::Artwork { item } => {
                // the chooser says why, as for a failed answer
                self.artwork_answered(*item, Err(refusal));
            }
            LibraryRequest::Row { .. }
            | LibraryRequest::All { .. }
            | LibraryRequest::SetWatched { .. }
            | LibraryRequest::ClearResume { .. }
            | LibraryRequest::Places { .. }
            | LibraryRequest::Picture { .. }
            | LibraryRequest::Episodes { .. }
            | LibraryRequest::Details { .. }
            | LibraryRequest::Explore { .. }
            | LibraryRequest::ExploreDetails { .. }
            | LibraryRequest::SetPlace { .. }
            // a search refused is answered as a failed search (`crate::library`)
            | LibraryRequest::Search { .. }
            // not asked yet (ui-dev's next round)
            | LibraryRequest::FileInfo { .. } => {}
            // answered as a failed request (`crate::library`); here should one come anyway
            LibraryRequest::RequestTitle { kind, tmdb_id, .. } => {
                self.requests
                    .answered(*kind, *tmdb_id, Err(lib::RequestError::Backlog));
            }
            LibraryRequest::RequestSeasons { tmdb_id, .. } => {
                self.requests
                    .answered(Kind::Shows, *tmdb_id, Err(lib::RequestError::Backlog));
            }
            LibraryRequest::ArrStatus { .. } => {
                self.settings.arr.answered(None);
            }
            // answered as a busy instance (`crate::library`); here should one come anyway
            LibraryRequest::ArrTitleState { kind, tmdb_id, .. } => {
                self.arr_title_state(
                    *kind,
                    *tmdb_id,
                    Err(lib::RequestError::Backlog),
                    Vec::new(),
                    now,
                );
            }
            LibraryRequest::ArrChoices { app, .. } => {
                self.arr_choices(*app, Err(lib::RequestError::Backlog), now);
            }
            // answered as a failure (`crate::library`); here should one come anyway
            LibraryRequest::ArrHookPreview { app, .. } => {
                self.hook_preview(*app, Err(lib::HookFailure::Backlog));
            }
            LibraryRequest::ArrHookInstall { app, .. } => {
                self.hook_done(
                    *app,
                    lib::HookAction::Install,
                    Err(lib::HookFailure::Backlog),
                );
            }
            LibraryRequest::ArrHookRemove { app, .. } => {
                self.hook_done(
                    *app,
                    lib::HookAction::Remove,
                    Err(lib::HookFailure::Backlog),
                );
            }
            // said under Settings' rows, on the reset's row
            LibraryRequest::ResetArtwork => self.settings.reset_refused(words::refusal(refusal)),
            // the same, on the database's row
            LibraryRequest::CheckStore | LibraryRequest::RepairStore => {
                self.settings.store.refused(refusal);
            }
        }
    }

    /// The glass's frost, 0.0 to 1.0.
    pub fn frost(&self) -> f32 {
        f32::from(self.frost_percent.min(100)) / 100.0
    }

    /// The frost as the core keeps it (at the start, a change made elsewhere, the answer to
    /// a change asked): whether it changed what Home shows.
    pub fn take_frost(&mut self, f: crate::frost::Frost) -> bool {
        let p = f.percent.min(100);
        let changed = (p, f.fixed) != (self.frost_percent, self.frost_fixed);
        self.frost_percent = p;
        self.frost_fixed = f.fixed;
        changed
    }

    /// The core's switches for the look (`ui.glass_blur`, `ui.debug_overlay`,
    /// `ui.ratings.icons`) and the score Explore's Top rated is ordered by, as it keeps them:
    /// whether any changed. A setting the core lacks keeps Home's default.
    pub fn take_switches(&mut self, settings: &Snapshot) -> bool {
        use crate::frost::{BLUR_KEY, OVERLAY_KEY, switch};
        let blur = switch(settings, BLUR_KEY).unwrap_or(true);
        let overlay = switch(settings, OVERLAY_KEY).unwrap_or(false);
        let mono = crate::ratings::mono(settings);
        let by = crate::ratings::top_rated_by(settings);
        let changed = (blur, overlay, mono, by)
            != (
                self.blur,
                self.debug_overlay,
                self.ratings_mono,
                self.explore.by_setting,
            );
        self.blur = blur;
        self.debug_overlay = overlay;
        self.ratings_mono = mono;
        self.explore.by_setting = by;
        changed
    }

    /// A frost change the core refused: why, in words.
    pub fn frost_refused(&mut self, fixed: bool, now: Duration) {
        let text = if fixed {
            "The glass frost is set by this box's configuration"
        } else {
            "The glass frost couldn't be changed"
        };
        self.toast(text, now);
    }

    /// The frost as Home draws it, for Settings' control.
    pub fn frost_now(&self) -> crate::frost::Frost {
        crate::frost::Frost {
            percent: self.frost_percent,
            fixed: self.frost_fixed,
        }
    }

    /// The core's settings now, and whether they answer one of Settings' changes.
    pub fn follow_settings(
        &mut self,
        settings: Snapshot,
        by: Option<tern_api::settings::SettingsId>,
    ) {
        let live = self.frost_now();
        self.hero_every = crate::frost::hero_every(&settings);
        if let Some(p) = self.playing.as_mut() {
            p.steps = crate::player::Steps::of(&settings);
        }
        self.settings.follow(settings, by, live);
    }

    /// How long the hero stays while the focus isn't on it: the core's setting, as it is now.
    #[cfg(test)]
    pub fn hero_every(&self) -> Duration {
        self.hero_every
    }

    /// The media sources' answer or news: what shows follows it, a change made is said;
    /// whether anything that shows changed (a poll's answer like the last draws nothing).
    pub fn on_sources(&mut self, e: tern_api::sources::SourcesEvent, now: Duration) -> bool {
        let live = self.frost_now();
        let before = (
            self.settings.sources.list.clone(),
            self.settings.sources.failed.clone(),
            self.settings.sources.editor.clone(),
            self.settings.row,
        );
        let said = self.settings.sources_event(e, now, live);
        let changed = said.is_some()
            || before
                != (
                    self.settings.sources.list.clone(),
                    self.settings.sources.failed.clone(),
                    self.settings.sources.editor.clone(),
                    self.settings.row,
                );
        if let Some(said) = said {
            self.toast(&said, now);
        }
        changed
    }

    /// A change of Settings' the core refused: why, in words, for a moment.
    pub fn setting_refused(&mut self, refusal: &Refusal, now: Duration) {
        self.toast(&crate::settings::refused(refusal), now);
    }

    /// The page `k` of [`PAGES`]: a shelf's, or a collection's view's while it is there.
    pub fn page(&self, k: usize) -> Option<&Content> {
        if k == COLLECTION {
            self.collection.as_ref().map(|v| &v.page)
        } else {
            self.content.get(k)
        }
    }

    fn page_mut(&mut self, k: usize) -> Option<&mut Content> {
        if k == COLLECTION {
            self.collection.as_mut().map(|v| &mut v.page)
        } else {
            self.content.get_mut(k)
        }
    }

    /// The content of the page shown, for one with rows.
    pub fn shown(&self) -> Option<&Content> {
        self.page(self.tab.shelf()?)
    }

    fn shown_mut(&mut self) -> Option<&mut Content> {
        self.page_mut(self.tab.shelf()?)
    }

    /// The bar's tab marked as the one shown: under a collection's view, the one it was
    /// opened from.
    pub fn bar_tab(&self) -> Tab {
        self.collection.as_ref().map_or(self.tab, |v| v.behind.tab)
    }

    /// The item the hero shows: one of the recently added, as it is now.
    pub fn hero(&self) -> Option<&lib::Item> {
        let c = self.shown()?;
        let id = c.hero?;
        c.rows.iter().flat_map(|r| &r.items).find(|i| i.id == id)
    }

    /// Whether the hero says of `item` the whole series it stands for, never an episode: any
    /// of TV's tiles but Continue's, which says its episode (the user, 2026-12-30: "the hero
    /// view for a whole series should show info ... for the whole series, not one random
    /// episode. the continue watching section is fine").
    pub fn says_series(&self, item: &lib::Item) -> bool {
        let led = |r: &Row| r.items.iter().take(r.lead).any(|i| i.id == item.id);
        item.show.is_some() && !self.content[shelf_of(Kind::Shows)].rows.iter().any(led)
    }

    /// Whether a title's screen is open that the tab's hero came down to
    /// (`crate::view::Morph::SlideIn`), a series' behind its episodes included, which Back
    /// from them returns to.
    pub fn slid_down(&self) -> bool {
        self.detail.as_ref().is_some_and(|d| d.slides)
            || self.page.as_ref().is_some_and(|d| d.slides)
            || self.explore_detail.as_ref().is_some_and(|e| e.slides)
    }

    /// The item a series' screen open over the tab was opened from, as it is now: the tile
    /// the focus is still on, else the hero's.
    pub fn opened_on(&self) -> Option<&lib::Item> {
        match self.focus {
            Focus::Row { row, col } => self.shown()?.rows.get(row)?.items.get(col),
            Focus::Bar(_) | Focus::Hero(_) | Focus::Window | Focus::Explore(_) | Focus::Search => {
                self.hero()
            }
        }
    }

    /// What the hero's Play button says and plays (the details screen's says the same): a
    /// film in progress "Resume", from its place; a series on TV, by the core's Continue
    /// (one item per series played: its episode in progress, else the next after the one
    /// watched last), "Resume" for an episode in progress and "Continue" for the next one,
    /// that episode played; else "Play", the hero's own item (a whole series', its show's
    /// own: [`Home::play_show`]).
    pub fn hero_play(&self) -> Option<(&'static str, &lib::Item)> {
        Some(self.play_of(self.hero()?))
    }

    /// What Play says and plays for the title `item` stands for ([`Home::hero_play`]), on the
    /// hero, on Explore's and on the title's own screen alike.
    pub fn play_of<'a>(&'a self, item: &'a lib::Item) -> (&'static str, &'a lib::Item) {
        if let Some(up) = item.show.and_then(|s| self.continues(s)) {
            let word = if in_progress(up) { RESUME } else { CONTINUE };
            return (word, up);
        }
        (if in_progress(item) { RESUME } else { PLAY }, item)
    }

    /// The core's Continue's item of the show `show`: its episode in progress, or the next.
    fn continues(&self, show: lib::ShowId) -> Option<&lib::Item> {
        match &self.content[shelf_of(Kind::Shows)].answers[0] {
            Answer::Items(next) => next.iter().find(|i| i.show == Some(show)),
            Answer::Waiting | Answer::Failed(_) => None,
        }
    }

    /// The episode the series `item` stands for (any of its episodes, or its own item) waits
    /// for: its next, not on the box yet, with nothing else of it left to play. Continue's
    /// item is then the one watched last, never to be played for it.
    pub fn awaited(&self, item: &lib::Item) -> Option<&lib::Awaited> {
        self.continues(item.show?)?
            .show_details
            .as_deref()?
            .awaited
            .as_deref()
    }

    /// When the next episode of a series that waits for one comes, in words, for today
    /// (`words::awaited`); none for a title with something to play.
    pub fn waits(&self, item: &lib::Item) -> Option<String> {
        self.awaited(item).map(|a| self.wait_words(a))
    }

    fn wait_words(&self, a: &lib::Awaited) -> String {
        words::awaited(a, self.today.as_ref())
    }

    /// As [`Home::awaited`], for an Explore title: one of the library's, by its TMDB id until
    /// its item is known.
    pub fn explore_awaited(&self, e: &lib::ExploreItem) -> Option<&lib::Awaited> {
        if e.in_library.is_none() || e.kind != Kind::Shows {
            return None;
        }
        if let Some(item) = self.explore.library_item(e) {
            return self.awaited(item);
        }
        let Answer::Items(next) = &self.content[shelf_of(Kind::Shows)].answers[0] else {
            return None;
        };
        next.iter()
            .filter_map(|i| i.show_details.as_deref())
            .find(|d| d.tmdb_id == Some(e.tmdb_id))?
            .awaited
            .as_deref()
    }

    /// As [`Home::waits`], for an Explore title.
    pub fn explore_waits(&self, e: &lib::ExploreItem) -> Option<String> {
        self.explore_awaited(e).map(|a| self.wait_words(a))
    }

    /// Whether the series the hero shown stands for waits for its next episode.
    fn hero_waits(&self) -> bool {
        if self.tab == Tab::Explore {
            self.explore
                .hero_item()
                .is_some_and(|e| self.explore_awaited(e).is_some())
        } else {
            self.hero().is_some_and(|i| self.awaited(i).is_some())
        }
    }

    /// The hero's first button that can have the focus: Play, or Details beside a Play that
    /// has nothing to play yet.
    fn hero_first(&self) -> HeroButton {
        if self.hero_has(HeroButton::Play) {
            HeroButton::Play
        } else {
            HeroButton::Details
        }
    }

    /// Says when `item`'s series' next episode comes, if it waits for one: whether it did
    /// (nothing plays then).
    fn says_waits(&mut self, item: &lib::Item, now: Duration) -> bool {
        let Some(line) = self.waits(item) else {
            return false;
        };
        self.toast(&line, now);
        true
    }

    /// Whether the tab shown has a hero (Explore's: the title it shows).
    fn has_hero(&self) -> bool {
        if self.tab == Tab::Explore {
            self.explore.hero_item().is_some()
        } else {
            self.hero().is_some()
        }
    }

    /// The ids of shelf `k`'s recently added, its hero's picks (none for a collection's view,
    /// whose hero is always the film the focus was on last).
    fn recent(&self, k: usize) -> Vec<ItemId> {
        let shelf = self.content.get(k);
        shelf
            .and_then(|c| c.rows.iter().find(|r| r.which == lib::Row::RecentlyAdded))
            .map(Row::picks)
            .unwrap_or_default()
    }

    /// What tells shelf `k`'s picks from another's.
    fn salt(&self, k: usize) -> u64 {
        self.seed ^ ((k as u64 + 1) << 32)
    }

    /// What tells Explore half `h`'s picks from the shelves'.
    fn explore_salt(&self, h: usize) -> u64 {
        self.seed ^ ((h as u64 + 3) << 32)
    }

    /// The hero shelf `k` shows after Right on Details or the next change: the one after it
    /// in what was shown, else the next pick, one of its recently added at random, neither
    /// the one shown nor (while there are others) one shown lately (for the backdrop to be
    /// fetched ahead).
    pub fn upcoming_hero(&self, k: usize) -> Option<ItemId> {
        let c = self.content.get(k)?;
        c.rot.upcoming(&self.recent(k), c.hero, self.salt(k))
    }

    /// Shelf `k`'s hero moved on at `now`: the next in what was shown, else a new pick.
    fn hero_on(&mut self, k: usize, now: Duration) -> bool {
        let (recent, salt) = (self.recent(k), self.salt(k));
        let Some(c) = self.page_mut(k) else {
            return false;
        };
        match c.rot.on(&recent, c.hero, salt, now) {
            Some(id) => {
                c.hero = Some(id);
                true
            }
            None => false,
        }
    }

    /// Shelf `k`'s hero back to the one shown before it, at `now`.
    fn hero_back(&mut self, k: usize, now: Duration) -> bool {
        let Some(c) = self.page_mut(k) else {
            return false;
        };
        match c.rot.back(now) {
            Some(id) => {
                c.hero = Some(id);
                true
            }
            None => false,
        }
    }

    /// The Explore title half `h`'s hero shows after Right on Details or the next change
    /// (its backdrop fetched ahead).
    pub fn upcoming_explore_hero(&self, h: usize) -> Option<u64> {
        let half = self.explore.halves.get(h)?;
        half.rot
            .upcoming(&self.explore.popular(h), half.hero, self.explore_salt(h))
    }

    /// Explore half `h`'s hero moved on at `now`: the next in what was shown, else a new pick
    /// from its Popular.
    fn explore_hero_on(&mut self, h: usize, now: Duration) -> bool {
        let (pool, salt) = (self.explore.popular(h), self.explore_salt(h));
        let half = &mut self.explore.halves[h];
        match half.rot.on(&pool, half.hero, salt, now) {
            Some(t) => {
                half.hero = Some(t);
                true
            }
            None => false,
        }
    }

    /// Explore half `h`'s hero back to the one shown before it, at `now`.
    fn explore_hero_back(&mut self, h: usize, now: Duration) -> bool {
        let half = &mut self.explore.halves[h];
        match half.rot.back(now) {
            Some(t) => {
                half.hero = Some(t);
                true
            }
            None => false,
        }
    }

    /// Whether the hero of the tab shown changes by itself now: Home shows the tab with
    /// nothing over it, the focus isn't on the hero (nor on a tile, which it follows), no
    /// request of its title is on its way, and there is another to show.
    fn hero_rotates(&self) -> bool {
        !self.covered()
            && !matches!(
                self.focus,
                Focus::Hero(_) | Focus::Row { .. } | Focus::Explore(ExploreAt::Tile { .. })
            )
            && self.has_hero()
            && !self
                .explore_asked()
                .is_some_and(|(kind, tmdb)| self.requests.requesting(kind, tmdb))
            && if self.tab == Tab::Explore {
                self.explore.popular(self.explore.half).len() > 1
            } else {
                self.tab.shelf().is_some_and(|k| self.recent(k).len() > 1)
            }
    }

    /// The tile the focus is on, with a page of rows showing and nothing over it: its page
    /// and item. The hero shows it once the focus has rested there.
    fn focused_tile(&self) -> Option<(usize, ItemId)> {
        if self.covered() {
            return None;
        }
        let Focus::Row { row, col } = self.focus else {
            return None;
        };
        let k = self.tab.shelf()?;
        let id = self.shown()?.rows.get(row)?.items.get(col)?.id;
        Some((k, id))
    }

    /// The library's titles the focus is likely to reach next on what shows, the likeliest
    /// first, each with how it would show: for their pictures to be asked, prepared and
    /// uploaded before they are reached (`crate::pictures`, `crate::layout::near_keys`).
    ///
    /// On a shelf's row and a collection's: the focused title (the hero follows it
    /// after [`HERO_FOLLOWS_AFTER`]), then the titles along the row, those the way the
    /// focus travels first ([`NEAR_ON`] of them, [`NEAR_BACK`] behind), then the tile the
    /// focus would land on in the row below and in the one above (the way it travels
    /// first). On the hero, and on Top rated's window chooser, the tile Down lands on and
    /// those along its row. On the bar, the hero of the other shelf, whose tab shows a key
    /// away. On a full list, the focused title (its screen, a key away, is its hero) and the
    /// posters of the next [`NEAR_ROWS`] rows the way the focus travels. Nothing of Explore's
    /// titles (they are not the library's: no picture of theirs is fetched before it is
    /// shown), nothing under a menu or a title's screen, and nothing while a file plays. The
    /// next hero pick is asked by the layout itself, as before.
    pub fn near(&self, travel: Travel, visit: &mut dyn FnMut(&lib::Item, NearAs)) {
        if self.playing.is_some()
            || self.going_down.is_some()
            || self.overlay.is_some()
            || self.detail.is_some()
            || self.explore_detail.is_some()
            || self.browser.is_some()
            || self.versions.is_some()
            || self.wizard.is_some()
        {
            return;
        }
        // along a row of `len` tiles from `at`: the way the focus travels first
        let along = |at: usize, len: usize, visit: &mut dyn FnMut(usize)| {
            let (on, back) = match travel {
                Travel::Left => (NEAR_BACK, NEAR_ON),
                Travel::Right | Travel::None | Travel::Up | Travel::Down => (NEAR_ON, NEAR_BACK),
            };
            let right = (1..=on).filter_map(|d| at.checked_add(d).filter(|c| *c < len));
            let left = (1..=back).filter_map(|d| at.checked_sub(d));
            if travel == Travel::Left {
                left.chain(right).for_each(visit);
            } else {
                right.chain(left).for_each(visit);
            }
        };
        if self.show.is_some() {
            return;
        }
        if let Some(all) = &self.all {
            // (on the chooser, what OK there lists isn't known)
            if all.chooser.is_none() {
                near_in_grid(&all.items, all.focus, travel, visit);
            }
            return;
        }
        if let Focus::Bar(_) = self.focus {
            let others = (0..self.content.len()).filter(|k| Some(*k) != self.tab.shelf());
            for c in others.filter_map(|k| self.content.get(k)) {
                let mut items = c.rows.iter().flat_map(|r| &r.items);
                if let Some(i) = items.find(|i| Some(i.id) == c.hero) {
                    visit(i, NearAs::Focused);
                }
            }
            return;
        }
        let Some(c) = self.shown() else {
            return;
        };
        // where the focus is, or the tile Down lands on (`Home::focus_first_row`,
        // `Home::key_window`)
        let (row, col, on) = match self.focus {
            Focus::Row { row, col } => (row, col, true),
            Focus::Hero(_) => (0, c.rows.first().map_or(0, |r| r.col), false),
            Focus::Window => match self.top_row() {
                Some(t) => (t, c.rows.get(t).map_or(0, |r| r.col), false),
                None => return,
            },
            Focus::Bar(_) | Focus::Explore(_) | Focus::Search => return,
        };
        let Some(r) = c.rows.get(row) else {
            return;
        };
        if let Some(i) = r.items.get(col) {
            visit(
                i,
                if on {
                    NearAs::Focused
                } else {
                    NearAs::Tile(r.span)
                },
            );
        }
        let in_row = |visit: &mut dyn FnMut(&lib::Item, NearAs)| {
            along(col, r.items.len(), &mut |c| {
                if let Some(i) = r.items.get(c) {
                    visit(i, NearAs::Tile(r.span));
                }
            });
        };
        let landing = |to: Option<usize>, visit: &mut dyn FnMut(&lib::Item, NearAs)| {
            if let Some(to) = to.and_then(|t| c.rows.get(t))
                && let Some(i) = to.items.get(to.landing(r, col))
            {
                visit(i, NearAs::Tile(to.span));
            }
        };
        let (below, above) = (row.checked_add(1), row.checked_sub(1));
        match travel {
            Travel::Down => {
                landing(below, visit);
                in_row(visit);
                landing(above, visit);
            }
            Travel::Up => {
                landing(above, visit);
                in_row(visit);
                landing(below, visit);
            }
            Travel::Left | Travel::Right | Travel::None => {
                in_row(visit);
                landing(below, visit);
                landing(above, visit);
            }
        }
    }

    /// Whether anything shows over the tab (playback, a menu, Settings, a list, a screen).
    fn covered(&self) -> bool {
        self.playing.is_some()
            || self.going_down.is_some()
            || self.overlay.is_some()
            || self.all.is_some()
            || self.show.is_some()
            || self.detail.is_some()
            || self.explore_detail.is_some()
            || self.browser.is_some()
    }

    /// Since when the focus rests where it is (for the hero to follow it).
    fn resting_since(&mut self, now: Duration) -> Duration {
        match self.follow {
            Some((f, at)) if f == self.focus => at,
            _ => {
                self.follow = Some((self.focus, now));
                now
            }
        }
    }

    /// The Explore title the focus is on, with the tab showing and nothing over it: its TMDB
    /// id.
    fn explore_focused(&self) -> Option<u64> {
        if self.covered() || self.tab != Tab::Explore {
            return None;
        }
        let Focus::Explore(ExploreAt::Tile { row, col }) = self.focus else {
            return None;
        };
        Some(self.explore.items(row).get(col)?.tmdb_id)
    }

    /// The time of day moved on (`secs`: the second of the local day); whether what shows
    /// of it (the minute) changed.
    pub fn set_wall(&mut self, secs: Option<u32>) -> bool {
        let minute = |s: Option<u32>| s.map(|s| s / 60);
        let changed = minute(self.wall) != minute(secs);
        self.wall = secs;
        changed
    }

    /// The day it is where the box is: whether it changed (what says when a series' next
    /// episode comes says it by the day).
    pub fn set_today(&mut self, today: Option<crate::clock::Today>) -> bool {
        let changed = self.today != today;
        self.today = today;
        changed
    }

    /// The titles not in the library whose fuller details Explore's hero still lacks (its
    /// logo among them): the one it shows, and the one it shows next (not with the focus on
    /// a tile, which the hero follows).
    fn details_lacking(&self) -> Vec<(Kind, u64)> {
        if self.covered() || self.tab != Tab::Explore {
            return Vec::new();
        }
        let next = match self.focus {
            Focus::Explore(ExploreAt::Tile { .. }) => None,
            Focus::Explore(ExploreAt::Window | ExploreAt::Switch)
            | Focus::Bar(_)
            | Focus::Hero(_)
            | Focus::Row { .. }
            | Focus::Window
            | Focus::Search => self.upcoming_explore_hero(self.explore.half),
        };
        [self.explore.shown_half().hero, next]
            .into_iter()
            .flatten()
            .filter_map(|t| self.explore.find(t))
            .filter(|e| e.in_library.is_none())
            .map(|e| (e.kind, e.tmdb_id))
            .filter(|t| self.explore.told.lacks(*t))
            .collect()
    }

    /// Explore's hero followed at `now`: its title's fuller details, and the next one's,
    /// asked once it has settled, each once. A title the hero came to from the tile the
    /// focus rested on has; any other once it has shown for [`HERO_FOLLOWS_AFTER`] (the
    /// heroes stepped through, or the tab passed over, ask nothing).
    fn ask_told(&mut self, now: Duration) -> Vec<Action> {
        let half = self.explore.half;
        let title = if self.covered() || self.tab != Tab::Explore {
            None
        } else {
            self.explore.shown_half().hero.map(|t| (half, t))
        };
        if self.told_rest.map(|(t, _)| t) != title {
            let followed = self.told_rest.is_some_and(|((h, _), _)| h == half)
                && self.explore_focused() == title.map(|(_, t)| t);
            let wait = if followed {
                Duration::ZERO
            } else {
                HERO_FOLLOWS_AFTER
            };
            self.told_rest = title.map(|t| (t, now + wait));
        }
        if self.told_rest.is_none_or(|(_, settled)| now < settled) {
            return Vec::new();
        }
        self.details_lacking()
            .into_iter()
            .filter(|t| self.explore.told.ask(*t))
            .map(|(kind, tmdb)| Action::AskExploreDetails(kind, tmdb))
            .collect()
    }

    /// When the hero of the tab shown next changes by itself.
    fn hero_deadline(&self) -> Option<Duration> {
        let since = if self.tab == Tab::Explore {
            self.explore.shown_half().rot.since
        } else {
            self.shown()?.rot.since
        };
        self.hero_rotates().then(|| since + self.hero_every)
    }

    fn focus_valid(&self, f: Focus) -> bool {
        match f {
            Focus::Bar(_) => true,
            Focus::Hero(b) => self.has_hero() && self.hero_has(b),
            // (a collection's row has the focus before its films came)
            Focus::Row { row, col } => self
                .shown()
                .and_then(|c| c.rows.get(row))
                .is_some_and(|r| col < r.items.len() || self.tab == Tab::Collection && col == 0),
            Focus::Window => self.top_row().is_some(),
            Focus::Explore(ExploreAt::Window | ExploreAt::Switch) => self.tab == Tab::Explore,
            Focus::Explore(ExploreAt::Tile { row, col }) => {
                self.tab == Tab::Explore && col < self.explore.items(row).len()
            }
            Focus::Search => self.tab == Tab::Search,
        }
    }

    /// Whether anything shows over the video now (the player's overlay, its bar, or what an
    /// episode offers).
    pub fn player_shows(&self, now: Duration) -> bool {
        self.playing.as_ref().is_some_and(|p| p.shows(now))
    }

    /// Whether the arrival notices wait: none shows over the wizard, nor while the box goes
    /// down.
    fn notices_held(&self) -> bool {
        self.wizard.is_some() || self.going_down.is_some()
    }

    /// Something Radarr or Sonarr fetched is in the library now: its notice, queued (shown
    /// at once when none shows); whether what shows changed. It takes no focus and no key.
    pub fn arrived(&mut self, a: &lib::Arrival, now: Duration) -> bool {
        let held = self.notices_held();
        self.notices.arrived(a, now, held)
    }

    fn toast(&mut self, text: &str, now: Duration) {
        self.toast_for(text, TOAST_FOR, now);
    }

    fn toast_for(&mut self, text: &str, long: Duration, now: Duration) {
        self.toast = Some(Toast {
            text: text.to_string(),
            until: now + long,
        });
    }

    /// The time moved on: a message, the player's overlay or bar that ran out goes (whether
    /// anything did), and the player's waiting skip and progress are asked for when due.
    pub fn tick(&mut self, now: Duration) -> (bool, Vec<Action>) {
        let mut changed = self.settings.tick(now);
        if self.busy.deadline().is_some_and(|t| t <= now) {
            self.busy.step(now);
            changed = true;
        }
        let held = self.notices_held();
        changed |= self.notices.tick(now, held);
        if self.toast.as_ref().is_some_and(|t| now >= t.until) {
            self.toast = None;
            changed = true;
        }
        let mut out = Vec::new();
        // the media sources' states followed while their section shows (and the wizard's
        // summary, which says how many there are)
        let open = (self.overlay == Some(Overlay::Settings) && self.settings.on_sources())
            || self
                .wizard
                .as_ref()
                .is_some_and(|w| w.step == crate::wizard::Step::Summary);
        if let Some(r) = self.settings.sources.poll(open, now) {
            out.push(Action::Sources(r));
        }
        out.extend(self.setup_tick(now, &mut changed));
        out.extend(self.backup_tick(now, &mut changed));
        // Radarr's and Sonarr's states the same, while Requests shows
        let open = self.overlay == Some(Overlay::Settings) && self.settings.on_requests();
        let setup = crate::requests::setup(&self.settings.snap);
        if self.settings.arr.poll(open, setup, now) {
            out.push(Action::ArrStatus);
        }
        // a pick list's choices, fetched once it opens (and again after a busy core)
        if self.overlay == Some(Overlay::Settings)
            && let Some(arr) = self.settings.pick_poll(now)
        {
            out.push(Action::ArrChoices(arr));
        }
        if let Some(p) = self.playing.as_mut() {
            let (moved, asks) = p.tick(now);
            changed |= moved;
            out.extend(asks.into_iter().map(Action::Playback));
        }
        // the hero follows the tile the focus rests on
        match (self.focused_tile(), self.explore_focused()) {
            (Some((k, id)), _) => {
                let at = self.resting_since(now);
                if now >= at + HERO_FOLLOWS_AFTER
                    && let Some(c) = self.page_mut(k).filter(|c| c.hero != Some(id))
                {
                    c.hero = Some(id);
                    changed = true;
                }
            }
            (None, Some(tmdb)) => {
                let at = self.resting_since(now);
                let half = self.explore.shown_half_mut();
                if now >= at + HERO_FOLLOWS_AFTER && half.hero != Some(tmdb) {
                    half.hero = Some(tmdb);
                    changed = true;
                }
            }
            (None, None) => self.follow = None,
        }
        let rotates = self.hero_rotates();
        let every = self.hero_every;
        if let Some(k) = self.tab.shelf()
            && let Some(c) = self.page_mut(k)
        {
            if !rotates {
                // held (focused, or nothing of the tab shows): the time counts from now on
                c.rot.since = now;
            } else if now >= c.rot.since + every {
                changed |= self.hero_on(k, now);
            }
        }
        // Explore's halves the same, through their Popular; the half not shown (or both,
        // off the tab) held
        let shown = (self.tab == Tab::Explore).then_some(self.explore.half);
        for h in 0..self.explore.halves.len() {
            let since = self.explore.halves[h].rot.since;
            if Some(h) != shown || !rotates {
                self.explore.halves[h].rot.since = now;
            } else if now >= since + self.hero_every {
                changed |= self.explore_hero_on(h, now);
            }
        }
        // the title whose state shows, asked of its instance: the "Not in your library"
        // screen's, a show's whose screen is open, or the one Explore's hero settled on
        self.settle_hero(now);
        self.requests.follow(self.arr_shown());
        let showing = self.request_showing();
        if let Some(t) = self.requests.poll(showing, now) {
            out.push(Action::ArrTitleState(t.0, t.1));
        }
        changed |= self.requests.wait(showing, now);
        out.extend(self.ask_told(now));
        self.explore_focus_valid();
        (changed, out)
    }

    /// When something next runs out (a message, the player's overlay or bar, its next
    /// progress), for the loop's wait.
    pub fn next_deadline(&self, now: Duration) -> Option<Duration> {
        let toast = self.toast.as_ref().map(|t| t.until);
        let notice = self.notices.deadline(self.notices_held());
        let player = self.playing.as_ref().and_then(|p| p.next_deadline(now));
        let shelf = self
            .focused_tile()
            .is_some_and(|(k, id)| self.page(k).is_some_and(|c| c.hero != Some(id)));
        let explore = self
            .explore_focused()
            .is_some_and(|t| self.explore.shown_half().hero != Some(t));
        let follow = (shelf || explore).then(|| match self.follow {
            Some((f, at)) if f == self.focus => at + HERO_FOLLOWS_AFTER,
            _ => now,
        });
        let typed = match self.overlay {
            Some(Overlay::Settings) => self.settings.deadline(),
            Some(Overlay::Power(_)) | None => None,
        };
        let sources = self.settings.sources.deadline();
        let arr = self.settings.arr.deadline();
        let pick = self
            .settings
            .pick_deadline()
            .filter(|_| self.overlay == Some(Overlay::Settings));
        let title = self.requests.deadline().filter(|_| self.request_showing());
        // Explore's hero settling on a title, whose state is asked then
        let settles = self
            .hero_rest
            .filter(|r| !r.settled && self.explore_asked() == Some(r.title))
            .map(|r| r.since + ASKS_AFTER);
        let told = self
            .told_rest
            .filter(|_| !self.details_lacking().is_empty())
            .map(|(_, settled)| settled);
        let wizard = self.wizard.as_ref().and_then(|w| w.deadline(now));
        let wireguard = self
            .settings
            .wireguard
            .deadline()
            .filter(|_| self.wireguard_shows());
        [
            toast,
            notice,
            player,
            self.hero_deadline(),
            follow,
            typed,
            sources,
            arr,
            pick,
            title,
            settles,
            told,
            wizard,
            wireguard,
            self.busy.deadline(),
        ]
        .into_iter()
        .flatten()
        .min()
    }

    fn new_session(&mut self) -> SessionId {
        let session = SessionId(self.next_session);
        self.next_session += 1;
        session
    }

    /// The player of a new session, knowing how far its step keys skip and which language
    /// subtitles would be wanted in.
    fn player(&self, session: SessionId, title: String, now: Duration) -> Player {
        let mut p = Player::open(session, title, now);
        p.steps = crate::player::Steps::of(&self.settings.snap);
        p.online.wanted = crate::player::online::Wanted {
            last: self.subs_language.clone(),
            titles: crate::settings::words::titles_locale(&self.settings.snap),
        };
        p
    }

    /// Opens a file as a new session: the player's overlay shows it opening.
    pub fn open(&mut self, path: PathBuf, title: String, now: Duration) -> Vec<Action> {
        let session = self.new_session();
        self.overlay = None;
        self.play_waits = None;
        self.playing = Some(self.player(session, title, now));
        vec![Action::Playback(PlaybackRequest::Open { session, path })]
    }

    /// Plays a library item as a new session: the core opens its file from where it stopped
    /// (`LibraryRequest::Play`), and plays it.
    pub(crate) fn play_item(&mut self, item: &lib::Item, now: Duration) -> Vec<Action> {
        let mut out = self.play_id(item.id, words::full_title(item), now);
        if let Some(p) = self.playing.as_mut() {
            p.heading = crate::player::Heading::of(item);
        }
        if !crate::player::Heading::wants_more(item) {
            out.retain(|a| !matches!(a, Action::AskItem(_)));
        }
        out
    }

    /// Plays the library item `id`, called `title` while it opens; the item asked of the
    /// library, for what the overlay says of it (its logo, an episode's name).
    fn play_id(&mut self, item: ItemId, title: String, now: Duration) -> Vec<Action> {
        let session = self.new_session();
        self.overlay = None;
        self.play_waits = None;
        let mut p = self.player(session, title, now);
        p.heading.item = Some(item);
        self.playing = Some(p);
        vec![
            Action::Library(LibraryRequest::Play { session, item }),
            Action::Playback(PlaybackRequest::Play { session }),
            Action::AskItem(item),
        ]
    }

    /// Opens the folder browser on `dir`, from `from` (the breadcrumb's first word).
    fn browse(&mut self, from: &str, dir: PathBuf, name: String) -> Vec<Action> {
        let (b, step) = Browser::open(from, dir, name);
        self.browser = Some(b);
        self.browser_step(step, Duration::ZERO)
    }

    /// What a browser's key asked, carried out.
    fn browser_step(&mut self, step: Step, now: Duration) -> Vec<Action> {
        match step {
            Step::Nothing => Vec::new(),
            Step::List(dir) => vec![Action::Browse(dir)],
            Step::Play(e) => self.open(e.path.clone(), title_of(&e), now),
            Step::Close => {
                self.browser = None;
                if std::mem::take(&mut self.settings_behind) && self.playing.is_none() {
                    self.overlay = Some(Overlay::Settings);
                }
                Vec::new()
            }
        }
    }

    /// A listing for the browser came: it fills its folder if that is still open.
    pub fn browser_listed(&mut self, dir: &std::path::Path, listing: Result<Listing, ListError>) {
        if let Some(b) = self.browser.as_mut() {
            b.listed(dir, listing);
        }
    }

    /// The core's answer to a power request: taken (the box goes down: said, and no key
    /// acts any more), or refused (why, for a moment).
    pub fn on_power(&mut self, e: PowerEvent, now: Duration) {
        let item = match e.request() {
            PowerRequest::Reboot => PowerItem::Reboot,
            PowerRequest::ShutDown => PowerItem::ShutDown,
        };
        match e {
            PowerEvent::Accepted { .. } => {
                self.going_down = Some(item);
                self.overlay = None;
                self.toast = None;
            }
            PowerEvent::Refused { refusal, .. } => {
                let what = match item {
                    PowerItem::ShutDown => "shut down",
                    PowerItem::Reboot | PowerItem::UpdateLibrary => "reboot",
                };
                let text = match refusal {
                    PowerRefusal::Backlog => "Tern is busy: try again in a moment".to_string(),
                    PowerRefusal::Busy => "A reboot or shutdown is already on its way".to_string(),
                    PowerRefusal::Unavailable { .. } => format!("Tern can't {what} this box"),
                    PowerRefusal::Failed { .. } => {
                        format!("The box didn't {what}: try again")
                    }
                };
                self.toast(&text, now);
            }
        }
    }

    /// A key pressed (or repeated: `repeat`); what to ask of the front. A hero that comes
    /// into view (another tab, Explore's other half) stays its interval from now.
    pub fn key(&mut self, key: Key, repeat: bool, now: Duration) -> Vec<Action> {
        let was = (self.tab, self.explore.half);
        let waited = self.play_waits.as_ref().map(|w| (w.show, self.place()));
        // on a list's scroll bar the key is the bar's (`home/bars.rs`)
        let mut out = if self.bar_key(key, repeat, now) {
            Vec::new()
        } else {
            self.key_on(key, repeat, now)
        };
        // a Play waiting for its series is let go by any other key that acts
        if let Some((show, place)) = waited
            && self.play_waits.as_ref().is_some_and(|w| w.show == show)
            && (!out.is_empty() || self.place() != place)
        {
            self.play_waits = None;
            // its answer is nobody's, unless a screen of the series asked too
            if self.show_open().is_none() && !out.contains(&Action::CloseEpisodes) {
                out.insert(0, Action::CloseEpisodes);
            }
        }
        self.settle_lists();
        if (self.tab, self.explore.half) != was {
            if let Some(c) = self.shown_mut() {
                c.rot.since = now;
            }
            if self.tab == Tab::Explore {
                self.explore.shown_half_mut().rot.since = now;
            }
        }
        out
    }

    /// Where the user is, as far as a Play can wait there: on a shelf or on a series' screen.
    fn place(&self) -> impl PartialEq + use<> {
        let page =
            |d: &crate::detail::DetailView| (d.button, d.open, d.menu.is_some(), d.art.is_some());
        (
            (self.tab, self.focus, self.shown().and_then(|c| c.hero)),
            (self.covered(), self.detail.as_ref().map(page)),
        )
    }

    fn key_on(&mut self, key: Key, repeat: bool, now: Duration) -> Vec<Action> {
        if self.going_down.is_some() {
            return Vec::new();
        }
        // the wizard's own steps take every key (its parts on the TV are Settings')
        if self.wizard.as_ref().is_some_and(|w| !w.on_tv()) {
            return self.key_wizard(key, repeat, now);
        }
        if let Some(p) = self.playing.as_mut() {
            let out = p.key(key, repeat, now);
            return self.player_out(out, now);
        }
        // a film's versions, unfolded from its Play: only they take the keys
        if let Some(p) = self.versions.as_mut() {
            return match p.key(key, repeat) {
                crate::versions::Picked::Stay => Vec::new(),
                crate::versions::Picked::Close => {
                    self.versions = None;
                    Vec::new()
                }
                crate::versions::Picked::Play(item) => {
                    self.versions = None;
                    self.play_item(&item, now)
                }
            };
        }
        if let Some(b) = self.browser.as_mut() {
            let step = b.key(key, repeat);
            return self.browser_step(step, now);
        }
        if self.detail.is_some() {
            let waits = self.page_waits();
            let step = match self.detail.as_mut() {
                Some(v) => {
                    v.waits = waits;
                    if waits && v.button == crate::detail::Button::Play {
                        v.button = crate::detail::Button::Options;
                    }
                    v.key(key, repeat)
                }
                None => return Vec::new(),
            };
            return self.detail_step(step, now);
        }
        if self.requests.pick.is_some() && self.arr_shown().is_some() {
            // a show's seasons to request, over its screen
            if repeat && !matches!(key, Key::Up | Key::Down) {
                return Vec::new();
            }
            return match self.requests.pick_key(key) {
                Some((tmdb, seasons)) => {
                    // Request more goes until the answer
                    self.explore_focus_valid();
                    vec![Action::RequestSeasons(tmdb, seasons)]
                }
                None => Vec::new(),
            };
        }
        if let Some(d) = &self.explore_detail {
            // Back, and OK on Request (or Request more): the title isn't the library's,
            // nothing plays
            let (kind, tmdb) = (d.item.kind, d.item.tmdb_id);
            if repeat {
                return Vec::new();
            }
            let (open, on_details, from_hero) = (d.open, d.on_details, d.from_hero);
            match Cmd::of(key) {
                // back from the details to the title's hero, when the screen began as it
                Cmd::Back if open && !from_hero => {
                    if let Some(d) = self.explore_detail.as_mut() {
                        d.open = false;
                    }
                    return Vec::new();
                }
                Cmd::Back => {
                    // (Explore's hero, the same title's, goes on with its state)
                    self.explore_detail = None;
                    self.requests.pick = None;
                    return Vec::new();
                }
                Cmd::Left | Cmd::Right => {
                    if let Some(d) = self.explore_detail.as_mut() {
                        d.on_details = Cmd::of(key) == Cmd::Right;
                    }
                    return Vec::new();
                }
                Cmd::Ok if on_details && !open => {
                    if let Some(d) = self.explore_detail.as_mut() {
                        d.open = true;
                    }
                    return Vec::new();
                }
                Cmd::Ok if on_details => {
                    self.toast("A title not in your library has no options", now);
                    return Vec::new();
                }
                Cmd::Ok => {}
                Cmd::Up
                | Cmd::Down
                | Cmd::Play
                | Cmd::PlayPause
                | Cmd::Pause
                | Cmd::Stop
                | Cmd::Forward
                | Cmd::Rewind
                | Cmd::Other => return Vec::new(),
            }
            return self.ask_title(kind, tmdb, true);
        }
        if let Some(v) = self.show.as_mut() {
            let offered = show_tmdb(v).is_some_and(|t| self.requests.more(Kind::Shows, t));
            v.more_offered = offered;
            let step = v.key(key, repeat);
            return self.show_step(step, now);
        }
        if let Some(a) = self.all.as_mut() {
            let step = a.key(key, repeat);
            return self.all_step(step, now);
        }
        // a digit types itself while the keyboard is open
        if let (Some(Overlay::Settings), Key::Number(d), true) =
            (self.overlay, key, self.settings.typing().is_some())
        {
            let live = self.frost_now();
            let ch = char::from(b'0' + d.get());
            self.settings.key_at(Nav::Char(ch), live, now);
            return Vec::new();
        }
        // and on the Search tab, wherever its focus is
        if let (None, Focus::Search, Key::Number(d), false) =
            (self.overlay, self.focus, key, repeat)
        {
            let step = self.search.char(char::from(b'0' + d.get()), now);
            return self.search_step(step);
        }
        let cmd = Cmd::of(key);
        // keys that act once: never on a held key's repeats
        if repeat && !cmd.repeats() {
            return Vec::new();
        }
        match self.overlay {
            Some(Overlay::Power(item)) => return self.key_power(cmd, item, now),
            Some(Overlay::Settings) => return self.key_settings(cmd, now),
            None => {}
        }
        match self.focus {
            Focus::Bar(item) => self.key_bar(cmd, item),
            Focus::Hero(b) => self.key_hero(cmd, b, now),
            Focus::Row { row, col } => self.key_row(cmd, row, col, now),
            Focus::Window => self.key_window(cmd),
            Focus::Explore(at) => self.key_explore(cmd, at, now),
            Focus::Search => self.key_search(cmd, now),
        }
    }

    /// The Search tab's keys: the keyboard's and the results' (`crate::search`).
    fn key_search(&mut self, cmd: Cmd, now: Duration) -> Vec<Action> {
        let (press, play) = match cmd {
            Cmd::Up => (Press::Up, false),
            Cmd::Down => (Press::Down, false),
            Cmd::Left => (Press::Left, false),
            Cmd::Right => (Press::Right, false),
            Cmd::Ok => (Press::Ok, false),
            Cmd::Back => (Press::Back, false),
            // Play on a result plays it (one the library has); on the keyboard nothing
            Cmd::Play | Cmd::PlayPause => match self.search.at {
                crate::search::At::Result(_) => (Press::Ok, true),
                crate::search::At::Keys => return Vec::new(),
            },
            Cmd::Pause | Cmd::Stop | Cmd::Forward | Cmd::Rewind | Cmd::Other => {
                return Vec::new();
            }
        };
        let step = self.search.press(press, play, now);
        match step {
            crate::search::Step::Open(e) => self.open_result(e, now),
            crate::search::Step::Play(SearchEntry::Local(item)) => {
                if self.says_waits(&item, now) {
                    return Vec::new();
                }
                self.play_item(&item, now)
            }
            crate::search::Step::Play(SearchEntry::Remote(t)) => {
                self.toast(&format!("{} isn't in your library", t.title), now);
                Vec::new()
            }
            crate::search::Step::Nothing
            | crate::search::Step::Ask(_)
            | crate::search::Step::Up
            | crate::search::Step::Leave => self.search_step(step),
        }
    }

    /// What the Search tab asked that isn't a result's: a search, the bar, leaving.
    fn search_step(&mut self, step: crate::search::Step) -> Vec<Action> {
        use crate::search::Step as S;
        match step {
            S::Nothing | S::Open(_) | S::Play(_) => Vec::new(),
            S::Ask(query) => vec![Action::Search(query)],
            S::Up => {
                self.focus_bar();
                Vec::new()
            }
            S::Leave => self.leave_search(),
        }
    }

    /// Back from the Search tab: the tab shown before it, the query cleared (an answer on
    /// its way dropped).
    fn leave_search(&mut self) -> Vec<Action> {
        let mut out = self.drop_search();
        let to = match self.search_from {
            Tab::Search | Tab::Collection => Tab::Movies,
            t @ (Tab::Movies | Tab::Tv | Tab::Explore) => t,
        };
        self.tab = to;
        self.focus = Focus::Bar(to.item());
        if to == Tab::Explore {
            out.extend(self.ask_explore());
        }
        out
    }

    /// The Search tab left: its query cleared and, if there was one, an empty search sent
    /// so the core sends nothing more of it to TMDB (an answer on its way dropped).
    fn drop_search(&mut self) -> Vec<Action> {
        let had = !self.search.text().is_empty();
        self.search.clear();
        if had {
            vec![Action::Search(None)]
        } else {
            Vec::new()
        }
    }

    /// A search result chosen: its screen, never playing it. The library's film its own
    /// screen, its show its seasons and episodes; TMDB's title its "Not in your library"
    /// screen, its fuller details asked.
    fn open_result(&mut self, e: SearchEntry, now: Duration) -> Vec<Action> {
        match e {
            SearchEntry::Local(item) if item.kind() == lib::ItemKind::Show => {
                self.open_episodes(&item, now)
            }
            SearchEntry::Local(item) => self.open_details(&item, now),
            SearchEntry::Remote(t) => self.open_title(crate::search::as_explore(&t)),
        }
    }

    /// The screen of a title not in the library opened, its fuller details asked unless they
    /// are here or on their way already (the hero's).
    fn open_title(&mut self, e: lib::ExploreItem) -> Vec<Action> {
        let (kind, tmdb) = (e.kind, e.tmdb_id);
        let mut d = ExploreDetail::open(e);
        d.details = self.explore.told.of(kind, tmdb).cloned().map(Box::new);
        self.explore_detail = Some(d);
        self.requests.open(kind, tmdb);
        if self.explore.told.ask((kind, tmdb)) {
            vec![Action::AskExploreDetails(kind, tmdb)]
        } else {
            Vec::new()
        }
    }

    /// The last search's answer (`crate::library` keeps only it): whether what shows changed.
    pub fn search_answered(&mut self, results: Result<SearchResults, LibraryError>) -> bool {
        self.search.answered(results)
    }

    fn key_settings(&mut self, cmd: Cmd, now: Duration) -> Vec<Action> {
        let nav = match cmd {
            Cmd::Up => Nav::Up,
            Cmd::Down => Nav::Down,
            Cmd::Left => Nav::Left,
            Cmd::Right => Nav::Right,
            Cmd::Ok => Nav::Ok,
            Cmd::Back => Nav::Back,
            Cmd::PlayPause
            | Cmd::Play
            | Cmd::Pause
            | Cmd::Stop
            | Cmd::Forward
            | Cmd::Rewind
            | Cmd::Other => return Vec::new(),
        };
        let live = self.frost_now();
        let out = self.settings.key_at(nav, live, now);
        if let Some(t) = &out.toast {
            self.toast(t, now);
        }
        if self.settings.scope.is_some() && (out.leave || out.next) {
            // a wizard's part on the TV: Back is a step back, Skip or Next a step on
            return self.wizard_moved(out.next);
        }
        if out.leave {
            self.settings.closed();
            self.overlay = None;
            self.focus = Focus::Bar(Item::Settings);
        }
        if out.wizard {
            // (`setup.done` stays as it is: left early, it doesn't come back at the next start)
            self.open_wizard(true);
            return Vec::new();
        }
        if let Some(ask) = out.setup {
            return vec![self.ssh_ask(ask)];
        }
        if let Some(ask) = out.wireguard {
            return self.wireguard_ask(ask);
        }
        if let Some(name) = out.browse {
            // the source's folder, Settings behind it until the browser closes
            self.overlay = None;
            self.settings_behind = true;
            let dir = name.folder();
            return self.browse("Settings", dir, name.as_str().to_string());
        }
        if let Some(r) = out.sources {
            return vec![Action::Sources(r)];
        }
        if out.reset_artwork {
            return vec![Action::Library(LibraryRequest::ResetArtwork)];
        }
        if let Some(r) = out.store {
            return vec![Action::Library(r)];
        }
        if let Some(r) = out.backup {
            return vec![Action::Backup(r)];
        }
        if let Some((arr, ask)) = out.hook {
            return vec![Action::Hook(arr, ask)];
        }
        match out.ask {
            Some(Ask::Frost(p)) => {
                // drawn at once; the core keeps it (`crate::front`)
                self.frost_percent = p;
                vec![Action::Frost(p)]
            }
            Some(ask) => vec![Action::Setting(ask)],
            None => Vec::new(),
        }
    }

    /// What a key in the full list asked, carried out.
    fn all_step(&mut self, step: crate::all::Step, now: Duration) -> Vec<Action> {
        use crate::all::Step as S;
        match step {
            S::Nothing => Vec::new(),
            S::Ask(kind, sort) => {
                let changed = self.all_sort[shelf_of(kind)] != sort;
                self.all_sort[shelf_of(kind)] = sort;
                let mut out = vec![Action::AskAll { kind, sort }];
                if changed {
                    out.push(self.remember_order(kind));
                }
                out
            }
            S::Turned(kind) => {
                if let Some(v) = &self.all {
                    self.all_reversed[shelf_of(kind)] = v.order().reversed;
                }
                vec![self.remember_order(kind)]
            }
            S::Play(item) => self.open_item(&item, false, now),
            S::Open(item) => match ShowView::open(item) {
                Some((v, step)) => {
                    self.show = Some(v);
                    self.show_step(step, now)
                }
                None => Vec::new(),
            },
            S::Close => {
                self.all = None;
                self.show = None;
                vec![Action::CloseAll]
            }
        }
    }

    /// What a key in a show's episodes asked, carried out.
    fn show_step(&mut self, step: crate::show::Step, now: Duration) -> Vec<Action> {
        use crate::show::Step as S;
        match step {
            S::Nothing => Vec::new(),
            S::Ask(show) => vec![Action::AskEpisodes(show)],
            S::Play(item) => self.play_item(&item, now),
            S::SetWatched(items, watched) => items
                .into_iter()
                .map(|item| Action::Library(LibraryRequest::SetWatched { item, watched }))
                .collect(),
            S::SetSeasonWatched {
                show,
                season,
                watched,
            } => vec![Action::Library(LibraryRequest::SetSeasonWatched {
                show,
                season,
                watched,
            })],
            S::RemoveSeason { show, season, what } => {
                // asked, not done: a refusal is said when the core answers one
                let text =
                    format!("Removing {what} from the library; the next update finds it again");
                self.toast(&text, now);
                self.removing = Some((Removal::Season { show, season }, what));
                vec![Action::Library(LibraryRequest::RemoveSeason {
                    show,
                    season,
                })]
            }
            S::ClearResume(item) => vec![Action::Library(LibraryRequest::ClearResume { item })],
            S::Remove { items, what, whole } => {
                // asked, not done: a refusal is said when the core answers one; the core
                // carries them out in the order sent
                let text =
                    format!("Removing {what} from the library; the next update finds it again");
                self.toast(&text, now);
                let mut out: Vec<Action> = items
                    .iter()
                    .map(|&item| Action::Library(LibraryRequest::Remove { item }))
                    .collect();
                self.removing = Some((Removal::Items(items), what));
                if whole {
                    self.show = None;
                    // nor its own screen, which its episodes were opened from
                    self.page = None;
                    out.push(Action::CloseEpisodes);
                }
                out
            }
            S::AskArtwork(item) => vec![Action::Library(LibraryRequest::Artwork { item })],
            S::SetArtwork {
                item,
                poster,
                backdrop,
            } => vec![Action::Library(LibraryRequest::SetArtwork {
                item,
                poster,
                backdrop,
            })],
            S::Say(text) => {
                self.toast(text, now);
                Vec::new()
            }
            S::RequestMore => {
                if let Some(t) = self.show.as_ref().and_then(show_tmdb) {
                    self.requests.open_pick(Kind::Shows, t, true);
                }
                Vec::new()
            }
            S::Close => {
                let shown = self.show.take();
                self.requests.close();
                // the series' own screen again, which goes on following its episodes
                if let Some(mut d) = self.page.take() {
                    d.series = shown.map(Box::new);
                    d.series_follows();
                    self.detail = Some(*d);
                    return Vec::new();
                }
                vec![Action::CloseEpisodes]
            }
        }
    }

    /// A show's own item, its seasons and episodes came: kept if that show is open, and its
    /// own item played if its Play waits for it ([`Home::play_show`]; a failed answer says
    /// so). Whether what shows changed, and what to ask.
    pub fn episodes_answered(
        &mut self,
        show: lib::ShowId,
        episodes: Result<Box<lib::ShowEpisodes>, LibraryError>,
        now: Duration,
    ) -> (bool, Vec<Action>) {
        let waits = self.play_waits.take_if(|w| w.show == show);
        let own = waits.map(|w| (w.title, episodes.as_ref().map(|e| e.item.clone())));
        let own = own.map(|(title, item)| (title, item.map_err(|e| *e)));
        let ours = match self.detail.as_mut() {
            Some(d) => d.episodes_answered(show, episodes),
            None => self
                .show
                .as_mut()
                .is_some_and(|v| v.answered(show, episodes)),
        };
        match own {
            None => (ours, Vec::new()),
            Some((_, Ok(own))) => {
                let at = if self.detail.is_some() {
                    PickerAt::Detail
                } else {
                    PickerAt::Hero
                };
                // (Continue's, should the series be in it by now)
                let item = self.play_of(&own).1.clone();
                (true, self.play_film(&item, at, now))
            }
            Some((title, Err(e))) => {
                let text = format!("Couldn't play {title}: {}", words::refusal(e));
                self.toast(&text, now);
                (true, Vec::new())
            }
        }
    }

    /// The show open, if one is: its episodes, or its own screen.
    pub fn show_open(&self) -> Option<lib::ShowId> {
        let page = self.detail.as_ref().and_then(|d| d.series.as_deref());
        self.show.as_ref().or(page).map(|v| v.show)
    }

    /// Whether the series whose own screen is open waits for its next episode.
    pub fn page_waits(&self) -> bool {
        self.detail
            .as_ref()
            .is_some_and(|d| d.series.is_some() && self.awaited(&d.item).is_some())
    }

    /// The key of the core's memory of a shelf's order.
    pub fn order_key(kind: Kind) -> &'static str {
        match kind {
            Kind::Films => "ui.sort.films",
            Kind::Shows => "ui.sort.shows",
        }
    }

    /// Asks the core to keep a shelf's order as it is now.
    fn remember_order(&self, kind: Kind) -> Action {
        let k = shelf_of(kind);
        let order = crate::all::Order {
            sort: crate::all::sort_index(self.all_sort[k]),
            reversed: self.all_reversed[k],
        };
        Action::Setting(crate::settings::Ask::Set {
            key: Home::order_key(kind).into(),
            value: tern_api::settings::Value::Number(order.pack()),
        })
    }

    /// The shelves' orders as the core remembers them (at the start; a core without the
    /// memory leaves Title, as it comes).
    pub fn take_orders(&mut self, settings: &Snapshot) {
        for kind in crate::library::KINDS {
            if let Some(s) = settings.get(Home::order_key(kind))
                && let tern_api::settings::Value::Number(n) = s.value
            {
                let o = crate::all::Order::unpack(n);
                let k = shelf_of(kind);
                self.all_sort[k] = crate::all::SORTS[o.sort];
                self.all_reversed[k] = o.reversed;
            }
        }
    }

    /// Opens a shelf's full list, in the order it was last shown in.
    fn open_all(&mut self, kind: Kind) -> Vec<Action> {
        let k = shelf_of(kind);
        let (v, step) = AllView::open_as(kind, self.all_sort[k], self.all_reversed[k]);
        self.all = Some(v);
        self.focus = Focus::Bar(self.tab.item());
        self.all_step(step, Duration::ZERO)
    }

    fn key_power(&mut self, cmd: Cmd, item: PowerItem, now: Duration) -> Vec<Action> {
        let enabled: Vec<PowerItem> = PowerItem::ALL.into_iter().filter(|i| i.enabled()).collect();
        let at = enabled.iter().position(|i| *i == item).unwrap_or(0);
        match cmd {
            Cmd::Up => match at.checked_sub(1).and_then(|i| enabled.get(i)) {
                Some(prev) => self.overlay = Some(Overlay::Power(*prev)),
                None => self.close_power(),
            },
            Cmd::Down => {
                if let Some(next) = enabled.get(at + 1) {
                    self.overlay = Some(Overlay::Power(*next));
                }
            }
            Cmd::Back | Cmd::Left | Cmd::Right => self.close_power(),
            Cmd::Ok => {
                self.close_power();
                if item == PowerItem::UpdateLibrary {
                    self.scan_asked = true;
                    self.toast(item.going(), now);
                }
                return vec![item.action()];
            }
            Cmd::PlayPause
            | Cmd::Play
            | Cmd::Pause
            | Cmd::Stop
            | Cmd::Forward
            | Cmd::Rewind
            | Cmd::Other => {}
        }
        Vec::new()
    }

    fn close_power(&mut self) {
        self.overlay = None;
        self.focus = Focus::Bar(Item::Power);
    }

    fn key_bar(&mut self, cmd: Cmd, item: Item) -> Vec<Action> {
        let i = item.index();
        match cmd {
            Cmd::Left | Cmd::Right => {
                let next = if cmd == Cmd::Left {
                    i.checked_sub(1)
                } else {
                    Some(i + 1)
                };
                if let Some(next) = next.and_then(|n| Item::ALL.get(n).copied()) {
                    self.focus = Focus::Bar(next);
                    if let Some(tab) = next.tab() {
                        let came = tab != self.tab && tab == Tab::Explore;
                        let mut out = Vec::new();
                        if tab == Tab::Search && self.tab != Tab::Search {
                            self.search_from = self.tab;
                        } else if self.tab == Tab::Search && tab != Tab::Search {
                            // another tab: the search left, its query dropped
                            out = self.drop_search();
                        }
                        self.tab = tab;
                        if came {
                            self.explore.told.try_again();
                            out.extend(self.ask_explore());
                        }
                        return out;
                    }
                }
            }
            Cmd::Down => self.enter_content(),
            Cmd::Ok => match item {
                Item::Power => {
                    self.overlay = PowerItem::ALL
                        .into_iter()
                        .find(|i| i.enabled())
                        .map(Overlay::Power);
                }
                Item::Settings => {
                    self.settings.open();
                    self.overlay = Some(Overlay::Settings);
                }
                Item::Search => self.enter_content(),
                Item::Movies => return self.open_all(Kind::Films),
                Item::Tv => return self.open_all(Kind::Shows),
                Item::Explore => self.enter_content(),
            },
            Cmd::Back if self.tab == Tab::Search => return self.leave_search(),
            Cmd::Back => {
                self.focus = Focus::Bar(Item::Movies);
                self.tab = Tab::Movies;
            }
            Cmd::Up
            | Cmd::PlayPause
            | Cmd::Play
            | Cmd::Pause
            | Cmd::Stop
            | Cmd::Forward
            | Cmd::Rewind
            | Cmd::Other => {}
        }
        Vec::new()
    }

    /// Down from the quad-bar: where the focus was in the tab's content, else its hero, else
    /// its first row; on Explore its switch.
    fn enter_content(&mut self) {
        if self.tab == Tab::Explore {
            // the switch, just under the quad-bar
            self.set_content_focus(Focus::Explore(ExploreAt::Switch));
            return;
        }
        if self.tab == Tab::Search {
            // the keyboard, or the result the focus was on
            self.focus = Focus::Search;
            return;
        }
        let Some(k) = self.tab.shelf() else {
            return;
        };
        let remembered = self.last_content.get(k).copied().flatten();
        let remembered = remembered.filter(|f| self.focus_valid(*f));
        let first_row = self
            .shown()
            .and_then(|c| c.rows.first())
            .map(|r| Focus::Row { row: 0, col: r.col });
        let target = remembered
            .or_else(|| self.has_hero().then(|| Focus::Hero(self.hero_first())))
            .or(first_row);
        if let Some(f) = target {
            self.set_content_focus(f);
        }
    }

    fn set_content_focus(&mut self, f: Focus) {
        self.focus = f;
        if let Some(last) = self.tab.shelf().and_then(|k| self.last_content.get_mut(k)) {
            *last = Some(f);
        }
        if self.tab == Tab::Explore {
            if let Focus::Explore(ExploreAt::Tile { row, col }) = f
                && let Some(r) = self.explore.shown_half_mut().rows.get_mut(row)
            {
                r.show(col);
            }
            // the half's own focus (the switch is both halves')
            if f != Focus::Explore(ExploreAt::Switch) {
                self.explore.shown_half_mut().last = Some(f);
            }
        }
        if let Focus::Row { row, col } = f
            && let Some(r) = self.shown_mut().and_then(|c| c.rows.get_mut(row))
        {
            r.col = col;
            r.show(col);
        }
    }

    /// The focus to the bar (a collection's view has none: it stays where it is).
    fn focus_bar(&mut self) {
        if self.tab != Tab::Collection {
            self.focus = Focus::Bar(self.tab.item());
        }
    }

    /// The focus to the first row, on the tile it was left on.
    fn focus_first_row(&mut self) {
        let col = self.shown().and_then(|c| c.rows.first()).map(|r| r.col);
        if let Some(col) = col {
            self.set_content_focus(Focus::Row { row: 0, col });
        }
    }

    /// The button of a title's cluster that has the focus: the hero's of the tab shown, or
    /// the title's screen's over it (its Options where the hero's Details is, an Explore
    /// title's Request more while it has one); none while none has, or a menu is open over
    /// them.
    pub fn lit_button(&self) -> Option<HeroButton> {
        if let Some(d) = &self.detail {
            return d.menu.is_none().then_some(match d.button {
                crate::detail::Button::Play if self.page_waits() => HeroButton::Details,
                crate::detail::Button::Play => HeroButton::Play,
                crate::detail::Button::Options => HeroButton::Details,
                // the third bubble's light, a series' screen's
                crate::detail::Button::Episodes => HeroButton::More,
            });
        }
        if let Some(e) = &self.explore_detail {
            return Some(if e.on_details {
                HeroButton::Details
            } else if self.requests.more(e.item.kind, e.item.tmdb_id) {
                HeroButton::More
            } else {
                HeroButton::Play
            });
        }
        match self.focus {
            Focus::Hero(b) => Some(b),
            Focus::Bar(_)
            | Focus::Row { .. }
            | Focus::Window
            | Focus::Explore(_)
            | Focus::Search => None,
        }
    }

    /// Whether the hero shown has the button `b` for the focus: Play unless its series waits
    /// for its next episode; Request more only for a show of Explore's with seasons not all
    /// there.
    fn hero_has(&self, b: HeroButton) -> bool {
        match b {
            HeroButton::Play => !self.hero_waits(),
            HeroButton::Details => true,
            HeroButton::More => self
                .explore_asked()
                .is_some_and(|(kind, tmdb)| self.requests.more(kind, tmdb)),
        }
    }

    fn key_hero(&mut self, cmd: Cmd, b: HeroButton, now: Duration) -> Vec<Action> {
        match cmd {
            // Left from the first steps back through the heroes shown, Right from Details on
            Cmd::Left if b == self.hero_first() => {
                let moved = if self.tab == Tab::Explore {
                    self.explore_hero_back(self.explore.half, now)
                } else {
                    self.tab.shelf().is_some_and(|k| self.hero_back(k, now))
                };
                if moved {
                    // that one's first (its Play may have nothing to play, or this one's had)
                    self.set_content_focus(Focus::Hero(self.hero_first()));
                }
            }
            Cmd::Right if b == HeroButton::Details => {
                if self.tab == Tab::Explore {
                    self.explore_hero_on(self.explore.half, now);
                } else if let Some(k) = self.tab.shelf() {
                    self.hero_on(k, now);
                }
            }
            Cmd::Left | Cmd::Right => {
                let to = match b {
                    HeroButton::More if cmd == Cmd::Left => HeroButton::Play,
                    HeroButton::More => HeroButton::Details,
                    HeroButton::Play | HeroButton::Details if self.hero_has(HeroButton::More) => {
                        HeroButton::More
                    }
                    HeroButton::Play => HeroButton::Details,
                    HeroButton::Details => HeroButton::Play,
                };
                self.set_content_focus(Focus::Hero(to));
            }
            // Explore's switch lies between its hero and the bar
            Cmd::Up if self.tab == Tab::Explore => self.set_explore_focus(ExploreAt::Switch),
            // with no bar to step out to, back to the film the hero came from
            Cmd::Back if self.tab == Tab::Collection => self.focus_first_row(),
            Cmd::Up | Cmd::Back => self.focus_bar(),
            Cmd::Down if self.tab == Tab::Explore => {
                let at = self
                    .explore_tile(explore::POPULAR)
                    .unwrap_or(ExploreAt::Window);
                self.set_explore_focus(at);
            }
            Cmd::Down => self.focus_first_row(),
            Cmd::Ok if b == HeroButton::Details => {
                // the hero's own screen, in progress or not, its cluster held as it comes
                let out = if self.tab == Tab::Explore {
                    match self.explore.hero_item().cloned() {
                        Some(e) => self.open_explore(e, Open::Details, now),
                        None => return Vec::new(),
                    }
                } else {
                    match self.hero().cloned() {
                        Some(i) => self.open_details(&i, now),
                        None => return Vec::new(),
                    }
                };
                self.opened_from_hero();
                return out;
            }
            // a title not in the library: Request, or Request more
            Cmd::Ok if self.explore_asked().is_some() => {
                if let Some((kind, tmdb)) = self.explore_asked() {
                    // what OK asks for is the hero's now, however short it has shown
                    if let Some(r) = self.hero_rest.as_mut() {
                        r.settled = true;
                    }
                    return self.ask_title(kind, tmdb, b == HeroButton::More);
                }
            }
            Cmd::Ok | Cmd::Play | Cmd::PlayPause => {
                if self.tab == Tab::Explore {
                    if let Some(e) = self.explore.hero_item().cloned() {
                        return self.play_explore(&e, now);
                    }
                } else if let Some((_, i)) = self.hero_play() {
                    let i = i.clone();
                    return match self.whole_series(&i) {
                        Some(show) => self.play_show(show, &i),
                        None => self.play_film(&i, PickerAt::Hero, now),
                    };
                }
            }
            Cmd::Pause | Cmd::Stop | Cmd::Forward | Cmd::Rewind | Cmd::Other => {}
        }
        Vec::new()
    }

    fn key_row(&mut self, cmd: Cmd, row: usize, col: usize, now: Duration) -> Vec<Action> {
        let Some(rows) = self.shown().map(|c| c.rows.clone()) else {
            return Vec::new();
        };
        let Some(r) = rows.get(row) else {
            return Vec::new();
        };
        let into = |to: &Row| to.landing(r, col);
        match cmd {
            Cmd::Left => {
                if col > 0 {
                    self.set_content_focus(Focus::Row { row, col: col - 1 });
                }
            }
            Cmd::Right => {
                if col + 1 < r.items.len() {
                    self.set_content_focus(Focus::Row { row, col: col + 1 });
                }
            }
            // from "Top rated" its chooser, at its title
            Cmd::Up if is_top(r.which) => self.set_content_focus(Focus::Window),
            Cmd::Up => match row
                .checked_sub(1)
                .and_then(|up| rows.get(up).map(|to| (up, to)))
            {
                Some((up, to)) => self.set_content_focus(Focus::Row {
                    row: up,
                    col: into(to),
                }),
                None if self.has_hero() => {
                    self.set_content_focus(Focus::Hero(self.hero_first()));
                }
                None => self.focus_bar(),
            },
            Cmd::Down => match rows.get(row + 1) {
                // nothing in "Top rated"'s window: its chooser
                Some(to) if to.items.is_empty() => self.set_content_focus(Focus::Window),
                Some(to) => self.set_content_focus(Focus::Row {
                    row: row + 1,
                    col: into(to),
                }),
                None => {}
            },
            // from the row's own items, Back returns to what is in progress
            Cmd::Back if r.lead > 0 && col >= r.lead => {
                self.set_content_focus(Focus::Row { row, col: 0 });
            }
            Cmd::Back if self.tab == Tab::Collection => self.close_collection(),
            Cmd::Back => self.focus_bar(),
            Cmd::Ok | Cmd::Play | Cmd::PlayPause => {
                if let Some(i) = r.items.get(col) {
                    let films = self.shown().is_some_and(|c| c.kind == Kind::Films);
                    // the hero already the title's (it follows the tile the focus rests on)
                    let shown = self.shown().and_then(|c| c.hero) == Some(i.id);
                    // OK on a series of any of TV's rows: its hero, as a film's from Movies'
                    // Continue and Recently added (the user, 2026-12-30); Play plays
                    let series = !films && cmd == Cmd::Ok && i.show.is_some();
                    let out = if series {
                        self.open_series_hero(i, now)
                    } else if let Some(show) = self.whole_series(i) {
                        self.play_show(show, i)
                    } else {
                        self.open_item(i, cmd != Cmd::Ok, now)
                    };
                    // the page's hero comes down to its place, the rows go down out of the
                    // frame (the user, 2026-12-19), a film's of a collection's view as one's of
                    // Movies' first row (the user, 2026-12-30); a title chosen before the hero
                    // has followed it cross-fades, and so does a collection's view as it opens
                    // (the user, 2026-12-28)
                    let first = films && r.which == lib::Row::RecentlyAdded;
                    if (series || first)
                        && shown
                        && let Some(d) = self.detail.as_mut()
                    {
                        d.slides = true;
                    }
                    return out;
                }
            }
            Cmd::Pause | Cmd::Stop | Cmd::Forward | Cmd::Rewind | Cmd::Other => {}
        }
        Vec::new()
    }

    /// The shelf shown's "Top rated" row: its place among the rows.
    pub fn top_row(&self) -> Option<usize> {
        self.tab.shelf()?;
        self.shown()?.rows.iter().position(|r| is_top(r.which))
    }

    /// The keys on "Top rated"'s window chooser (as Explore's): Left and Right change the
    /// window at once (its row asked), Down to its titles, Up to the row above (else the
    /// hero, else the bar), Back to the bar.
    fn key_window(&mut self, cmd: Cmd) -> Vec<Action> {
        let (Some(k), Some(t)) = (self.tab.shelf(), self.top_row()) else {
            return Vec::new();
        };
        let rows = &self.content[k].rows;
        match cmd {
            Cmd::Left | Cmd::Right => {
                let all = lib::Window::ALL;
                let at = explore::window_index(self.top[k]);
                let to = if cmd == Cmd::Left {
                    at.checked_sub(1)
                } else {
                    Some(at + 1).filter(|i| *i < all.len())
                };
                if let Some(w) = to.map(|i| all[i]) {
                    return self.set_top(k, w);
                }
            }
            Cmd::Down => {
                let r = &rows[t];
                if !r.items.is_empty() {
                    let col = r.col.min(r.items.len() - 1);
                    self.set_content_focus(Focus::Row { row: t, col });
                }
            }
            Cmd::Up => match t.checked_sub(1) {
                Some(up) => {
                    let col = rows[up].col.min(rows[up].items.len().saturating_sub(1));
                    self.set_content_focus(Focus::Row { row: up, col });
                }
                None if self.has_hero() => {
                    self.set_content_focus(Focus::Hero(self.hero_first()));
                }
                None => self.focus_bar(),
            },
            Cmd::Back => self.focus_bar(),
            Cmd::Ok
            | Cmd::PlayPause
            | Cmd::Play
            | Cmd::Pause
            | Cmd::Stop
            | Cmd::Forward
            | Cmd::Rewind
            | Cmd::Other => {}
        }
        Vec::new()
    }

    /// Shelf `k`'s "Top rated" in the window `w`: its row asked; what it showed stays until
    /// the answer comes, from its start.
    fn set_top(&mut self, k: usize, w: lib::Window) -> Vec<Action> {
        if self.top[k] == w {
            return Vec::new();
        }
        self.top[k] = w;
        self.make_rows(k);
        vec![Action::AskTop(self.content[k].kind, w)]
    }

    /// The Explore lists shown, asked (the core answers at once from what it keeps, and
    /// fetches again what is old).
    fn ask_explore(&self) -> Vec<Action> {
        self.explore
            .shown()
            .into_iter()
            .map(Action::AskExplore)
            .collect()
    }

    fn set_explore_focus(&mut self, at: ExploreAt) {
        self.set_content_focus(Focus::Explore(at));
    }

    /// The focus on a row of Explore's half shown, where it was in it; none while it has no
    /// titles.
    fn explore_tile(&self, row: usize) -> Option<ExploreAt> {
        let n = self.explore.items(row).len();
        let col = self.explore.shown_half().rows.get(row)?.col;
        (n > 0).then(|| ExploreAt::Tile {
            row,
            col: col.min(n - 1),
        })
    }

    /// The hero's Play on Explore (its first that can have the focus), else (no title to
    /// show) the switch.
    fn explore_top(&self) -> Focus {
        if self.has_hero() {
            Focus::Hero(self.hero_first())
        } else {
            Focus::Explore(ExploreAt::Switch)
        }
    }

    /// Explore's keys apart from its hero's: the switch (Left and Right change the half, Down
    /// the hero), the titles along a row and between the rows keeping the column on screen
    /// (Up from Popular the hero, from Top rated its window chooser), Folders under them; OK
    /// opens a title, Play plays one the library has; Back to the bar.
    fn key_explore(&mut self, cmd: Cmd, at: ExploreAt, now: Duration) -> Vec<Action> {
        let (pop, top) = (explore::POPULAR, explore::TOP);
        let n = |h: &Home, r: usize| h.explore.items(r).len();
        // the column on screen, kept from row to row
        let into = |h: &Home, from: usize, col: usize, to: usize| {
            let rows = &h.explore.shown_half().rows;
            let on_screen = col.saturating_sub(rows[from].first);
            (rows[to].first + on_screen).min(n(h, to).saturating_sub(1))
        };
        let tile = |row, col| ExploreAt::Tile { row, col };
        match (at, cmd) {
            (ExploreAt::Switch, Cmd::Left | Cmd::Right) => {
                let step = if cmd == Cmd::Left { -1 } else { 1 };
                if self.explore.move_half(step) {
                    self.explore.told.try_again();
                    self.set_explore_focus(ExploreAt::Switch);
                    return self.ask_explore();
                }
            }
            (ExploreAt::Switch, Cmd::Up | Cmd::Back) => self.focus_bar(),
            (ExploreAt::Switch, Cmd::Down | Cmd::Ok) => {
                // where the focus was in the half shown, else its hero, else its rows
                let remembered = self
                    .explore
                    .shown_half()
                    .last
                    .filter(|f| self.focus_valid(*f));
                let to = remembered.unwrap_or_else(|| match self.explore_top() {
                    Focus::Hero(b) => Focus::Hero(b),
                    Focus::Bar(_)
                    | Focus::Row { .. }
                    | Focus::Window
                    | Focus::Explore(_)
                    | Focus::Search => {
                        Focus::Explore(self.explore_tile(pop).unwrap_or(ExploreAt::Window))
                    }
                });
                self.set_content_focus(to);
            }
            (ExploreAt::Tile { row, col }, Cmd::Left) if col > 0 => {
                self.set_explore_focus(tile(row, col - 1));
            }
            (ExploreAt::Tile { row, col }, Cmd::Right) if col + 1 < n(self, row) => {
                self.set_explore_focus(tile(row, col + 1));
            }
            (ExploreAt::Tile { row, .. }, Cmd::Up) if row == pop => {
                let to = self.explore_top();
                self.set_content_focus(to);
            }
            (ExploreAt::Tile { .. }, Cmd::Up) => self.set_explore_focus(ExploreAt::Window),
            (ExploreAt::Tile { row, col }, Cmd::Down) if row == pop => {
                let to = if n(self, top) > 0 {
                    tile(top, into(self, pop, col, top))
                } else {
                    ExploreAt::Window
                };
                self.set_explore_focus(to);
            }
            // nothing under Top rated
            (ExploreAt::Tile { .. }, Cmd::Down) => {}
            (ExploreAt::Tile { row, col }, Cmd::Ok) => {
                if let Some(e) = self.explore.items(row).get(col).cloned() {
                    let tmdb = e.tmdb_id;
                    let out = self.open_explore(e, Open::Poster, now);
                    self.opened_from_poster(tmdb);
                    return out;
                }
            }
            (ExploreAt::Tile { row, col }, Cmd::Play | Cmd::PlayPause) => {
                if let Some(e) = self.explore.items(row).get(col).cloned() {
                    return self.play_explore(&e, now);
                }
            }
            (ExploreAt::Window, Cmd::Left | Cmd::Right) => {
                let step = if cmd == Cmd::Left { -1 } else { 1 };
                if let Some(list) = self.explore.move_window(step) {
                    return vec![Action::AskExplore(list)];
                }
            }
            (ExploreAt::Window, Cmd::Up) => {
                let to = self
                    .explore_tile(pop)
                    .map_or_else(|| self.explore_top(), Focus::Explore);
                self.set_content_focus(to);
            }
            (ExploreAt::Window, Cmd::Down | Cmd::Ok) => {
                if let Some(at) = self.explore_tile(top) {
                    self.set_explore_focus(at);
                }
            }
            (ExploreAt::Tile { .. } | ExploreAt::Window, Cmd::Back) => self.focus_bar(),
            (
                ExploreAt::Tile { .. },
                Cmd::Left
                | Cmd::Right
                | Cmd::Pause
                | Cmd::Stop
                | Cmd::Forward
                | Cmd::Rewind
                | Cmd::Other,
            )
            | (
                ExploreAt::Window | ExploreAt::Switch,
                Cmd::PlayPause
                | Cmd::Play
                | Cmd::Pause
                | Cmd::Stop
                | Cmd::Forward
                | Cmd::Rewind
                | Cmd::Other,
            ) => {}
        }
        Vec::new()
    }

    /// An Explore title chosen, by OK on its poster or the hero's Details: one the library
    /// has is that item ([`Home::open_library`]; asked first when not known yet); another
    /// opens a screen of its own, its fuller details asked.
    fn open_explore(&mut self, e: lib::ExploreItem, open: Open, now: Duration) -> Vec<Action> {
        match e.in_library {
            Some(id) => match self.explore.known.get(&id).cloned() {
                Some(item) => self.open_library(&item, open, now),
                None => {
                    // opened once the core says what it is
                    self.explore.pending = Some(Pending {
                        id,
                        open,
                        focus: self.focus,
                    });
                    vec![Action::AskItem(id)]
                }
            },
            None => self.open_title(e),
        }
    }

    /// An Explore title played (the hero's Play, the Play key on a poster): the library's
    /// item (a film from where it stopped, a show its next episode); one the library hasn't
    /// says so, and a show waiting for its next episode when that comes.
    fn play_explore(&mut self, e: &lib::ExploreItem, now: Duration) -> Vec<Action> {
        if let Some(line) = self.explore_waits(e) {
            self.toast(&line, now);
            return Vec::new();
        }
        match e.in_library {
            Some(id) => match self.explore.known.get(&id).cloned() {
                Some(item) => self.play_film(&item, PickerAt::Hero, now),
                None => {
                    let title = match e.year {
                        Some(y) => format!("{} ({y})", e.title),
                        None => e.title.clone(),
                    };
                    self.play_id(id, title, now)
                }
            },
            None => {
                self.toast(&format!("{} isn't in your library", e.title), now);
                Vec::new()
            }
        }
    }

    /// A library item chosen from Explore: OK on a film's poster as on Movies (its
    /// screen), on a show's its episodes; the hero's Details, its own screen.
    fn open_library(&mut self, item: &lib::Item, open: Open, now: Duration) -> Vec<Action> {
        match (item.kind(), open) {
            (lib::ItemKind::Film, Open::Poster) => self.open_item(item, false, now),
            (lib::ItemKind::Show, Open::Poster) => self.open_episodes(item, now),
            (_, Open::Details) | (lib::ItemKind::Episode | lib::ItemKind::Unknown, _) => {
                self.open_details(item, now)
            }
        }
    }

    /// A title's hero just opened by OK on its Explore poster (a film's of the library, or a
    /// title's not in it): Explore's hero comes down to its place and the rows go down out of
    /// the frame, as Movies' Recently added's do (the user, 2026-12-28; `film_slide`); one
    /// chosen before the hero has followed it cross-fades.
    fn opened_from_poster(&mut self, tmdb: u64) {
        let shown = self.explore.shown_half().hero == Some(tmdb);
        if let Some(d) = self.detail.as_mut() {
            d.slides = shown;
        } else if let Some(e) = self.explore_detail.as_mut() {
            e.slides = shown;
        }
    }

    /// The title's screen just opened was opened by the hero's Details: the hero's cluster
    /// is held as it comes (`crate::view::Morph`), its Details becoming the screen's Options.
    fn opened_from_hero(&mut self) {
        if let Some(d) = self.detail.as_mut() {
            d.opened_from_hero();
        } else if let Some(e) = self.explore_detail.as_mut() {
            e.from_hero = true;
            e.open = true;
            e.on_details = true;
        }
    }

    /// An item's details (the hero's Details): a film's own screen; the whole series' for a
    /// show or any episode of it (an episode's own are in the series' list of episodes).
    fn open_details(&mut self, item: &lib::Item, now: Duration) -> Vec<Action> {
        if item.collection().is_some() {
            return self.open_collection(item);
        }
        match item.kind() {
            lib::ItemKind::Film => self.open_film(item, now),
            lib::ItemKind::Show | lib::ItemKind::Episode | lib::ItemKind::Unknown => {
                match crate::detail::DetailView::open_series(item.clone()) {
                    Some((d, step)) => {
                        self.detail = Some(d);
                        self.detail_step(step, now)
                    }
                    None => {
                        self.toast("Tern hasn't recognised this file: it has no details", now);
                        Vec::new()
                    }
                }
            }
        }
    }

    /// The hero of the series a tile of TV's stands for (OK on it): its own screen, its
    /// details shut, the focus on Play, or on Details while it waits for its next episode.
    fn open_series_hero(&mut self, item: &lib::Item, now: Duration) -> Vec<Action> {
        let waits = self.awaited(item).is_some();
        match crate::detail::DetailView::series_hero(item.clone(), waits) {
            Some((d, step)) => {
                self.detail = Some(d);
                self.detail_step(step, now)
            }
            None => Vec::new(),
        }
    }

    /// A show's seasons and episodes opened (OK on its poster on Explore).
    fn open_episodes(&mut self, item: &lib::Item, now: Duration) -> Vec<Action> {
        match ShowView::open(item.clone()) {
            Some((v, step)) => {
                self.show = Some(v);
                self.show_step(step, now)
            }
            None => Vec::new(),
        }
    }

    /// An Explore list answered; what to ask next (the library items behind its films).
    pub fn explore_answered(
        &mut self,
        list: lib::ExploreList,
        explore: Result<lib::Explore, lib::ExploreError>,
    ) -> Vec<Action> {
        let wanted = self.explore.answered(list, explore);
        self.explore_focus_valid();
        wanted.into_iter().map(Action::AskItem).collect()
    }

    /// The core says an Explore list changed (or couldn't be fetched); what to ask.
    pub fn explore_changed(
        &mut self,
        list: lib::ExploreList,
        error: Option<lib::ExploreError>,
    ) -> Vec<Action> {
        let ask = self.explore.changed(list, error);
        self.explore_focus_valid();
        ask.into_iter().map(Action::AskExplore).collect()
    }

    /// The answer to a title asked of Radarr or Sonarr: whether its screen shows it.
    pub fn title_requested(
        &mut self,
        kind: Kind,
        tmdb: u64,
        result: Result<lib::RequestOutcome, lib::RequestError>,
    ) -> bool {
        let waited = self.requests.answered(kind, tmdb, result);
        waited && self.title_shows(kind, tmdb)
    }

    /// OK on a title's Request, or (`more`, when it has it) its Request more: its seasons to
    /// choose from open, or the title is asked of its instance whole.
    fn ask_title(&mut self, kind: Kind, tmdb: u64, more: bool) -> Vec<Action> {
        self.requests.follow(Some((kind, tmdb)));
        if more && self.requests.more(kind, tmdb) {
            self.requests.open_pick(kind, tmdb, true);
        } else if self.requests.button(kind, tmdb).active
            && self.requests.open_pick(kind, tmdb, false)
        {
            // a show's seasons to choose from
        } else if self.requests.ask(kind, tmdb) {
            return vec![Action::RequestTitle(kind, tmdb)];
        }
        Vec::new()
    }

    /// The title not in the library that Explore's hero shows, with nothing over it: its
    /// kind and TMDB id.
    fn explore_asked(&self) -> Option<(Kind, u64)> {
        if self.covered() || self.tab != Tab::Explore {
            return None;
        }
        let e = self.explore.hero_item()?;
        e.in_library.is_none().then_some((e.kind, e.tmdb_id))
    }

    /// Whether the title's state shows: its screen's, a show's, or Explore's hero's (whether
    /// or not the hero has settled on it).
    fn title_shows(&self, kind: Kind, tmdb: u64) -> bool {
        let t = Some((kind, tmdb));
        self.arr_shown() == t || self.explore_asked() == t
    }

    /// Explore's hero followed at `now`: once it has shown a title not in the library for
    /// [`ASKS_AFTER`], the title's state is asked (scrolling along a row, or a hero passing
    /// by, asks nothing). One whose state is followed already (its screen just closed) goes
    /// on at once.
    fn settle_hero(&mut self, now: Duration) {
        let Some(title) = self.explore_asked() else {
            self.hero_rest = None;
            return;
        };
        let followed = self.requests.followed() == Some(title);
        let r = self
            .hero_rest
            .filter(|r| r.title == title)
            .unwrap_or(HeroRest {
                title,
                since: now,
                settled: followed,
            });
        self.hero_rest = Some(HeroRest {
            settled: r.settled || now >= r.since + ASKS_AFTER,
            ..r
        });
    }

    /// Whether the show whose screen is on top offers Request more.
    pub fn show_more(&self) -> bool {
        self.show.as_ref().and_then(show_tmdb).is_some_and(|t| {
            self.arr_shown() == Some((Kind::Shows, t)) && self.requests.more(Kind::Shows, t)
        })
    }

    /// The title whose state on its instance is followed: the "Not in your library" screen's,
    /// else the show whose screen is on top (its TMDB id known), else the title not in the
    /// library Explore's hero has settled on.
    pub fn arr_shown(&self) -> Option<(Kind, u64)> {
        if let Some(d) = &self.explore_detail {
            return Some((d.item.kind, d.item.tmdb_id));
        }
        if self.detail.is_some() || self.browser.is_some() {
            return None;
        }
        if let Some(t) = self.explore_asked() {
            return self
                .hero_rest
                .is_some_and(|r| r.settled && r.title == t)
                .then_some(t);
        }
        self.show
            .as_ref()
            .and_then(show_tmdb)
            .map(|t| (Kind::Shows, t))
    }

    /// Whether the "Not in your library" screen, or a show's, shows (nothing over it): its
    /// title's state is asked only then.
    fn request_showing(&self) -> bool {
        self.arr_shown().is_some()
            && self.playing.is_none()
            && self.overlay.is_none()
            && self.going_down.is_none()
            && self.wizard.is_none()
    }

    /// A title's state on its instance: whether its screen shows a change.
    pub fn arr_title_state(
        &mut self,
        kind: Kind,
        tmdb: u64,
        state: Result<lib::TitleState, lib::RequestError>,
        seasons: Vec<lib::ArrSeason>,
        now: Duration,
    ) -> bool {
        let changed = self.requests.state(kind, tmdb, state, seasons, now);
        // (its Request more may be gone)
        self.explore_focus_valid();
        changed && self.wizard.is_none() && self.title_shows(kind, tmdb)
    }

    /// The core says a title's state changed on its instance: asked again if its screen is
    /// open (nothing to draw until the answer).
    pub fn arr_news(&mut self, kind: Kind, tmdb: u64) {
        self.requests.news(kind, tmdb);
    }

    /// An instance's profiles and folders: whether Settings' pick list shows them.
    pub fn arr_choices(
        &mut self,
        app: lib::ArrApp,
        choices: Result<lib::InstanceChoices, lib::RequestError>,
        now: Duration,
    ) -> bool {
        self.settings.choices_answered(app, choices, now) && self.overlay == Some(Overlay::Settings)
    }

    /// Radarr's and Sonarr's states (none: not asked now): whether Settings shows a change.
    pub fn arr_status(&mut self, states: Option<crate::requests::Statuses>) -> bool {
        let live = self.frost_now();
        self.settings.arr_answered(states, live)
            && self.overlay == Some(Overlay::Settings)
            && self.settings.on_requests()
    }

    /// What adding Tern's entry would do: whether the dialog shows it.
    pub fn hook_preview(
        &mut self,
        app: lib::ArrApp,
        result: Result<lib::HookPreview, lib::HookFailure>,
    ) -> bool {
        self.settings
            .hook
            .as_mut()
            .filter(|d| d.arr.app() == app)
            .is_some_and(|d| d.preview(result))
    }

    /// An install's or a removal's answer: the dialog says it, and the instances are asked
    /// again for the row; whether the dialog shows it.
    pub fn hook_done(
        &mut self,
        app: lib::ArrApp,
        action: lib::HookAction,
        result: Result<(), lib::HookFailure>,
    ) -> bool {
        self.settings.arr.refresh();
        self.settings
            .hook
            .as_mut()
            .filter(|d| d.arr.app() == app)
            .is_some_and(|d| d.done(action, result))
    }

    /// An Explore title's fuller details; whether its screen or the hero shows them.
    pub fn explore_details_answered(
        &mut self,
        kind: Kind,
        tmdb: u64,
        details: Result<Box<lib::Details>, lib::ExploreError>,
    ) -> bool {
        // kept for the hero's words too, so that a title's screen goes back into the hero's
        // card with nothing of its words changing; a failure the hero says nothing of
        let had = details.is_ok();
        self.explore
            .details_answered(kind, tmdb, details.as_ref().ok().cloned());
        let screen = self
            .explore_detail
            .as_mut()
            .is_some_and(|d| d.answered(kind, tmdb, details));
        screen || had && self.hero_tells(kind, tmdb)
    }

    /// Whether Explore's hero shows the title, or shows it next (its logo is then asked for
    /// ahead, unseen).
    fn hero_tells(&self, kind: Kind, tmdb: u64) -> bool {
        let half = self.explore.half;
        !self.covered()
            && self.tab == Tab::Explore
            && self.explore.kind() == kind
            && (self.explore.shown_half().hero == Some(tmdb)
                || self.upcoming_explore_hero(half) == Some(tmdb))
    }

    /// A library item the core answered by id: kept wherever it shows; an Explore title
    /// chosen before it came opens now, if the focus is still on what chose it. Whether
    /// anything changed, and what to ask.
    pub fn item_answered(&mut self, item: &lib::Item, now: Duration) -> (bool, Vec<Action>) {
        let mut changed = self.item_changed(item);
        // a collection's entry: its view's films, a film's screen's "Collection"
        changed |= self.collection_answered(item);
        if let Some(d) = self.detail.as_mut() {
            changed |= d.collection_answered(item);
        }
        if let Some(p) = self.explore.pending.filter(|p| p.id == item.id) {
            self.explore.pending = None;
            if self.tab == Tab::Explore && !self.covered() && self.focus == p.focus {
                let out = self.open_library(item, p.open, now);
                if p.open == Open::Details && matches!(p.focus, Focus::Hero(_)) {
                    self.opened_from_hero();
                }
                if p.open == Open::Poster
                    && let Focus::Explore(ExploreAt::Tile { row, col }) = p.focus
                    && let Some(tmdb) = self.explore.items(row).get(col).map(|e| e.tmdb_id)
                {
                    self.opened_from_poster(tmdb);
                }
                return (true, out);
            }
        }
        (changed, Vec::new())
    }

    /// A library item asked by id couldn't be had; whether that changed what shows (a
    /// collection's films that can't be listed).
    pub fn item_unanswered(&mut self, id: ItemId) -> bool {
        self.explore.item_failed(id);
        let failed = self.collection.as_mut().is_some_and(|v| v.failed(id));
        if self.explore.pending.is_some_and(|p| p.id == id) {
            self.explore.pending = None;
        }
        failed
    }

    /// The library items to ask again when `kind`'s ratings change: Explore's of the kind, a
    /// film's or a series' own screen's.
    pub fn rated_items(&self, kind: Kind) -> Vec<ItemId> {
        let mut ids = self.explore.library_ids(kind);
        if let Some(d) = &self.detail
            && d.series.is_some() == (kind == Kind::Shows)
            && let Some(own) = d.own()
            && !ids.contains(&own)
        {
            ids.push(own);
        }
        ids
    }

    /// The focus on Explore kept where it can be after a list changed: on its row, else the
    /// hero, else the switch (Top rated's: its chooser).
    fn explore_focus_valid(&mut self) {
        if self.tab != Tab::Explore {
            return;
        }
        let to = match self.focus {
            Focus::Explore(ExploreAt::Tile { row, col }) => {
                match (self.explore.items(row).len(), row) {
                    (0, explore::POPULAR) => self.explore_top(),
                    (0, _) => Focus::Explore(ExploreAt::Window),
                    (n, _) => Focus::Explore(ExploreAt::Tile {
                        row,
                        col: col.min(n - 1),
                    }),
                }
            }
            Focus::Hero(_) if !self.has_hero() => Focus::Explore(ExploreAt::Switch),
            // a button that went (Request more, or the title's changed): the first
            Focus::Hero(b) if !self.covered() && !self.hero_has(b) => {
                Focus::Hero(self.hero_first())
            }
            Focus::Hero(_) | Focus::Explore(_) | Focus::Bar(_) | Focus::Row { .. } => {
                return;
            }
            Focus::Search | Focus::Window => return,
        };
        if to != self.focus {
            self.set_content_focus(to);
        }
    }

    /// An item chosen: a film opens its own screen, one in progress too (the user, 2026-12-30;
    /// it played until then), unless `play` (the Play key), which plays it; anything else plays
    /// (a series waiting for its next episode says when that comes).
    fn open_item(&mut self, item: &lib::Item, play: bool, now: Duration) -> Vec<Action> {
        // a collection opens its own view; its Play is the core's pick
        if !play && item.collection().is_some() {
            return self.open_collection(item);
        }
        if play || item.kind() != lib::ItemKind::Film {
            if self.says_waits(item, now) {
                return Vec::new();
            }
            return self.play_item(item, now);
        }
        self.open_film(item, now)
    }

    /// A film's own screen opened, its file asked of the core at once.
    fn open_film(&mut self, item: &lib::Item, now: Duration) -> Vec<Action> {
        let mut d = crate::detail::DetailView::open(item.clone());
        let step = d.ask_file();
        // its collection's name, for its information: the view open names it, else asked
        let of = item.details.as_deref().and_then(|d| d.in_collection);
        let known = self
            .collection
            .as_ref()
            .filter(|c| Some(c.entry.id) == of)
            .and_then(|c| c.entry.collection().map(|c| c.name.clone()));
        let ask = match (of, known) {
            (Some(_), Some(name)) => {
                d.collection = Some(name);
                None
            }
            (Some(id), None) => Some(Action::AskItem(id)),
            (None, _) => None,
        };
        self.detail = Some(d);
        let mut out = self.detail_step(step, now);
        out.extend(ask);
        out
    }

    /// A title played by a Play button (a hero's, its own screen's): a film with two versions
    /// or more has its Play capsule unfold into them (`crate::versions`), a series waiting
    /// for its next episode says when that comes; else it plays.
    fn play_film(&mut self, item: &lib::Item, at: PickerAt, now: Duration) -> Vec<Action> {
        if self.says_waits(item, now) {
            return Vec::new();
        }
        match VersionPicker::offer(item, at) {
            Some(p) => {
                self.versions = Some(p);
                // the capsule it unfolds from has the focus
                match at {
                    PickerAt::Hero => self.focus = Focus::Hero(HeroButton::Play),
                    PickerAt::Detail => {
                        if let Some(d) = self.detail.as_mut() {
                            d.button = crate::detail::Button::Play;
                        }
                    }
                }
                Vec::new()
            }
            None => self.play_item(item, now),
        }
    }

    /// The show of the whole series the episode `item` stands for (its newest: Recently
    /// added's tiles): one not in Continue, of which Play plays the next episode. None for
    /// Continue's own episodes, for a show's own item (the core plays its next episode) and
    /// for what is of no show.
    fn whole_series(&self, item: &lib::Item) -> Option<lib::ShowId> {
        item.show
            .filter(|s| item.kind() == lib::ItemKind::Episode && self.continues(*s).is_none())
    }

    /// Play on the whole series `show`, known only by its episode `item`: its show's own item
    /// is asked of the core, once, and played as it comes ([`Home::episodes_answered`]), for
    /// the core plays that one's next episode (in progress, else the first not watched, else
    /// the first). Any other key that acts lets it go ([`Home::key`]).
    fn play_show(&mut self, show: lib::ShowId, item: &lib::Item) -> Vec<Action> {
        if self.play_waits.as_ref().is_some_and(|w| w.show == show) {
            return Vec::new();
        }
        self.play_waits = Some(PlayWaits {
            show,
            title: words::hero_title(&words::show_face(item)),
        });
        // its screen asked as it opened: again only once that failed
        if let Some(v) = self.detail.as_mut().and_then(|d| d.series.as_mut()) {
            if v.loading == crate::all::Loading::Pending {
                return Vec::new();
            }
            v.loading = crate::all::Loading::Pending;
        }
        vec![Action::AskEpisodes(show)]
    }

    /// A collection's view opened in place of the page shown (Back returns to it), the focus
    /// on its row, its films asked of the core.
    fn open_collection(&mut self, item: &lib::Item) -> Vec<Action> {
        let view = CollectionView::open(item.clone(), self.tab, self.focus, self.begun());
        let Some(mut v) = view else {
            return Vec::new();
        };
        v.behind.all = self.all.take();
        self.focus = Focus::Row {
            row: 0,
            col: v.page.rows.first().map_or(0, |r| r.col),
        };
        self.tab = Tab::Collection;
        self.collection = Some(v);
        vec![Action::AskItem(item.id)]
    }

    /// Back from a collection's view: what it was opened from, the focus where it was.
    fn close_collection(&mut self) {
        let Some(v) = self.collection.take() else {
            return;
        };
        self.tab = v.behind.tab;
        self.focus = v.behind.focus;
        self.all = v.behind.all;
        self.settle_focus();
        self.explore_focus_valid();
    }

    /// The core's answer for an item: the films of the collection's view open, when it is
    /// its entry; whether it was. The focus stays on its film, or on the hero.
    fn collection_answered(&mut self, item: &lib::Item) -> bool {
        let begun = self.begun().to_vec();
        let answered = |v: &mut CollectionView| v.answered(item, &begun);
        if !self.collection.as_mut().is_some_and(answered) {
            return false;
        }
        if matches!(self.focus, Focus::Row { .. }) || !self.has_hero() {
            self.focus_first_row();
        }
        self.fold_versions();
        true
    }

    /// The films in progress, the one played last first (Movies' Continue).
    fn begun(&self) -> &[lib::Item] {
        match &self.content[shelf_of(Kind::Films)].answers[0] {
            Answer::Items(i) => i,
            Answer::Waiting | Answer::Failed(_) => &[],
        }
    }

    /// The core's answer to the artwork a film's screen asked for; whether it changed what
    /// shows.
    pub fn artwork_answered(
        &mut self,
        item: lib::ItemId,
        choices: Result<tern_api::library::ArtworkChoices, LibraryError>,
    ) -> bool {
        if let Some(d) = self.detail.as_mut() {
            return d.artwork_answered(item, choices);
        }
        self.show
            .as_mut()
            .is_some_and(|v| v.artwork_answered(item, choices))
    }

    /// The core's answer to the file a film's screen asked for; whether it changed what
    /// shows.
    pub fn file_answered(
        &mut self,
        item: ItemId,
        info: Result<Box<lib::FileInfo>, LibraryError>,
    ) -> bool {
        self.detail
            .as_mut()
            .is_some_and(|d| d.file_answered(item, info))
    }

    /// What a key on a film's or a series' screen asked, carried out.
    fn detail_step(&mut self, step: crate::detail::Step, now: Duration) -> Vec<Action> {
        use crate::detail::Step as S;
        match step {
            S::Nothing => Vec::new(),
            // a series': as its hero's, its episode in progress or the next
            S::Play(item) => {
                // not in Continue, and its show's own item not there yet
                let asked = |d: &crate::detail::DetailView| d.series.is_some() && d.own().is_none();
                if let Some(show) = item.show
                    && self.continues(show).is_none()
                    && self.detail.as_ref().is_some_and(asked)
                {
                    return self.play_show(show, &item);
                }
                let item = self.play_of(&item).1.clone();
                self.play_film(&item, PickerAt::Detail, now)
            }
            S::AskEpisodes(show) => vec![Action::AskEpisodes(show)],
            S::Episodes => {
                if let Some(mut d) = self.detail.take()
                    && let Some(mut v) = d.series.take()
                {
                    // its list has the focus, where it was in it
                    v.chooser = false;
                    v.bubble = false;
                    v.more = false;
                    self.show = Some(*v);
                    self.page = Some(Box::new(d));
                }
                Vec::new()
            }
            S::SetWatched(item, watched) => {
                vec![Action::Library(LibraryRequest::SetWatched {
                    item,
                    watched,
                })]
            }
            S::Remove(item) => {
                let series = self.detail.take().is_some_and(|d| d.series.is_some());
                // asked, not done: a refusal is said when the core answers one
                let title = words::full_title(&item);
                let text =
                    format!("Removing {title} from the library; the next update finds it again");
                self.toast(&text, now);
                self.removing = Some((Removal::Items(vec![item.id]), title));
                let mut out = vec![Action::Library(LibraryRequest::Remove { item: item.id })];
                // a film of the collection open: its films asked again
                if let Some(c) = &self.collection {
                    out.push(Action::AskItem(c.entry.id));
                }
                if series {
                    out.push(Action::CloseEpisodes);
                }
                out
            }
            S::AskArtwork(item) => vec![Action::Library(LibraryRequest::Artwork { item })],
            S::AskFileInfo(item) => vec![Action::AskFileInfo(item)],
            S::SetArtwork {
                item,
                poster,
                backdrop,
            } => vec![Action::Library(LibraryRequest::SetArtwork {
                item,
                poster,
                backdrop,
            })],
            S::Say(text) => {
                self.toast(text, now);
                Vec::new()
            }
            S::Close => {
                let series = self.detail.take().is_some_and(|d| d.series.is_some());
                series
                    .then_some(Action::CloseEpisodes)
                    .into_iter()
                    .collect()
            }
        }
    }

    /// What the player asked: its requests sent, its message shown, the next episode played
    /// in its place; at its end Home is back where it was.
    fn player_out(&mut self, out: crate::player::Out, now: Duration) -> Vec<Action> {
        if let Some(t) = &out.toast {
            self.toast(t, now);
        }
        if let Some(l) = self
            .playing
            .as_ref()
            .and_then(|p| p.online.wanted.last.as_ref())
            && self.subs_language.as_ref() != Some(l)
        {
            self.subs_language = Some(l.clone());
        }
        if out.ended {
            self.playing = None;
        }
        let online = out.subtitles.into_iter().map(Action::Subtitles);
        let mut asks: Vec<Action> = out
            .requests
            .into_iter()
            .map(Action::Playback)
            .chain(online)
            .collect();
        // the next episode, in this one's place: Home doesn't show between them
        if let Some(item) = out.next {
            asks.extend(self.play_item(&item, now));
        }
        asks
    }

    /// What the core tells of subtitles online; what to ask next. A search's end names its
    /// file: another's is nobody's any more.
    pub fn on_subtitles(
        &mut self,
        e: tern_api::subtitles::SubtitlesEvent,
        now: Duration,
    ) -> Vec<Action> {
        use tern_api::subtitles::SubtitlesEvent;
        let Some(p) = self.playing.as_mut() else {
            return Vec::new();
        };
        if let SubtitlesEvent::Found { session, .. } = &e
            && *session != p.session
        {
            return Vec::new();
        }
        let out = p.on_subtitles(e, now);
        self.player_out(out, now)
    }

    /// A playback event of the core's; what to ask next. Only the session playing is
    /// followed: an old one's end (after a Stop, Home is back already) is its own business.
    pub fn on_playback(&mut self, e: PlaybackEvent, now: Duration) -> Vec<Action> {
        let Some(p) = self.playing.as_mut() else {
            return Vec::new();
        };
        if e.session() != p.session {
            return Vec::new();
        }
        let out = p.on_event(e, now);
        self.player_out(out, now)
    }
}

mod backup;
mod bars;
mod setup;
pub use setup::wants_wizard;

/// A show's TMDB id, as its own item's details carry it (asked of Sonarr by it).
fn show_tmdb(v: &crate::show::ShowView) -> Option<u64> {
    v.own()?.details.as_ref().and_then(|d| d.tmdb_id)
}

#[cfg(test)]
mod tests;

#[cfg(test)]
mod explore_hero_tests;

#[cfg(test)]
mod explore_tests;

#[cfg(test)]
mod search_tests;

#[cfg(test)]
mod seasons_tests;

#[cfg(test)]
mod series_tests;

#[cfg(test)]
mod versions_tests;

#[cfg(test)]
mod bars_tests;
