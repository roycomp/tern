// SPDX-License-Identifier: MIT
// Copyright (C) 2026-present Tern (https://github.com/roycomp/tern)

//! Home as the core runs it, apart from the threads and GL: the link's events and the GPU
//! plane's, turned into Home's decisions, requests to the core and frames. A frame is drawn
//! for one flip of the display (its time predicted from the last flip and the period, so
//! motion follows the display's own clock) and submitted with its fence. Usually one is in
//! flight at a time, the next drawn once the core says it is on screen (`Shown`) or gone
//! (`Released`); where a frame takes more than a period and the GPU's own part fits one, the
//! next is drawn while that one still waits for its flip and handed over when it is shown
//! (`crate::pace`, which decides both). Frames are drawn only while something changed or
//! moves; at rest no frame is drawn, and what the painter can make ready for the next move
//! is made once the move has been over for a moment (`REST_AFTER`; the still part's copy,
//! the other curves' programs: `Painter::at_rest`, `Painter::warm_more`), after which the
//! loop waits. While a file
//! plays the plane shows only the player's overlay, its thin bar, what an episode offers
//! (Skip intro, Up next) and messages, and is taken off when they are gone.
//!
//! The library's pictures (`crate::pictures`) are uploaded at the start of a frame, at most
//! two a frame, each timed, and a frame is drawn between two rounds of them; a frame is drawn
//! while pictures wait to be uploaded or fade in.
//!
//! A frame that would hold exactly what the last one drawn held is not drawn (`Scene` is
//! compared as data): whatever made Home look again (an item changed off screen, a setting
//! that changes nothing seen), a still Home draws nothing. A frame is aimed at the first flip
//! it can make: what it takes is reckoned from the last frames (the second largest of their
//! GPU figures, which hold the renderer's CPU time, and the layout's time before them:
//! `crate::pace`), and a frame that can't be finished before the next flip is drawn for the
//! one after (`Target::Flip`), its motion timed for it, so the core counts late only a frame
//! that broke its own reckoning.
//!
//! Every ten seconds in which frames were drawn, a `gpu-home:` line says how smooth they were:
//! frames drawn (how many of them ahead, `crate::pace`) and shown, frames not drawn as nothing
//! changed, GPU time (average and 99th percentile), the renderer's and the layout's time on
//! the CPU, frames the core showed late, flips missed while moving; and the pictures
//! uploaded (each one's time on the CPU, the most in one frame), the textures' memory and how
//! many were let go. The debug overlay (`crate::overlay`), while the core's switch has it on,
//! shows the last second of the same and more, over everything.

use std::time::Duration;

use tern_api::browse::BrowseEvent;
use tern_api::input::{InputEvent, KeyState};
use tern_api::plane::gpu::{
    BufferId, Flip, GpuEvent, GpuPlane, Output, Release, Revoke, SetId, Submit, SubmitError, Target,
};
use tern_api::plane::{Plane, PlaneError, PlaneEvent, Transfer};
use tern_api::settings::{
    Refusal, SettingKey, SettingsEvent, SettingsId, SettingsRequest, Snapshot, Value,
};
use tern_api::setup::{SetupEvent, SetupRequest, WireGuardError};
use tern_api::subtitles::SubtitlesRequest;
use tern_api::ui::{Next, Start};
use tern_api::{CoreEvent, Request};

use tern_api::library::{MarksLost, MatchProgress};

use crate::folders::Folders;
use crate::frost::{self, Frost};
use crate::home::{Action, Home, Travel};
use crate::layout;
use crate::library::{Library, Update};
use crate::overlay::{self, Facts};
use crate::pace::{Pace, Part, Stopwatch};
use crate::paint::{FrameStats, Painter};
use crate::pictures::{self, Pictures};
use crate::player::Offer;
use crate::scene::{Layer, Scene};
use crate::settings::Ask;
use crate::stats::Frames;
use crate::system::{Sampler, System};
use crate::text::Fonts;
use crate::view::View;

/// A lend that failed is tried again after this.
const LEND_RETRY: Duration = Duration::from_secs(1);
/// How long the loop waits for the plane while a frame is in flight or due.
const FRAME_WAIT: Duration = Duration::from_millis(4);
/// With nothing moving, a picture is uploaded ahead of the focus only where that is taken
/// to cost this much at most, ms (`Pictures::upload_ms`): a key pressed meanwhile waits
/// that long for its frame to begin, under a refresh at 60 Hz.
const AHEAD_REST_MS: f64 = 12.0;
/// In a frame, one is uploaded only where the frame can spare its cost and this much
/// more, ms.
const AHEAD_SPARE_MS: f64 = 1.0;
/// How long it waits for the link at rest.
const IDLE_WAIT: Duration = Duration::from_millis(250);
/// How long after a move's last frame the painter is told of the rest (`Painter::at_rest`:
/// the still part's copy, a pass that took the Pi 5's GPU up to 16.4 ms at 1080p, a whole
/// refresh). A key that follows a move within this does not meet it, so presses in quick
/// succession, each as the move before it ends, lose no flip to it; the frames of a move
/// begun before the copy is made are drawn whole or from the copy made before, the same
/// pixels either way.
const REST_AFTER: Duration = Duration::from_millis(200);
/// How long it waits while a picture is with the pictures' thread (`crate::prepare`).
const PREPARE_WAIT: Duration = Duration::from_millis(2);
/// The smoothness line's period.
pub const REPORT_EVERY: Duration = Duration::from_secs(10);

/// A frame submitted and not yet shown.
#[derive(Clone, Copy, Debug)]
struct InFlight {
    buffer: BufferId,
    /// Drawn straight after the one before, while moving: a gap in the flips is a miss.
    continued: bool,
    /// The flip it was drawn for (none: the next one, before any flip was known).
    target: Option<u64>,
    /// Drawn while the one before it waited for its flip.
    ahead: bool,
}

/// A frame drawn while the one before it still waits for its flip (`crate::pace`): the UI's
/// own, with its fence, until that one is on screen; submitted then.
#[derive(Debug)]
struct Ahead {
    buffer: BufferId,
    fence: Option<std::os::fd::OwnedFd>,
    /// The flip it was drawn for.
    target: u64,
    continued: bool,
}

/// The smoothness counts of one report's window.
#[derive(Debug, Default)]
struct Window {
    began: Option<Duration>,
    drawn: u64,
    shown: u64,
    late: u64,
    missed: u64,
    gpu: Vec<f64>,
    cpu: Vec<f64>,
    core_late_at_start: u64,
    /// Frames due that would have held the same as the last: not drawn.
    alike: u64,
    /// Frames drawn while the one before still waited for its flip (`crate::pace`).
    ahead: u64,
    /// Each frame's time on the CPU before the renderer: the scene laid out, ms.
    layout: Vec<f64>,
}

/// The debug overlay while it shows: the box's sampler, its last reading, its layer, when its
/// words are made again.
struct Overlay {
    sampler: Option<Sampler>,
    system: Option<System>,
    layer: Layer,
    next: Duration,
}

pub struct Front {
    pub home: Home,
    pub view: View,
    library: Library,
    pictures: Pictures,
    /// A picture the last frame drew was still fading in.
    fading: bool,
    folders: Folders,
    fonts: Fonts,
    painter: Box<dyn Painter>,
    set: Option<SetId>,
    /// The set's buffers, and whether each is the UI's to draw into.
    bufs: Vec<(BufferId, bool)>,
    in_flight: Option<InFlight>,
    /// The frame drawn ahead of the one in flight, not yet submitted.
    ahead: Option<Ahead>,
    lend_at: Option<Duration>,
    output: Option<Output>,
    /// Something changed: a frame is due.
    dirty: bool,
    /// WireGuard's state as the journal last had it: said again only once it changed.
    wireguard_said: Option<String>,
    /// The time of day where the box is.
    clock: crate::clock::Clock,
    /// The plane is taken off (a file plays, nothing over it).
    hidden: bool,
    /// The view rested at the last frame: the next motion starts a period before its frame.
    resting: bool,
    last_flip: Option<Flip>,
    last_shown: Option<u64>,
    window: Window,
    requests: Vec<Request>,
    /// The frost as the core last said it (none: its settings lack it), what a refused
    /// change goes back to.
    core_frost: Option<Frost>,
    /// The frost changes asked and not answered yet, oldest first: an answer is shown only
    /// once it is the last of them, so held keys never step back.
    frost_asked: Vec<SettingsId>,
    next_settings_id: u64,
    lines: Vec<String>,
    said: Vec<&'static str>,
    /// The last frame drawn's scene (none: nothing shows, or what showed is gone): one due
    /// that would hold the same isn't drawn, unless `redraw`; at a change of screen it is
    /// what fades out ([`View::leave`]), without the overlay when `last_overlaid`.
    last_scene: Option<Scene>,
    last_overlaid: bool,
    /// The next frame is drawn whatever it holds (the plane asked, or the last wasn't shown).
    redraw: bool,
    /// The last second of frames (the overlay's).
    frames: Frames,
    overlay: Option<Overlay>,
    /// What the last frame asked of the GPU, and the pictures uploaded for it.
    last_stats: FrameStats,
    last_uploads: u32,
    /// The UI's buffers' size.
    buffer_size: Option<(u32, u32)>,
    /// Where matching with TMDB stands, as the core last said.
    matching: Option<MatchProgress>,
    /// What frames cost and how they are paced.
    pace: Pace,
    /// The CPU's time as the pacing measures it.
    stopwatch: Stopwatch,
    /// The way the focus last moved, and the pictures ahead of it as last told the store
    /// (`Home::near`); `near_next` is the list being made, kept for its memory.
    travel: Travel,
    near: Vec<crate::scene::PicKey>,
    near_next: Vec<crate::scene::PicKey>,
    /// When a picture was last uploaded ahead of the focus with nothing moving.
    ahead_at: Option<Duration>,
    /// Nothing is prepared ahead of the focus (the tests' and the audit's switch: in the
    /// program it always is).
    nothing_ahead: bool,
    /// The painter has programs no frame has needed yet, to make while nothing moves
    /// (`Painter::warm_more`): from the first frame drawn until it says there are none.
    warming: Warming,
    /// Whether the painter was told of this rest (`Painter::at_rest`): once after the last
    /// frame of a move, [`REST_AFTER`] after it was drawn, not again until another frame
    /// is drawn. When the last frame was drawn, and when the loop last turned.
    settled: bool,
    drawn_at: Option<Duration>,
    ticked: Duration,
    /// [`REST_AFTER`]; the audit's scripts have none (their time is their record's).
    rest_after: Duration,
    /// Settings' turn, drawn from what is blurred once (`crate::once`). Whether the frame
    /// laid out last had Settings turning; whether the frame after the turn's last is owed,
    /// drawn whole; and whether the painter may have more of a turn to make ready
    /// (`Painter::turn_ahead`), asked while nothing moves.
    turn_moved: bool,
    turn_rest: bool,
    turn_more: bool,
    /// Whether the last turn came as far as drawing or making ready (the plane on, a GPU
    /// plane there): only then does the next one make anything ready, and only then is
    /// the loop kept turning for it ([`Front::readies`]).
    reached: bool,
}

/// Where the painter's programs made ahead are (`Front::warming`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Warming {
    /// No frame drawn yet: the first picture is not kept waiting for them.
    BeforeTheFirstFrame,
    /// One more each time the loop turns with nothing to draw.
    AtRest,
    Done,
}

/// A line for the journal: Home's own (`home-ui: `).
fn line(body: &str) -> String {
    format!("home-ui: {body}")
}

impl Front {
    /// Home on `start`, drawn by `painter`; `clock` gives the time of day it shows (the
    /// system's, or a test's that doesn't move).
    pub fn new(
        start: &Start,
        painter: Box<dyn Painter>,
        fonts: Fonts,
        clock: crate::clock::Clock,
    ) -> Front {
        let mut home = Home::with_settings(start.settings.clone());
        // the hero's pick differs from one start to the next
        home.set_seed(seed());
        // the frost the core keeps (a core without the setting: Home's default, in memory)
        let core_frost = frost::frost(&start.settings);
        if let Some(f) = core_frost {
            home.take_frost(f);
        }
        home.take_orders(&start.settings);
        // a box not set up yet: the wizard first
        if crate::home::wants_wizard(&start.settings) {
            home.open_wizard(false);
        }
        let view = View::new(&home);
        Front {
            home,
            view,
            library: Library::new(),
            // the tests' pictures are ready in the turn they come in
            pictures: if cfg!(test) {
                Pictures::new()
            } else {
                Pictures::threaded()
            },
            fading: false,
            clock,
            folders: Folders::new(),
            fonts,
            painter,
            set: None,
            bufs: Vec::new(),
            in_flight: None,
            ahead: None,
            lend_at: Some(Duration::ZERO),
            output: None,
            dirty: true,
            wireguard_said: None,
            hidden: false,
            resting: true,
            last_flip: None,
            last_shown: None,
            window: Window::default(),
            requests: Vec::new(),
            core_frost,
            frost_asked: Vec::new(),
            next_settings_id: 1,
            lines: Vec::new(),
            said: Vec::new(),
            last_scene: None,
            last_overlaid: false,
            redraw: false,
            frames: Frames::new(),
            overlay: None,
            last_stats: FrameStats::default(),
            last_uploads: 0,
            buffer_size: None,
            matching: None,
            pace: Pace::default(),
            // the tests' clocks are their own: no wall-clock time enters a decision there
            stopwatch: if cfg!(test) {
                Stopwatch::STILL
            } else {
                Stopwatch::Real
            },
            travel: Travel::None,
            near: Vec::new(),
            near_next: Vec::new(),
            ahead_at: None,
            nothing_ahead: false,
            warming: Warming::BeforeTheFirstFrame,
            drawn_at: None,
            ticked: Duration::ZERO,
            rest_after: REST_AFTER,
            turn_moved: false,
            turn_rest: false,
            turn_more: false,
            settled: true,
            reached: false,
        }
    }

    pub fn take_requests(&mut self) -> Vec<Request> {
        let mut r = std::mem::take(&mut self.requests);
        r.extend(self.library.take_requests());
        r.extend(self.pictures.take_requests());
        r.extend(self.folders.take_requests());
        r
    }

    pub fn take_lines(&mut self) -> Vec<String> {
        let mut l = std::mem::take(&mut self.lines);
        l.extend(self.painter.take_lines().iter().map(|body| line(body)));
        l.extend(self.library.take_lines());
        l.extend(self.pictures.take_lines());
        l
    }

    fn settings_id(&mut self) -> SettingsId {
        let id = SettingsId(self.next_settings_id);
        self.next_settings_id += 1;
        id
    }

    pub fn say(&mut self, body: &str) {
        self.lines.push(line(body));
    }

    fn once(&mut self, key: &'static str, body: &str) {
        if !self.said.contains(&key) {
            self.said.push(key);
            self.say(body);
        }
    }

    fn transfer(&self) -> Transfer {
        self.output.map_or(Transfer::Sdr, |o| o.transfer)
    }

    fn act(&mut self, actions: Vec<Action>) {
        // WireGuard's state asked again changes nothing on screen: no frame for it
        let quiet = !actions.is_empty()
            && actions
                .iter()
                .all(|a| matches!(a, Action::Setup(SetupRequest::WireGuardStatus { .. })));
        for a in actions {
            match a {
                Action::Playback(r) => self.requests.push(r.into()),
                Action::Subtitles(r) => {
                    // that one is asked, never the language nor the file
                    if matches!(r, SubtitlesRequest::Find { .. }) {
                        self.say("subtitles: a search online asked");
                    }
                    self.requests.push(Request::Subtitles(r));
                }
                Action::Library(r) => {
                    if r == tern_api::library::LibraryRequest::Scan {
                        self.say("library: a scan asked");
                    }
                    self.requests.push(Request::Library(r));
                }
                Action::AskAll { kind, sort } => self.library.ask_all(kind, sort),
                Action::CloseAll => self.library.forget_all(),
                Action::AskEpisodes(show) => self.library.ask_episodes(show),
                Action::CloseEpisodes => self.library.forget_episodes(),
                Action::AskExplore(list) => self.library.ask_explore(list),
                Action::AskExploreDetails(kind, tmdb) => {
                    self.library.ask_explore_details(kind, tmdb)
                }
                Action::AskItem(item) => self.library.ask_item(item),
                Action::AskTop(kind, w) => self.library.set_top(kind, w),
                Action::AskFileInfo(item) => self.library.ask_file_info(item),
                Action::Search(query) => self.library.ask_search(query),
                Action::Power(r) => {
                    self.say(&format!("power: {r:?} asked"));
                    self.requests.push(Request::Power(r));
                }
                Action::Setting(ask) => {
                    let id = self.settings_id();
                    let request = match &ask {
                        Ask::Set { key, value } => SettingsRequest::Set {
                            id,
                            key: key.clone(),
                            value: value.clone(),
                        },
                        Ask::Auto { group, on } => SettingsRequest::Auto {
                            id,
                            group: *group,
                            on: *on,
                        },
                        Ask::Frost(p) => SettingsRequest::Set {
                            id,
                            key: SettingKey::new(frost::KEY),
                            value: Value::Number(i64::from(*p)),
                        },
                    };
                    self.home.settings.asked(id, &ask);
                    self.requests.push(Request::Settings(request));
                }
                Action::Browse(dir) => self.folders.browse(dir),
                // never logged: a draft's password is hidden, its host and path are the user's
                Action::Sources(r) => self.requests.push(Request::Sources(r)),
                // never the title: its kind only, as the core's own lines
                Action::RequestTitle(kind, tmdb) => {
                    self.say(&format!("requests: a {} asked", kind_word(kind)));
                    self.library.ask_request(kind, tmdb);
                }
                Action::RequestSeasons(tmdb, seasons) => {
                    self.say("requests: a show's seasons asked");
                    self.library.ask_seasons(tmdb, seasons);
                }
                Action::ArrStatus => self.library.ask_arr_status(),
                Action::ArrTitleState(kind, tmdb) => self.library.ask_arr_state(kind, tmdb),
                Action::ArrChoices(arr) => self.library.ask_choices(arr.app()),
                Action::Hook(arr, ask) => {
                    self.say(&format!("arr: {} entry, {ask:?} asked", arr.name()));
                    self.library.ask_hook(arr.app(), ask);
                }
                // WireGuard's state, asked every 2 s while it shows: not in the journal
                Action::Setup(r @ SetupRequest::WireGuardStatus { .. }) => {
                    self.requests.push(Request::Setup(r));
                }
                Action::Setup(r) => {
                    // its kind only: never a password, nor the page's code
                    self.say(&format!("setup: {} asked", setup_word(&r)));
                    self.requests.push(Request::Setup(r));
                }
                Action::Backup(r) => {
                    if let Some(said) = crate::backup::asked_line(&r) {
                        self.say(&said);
                    }
                    self.requests.push(Request::Backup(r));
                }
                Action::Frost(p) => {
                    // a core without the setting: kept in memory only
                    if self.core_frost.is_some() {
                        let id = self.settings_id();
                        self.frost_asked.push(id);
                        self.requests.push(Request::Settings(SettingsRequest::Set {
                            id,
                            key: SettingKey::new(frost::KEY),
                            value: Value::Number(i64::from(p)),
                        }));
                    }
                }
            }
        }
        self.dirty |= !quiet;
    }

    /// Something read from the link (not the stop, which the loop handles).
    pub fn on_next(&mut self, next: Next, now: Duration, plane: &mut dyn Plane) {
        match next {
            Next::Event(e) => self.on_event(e, now),
            Next::Plane(PlaneEvent::Ready) => {
                self.dirty = true;
                self.redraw = true;
                if self.set.is_none()
                    && let Some(gpu) = plane.gpu()
                {
                    self.lend(now, gpu);
                }
            }
            Next::Plane(PlaneEvent::Redraw) => {
                self.dirty = true;
                self.redraw = true;
            }
            Next::Stop => {}
        }
    }

    fn on_event(&mut self, e: CoreEvent, now: Duration) {
        match e {
            CoreEvent::Input(InputEvent::Key(k)) => match k.state {
                // the box going down: no key acts, nothing is drawn again for one
                KeyState::Pressed | KeyState::Repeated if self.home.going_down.is_some() => {}
                KeyState::Pressed | KeyState::Repeated => {
                    if let Some(way) = Travel::of(k.key) {
                        self.travel = way;
                    }
                    let actions = self.home.key(k.key, k.state == KeyState::Repeated, now);
                    self.act(actions);
                }
                KeyState::Released => {}
            },
            CoreEvent::Browse(BrowseEvent::Listed { id, listing, .. }) => {
                if let Some((dir, listing)) = self.folders.on_listed(id, listing) {
                    self.home.browser_listed(&dir, listing);
                    self.dirty = true;
                }
            }
            CoreEvent::Library(e) => {
                if self.pictures.on_event(&e, now) {
                    // a picture to upload: a frame for it
                    self.dirty = true;
                }
                for u in self.library.on_event(e, now) {
                    self.on_library(u, now);
                }
            }
            CoreEvent::Playback(p) => {
                let actions = self.home.on_playback(p, now);
                self.act(actions);
            }
            CoreEvent::Settings(e) => self.on_settings(e, now),
            CoreEvent::Power(p) => {
                self.say(&format!("power: {p:?}"));
                self.home.on_power(p, now);
                self.dirty = true;
            }
            // the core's own policies answer the TV
            CoreEvent::Tv(_) => {}
            CoreEvent::Subtitles(e) => {
                let actions = self.home.on_subtitles(e, now);
                self.act(actions);
            }
            CoreEvent::Sources(e) => {
                if self.home.on_sources(e, now) {
                    self.dirty = true;
                }
            }
            // asked every 2 s while it shows: in the journal once it changed (a busy core
            // says nothing of it), never the server; drawn once what shows changed
            CoreEvent::Setup(SetupEvent::WireGuard { id, status }) => {
                let busy = matches!(status, Err(WireGuardError::Busy | WireGuardError::Backlog));
                let said = crate::wireguard::journal(&status);
                if !busy && self.wireguard_said.as_ref() != Some(&said) {
                    self.say(&format!("setup: {said}"));
                    self.wireguard_said = Some(said);
                }
                if self.home.on_wireguard(id, &status, now) {
                    self.dirty = true;
                }
            }
            CoreEvent::Backup(e) => {
                if let Some(said) = crate::backup::news_line(&e) {
                    self.say(&said);
                }
                if self.home.on_backup(&e, now) {
                    self.dirty = true;
                }
            }
            CoreEvent::Setup(e) => {
                self.say(&format!("setup: {}", setup_news(&e)));
                let actions = self.home.on_setup(&e, now);
                self.act(actions);
            }
        }
    }

    /// What came from the library, for Home: drawn again when it changed what shows.
    fn on_library(&mut self, u: Update, now: Duration) {
        match u {
            Update::Row { kind, row, items } => {
                if !self.home.rows_answered(kind, row, items) {
                    return;
                }
            }
            Update::All { kind, sort, list } => self.home.all_answered(kind, sort, list),
            Update::Episodes { show, episodes } => {
                let (changed, actions) = self.home.episodes_answered(show, episodes, now);
                self.act(actions);
                if !changed {
                    return;
                }
            }
            Update::Item(item) => {
                if !self.home.item_changed(&item) {
                    return;
                }
            }
            Update::Details { item, details } => match details {
                Ok(i) => {
                    let (changed, actions) = self.home.item_answered(&i, now);
                    self.act(actions);
                    if !changed {
                        return;
                    }
                }
                Err(_) => {
                    if !self.home.item_unanswered(item) {
                        return;
                    }
                }
            },
            Update::Explore { list, explore } => {
                let actions = self.home.explore_answered(list, explore);
                self.act(actions);
            }
            Update::ExploreChanged { list, error } => {
                let actions = self.home.explore_changed(list, error);
                self.act(actions);
            }
            Update::ExploreDetails {
                kind,
                tmdb_id,
                details,
            } => {
                if !self.home.explore_details_answered(kind, tmdb_id, details) {
                    return;
                }
            }
            Update::Search(results) => {
                if !self.home.search_answered(results) {
                    return;
                }
            }
            Update::RatingsChanged(kind) => {
                // what shows of the kind beyond its rows asked again: the full list, a film's
                // screen, Explore's library films
                if let Some((k, sort)) = self.home.all_open().filter(|(k, _)| *k == kind) {
                    self.library.ask_all(k, sort);
                }
                for id in self.home.rated_items(kind) {
                    self.library.ask_item(id);
                }
                return;
            }
            Update::Artwork { item, choices } => {
                if !self.home.artwork_answered(item, choices) {
                    return;
                }
            }
            Update::ListChanged(kind) => {
                if let Some((k, sort)) = self.home.all_open().filter(|(k, _)| *k == kind) {
                    self.library.ask_all(k, sort);
                }
                // a show's episodes (some removed, from its view or elsewhere), however it
                // was opened (the full list, Search, Explore)
                if kind == tern_api::library::Kind::Shows
                    && let Some(show) = self.home.show_open()
                {
                    self.library.ask_episodes(show);
                }
                return;
            }
            Update::EpisodesChanged(show) => {
                if self.home.show_open() == Some(show) {
                    self.library.ask_episodes(show);
                }
                return;
            }
            Update::Scanning(counts) => {
                if !self.home.scanning(counts, now) {
                    return;
                }
            }
            Update::Matching(progress) => {
                // (the overlay's words take it at their next making)
                self.matching = Some(progress);
                if !self.home.matching(&progress, now) {
                    return;
                }
            }
            Update::Scanned(counts) => {
                self.say(&format!(
                    "library: scanned, {} files ({} new, {} missing), {} places offline",
                    counts.files, counts.new, counts.missing, counts.offline
                ));
                self.home.scanned(counts, now);
                if let Some((kind, sort)) = self.home.all_open() {
                    self.library.ask_all(kind, sort);
                }
                if let Some(show) = self.home.show_open() {
                    self.library.ask_episodes(show);
                }
            }
            Update::ArtworkReset { titles, pictures } => {
                self.say(&format!(
                    "library: artwork reset, {titles} titles to fetch again, {pictures} pictures \
                     removed"
                ));
                let actions = self.home.artwork_reset(titles, now);
                self.act(actions);
            }
            Update::StoreChecked(health) => {
                self.say(match health {
                    tern_api::library::StoreHealth::Sound => "library: database checked, sound",
                    tern_api::library::StoreHealth::Damaged { marks: true } => {
                        "library: database checked, damaged, the marks whole"
                    }
                    tern_api::library::StoreHealth::Damaged { marks: false } => {
                        "library: database checked, damaged, the marks too"
                    }
                });
                self.home.settings.store.checked(health);
            }
            Update::StoreRepairing => {
                self.say("library: database repair asked, the program restarts");
                self.home.settings.store.repairing();
            }
            Update::StoreRepaired(repair) => {
                self.say(&match repair {
                    None => "library: database not repaired, left as it was".to_string(),
                    Some(r) if r.marks_lost == MarksLost::Anew => {
                        "library: database not readable, a new one started".to_string()
                    }
                    Some(r) => format!(
                        "library: database repaired, {} entries to fetch again, marks lost: \
                         {:?}",
                        r.refetched, r.marks_lost
                    ),
                });
                self.home.store_repaired(repair, now);
            }
            Update::Playing { session, item } => {
                let (changed, actions) = self.home.library_playing(session, &item);
                if !actions.is_empty() {
                    self.act(actions);
                }
                if !changed {
                    return;
                }
            }
            Update::Marks { session, marks } => {
                if !self.home.library_marks(session, marks) {
                    return;
                }
            }
            Update::TitleRequested {
                kind,
                tmdb_id,
                result,
            } => {
                // the instance's own message by its length only (`RequestError`'s Debug)
                self.say(&format!(
                    "requests: a {} answered {result:?}",
                    kind_word(kind)
                ));
                if !self.home.title_requested(kind, tmdb_id, result) {
                    return;
                }
            }
            // never the title: its kind and the state's shape only
            Update::ArrTitleState {
                kind,
                tmdb_id,
                state,
                seasons,
            } => {
                if let Err(e) = &state {
                    self.say(&format!(
                        "requests: a {}'s state not had: {e:?}",
                        kind_word(kind)
                    ));
                }
                if !self
                    .home
                    .arr_title_state(kind, tmdb_id, state, seasons, now)
                {
                    return;
                }
            }
            Update::ArrNews { kind, tmdb_id } => {
                self.home.arr_news(kind, tmdb_id);
                return;
            }
            // the instance's names and paths never logged: their counts only
            Update::ArrChoices { app, choices } => {
                self.say(&format!(
                    "arr: {app:?} choices: {:?}",
                    choices
                        .as_ref()
                        .map(|c| (c.profiles.len(), c.folders.len()))
                ));
                if !self.home.arr_choices(app, choices, now) {
                    return;
                }
            }
            Update::ArrStatus(states) => {
                if !self.home.arr_status(states) {
                    return;
                }
            }
            // a failure's own text by its length only (`HookFailure`'s Debug)
            Update::HookPreview { app, result } => {
                self.say(&format!(
                    "arr: {app:?} entry previewed: {:?}",
                    result.as_ref().map(|_| ())
                ));
                if !self.home.hook_preview(app, result) {
                    return;
                }
            }
            Update::HookDone {
                app,
                action,
                result,
            } => {
                self.say(&format!("arr: {app:?} entry {action:?}: {result:?}"));
                if !self.home.hook_done(app, action, result) {
                    return;
                }
            }
            // whether it was read, never its name
            Update::FileInfo { item, info } => {
                if let Err(e) = &info {
                    self.say(&format!("library: a file's information not had: {e:?}"));
                }
                if !self.home.file_answered(item, info) {
                    return;
                }
            }
            // its kind and count only, never the title
            Update::Arrived(a) => {
                self.say(&format!(
                    "library: arrived, a {} ({} files, requested {})",
                    kind_word(a.kind),
                    a.count,
                    a.requested
                ));
                if !self.home.arrived(&a, now) {
                    return;
                }
            }
            Update::Refused { request, refusal } => {
                self.say(&format!("library: refused ({refusal:?})"));
                self.home.library_refused(&request, refusal, now);
            }
        }
        self.dirty = true;
    }

    /// Whether `id` was the last frost change asked (it is then answered: none is left).
    fn frost_answered(&mut self, id: SettingsId) -> Option<bool> {
        let at = self.frost_asked.iter().position(|a| *a == id)?;
        self.frost_asked.drain(..=at);
        Some(self.frost_asked.is_empty())
    }

    /// The frost as the core now has it, shown unless a later change of Home's is still on
    /// its way.
    fn follow_frost(&mut self, settings: &Snapshot, shown: bool) {
        let Some(f) = frost::frost(settings) else {
            return;
        };
        self.core_frost = Some(f);
        if shown && self.home.take_frost(f) {
            self.dirty = true;
        }
    }

    fn on_settings(&mut self, e: SettingsEvent, now: Duration) {
        match e {
            SettingsEvent::Changed { by, settings, .. } => {
                // a change of the core's own or another's, or the answer to Home's
                let last = match by {
                    Some(id) => self
                        .frost_answered(id)
                        .unwrap_or(self.frost_asked.is_empty()),
                    None => self.frost_asked.is_empty(),
                };
                self.follow_frost(&settings, last);
                if self.home.take_switches(&settings) {
                    self.say(&format!(
                        "glass blur {}, debug overlay {}",
                        if self.home.blur { "on" } else { "off" },
                        if self.home.debug_overlay { "on" } else { "off" }
                    ));
                }
                self.home.follow_settings(settings, by);
                self.dirty = true;
            }
            SettingsEvent::Unchanged { id } => {
                if self.frost_answered(id).is_none() {
                    self.home.settings.answered(id);
                }
            }
            SettingsEvent::Refused { id, refusal } => {
                let Some(last) = self.frost_answered(id) else {
                    if self.home.settings.answered(id) {
                        // what was shown goes back to the core's; why, for a moment
                        self.say(&format!("a setting's change refused: {refusal:?}"));
                        self.home.setting_refused(&refusal, now);
                        self.dirty = true;
                    }
                    return;
                };
                let fixed = matches!(refusal, Refusal::Fixed { .. } | Refusal::ReadOnly);
                self.say(&format!("the glass frost refused: {refusal:?}"));
                if let Some(f) = self.core_frost.as_mut() {
                    f.fixed |= fixed;
                }
                if last && let Some(f) = self.core_frost {
                    self.home.take_frost(f);
                }
                self.home.frost_refused(fixed, now);
                self.dirty = true;
            }
        }
    }

    pub fn on_gpu(&mut self, e: GpuEvent, now: Duration, gpu: &mut dyn GpuPlane) {
        match e {
            GpuEvent::Shown {
                buffer,
                flip,
                late_by,
            } => {
                self.last_flip = Some(flip);
                if let Some(f) = self.in_flight.filter(|f| f.buffer == buffer) {
                    self.in_flight = None;
                    self.window.shown += 1;
                    if late_by > 0 {
                        self.window.late += 1;
                    }
                    let mut missed = 0;
                    if let (true, Some(prev)) = (f.continued, self.last_shown) {
                        missed = flip.sequence.saturating_sub(prev + 1);
                        self.window.missed += missed;
                    }
                    self.frames.shown(now, late_by > 0, missed);
                    if f.ahead && late_by > 0 {
                        // one ahead did not hold a frame a flip (`Pace::failed`)
                        self.pace.failed(flip.sequence);
                    }
                    self.last_shown = Some(flip.sequence);
                    // the one drawn ahead of it goes to the core now
                    self.submit_ahead(now, gpu);
                }
            }
            GpuEvent::Released { buffer, why } => {
                if let Some(b) = self.bufs.iter_mut().find(|(id, _)| *id == buffer) {
                    b.1 = true;
                }
                if self.in_flight.is_some_and(|f| f.buffer == buffer) {
                    self.in_flight = None;
                    // never shown: drawn again
                    self.dirty = true;
                    self.redraw = true;
                    self.submit_ahead(now, gpu);
                }
                match why {
                    Release::OffScreen | Release::Hidden | Release::Replaced => {}
                    Release::Refused { errno } => self.once(
                        "refused",
                        &format!("the display refused a frame's commit (errno {errno:?})"),
                    ),
                }
            }
            GpuEvent::Output(o) => {
                if self.output != Some(o) {
                    self.output = Some(o);
                    self.redraw = true;
                    self.say(&format!(
                        "output: {} (period {:.3} ms), {:?}",
                        o.mode.text(),
                        o.period.as_secs_f64() * 1000.0,
                        o.transfer
                    ));
                    self.dirty = true;
                }
            }
            GpuEvent::Revoked { set, why } => {
                if self.set != Some(set) {
                    return;
                }
                self.drop_set();
                self.lend_at = match why {
                    Revoke::Mode => Some(now),
                    // nothing to lend until the display is Ready again
                    Revoke::Closed => None,
                };
                if why == Revoke::Mode {
                    self.lend(now, gpu);
                }
            }
            // the tap is never asked for in v1
            GpuEvent::Video(_) => {}
        }
    }

    fn lend(&mut self, now: Duration, gpu: &mut dyn GpuPlane) {
        self.lend_at = None;
        match gpu.lend() {
            Ok(set) => {
                let id = set.set;
                let bufs: Vec<(BufferId, bool)> =
                    set.buffers.iter().map(|b| (b.info.id, true)).collect();
                let buffer_size = set.buffers.first().map(|b| (b.info.width, b.info.height));
                let size = buffer_size.map(|(w, h)| format!("{w}x{h}"));
                let scale = set
                    .buffers
                    .first()
                    .map_or(1.0, |b| b.info.width as f32 / crate::scene::VIEW_W);
                match self.painter.import_set(set) {
                    Ok(()) => {
                        self.set = Some(id);
                        self.bufs = bufs;
                        self.in_flight = None;
                        self.ahead = None;
                        self.dirty = true;
                        // new buffers (and maybe the pictures' textures let go): nothing of
                        // the last frame is drawn again
                        self.last_scene = None;
                        self.buffer_size = buffer_size;
                        self.say(&format!(
                            "set {}: {} buffers {} lent and imported",
                            id.0,
                            self.bufs.len(),
                            size.unwrap_or_default()
                        ));
                        if self.output.is_none() {
                            self.output = gpu.output();
                        }
                        // the pictures asked at the buffers' size (again, if it changed)
                        for tex in self.pictures.set_scale(scale) {
                            self.painter.free(tex);
                        }
                    }
                    Err(e) => {
                        self.once("import", &format!("FAILED importing the lent buffers: {e}"));
                        self.lend_at = Some(now + LEND_RETRY);
                    }
                }
            }
            // no display: Ready says when there is one
            Err(PlaneError::NotReady) => {}
            Err(PlaneError::Busy) => self.lend_at = Some(now + LEND_RETRY),
            Err(PlaneError::Failed { errno }) => {
                self.once(
                    "lend",
                    &format!("FAILED the core couldn't lend its buffers (errno {errno:?})"),
                );
                self.lend_at = Some(now + LEND_RETRY);
            }
        }
    }

    fn drop_set(&mut self) {
        self.painter.drop_set();
        self.set = None;
        self.bufs.clear();
        self.in_flight = None;
        // its fence closed with it
        self.ahead = None;
        // no frame until another set is lent: what moves goes on from where it was then,
        // its clock not jumped over the gap, and the gap is no row of missed flips
        self.resting = true;
    }

    /// Whether a frame is in flight or one is wanted, or the next turn makes something ready
    /// for the next move: the loop then follows the plane closely.
    pub fn busy(&self) -> bool {
        self.in_flight.is_some()
            || self.ahead.is_some()
            || self.readies()
            || (self.painter.can_draw() && self.set.is_some() && self.wants_frame())
    }

    /// Whether the next turn, with nothing to draw, tells the painter of the rest, makes
    /// one of its programs or prepares a turn ahead (the last two once the move has been
    /// over for a moment, as the rest is told). Never while the plane is off for a file or
    /// there is no GPU plane (those turns end before they come to it), and never while a
    /// frame is wanted.
    fn readies(&self) -> bool {
        let due = self.rest_due(self.ticked);
        let rest = if self.settled {
            self.warming == Warming::AtRest
        } else {
            due
        };
        self.reached && !self.hidden && !self.wants_frame() && (rest || (self.turn_more && due))
    }

    /// Whether the move has been over long enough for the painter to be told of the rest
    /// ([`REST_AFTER`]).
    fn rest_due(&self, now: Duration) -> bool {
        self.drawn_at.is_none_or(|at| now >= at + self.rest_after)
    }

    fn wants_frame(&self) -> bool {
        // pictures to upload or fading in, while Home shows (over a file playing only for the
        // still on the next episode's card)
        let card = |p: &crate::player::Player| p.offer(self.ticked) == Some(Offer::Next);
        let shown = self.home.playing.as_ref().is_none_or(card);
        let pictures = shown && (self.fading || self.pictures.has_uploads());
        self.dirty || self.view.animating() || pictures || self.turn_rest
    }

    /// How long the loop may wait before it must look again.
    pub fn wait(&self, now: Duration) -> Duration {
        if self.readies() && self.settled && !self.turn_more {
            // the next turn makes a program: at once
            return Duration::ZERO;
        }
        if self.busy() {
            return FRAME_WAIT;
        }
        let mut wait = IDLE_WAIT;
        // the painter is told of the rest once the move has been over for a moment (never
        // while a frame is wanted: that turn draws, or with no set to draw into, waits for
        // one, and the rest is told only after a frame)
        if self.reached
            && !self.hidden
            && !self.settled
            && !self.wants_frame()
            && let Some(at) = self.drawn_at
        {
            wait = wait.min((at + self.rest_after).saturating_sub(now));
        }
        if let Some(at) = self.home.next_deadline(now) {
            wait = wait.min(at.saturating_sub(now));
        }
        if let Some(at) = self.lend_at {
            wait = wait.min(at.saturating_sub(now));
        }
        if let Some(at) = self.library.next_deadline() {
            wait = wait.min(at.saturating_sub(now));
        }
        if let Some(at) = self.pictures.next_deadline() {
            wait = wait.min(at.saturating_sub(now));
        }
        // a picture is with its thread, which can't wake the loop: looked for shortly
        if self.pictures.preparing() {
            wait = wait.min(PREPARE_WAIT);
        }
        // a picture ahead of the focus goes up once this refresh is over
        if self.ahead_waits() {
            let period = self
                .output
                .map_or(Duration::from_micros(16_667), |o| o.period);
            let at = self.ahead_at.map_or(now, |at| at + period);
            wait = wait.min(at.saturating_sub(now));
        }
        if let Some(o) = &self.overlay {
            wait = wait.min(o.next.saturating_sub(now));
        }
        // the clock's next minute
        if let Some(s) = self.home.wall {
            wait = wait.min(Duration::from_secs(u64::from(60 - s % 60)));
        }
        wait.max(Duration::from_millis(1))
    }

    /// The next flip after now: its place in the flips (none before the first flip is
    /// known), when it is due (the last flip and the period, else a period from now), and
    /// the period.
    fn next_flip(&self, now: Duration, gpu: &dyn GpuPlane) -> (Option<u64>, Duration, Duration) {
        let flip = gpu.last_flip().or(self.last_flip);
        let period = self
            .output
            .map(|o| o.period)
            .or(flip.map(|f| f.period))
            .filter(|p| !p.is_zero())
            .unwrap_or(Duration::from_micros(16_667));
        match flip {
            Some(f) if now >= f.at => {
                let k = (now - f.at).as_nanos() / period.as_nanos().max(1) + 1;
                let ahead = period.as_nanos() * k;
                (
                    Some(f.sequence + k as u64),
                    f.at + Duration::from_nanos(ahead as u64),
                    period,
                )
            }
            Some(f) => (Some(f.sequence + 1), f.at.max(now) + period, period),
            None => (None, now + period, period),
        }
    }

    /// The flip a frame begun now is drawn for with nothing in flight, `spent` of CPU time
    /// gone on it already: the first it can be finished for (`Pace::aim`); its target, when
    /// it is due, the period.
    fn aim(&self, now: Duration, spent: f64, gpu: &dyn GpuPlane) -> (Target, Duration, Duration) {
        let (seq, next, period) = self.next_flip(now, gpu);
        let (on, at) = self.pace.aim(now, spent, next, period);
        let target = match seq {
            Some(s) => Target::Flip { sequence: s + on },
            None => Target::Next,
        };
        (target, at, period)
    }

    /// The flip a frame drawn ahead of the one in flight (`flight`) is for: the one after
    /// the flip that one is shown at, at the earliest; its place in the flips, when it is
    /// due, the period. None before any flip is known.
    fn aim_ahead(
        &self,
        now: Duration,
        flight: InFlight,
        gpu: &dyn GpuPlane,
    ) -> Option<(u64, Duration, Duration)> {
        let (seq, next, period) = self.next_flip(now, gpu);
        let n = seq?;
        let shown = flight.target.map_or(n, |t| t.max(n));
        let target = shown + 1;
        let on = u32::try_from(target - n).ok()?;
        Some((target, next + period * on, period))
    }

    /// The debug overlay as the core's switch has it: begun (its sampler started, the GPU
    /// timed by pass) or ended; its words made again when due, Home drawn when they changed.
    fn sync_overlay(&mut self, now: Duration) {
        match (self.home.debug_overlay, self.overlay.is_some()) {
            (true, false) => {
                let sampler = match Sampler::start() {
                    Ok(s) => Some(s),
                    Err(e) => {
                        self.once("sampler", &e);
                        None
                    }
                };
                self.overlay = Some(Overlay {
                    sampler,
                    system: None,
                    layer: Layer::new(),
                    next: now,
                });
                self.painter.time_passes(true);
            }
            (false, true) => {
                // the sampler's thread joined here
                self.overlay = None;
                self.painter.time_passes(false);
                self.dirty = true;
            }
            (true, true) | (false, false) => {}
        }
        let Some(o) = self.overlay.as_mut() else {
            return;
        };
        if now < o.next {
            return;
        }
        o.next = (o.next + overlay::EVERY).max(now);
        if let Some(s) = o.sampler.as_ref().and_then(Sampler::latest) {
            o.system = Some(s);
        }
        let system = o.system.clone();
        let facts = Facts {
            summary: self.frames.summary(now),
            output: self.output,
            buffers: self.buffer_size,
            frame: self.last_stats,
            uploads: self.last_uploads,
            picture_bytes: self.pictures.bytes(),
            picture_budget: pictures::BUDGET_BYTES,
            textures: self.pictures.textures(),
            frost: self.home.frost_percent,
            blur: self.home.blur,
            system: system.as_ref(),
            scan: self.home.scan,
            matching: self.matching,
        };
        let layer = overlay::layer(&self.fonts, &overlay::lines(&facts));
        if let Some(o) = self.overlay.as_mut()
            && o.layer != layer
        {
            o.layer = layer;
            self.dirty = true;
        }
    }

    /// Moves Home on: lends, ends what ran out, draws and submits a frame when one is due,
    /// takes the plane off when nothing shows over a file.
    pub fn tick(&mut self, now: Duration, plane: &mut dyn Plane) {
        self.ticked = now;
        // the time of day and the day first (after a sleep both have gone on): what is told by
        // the day below is told by this one
        let (wall, today) = self.clock.now().unzip();
        let moved = self.home.set_today(today) | self.home.set_wall(wall);
        let (changed, actions) = self.home.tick(now);
        if changed {
            self.dirty = true;
        }
        // the clock's minute changed: drawn where it shows (Home's bar, the player's overlay)
        // and with it the day, which says when a series' next episode comes
        if moved && (self.home.playing.is_none() || self.home.player_shows(now)) {
            self.dirty = true;
        }
        self.library.tick(now);
        // the pictures the focus is likely to reach next, told the store when they change:
        // asked, prepared and uploaded before a frame wants them (`crate::pictures`)
        if !self.nothing_ahead {
            layout::near_keys(&self.home, self.travel, &mut self.near_next);
            if self.near_next != self.near {
                self.pictures.ahead(&self.near_next);
                std::mem::swap(&mut self.near, &mut self.near_next);
            }
        }
        // the pictures their thread has looked through: uploaded with the next frame
        self.pictures.collect();
        self.pictures.pump(now);
        if !actions.is_empty() {
            self.act(actions);
        }
        // an answer or an event may have changed a list under its bar
        if self.dirty {
            self.home.settle_lists();
        }
        self.view.sync(&self.home, now);
        for t in self.painter.gpu_times() {
            self.window.gpu.push(t.total);
            self.frames.gpu(now, t);
            self.pace.gpu(t.total, t.cpu);
        }
        self.sync_overlay(now);
        self.reached = false;
        // a file plays with nothing over it (the overlay off): the plane off
        let nothing_over = self.home.playing.is_some()
            && !self.home.player_shows(now)
            && self.home.toast.is_none()
            && self.overlay.is_none()
            && !self.view.animating();
        if nothing_over {
            if !self.hidden {
                match plane.hide() {
                    Ok(()) => {
                        self.hidden = true;
                        self.last_scene = None;
                        // a frame drawn ahead is not shown: its buffer is the UI's still
                        if let Some(a) = self.ahead.take()
                            && let Some(b) = self.bufs.iter_mut().find(|(id, _)| *id == a.buffer)
                        {
                            b.1 = true;
                        }
                    }
                    Err(e) => self.once("hide", &format!("the plane couldn't be taken off: {e:?}")),
                }
            }
            self.dirty = false;
            // no scene stays on screen: nothing to tell the painter of, and nothing is
            // made ready while the file plays (the loop waits as it did)
            self.settled = true;
            self.report(now, plane);
            return;
        }
        let Some(gpu) = plane.gpu() else {
            self.once(
                "no gpu",
                "FAILED the core offers no GPU plane: nothing is drawn",
            );
            return;
        };
        if self.lend_at.is_some_and(|at| now >= at) && self.set.is_none() {
            self.lend(now, gpu);
        }
        self.reached = true;
        if self.wants_frame() {
            self.draw(now, gpu);
        } else if self.turn_more && self.rest_due(now) {
            // before the rest's own work, once the move has been over for a moment (a key
            // that follows at once does not meet it): a turn may begin at the next key
            self.turn_ahead();
        } else if !self.settled {
            // the move is over: what the painter can make ready for the next one, once,
            // when it has been over for a moment (a key that follows at once does not
            // meet it); pictures ahead of the focus go up meanwhile, as they are bounded
            if self.rest_due(now) {
                self.settle();
            } else {
                self.upload_ahead_at_rest(now, gpu);
            }
        } else if self.warming == Warming::AtRest {
            // one program a turn, before anything else that waits for a rest
            if !self.painter.warm_more() {
                self.warming = Warming::Done;
            }
        } else {
            self.upload_ahead_at_rest(now, gpu);
        }
        self.report(now, plane);
    }

    /// The audit's: the picture store.
    #[cfg(test)]
    pub(crate) fn pictures_mut(&mut self) -> &mut Pictures {
        &mut self.pictures
    }

    /// Whether the next turn makes one of the painter's programs (nothing to draw, some
    /// left): the audit gives those turns no time of its scenarios'.
    #[cfg(test)]
    pub(crate) fn warming(&self) -> bool {
        self.warming == Warming::AtRest && !self.wants_frame()
    }

    /// Whether the painter is still to be told of this rest (the tests' and the audit's,
    /// which let the time pass: the front is not busy while it waits for that).
    #[cfg(test)]
    pub(crate) fn owes_rest(&self) -> bool {
        self.reached && !self.hidden && !self.settled && !self.wants_frame()
    }

    /// The audit's: the painter is told of a rest as the move ends, as it was when the
    /// scripts' frames were recorded (a file's position on screen follows their time).
    #[cfg(test)]
    pub(crate) fn rest_at_once(&mut self) {
        self.rest_after = Duration::ZERO;
    }

    /// The tests' and the audit's: nothing is prepared ahead of the focus from here on.
    #[cfg(test)]
    pub(crate) fn nothing_ahead(&mut self) {
        self.nothing_ahead = true;
        self.near.clear();
        self.pictures.ahead(&[]);
    }

    /// With nothing to draw and no frame on its way: one more thing made ready for a
    /// pane's turn over the frame that shows (`Painter::turn_ahead`), until there is none.
    fn turn_ahead(&mut self) {
        if self.in_flight.is_some() || self.ahead.is_some() {
            return;
        }
        self.turn_more = match self.last_scene.as_ref().filter(|s| s.turn.is_some()) {
            None => false,
            Some(scene) => match self.painter.turn_ahead(scene) {
                Ok(more) => more,
                Err(e) => {
                    self.once("turn ahead", &format!("FAILED preparing a turn: {e}"));
                    false
                }
            },
        };
    }

    /// The first turn with nothing to draw after a frame: the painter told that the scene
    /// it drew last stays (`Painter::at_rest`), once the frame is off the GPU's hands.
    fn settle(&mut self) {
        if self.in_flight.is_some() || self.ahead.is_some() {
            return;
        }
        self.settled = true;
        let Some(scene) = &self.last_scene else {
            return;
        };
        if let Err(e) = self.painter.at_rest(scene) {
            self.once("at rest", &format!("FAILED preparing the next move: {e}"));
        }
    }

    /// With nothing to draw and no frame on its way: one picture ahead of the focus to the
    /// GPU, one a refresh at most and none that would take longer than [`AHEAD_REST_MS`] (a
    /// key pressed meanwhile waits that long for its frame to begin).
    fn upload_ahead_at_rest(&mut self, now: Duration, gpu: &dyn GpuPlane) {
        if !self.pictures.has_ahead_uploads()
            || !self.painter.can_draw()
            || self.in_flight.is_some()
            || self.ahead.is_some()
            || self.home.playing.is_some()
        {
            return;
        }
        let period = self.next_flip(now, gpu).2;
        if self.ahead_at.is_some_and(|at| now < at + period) {
            return;
        }
        let stopwatch = self.stopwatch;
        let painter = &mut self.painter;
        let done = self
            .pictures
            .upload_ahead(now, AHEAD_REST_MS, |tex, image, prepared| {
                let lap = stopwatch.start(Part::Uploads);
                painter.upload(tex, image, prepared)?;
                Ok(lap.ms())
            });
        if done.is_some() {
            self.ahead_at = Some(now);
            for tex in self.pictures.evict() {
                self.painter.free(tex);
            }
        }
    }

    /// Whether a picture ahead of the focus is uploaded once the refresh is over (the
    /// loop looks again then). Never while a frame is wanted: that turn goes to the draw,
    /// which with no set to draw into does nothing, never to the upload.
    fn ahead_waits(&self) -> bool {
        !self.wants_frame()
            && self.home.playing.is_none()
            && self.in_flight.is_none()
            && self.ahead.is_none()
            && self.painter.can_draw()
            && self.pictures.ahead_upload_within(AHEAD_REST_MS)
    }

    fn draw(&mut self, now: Duration, gpu: &mut dyn GpuPlane) {
        if !self.painter.can_draw() || self.set.is_none() || self.ahead.is_some() {
            return;
        }
        let period = self.next_flip(now, gpu).2;
        if self.in_flight.is_none() && !self.view.animating() {
            self.pace.rest();
        }
        // a frame waits for its flip: the next is drawn now only where frames are drawn one
        // ahead (`crate::pace`), else once that one is on screen
        if self.in_flight.is_some() && !self.pace.wants_ahead(period) {
            return;
        }
        let Some(buffer) = self.bufs.iter().find(|(_, ours)| *ours).map(|(b, _)| *b) else {
            return;
        };
        // with a frame in flight: the flip the next would be for, and whether it could be
        // drawn for it at all, before anything is uploaded for it
        let flight = match self.in_flight {
            None => None,
            Some(flight) => {
                let Some((sequence, at, period)) = self.aim_ahead(now, flight, gpu) else {
                    return;
                };
                if !self.pace.fits(now, 0.0, at) {
                    // the GPU would not be done with it in time: once that one is shown
                    self.pace.failed(sequence);
                    return;
                }
                Some((sequence, at, period))
            }
        };
        // a couple of pictures to the GPU, timed, before the frame that shows them and
        // before it is aimed: the time they take is the frame's. None while pictures
        // uploaded before still wait for their frame (it did not fit after them): a frame
        // is drawn between two rounds of uploads, always
        let mut spent = 0.0;
        if self.pictures.fresh() == 0 {
            let whole = self.stopwatch.start(Part::Uploads);
            let stopwatch = self.stopwatch;
            let first = self.next_flip(now, gpu).1;
            let painter = &mut self.painter;
            self.pictures.upload(first, |tex, image, prepared| {
                let lap = stopwatch.start(Part::Uploads);
                painter.upload(tex, image, prepared)?;
                Ok(lap.ms())
            });
            spent = whole.ms();
        }
        let uploads = u32::try_from(self.pictures.fresh()).unwrap_or(u32::MAX);
        // nothing this frame wants went up, and no frame waits for its flip: one picture
        // ahead of the focus, where this frame has the time to spare for it and still makes
        // the next flip
        if flight.is_none()
            && uploads == 0
            && self.home.playing.is_none()
            && self.pictures.has_ahead_uploads()
        {
            let next = self.next_flip(now, gpu).1;
            let spare = self.pace.spare(now, spent, next) - AHEAD_SPARE_MS;
            if spare > 0.0 {
                let stopwatch = self.stopwatch;
                let painter = &mut self.painter;
                let done = self
                    .pictures
                    .upload_ahead(now, spare, |tex, image, prepared| {
                        let lap = stopwatch.start(Part::Uploads);
                        painter.upload(tex, image, prepared)?;
                        Ok(lap.ms())
                    });
                spent += done.unwrap_or(0.0);
            }
        }
        let (target, at, period) = match flight {
            None => self.aim(now, spent, gpu),
            Some((sequence, at, period)) => {
                if !self.pace.fits(now, spent, at) {
                    // the uploads took its time: drawn once the one in flight is shown,
                    // and nothing more is uploaded until then
                    return;
                }
                (Target::Flip { sequence }, at, period)
            }
        };
        // the pictures uploaded since the last frame come in with this frame's own flip
        self.pictures.restamp(at);
        let continued = !self.resting;
        if self.resting {
            // the motion starts now: its first frame a period in
            self.view.restart(at.saturating_sub(period));
        }
        self.view.step(at);
        let laying = self.stopwatch.start(Part::Layout);
        let mut own = layout::scene_with(
            &self.home,
            &self.view,
            &self.fonts,
            &self.pictures,
            at,
            self.transfer(),
        );
        self.pictures.resolve(&mut own);
        // a change of screen: what was on screen fades out under it, from where it was
        if self.view.leaving() {
            let mut shown = self.last_scene.take();
            if let Some(s) = shown.as_mut().filter(|_| self.last_overlaid) {
                s.layers.pop();
            }
            self.view.leave(shown);
        }
        let mut scene = self.view.blend(own);
        // where a turn is (`crate::once`) is said only while Settings moves and in the frame
        // it comes to rest in; the frame after that is drawn whole, so what stays on screen
        // is no mix of what was blurred before. None while a screen fades under this one
        // (its layers are among the frame's).
        if self.view.turning() {
            scene.turn = None;
        }
        self.turn_rest = false;
        if let Some(t) = scene.turn.as_mut().filter(|t| t.now.is_some()) {
            let moving = !self.view.settings.settled();
            if moving || self.turn_moved {
                self.turn_rest = !moving;
            } else {
                t.now = None;
            }
            self.turn_moved = moving;
        } else {
            self.turn_moved = false;
        }
        if self.view.turning() {
            // the pictures of the screen fading out kept on the GPU while they show
            self.pictures.hold(&mut scene);
        }
        for tex in self.pictures.evict() {
            self.painter.free(tex);
        }
        self.pictures.pump(now);
        self.fading = self.pictures.animating(at);
        let overlaid = if let Some(o) = &self.overlay {
            // drawn last, over everything
            scene.layers.push(o.layer.clone());
            true
        } else {
            false
        };
        if !self.redraw && self.last_scene.as_ref() == Some(&scene) {
            // nothing would change on screen: no frame
            self.dirty = false;
            self.resting = !self.view.animating();
            if self.window.began.is_some() {
                self.window.alike += 1;
            }
            return;
        }
        let front_ms = laying.ms();
        let rendered = match self.painter.render(buffer, &mut scene) {
            Ok(r) => r,
            Err(e) => {
                self.once("render", &format!("FAILED drawing a frame: {e}"));
                return;
            }
        };
        if self.warming == Warming::BeforeTheFirstFrame {
            self.warming = Warming::AtRest;
        }
        self.settled = false;
        if let Some(e) = rendered.gl_error {
            self.once("gl error", &format!("GL error {e:#06x} drawing a frame"));
        }
        self.pace.drawn(
            now + Duration::from_secs_f64((spent + front_ms).max(0.0) / 1000.0),
            front_ms,
        );
        let sequence = match target {
            Target::Flip { sequence } => Some(sequence),
            Target::Next => None,
        };
        let late = gpu.counters().late;
        let drawn = |f: &mut Front, scene: Scene| {
            f.dirty = false;
            f.hidden = false;
            f.resting = !f.view.animating();
            if f.window.began.is_none() {
                f.window.began = Some(now);
                f.window.core_late_at_start = late;
            }
            f.window.drawn += 1;
            f.window.cpu.push(rendered.cpu_ms);
            f.window.layout.push(front_ms);
            f.frames.drawn(now, rendered.cpu_ms);
            f.last_stats = rendered.stats;
            f.last_uploads = uploads;
            f.turn_more = scene.turn.is_some();
            f.drawn_at = Some(now);
            f.last_scene = Some(scene);
            f.last_overlaid = overlaid;
            f.redraw = false;
        };
        if let (Some(_), Some(target)) = (self.in_flight, sequence) {
            // drawn ahead: the UI's until the one in flight is on screen
            if let Some(b) = self.bufs.iter_mut().find(|(id, _)| *id == buffer) {
                b.1 = false;
            }
            drawn(self, scene);
            self.window.ahead += 1;
            self.ahead = Some(Ahead {
                buffer,
                fence: rendered.fence,
                target,
                continued,
            });
            return;
        }
        let flight = InFlight {
            buffer,
            continued,
            target: sequence,
            ahead: false,
        };
        if self.submit(now, gpu, flight, rendered.fence) {
            drawn(self, scene);
        }
    }

    /// The frame drawn ahead handed to the core, the one before it being on screen (or
    /// never to be).
    fn submit_ahead(&mut self, now: Duration, gpu: &mut dyn GpuPlane) {
        let Some(a) = self.ahead.take() else {
            return;
        };
        // for the flip it was drawn for; where the one before it was shown a flip late (or
        // not at all) that one is past, and it goes out for the next: the one slow frame is
        // the late one, this one is not a second
        let next = self.next_flip(now, gpu).0;
        let flight = InFlight {
            buffer: a.buffer,
            continued: a.continued,
            target: Some(next.map_or(a.target, |n| n.max(a.target))),
            ahead: true,
        };
        if !self.submit(now, gpu, flight, a.fence) {
            // not taken: what it held is drawn again
            self.dirty = true;
            self.redraw = true;
            self.last_scene = None;
        }
    }

    /// A drawn buffer handed to the core for its flip: whether it took it. Refused, the
    /// buffer is the UI's still (or the core's until its release, where it says so), and
    /// the set is dropped where it is gone.
    fn submit(
        &mut self,
        now: Duration,
        gpu: &mut dyn GpuPlane,
        flight: InFlight,
        fence: Option<std::os::fd::OwnedFd>,
    ) -> bool {
        let buffer = flight.buffer;
        let submit = Submit {
            buffer,
            fence,
            target: flight
                .target
                .map_or(Target::Next, |sequence| Target::Flip { sequence }),
        };
        let ours = |f: &mut Front, yes: bool| {
            if let Some(b) = f.bufs.iter_mut().find(|(id, _)| *id == buffer) {
                b.1 = yes;
            }
        };
        match gpu.submit(submit) {
            Ok(()) => {
                ours(self, false);
                self.in_flight = Some(flight);
                true
            }
            Err(SubmitError::InUse) => {
                // the core's until its Released (the CPU path's last frame at the start)
                ours(self, false);
                false
            }
            Err(e @ (SubmitError::NotReady | SubmitError::Revoked | SubmitError::Unknown)) => {
                self.say(&format!(
                    "submit refused ({e:?}): the set's imports dropped"
                ));
                self.drop_set();
                self.lend_at = match e {
                    SubmitError::NotReady => None,
                    SubmitError::Revoked | SubmitError::Unknown | SubmitError::InUse => {
                        Some(now + LEND_RETRY)
                    }
                };
                false
            }
        }
    }

    /// The smoothness line, once a window of [`REPORT_EVERY`] with frames in it has passed.
    fn report(&mut self, now: Duration, plane: &mut dyn Plane) {
        let Some(began) = self.window.began else {
            return;
        };
        if now < began + REPORT_EVERY {
            return;
        }
        let core_late = plane.gpu().map(|g| {
            g.counters()
                .late
                .saturating_sub(self.window.core_late_at_start)
        });
        let w = std::mem::take(&mut self.window);
        let period = self.output.map_or(String::from("unknown"), |o| {
            format!("{:.3} ms", o.period.as_secs_f64() * 1000.0)
        });
        let p = self.pictures.take_stats();
        let pictures = format!(
            "; pictures {} uploaded (cpu {} ms, at most {} a frame; {} before a frame wanted \
             them, {} of those drawn since), {:.1} MB in {} textures, {} let go",
            p.uploads,
            stats(&p.upload_ms),
            p.most_in_a_frame,
            p.ahead,
            p.ahead_drawn,
            self.pictures.bytes() as f64 / (1024.0 * 1024.0),
            self.pictures.textures(),
            p.evicted,
        );
        self.lines.push(format!(
            "gpu-home: {:.1} s: {} frames drawn ({} ahead), {} shown, {} alike not drawn, {} late \
             (core {}), {} flips missed while moving; gpu {} ms; cpu {} ms; layout {} ms; \
             refresh period {period}{pictures}",
            now.saturating_sub(began).as_secs_f64(),
            w.drawn,
            w.ahead,
            w.shown,
            w.alike,
            w.late,
            core_late.map_or("n/a".to_string(), |l| l.to_string()),
            w.missed,
            stats(&w.gpu),
            stats(&w.cpu),
            stats(&w.layout),
        ));
    }

    /// The plane's buffers given back at the end.
    pub fn finish(&mut self, plane: &mut dyn Plane) {
        self.drop_set();
        if plane.hide().is_err() {
            self.say("the plane couldn't be taken off at the end");
        }
    }

    /// The set's buffers and which are the UI's (for the tests).
    #[cfg(test)]
    pub fn buffers(&self) -> &[(BufferId, bool)] {
        &self.bufs
    }

    #[cfg(test)]
    pub fn in_flight(&self) -> Option<BufferId> {
        self.in_flight.map(|f| f.buffer)
    }

    #[cfg(test)]
    pub fn set(&self) -> Option<SetId> {
        self.set
    }

    #[cfg(test)]
    pub fn hidden(&self) -> bool {
        self.hidden
    }

    #[cfg(test)]
    pub fn current_transfer(&self) -> Transfer {
        self.transfer()
    }
}

/// A number that differs from one start to the next (std's own random hash keys).
/// A kind in a journal line.
/// A setup request's kind, for the journal.
fn setup_word(r: &tern_api::setup::SetupRequest) -> &'static str {
    use tern_api::setup::SetupRequest as R;
    match r {
        R::Start { .. } => "a setup page",
        R::End { .. } => "the setup page's end",
        R::Finish { .. } => "set up",
        R::SshStatus { .. } => "SSH's status",
        R::SshSwitch { on: true, .. } => "SSH on",
        R::SshSwitch { on: false, .. } => "SSH off",
        R::SshPassword { .. } => "a new SSH password",
        R::WireGuardStatus { .. } => "WireGuard's status",
        R::WireGuardImport { .. } => "a WireGuard config",
        R::WireGuardSwitch { on: true, .. } => "WireGuard on",
        R::WireGuardSwitch { on: false, .. } => "WireGuard off",
        R::WireGuardRemove { .. } => "WireGuard's config removed",
    }
}

/// The setup's news, for the journal: never the page's address or code.
fn setup_news(e: &tern_api::setup::SetupEvent) -> String {
    use tern_api::setup::SetupEvent as E;
    match e {
        E::Started { session, .. } => {
            format!("the setup page open for {} s", session.expires_in.as_secs())
        }
        E::Ended { reason, .. } => format!("the setup page ended: {reason:?}"),
        E::Section { section, result } => format!("{section:?} saved: {result:?}"),
        E::Done { done, .. } => format!("set up: {done}"),
        E::Ssh { status, .. } => format!("SSH: {status:?}"),
        E::WireGuard { status, .. } => crate::wireguard::journal(status),
        E::Refused { error, .. } => format!("refused: {error:?}"),
    }
}

fn kind_word(kind: tern_api::library::Kind) -> &'static str {
    match kind {
        tern_api::library::Kind::Films => "film",
        tern_api::library::Kind::Shows => "show",
    }
}

fn seed() -> u64 {
    use std::hash::{BuildHasher, Hasher};
    std::collections::hash_map::RandomState::new()
        .build_hasher()
        .finish()
}

/// "avg 2.91, p99 3.40" of a list of milliseconds, or "n/a".
fn stats(v: &[f64]) -> String {
    if v.is_empty() {
        return "n/a".to_string();
    }
    let mut s = v.to_vec();
    s.sort_by(f64::total_cmp);
    let avg = s.iter().sum::<f64>() / s.len() as f64;
    let p99 = s[((s.len() as f64 * 0.99).ceil() as usize).clamp(1, s.len()) - 1];
    format!("avg {avg:.2}, p99 {p99:.2}")
}

#[cfg(test)]
mod tests;
