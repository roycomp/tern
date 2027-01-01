// SPDX-License-Identifier: MIT
// Copyright (C) 2026-present Tern (https://github.com/roycomp/tern)

//! What moves on screen, apart from what Home decided: a spring for each value that glides
//! (a bar item widening, the focus's glow, a row's and the page's scroll, a menu, a message,
//! the player's overlay, bar and lists, the folder browser's grid, a shelf's full list and its
//! sort chooser, a show's episodes and its season chooser, the hero's change from one title to
//! the next, and a change of screen). [`View::sync`] gives them their targets from Home after
//! each change; [`View::step`] moves them to a frame's time. Home redraws while any of them
//! moves ([`View::animating`]) and not at all once they rest.

use std::collections::HashMap;
use std::time::Duration;

use std::cell::Cell;

use tern_api::library::{ItemId, PictureId};

use crate::busy::Ring;
use crate::home::{
    COLLECTION, ExploreAt, Focus, HeroButton, Home, Item, Overlay, PAGES, ROWS, Tab,
};
use crate::layout;
use crate::motion::{Spring, speed};
use crate::options::{Options, Scope};
use crate::player::{Control, ListKind, Offer};
use crate::scene::{Layer, Scene, Shade, Shape};
use crate::scrollbar::ListId;

/// A tile: its page (a shelf, a collection's view: `crate::home::PAGES`), row and column; the
/// browser's are (`BROWSER`, its folder's depth, its index), the full list's (`FULL`, 0, its
/// index).
pub type TileId = (usize, usize, usize);
pub const BROWSER: usize = PAGES;
pub const FULL: usize = 4;
/// A show's episodes: (`EPISODES`, the season's index, the episode's).
pub const EPISODES: usize = 5;
/// Explore's titles: (`EXPLORE`, the row, the title's index), the half shown's.
pub const EXPLORE: usize = 6;
/// The Search tab's results: (`SEARCH`, 0, the result's index).
pub const SEARCH: usize = 7;

/// The Search tab's springs: the keyboard's lens (its first column, row and width in
/// columns) and whether the keys have the focus (0 to 1); the results' scroll, in pixels.
pub struct SearchSprings {
    pub kb_col: Spring,
    pub kb_row: Spring,
    pub kb_w: Spring,
    pub kb_focus: Spring,
    pub scroll: Spring,
}

impl SearchSprings {
    fn new() -> SearchSprings {
        SearchSprings {
            kb_col: Spring::new(0.0, speed::MOVE),
            kb_row: Spring::new(0.0, speed::MOVE),
            kb_w: Spring::new(1.0, speed::MOVE),
            kb_focus: Spring::fade(0.0, speed::FADE),
            scroll: Spring::pixels(0.0, speed::MOVE),
        }
    }

    fn all_mut(&mut self) -> [&mut Spring; 5] {
        [
            &mut self.kb_col,
            &mut self.kb_row,
            &mut self.kb_w,
            &mut self.kb_focus,
            &mut self.scroll,
        ]
    }

    fn all(&self) -> [&Spring; 5] {
        [
            &self.kb_col,
            &self.kb_row,
            &self.kb_w,
            &self.kb_focus,
            &self.scroll,
        ]
    }

    fn sync(&mut self, home: &Home) {
        let s = &home.search;
        let (col, w) = s.kb.focus_span();
        self.kb_col.to(f32::from(col));
        self.kb_row.to(s.kb.row as f32);
        self.kb_w.to(f32::from(w));
        target(
            &mut self.kb_focus,
            home.focus == Focus::Search
                && s.at == crate::search::At::Keys
                && home.overlay.is_none(),
        );
        self.scroll.to(home.list_scroll(ListId::Search));
    }
}

/// The card of the next episode, as it shows (and as it fades out once the player is on to
/// that episode).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct UpNext {
    pub item: tern_api::library::Item,
    /// The seconds until it starts by itself, when known.
    pub starts_in: Option<u64>,
}

/// The player's springs: the overlay, the thin bar, each control's focus, the file's facts
/// showing, a list opening and its lens and scroll (in items), what an episode offers.
pub struct PlaySprings {
    pub overlay: Spring,
    pub bar: Spring,
    pub controls: [Spring; 4],
    pub info: Spring,
    pub popup: Spring,
    /// The focused item and the list's first item shown: over video they jump, never
    /// glide (fades only, at 24 Hz): springs at rest on their target.
    pub pop_lens: Spring,
    pub pop_scroll: Spring,
    /// The item the focus left, and the fade from its lens to the new one's (0 to 1).
    pub pop_was: f32,
    pub pop_fade: Spring,
    /// The button that skips the title sequence, and the next episode's card.
    pub skip_intro: Spring,
    pub up_next: Spring,
    pub card: Option<Box<UpNext>>,
    /// The list the springs last followed (a new one snaps them).
    popup_kind: Option<ListKind>,
}

impl PlaySprings {
    fn new() -> PlaySprings {
        PlaySprings {
            overlay: Spring::fade(0.0, speed::FADE),
            bar: Spring::fade(0.0, speed::FADE),
            controls: fades(speed::WIDEN),
            info: Spring::fade(0.0, speed::FADE),
            popup: Spring::fade(0.0, speed::FADE),
            pop_lens: Spring::new(0.0, speed::MOVE),
            pop_scroll: Spring::new(0.0, speed::MOVE),
            pop_was: 0.0,
            pop_fade: Spring::fade(1.0, speed::FADE),
            skip_intro: Spring::fade(0.0, speed::FADE),
            up_next: Spring::fade(0.0, speed::FADE),
            card: None,
            popup_kind: None,
        }
    }

    fn all_mut(&mut self) -> impl Iterator<Item = &mut Spring> {
        self.controls.iter_mut().chain([
            &mut self.overlay,
            &mut self.bar,
            &mut self.info,
            &mut self.popup,
            &mut self.pop_lens,
            &mut self.pop_scroll,
            &mut self.pop_fade,
            &mut self.skip_intro,
            &mut self.up_next,
        ])
    }

    fn all(&self) -> impl Iterator<Item = &Spring> {
        self.controls.iter().chain([
            &self.overlay,
            &self.bar,
            &self.info,
            &self.popup,
            &self.pop_lens,
            &self.pop_scroll,
            &self.pop_fade,
            &self.skip_intro,
            &self.up_next,
        ])
    }

    fn sync(&mut self, home: &Home, now: Duration) {
        let Some(p) = &home.playing else {
            // Home is back: nothing of the player fades over it
            for s in self.all_mut() {
                s.snap(0.0);
            }
            self.popup_kind = None;
            self.card = None;
            return;
        };
        let overlay = p.overlay_visible(now);
        target(&mut self.overlay, overlay);
        target(&mut self.bar, p.bar_visible(now) && !overlay);
        for c in Control::ALL {
            target(&mut self.controls[c.index()], overlay && p.control == c);
        }
        target(&mut self.info, p.info_visible(now));
        let offer = p.offer(now);
        target(&mut self.skip_intro, offer == Some(Offer::Intro));
        target(&mut self.up_next, offer == Some(Offer::Next));
        // kept as it was while it fades out: the player may be on to that episode by then
        if let Some(item) = p.up_next().filter(|_| offer == Some(Offer::Next)) {
            let starts_in = p.starts_in();
            match self.card.as_mut().filter(|c| c.item == *item) {
                Some(c) => c.starts_in = starts_in,
                None => {
                    self.card = Some(Box::new(UpNext {
                        item: item.clone(),
                        starts_in,
                    }));
                }
            }
        }
        let kind = p.popup.map(|q| q.kind);
        target(&mut self.popup, kind.is_some());
        if let Some(q) = p.popup {
            let scroll = home.list_scroll(ListId::Player(q.kind));
            let focus = q.focus as f32;
            if kind != self.popup_kind {
                self.pop_was = focus;
                self.pop_fade.snap(1.0);
            } else if focus != self.pop_lens.target {
                // the lens fades over to the new item
                self.pop_was = self.pop_lens.target;
                self.pop_fade.snap(0.0);
                self.pop_fade.to(1.0);
            }
            self.pop_lens.snap(focus);
            self.pop_scroll.snap(scroll);
        }
        self.popup_kind = kind;
    }
}

/// Settings' springs: the lenses (the focus's glass) gliding in the column, the rows and a
/// list; the rows', the column's and a list's scroll; which side has the focus; a list
/// opening.
pub struct SetSprings {
    /// The column's lens: the section's index.
    pub col_lens: Spring,
    pub col_scroll: Spring,
    /// The rows' lens: the focused row's top, in the list's pixels.
    pub row_lens: Spring,
    pub scroll: Spring,
    /// 0: the column has the focus; 1: the rows.
    pub side: Spring,
    pub popup: Spring,
    /// A list's lens: the item's index; its scroll, in items.
    pub pop_lens: Spring,
    pub pop_scroll: Spring,
    /// The on-screen keyboard: shown (0 to 1), its lens's first column, row and width in
    /// columns.
    pub kb: Spring,
    pub kb_col: Spring,
    pub kb_row: Spring,
    pub kb_w: Spring,
    /// A media source's editor or Tern's entry's dialog: shown (0 to 1), its lens's row.
    pub ed: Spring,
    pub ed_lens: Spring,
    /// The section (a backup's parts in it) and the list the springs last followed (a new one
    /// snaps them).
    section: (usize, Option<tern_api::backup::BackupAt>),
    popup_key: Option<String>,
    kb_open: bool,
    ed_open: bool,
}

impl SetSprings {
    fn new() -> SetSprings {
        SetSprings {
            col_lens: Spring::new(0.0, speed::MOVE),
            col_scroll: Spring::new(0.0, speed::MOVE),
            row_lens: Spring::pixels(0.0, speed::MOVE),
            scroll: Spring::pixels(0.0, speed::MOVE),
            side: Spring::fade(0.0, speed::FADE),
            popup: Spring::fade(0.0, speed::FADE),
            pop_lens: Spring::new(0.0, speed::MOVE),
            pop_scroll: Spring::new(0.0, speed::MOVE),
            kb: Spring::fade(0.0, speed::FADE),
            kb_col: Spring::new(0.0, speed::MOVE),
            kb_row: Spring::new(0.0, speed::MOVE),
            kb_w: Spring::new(1.0, speed::MOVE),
            ed: Spring::fade(0.0, speed::FADE),
            ed_lens: Spring::new(0.0, speed::MOVE),
            section: (0, None),
            popup_key: None,
            kb_open: false,
            ed_open: false,
        }
    }

    fn all_mut(&mut self) -> [&mut Spring; 14] {
        [
            &mut self.col_lens,
            &mut self.col_scroll,
            &mut self.row_lens,
            &mut self.scroll,
            &mut self.side,
            &mut self.popup,
            &mut self.pop_lens,
            &mut self.pop_scroll,
            &mut self.kb,
            &mut self.kb_col,
            &mut self.kb_row,
            &mut self.kb_w,
            &mut self.ed,
            &mut self.ed_lens,
        ]
    }

    fn all(&self) -> [&Spring; 14] {
        [
            &self.col_lens,
            &self.col_scroll,
            &self.row_lens,
            &self.scroll,
            &self.side,
            &self.popup,
            &self.pop_lens,
            &self.pop_scroll,
            &self.kb,
            &self.kb_col,
            &self.kb_row,
            &self.kb_w,
            &self.ed,
            &self.ed_lens,
        ]
    }

    /// The targets for Settings as it is now.
    fn sync(&mut self, home: &Home) {
        let t = layout::settings_targets(home, self.col_scroll.target);
        self.col_lens.to(t.col_lens);
        self.col_scroll.to(t.col_scroll);
        self.scroll.to(t.scroll);
        self.row_lens.to(t.row_lens);
        self.side.to(t.side);
        let s = &home.settings;
        let section = (s.section, s.backup.opened());
        if section != self.section {
            // another section's rows: shown in place, nothing glides across
            self.section = section;
            self.scroll.snap(t.scroll);
            self.row_lens.snap(t.row_lens);
        }
        let key = s.popup_id();
        target(&mut self.popup, s.popup.is_some());
        if key.is_some() && key != self.popup_key {
            self.pop_lens.snap(t.pop_lens);
            self.pop_scroll.snap(t.pop_scroll);
        }
        self.popup_key = key;
        self.pop_lens.to(t.pop_lens);
        self.pop_scroll.to(t.pop_scroll);
        let open = s.typing().is_some();
        target(&mut self.kb, open);
        if let Some((col, row, w)) = t.kb_lens {
            if open && !self.kb_open {
                // opened: the lens on its first key at once
                self.kb_col.snap(col);
                self.kb_row.snap(row);
                self.kb_w.snap(w);
            }
            self.kb_col.to(col);
            self.kb_row.to(row);
            self.kb_w.to(w);
        }
        self.kb_open = open;
        // a source's editor, or Tern's entry's dialog: the same panel's springs
        let editing = s.sources.editor.is_some() || s.hook.is_some();
        target(&mut self.ed, editing);
        if let Some(row) = t.ed_lens {
            if !self.ed_open {
                // opened: the lens on its first row at once
                self.ed_lens.snap(row);
            }
            self.ed_lens.to(row);
        }
        self.ed_open = editing;
    }
}

/// The wizard's springs: shown (0 to 1, its parts on the TV too), the step coming in (0 to 1,
/// at each change of step), the column of its parts on the TV (0 to 1, with the first of them
/// that shows; it stays from part to part), the buttons' lens (the focused one's index), the
/// password's keyboard's lens (its first column, row and width).
pub struct WizSprings {
    pub shown: Spring,
    pub step_in: Spring,
    pub parts: Spring,
    pub lens: Spring,
    pub kb_col: Spring,
    pub kb_row: Spring,
    pub kb_w: Spring,
    /// The step the springs last followed (a new one snaps the lens, its content comes in).
    step: Option<crate::wizard::Step>,
}

impl WizSprings {
    fn new() -> WizSprings {
        WizSprings {
            shown: Spring::fade(0.0, speed::FADE),
            step_in: Spring::fade(1.0, speed::FADE),
            parts: Spring::fade(1.0, speed::FADE),
            lens: Spring::new(0.0, speed::MOVE),
            kb_col: Spring::new(0.0, speed::MOVE),
            kb_row: Spring::new(0.0, speed::MOVE),
            kb_w: Spring::new(1.0, speed::MOVE),
            step: None,
        }
    }

    fn all_mut(&mut self) -> [&mut Spring; 7] {
        [
            &mut self.shown,
            &mut self.step_in,
            &mut self.parts,
            &mut self.lens,
            &mut self.kb_col,
            &mut self.kb_row,
            &mut self.kb_w,
        ]
    }

    fn all(&self) -> [&Spring; 7] {
        [
            &self.shown,
            &self.step_in,
            &self.parts,
            &self.lens,
            &self.kb_col,
            &self.kb_row,
            &self.kb_w,
        ]
    }

    /// The targets for the wizard as it is now. Whether a part on the TV just came on
    /// (Settings' rows are then others, on the wizard's pane).
    fn sync(&mut self, home: &Home) -> bool {
        target(&mut self.shown, home.wizard_shows());
        let Some(w) = &home.wizard else {
            self.step = None;
            return false;
        };
        let new = self.step != Some(w.step);
        let (col, kw) = w.entry.as_ref().map_or((0, 1), |e| e.kb.focus_span());
        let row = w.entry.as_ref().map_or(0, |e| e.kb.row);
        if new {
            // a new step: its content comes in, the lenses on their places at once
            if w.on_tv() && !matches!(self.step, Some(crate::wizard::Step::Tv(_))) {
                self.parts.snap(0.0);
                self.parts.to(1.0);
            }
            self.step = Some(w.step);
            self.step_in.snap(0.0);
            self.step_in.to(1.0);
            self.lens.snap(w.focus as f32);
            self.kb_col.snap(f32::from(col));
            self.kb_row.snap(row as f32);
            self.kb_w.snap(f32::from(kw));
        }
        self.lens.to(w.focus as f32);
        self.kb_col.to(f32::from(col));
        self.kb_row.to(row as f32);
        self.kb_w.to(f32::from(kw));
        new && w.on_tv()
    }
}

/// Which way a title's screen (a film's or a series', a title's not in the library: the
/// screens that open in place, [`TitleScreen`]) and what it was opened from change into each
/// other: its cluster slides between the hero's place and its top part, the screen's lower
/// part (its information) comes up from below the frame or goes
/// back down out of it, on the hero's spring. Opened by a hero's Details the hero's cluster
/// is held ([`View::morph_held`]): it moves, and its Details morphs into Options; opened
/// from a tile, the cluster fades in as it rises.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Morph {
    /// A title's screen coming.
    ToDetail,
    /// Back from it: the screen it was opened from again.
    ToHero,
    /// A title's hero opened from the tile the tab's hero followed ([`TitleScreen::slides`]):
    /// that hero coming down to its place, the rows going out of the frame
    /// (`crate::layout::film_slide`).
    SlideIn,
    /// Back from that hero: the same backwards.
    SlideOut,
}

impl Morph {
    /// The way that undoes this one.
    fn back(self) -> Morph {
        match self {
            Morph::ToDetail => Morph::ToHero,
            Morph::ToHero => Morph::ToDetail,
            Morph::SlideIn => Morph::SlideOut,
            Morph::SlideOut => Morph::SlideIn,
        }
    }
}

/// A title's screen as it was shown, kept to draw it going as the morph runs backwards
/// (Back from it).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum TitleScreen {
    /// A film's, or a series' ([`crate::detail::DetailView::series`]).
    Film(Box<crate::detail::DetailView>),
    Title(Box<crate::explore::ExploreDetail>),
}

impl TitleScreen {
    /// Whether `home` shows this same screen as it is (nothing to copy).
    fn same(&self, home: &Home) -> bool {
        match (self, Screen::of(home)) {
            (TitleScreen::Film(d), Screen::Detail(_)) => home.detail.as_ref() == Some(d.as_ref()),
            (TitleScreen::Title(e), Screen::ExploreDetail) => {
                home.explore_detail.as_ref() == Some(e.as_ref())
            }
            (TitleScreen::Film(_) | TitleScreen::Title(_), _) => false,
        }
    }

    /// The title's screen `home` shows, copied; none for another screen.
    fn of(home: &Home) -> Option<TitleScreen> {
        match Screen::of(home) {
            Screen::Detail(_) => home.detail.clone().map(|d| TitleScreen::Film(Box::new(d))),
            Screen::ExploreDetail => home
                .explore_detail
                .clone()
                .map(|e| TitleScreen::Title(Box::new(e))),
            Screen::Down
            | Screen::Player
            | Screen::Chooser
            | Screen::Show
            | Screen::Full
            | Screen::Browser(_)
            | Screen::Tab(..) => None,
        }
    }

    /// Whether its details show.
    pub fn open(&self) -> bool {
        match self {
            TitleScreen::Film(d) => d.open,
            TitleScreen::Title(e) => e.open,
        }
    }

    /// Whether the title's screen `home` shows has its details showing; none for another
    /// screen (or a title's under its artwork chooser).
    fn open_in(home: &Home) -> Option<bool> {
        match Screen::of(home) {
            Screen::Detail(_) => home.detail.as_ref().map(|d| d.open),
            Screen::ExploreDetail => home.explore_detail.as_ref().map(|e| e.open),
            Screen::Down
            | Screen::Player
            | Screen::Chooser
            | Screen::Show
            | Screen::Full
            | Screen::Browser(_)
            | Screen::Tab(..) => None,
        }
    }

    /// Whether its hero slides in and out: a film's opened from Movies' Continue or Recently
    /// added or a collection's row, a series' from a tile of TV's, a film's or a title's not in the library from an
    /// Explore poster.
    pub fn slides(&self) -> bool {
        match self {
            TitleScreen::Film(d) => d.slides,
            TitleScreen::Title(e) => e.slides,
        }
    }

    /// Whether it was opened by a hero's Details.
    pub fn by_hero(&self) -> bool {
        match self {
            TitleScreen::Film(d) => d.from_hero,
            TitleScreen::Title(e) => e.from_hero,
        }
    }
}

/// What is on screen, as far as a change of it is a change of screen (Settings and the
/// power menu come over a screen with their own motion).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Screen {
    /// Tern is closing.
    Down,
    Player,
    /// A film's or a show's artwork to choose from.
    Chooser,
    /// A film's or a series' own screen, its Options menu open or not.
    Detail(bool),
    /// An Explore film not in the library, on its own screen.
    ExploreDetail,
    /// A series' seasons and episodes: they come and go by the cross-fade.
    Show,
    Full,
    /// A folder, by its depth.
    Browser(usize),
    /// A tab, or a collection's view; for Explore, its half shown (a change of half is a
    /// change of screen).
    Tab(Tab, usize),
}

impl Screen {
    /// A title's screen ([`TitleScreen`]): it opens and closes by the morph.
    fn titled(self) -> bool {
        matches!(self, Screen::Detail(_) | Screen::ExploreDetail)
    }

    /// A screen a title's screen is opened from, and goes back to, by the morph: a tab, a
    /// collection's view, a shelf's full list, a folder (not the player, nor the artwork
    /// chooser it covers).
    fn opens_titles(self) -> bool {
        matches!(self, Screen::Tab(..) | Screen::Full | Screen::Browser(_))
    }

    pub fn of(home: &Home) -> Screen {
        if home.going_down.is_some() {
            Screen::Down
        } else if home.playing.is_some() {
            Screen::Player
        } else if let Some(d) = &home.detail {
            if d.art.is_some() {
                Screen::Chooser
            } else {
                Screen::Detail(d.menu.is_some())
            }
        } else if home.explore_detail.is_some() {
            Screen::ExploreDetail
        } else if let Some(v) = &home.show {
            if v.art.is_some() {
                Screen::Chooser
            } else {
                Screen::Show
            }
        } else if home.all.is_some() {
            Screen::Full
        } else if let Some(b) = &home.browser {
            Screen::Browser(b.levels.len())
        } else {
            let half = match home.tab {
                Tab::Explore => home.explore.half,
                Tab::Search | Tab::Movies | Tab::Tv | Tab::Collection => 0,
            };
            Screen::Tab(home.tab, half)
        }
    }
}

/// What was on screen when the screen changed (its layers and background as drawn, and the
/// shade over it), fading out.
#[derive(Clone, Debug)]
struct Kept {
    layers: Vec<Layer>,
    background: Vec<Shape>,
    shade: Shade,
}

impl Default for Kept {
    fn default() -> Kept {
        Kept {
            layers: Vec::new(),
            background: Vec::new(),
            shade: Shade::NONE,
        }
    }
}

/// What a backdrop that follows the focus (a shelf's hero's, Explore's) last showed,
/// written as each frame is laid out (`crate::layout::follow_backdrop`): the backdrop held
/// whole on screen while the focused title's comes; the focused title's at the last frame
/// and how far it was in then.
#[derive(Default)]
pub struct BackdropMemory {
    pub held: Cell<Option<PictureId>>,
    pub now: Cell<Option<PictureId>>,
    pub shown: Cell<f32>,
}

/// [`View::backdrops`]' slot of Explore's hero (the pages' are their own numbers).
pub const EXPLORE_BACKDROP: usize = PAGES;

pub struct View {
    /// Each bar item's word, shown (1) or not (0).
    pub bar_open: [Spring; 6],
    /// Each bar item's focus.
    pub bar_lit: [Spring; 6],
    /// The tab shown, marked in the bar when the focus is elsewhere.
    pub bar_active: [Spring; 6],
    /// The clock bar's circles (`crate::busy::Ring`): each there (1) or not (0), the bar
    /// opening for it, and how full it is.
    pub busy: [Spring; 2],
    pub busy_done: [Spring; 2],
    /// The hero's Play and Details lit under the focus.
    pub hero: [Spring; 3],
    /// The page's scroll, down.
    pub page: Spring,
    /// How far the rows sit below their place: [`layout::ROWS_PEEK`] while the focus is
    /// on the bar or the hero, none once it is on a row.
    pub peek: Spring,
    /// The corner's carets, more above and more below (`layout::more`): each shown (1) or
    /// not (0), fading on its own.
    pub more: [Spring; 2],
    /// Each row's scroll, right, by page (the shelves, a collection's view).
    pub rows: [[Spring; ROWS]; PAGES],
    /// The tiles' focus, kept while one glows or fades.
    pub tiles: HashMap<TileId, Spring>,
    pub menu: Spring,
    pub settings: Spring,
    pub toast: Spring,
    /// The arrival notice shown (1) or not (0), and its words, kept while it fades out.
    pub notice: Spring,
    pub notice_text: crate::arrivals::Notice,
    /// The last message, kept while it fades out.
    pub toast_text: String,
    /// The player's motion.
    pub play: PlaySprings,
    /// The folder browser's grid's scroll.
    pub grid: Spring,
    /// A shelf's full list: its grid's scroll; the sort chooser's lens (the sort's index) and
    /// whether the chooser has the focus (0 to 1).
    pub full_grid: Spring,
    pub sort_lens: Spring,
    pub sort_focus: Spring,
    /// A show's episodes: its list's scroll (pixels); the season chooser's lens (the
    /// season's index) and whether the chooser has the focus (0 to 1).
    pub show_list: Spring,
    pub season_lens: Spring,
    pub season_focus: Spring,
    /// The series' Options bubble's focus (0 to 1).
    pub bubble_focus: Spring,
    /// An episode's row aside (1) for its options, which come forward at its left, or in its
    /// place (0); its options as they were last shown, kept while it slides back.
    pub aside: Spring,
    pub aside_shown: Option<(ItemId, Options)>,
    /// A show's Request more bubble: how far it shows, and its focus (0 to 1).
    pub more_shown: Spring,
    pub more_focus: Spring,
    /// Each page's hero: the one shown, the one before it, and how far the change from it
    /// has come (0 to 1: the backdrop and the words cross-fade).
    pub hero_now: [Option<ItemId>; PAGES],
    pub hero_was: [Option<ItemId>; PAGES],
    pub hero_mix: [Spring; PAGES],
    /// Explore, by half: each row's scroll, right; the window chooser's lens (the window's
    /// index). Whether the chooser has the focus (0 to 1); the switch's lens (the half's
    /// index) and whether it has the focus; the half's content coming in (0 to 1) at each
    /// change of half; the hero's title (its half and TMDB id), the one before it and the
    /// change from it (0 to 1).
    pub explore_rows: [[Spring; crate::explore::ROWS]; 2],
    pub window_lens: [Spring; 2],
    pub window_focus: Spring,
    /// Movies' and TV's "Top rated" window chooser: its lens (a window's index) and focus.
    pub top_lens: [Spring; 2],
    pub top_focus: Spring,
    pub switch_lens: Spring,
    pub switch_focus: Spring,
    pub half_in: Spring,
    pub explore_now: Option<(usize, u64)>,
    pub explore_was: Option<(usize, u64)>,
    pub explore_mix: Spring,
    /// The title not in the library shown (Explore's hero's, or its own screen's) and how
    /// far its fuller details have come into its words (0 to 1): there with it, or coming
    /// in once they are answered while it shows.
    told_now: Option<(tern_api::library::Kind, u64)>,
    pub told: Spring,
    /// What the title's screen shown says of its story, as it changes while it is open.
    pub(crate) overviews: layout::Overviews,
    /// The backdrops that follow the focus: each page's hero's, Explore's.
    pub backdrops: [BackdropMemory; PAGES + 1],
    /// A film's versions unfolding from its Play capsule (0: the capsule; 1: the list), on
    /// the hero's morph spring, and the list as it was last shown, kept while it folds
    /// back.
    pub picker: Spring,
    pub picker_shown: Option<crate::versions::VersionPicker>,
    /// Its scroll, in rows (a list of more than it shows).
    pub picker_scroll: Spring,
    /// Each list's scroll bar's focus (0 to 1), by [`ListId::index`].
    pub bars: [Spring; ListId::COUNT],
    /// Settings' motion.
    pub set: SetSprings,
    /// The Search tab's motion.
    pub search: SearchSprings,
    /// The wizard's motion.
    pub wiz: WizSprings,
    /// The screen showing, and how far the change to it has come (0 to 1): what was on
    /// screen before it (`ghost`, the last frame drawn, given by [`View::leave`]) fades out
    /// as it fades in, the same wherever a screen changes.
    screen: Screen,
    pub turn: Spring,
    /// A title's screen and what it was opened from morphing into each other (0 to 1, at
    /// the hero's pace), and which way; none for any other change. Turned round part way
    /// (Back while it opens, Details again while it closes), it goes back from where it is,
    /// at the speed it had.
    pub morph: Spring,
    pub morph_way: Option<Morph>,
    /// Whether the morph under way holds the hero's cluster (the screen opened by a hero's
    /// Details, or going back to it); else the screen's own cluster fades as it moves.
    pub morph_held: bool,
    /// A title's hero that slides ([`TitleScreen::slides`]) coming down to its place or
    /// going back up into the tab's (0 to 1, at the hero's pace), and which way
    /// ([`Morph::SlideIn`], [`Morph::SlideOut`]). A spring of its own, apart from
    /// [`View::morph`]: Details chosen while the hero still slides in opens its details from
    /// where the cluster is, both motions going on together.
    pub slide: Spring,
    pub slide_way: Option<Morph>,
    /// The hero going (Back from it), its backdrop drawn as it slides out.
    slide_going: Option<TitleScreen>,
    /// The title's screen shown, as of the last sync: kept to draw it going.
    shown_title: Option<TitleScreen>,
    /// The title's screen going (Back from it), drawn as the morph runs backwards.
    closing: Option<TitleScreen>,
    /// Whether the title's screen shown had its details showing (as of the last sync).
    shown_open: Option<bool>,
    ghost: Option<Kept>,
    /// A turn has begun and waits for what was on screen ([`View::leaving`]).
    leaving: bool,
    shown_tab: Tab,
    shown_half: usize,
    /// The browser's depth the springs last followed (0: closed).
    shown_depth: usize,
    /// Whether the full list and a show's episodes were open when the springs last
    /// followed them (one opened: it comes in where it is).
    full_open: bool,
    show_open: bool,
    last: Option<Duration>,
}

fn springs<const N: usize>(omega: f32) -> [Spring; N] {
    [Spring::new(0.0, omega); N]
}

/// What only fades or lights up.
fn fades<const N: usize>(omega: f32) -> [Spring; N] {
    [Spring::fade(0.0, omega); N]
}

/// Rows' scrolls, in pixels.
fn scrolls<const N: usize>() -> [Spring; N] {
    [Spring::pixels(0.0, speed::MOVE); N]
}

fn target(s: &mut Spring, on: bool) {
    s.to(if on { 1.0 } else { 0.0 });
}

impl View {
    pub fn new(home: &Home) -> View {
        let mut v = View {
            bar_open: springs(speed::WIDEN),
            bar_lit: fades(speed::WIDEN),
            bar_active: fades(speed::FADE),
            busy: springs(speed::WIDEN),
            busy_done: springs(speed::HERO_FADE),
            hero: springs(speed::HERO_MOVE),
            page: Spring::pixels(0.0, speed::MOVE),
            peek: Spring::pixels(layout::ROWS_PEEK, speed::HERO_MOVE),
            more: fades(speed::FADE),
            rows: [scrolls(); PAGES],
            tiles: HashMap::new(),
            menu: Spring::fade(0.0, speed::FADE),
            settings: Spring::fade(0.0, speed::FADE),
            toast: Spring::fade(0.0, speed::FADE),
            notice: Spring::fade(0.0, speed::FADE),
            notice_text: crate::arrivals::Notice {
                lead: "",
                text: String::new(),
            },
            toast_text: String::new(),
            play: PlaySprings::new(),
            grid: Spring::pixels(0.0, speed::MOVE),
            full_grid: Spring::pixels(0.0, speed::MOVE),
            sort_lens: Spring::new(0.0, speed::MOVE),
            sort_focus: Spring::fade(0.0, speed::FADE),
            show_list: Spring::pixels(0.0, speed::MOVE),
            season_lens: Spring::new(0.0, speed::MOVE),
            season_focus: Spring::fade(0.0, speed::FADE),
            bubble_focus: Spring::new(0.0, speed::FADE),
            aside: Spring::fraction(0.0, speed::WIDEN),
            aside_shown: None,
            more_shown: Spring::fade(0.0, speed::FADE),
            more_focus: Spring::new(0.0, speed::FADE),
            hero_now: [None; PAGES],
            hero_was: [None; PAGES],
            hero_mix: [Spring::fade(1.0, speed::HERO_FADE); PAGES],
            explore_rows: [scrolls(), scrolls()],
            window_lens: [Spring::new(
                crate::explore::window_index(crate::explore::DEFAULT_WINDOW) as f32,
                speed::MOVE,
            ); 2],
            window_focus: Spring::fade(0.0, speed::FADE),
            top_lens: home
                .top
                .map(|w| Spring::new(crate::explore::window_index(w) as f32, speed::MOVE)),
            top_focus: Spring::fade(0.0, speed::FADE),
            switch_lens: Spring::new(home.explore.half as f32, speed::MOVE),
            switch_focus: Spring::fade(0.0, speed::FADE),
            half_in: Spring::fade(1.0, speed::FADE),
            explore_now: None,
            explore_was: None,
            explore_mix: Spring::fade(1.0, speed::HERO_FADE),
            told_now: None,
            told: Spring::fade(0.0, speed::FADE),
            overviews: layout::Overviews::new(),
            backdrops: Default::default(),
            picker: Spring::fraction(0.0, speed::HERO_MOVE),
            picker_shown: None,
            picker_scroll: Spring::new(0.0, speed::MOVE),
            bars: fades(speed::FADE),
            set: SetSprings::new(),
            search: SearchSprings::new(),
            wiz: WizSprings::new(),
            screen: Screen::of(home),
            turn: Spring::fade(1.0, speed::FADE),
            morph: Spring::fraction(1.0, speed::HERO_MOVE),
            morph_way: None,
            morph_held: false,
            slide: Spring::fraction(1.0, speed::HERO_MOVE),
            slide_way: None,
            slide_going: None,
            shown_title: None,
            closing: None,
            shown_open: None,
            ghost: None,
            leaving: false,
            shown_tab: home.tab,
            shown_half: home.explore.half,
            shown_depth: 0,
            full_open: false,
            show_open: false,
            last: None,
        };
        v.sync(home, Duration::ZERO);
        // the first frame shows where things are, with nothing gliding into place
        v.settle();
        v
    }

    /// Every spring at its target.
    pub fn settle(&mut self) {
        let all = self
            .bar_open
            .iter_mut()
            .chain(&mut self.bar_lit)
            .chain(&mut self.bar_active)
            .chain(&mut self.busy)
            .chain(&mut self.busy_done)
            .chain(&mut self.hero)
            .chain(&mut self.more)
            .chain(self.rows.iter_mut().flatten())
            .chain(self.tiles.values_mut())
            .chain([
                &mut self.page,
                &mut self.peek,
                &mut self.told,
                &mut self.overviews.mix,
                &mut self.menu,
                &mut self.settings,
                &mut self.toast,
                &mut self.notice,
                &mut self.grid,
                &mut self.full_grid,
                &mut self.sort_lens,
                &mut self.sort_focus,
                &mut self.show_list,
                &mut self.season_lens,
                &mut self.season_focus,
                &mut self.bubble_focus,
                &mut self.aside,
                &mut self.more_shown,
                &mut self.more_focus,
                &mut self.turn,
                &mut self.morph,
                &mut self.slide,
                &mut self.window_focus,
                &mut self.top_focus,
                &mut self.switch_lens,
                &mut self.switch_focus,
                &mut self.half_in,
                &mut self.explore_mix,
                &mut self.picker,
                &mut self.picker_scroll,
            ])
            .chain(&mut self.bars)
            .chain(&mut self.window_lens)
            .chain(&mut self.top_lens)
            .chain(self.explore_rows.iter_mut().flatten())
            .chain(&mut self.hero_mix)
            .chain(self.play.all_mut())
            .chain(self.set.all_mut())
            .chain(self.search.all_mut())
            .chain(self.wiz.all_mut());
        for s in all {
            s.snap(s.target);
        }
        self.overviews.rest();
    }

    /// The shelves' springs at their targets: under a file that plays Home isn't drawn, so what
    /// changes there (a series begun goes to Continue, the hero and the focus with it) moves
    /// nothing, and wakes nothing to draw over the video.
    fn rest_shelves(&mut self) {
        let all = self
            .hero
            .iter_mut()
            .chain(&mut self.more)
            .chain(self.rows.iter_mut().flatten())
            .chain(self.tiles.values_mut())
            .chain(&mut self.hero_mix)
            .chain([&mut self.page, &mut self.peek]);
        for s in all {
            s.snap(s.target);
        }
    }

    /// Whether a change of screen has begun that waits for what was on screen: the front
    /// end gives it ([`View::leave`]) before the next frame's [`View::blend`]. Nothing is
    /// kept of a frame until then.
    pub fn leaving(&self) -> bool {
        self.leaving
    }

    /// What was on screen when the screen changed: the last frame drawn, as drawn (a change
    /// in the middle of another, both screens as they were blended), without what the front
    /// end drew over it; none when nothing showed. It fades out from there.
    pub fn leave(&mut self, shown: Option<Scene>) {
        self.leaving = false;
        self.ghost = Some(shown.map_or_else(Kept::default, |s| Kept {
            layers: s.layers,
            background: s.background,
            shade: s.shade,
        }));
    }

    /// How far the morph `way` has come (0 to 1): 1 when it isn't under way.
    pub fn morphing(&self, way: Morph) -> f32 {
        if self.morph_way == Some(way) {
            self.morph.value.clamp(0.0, 1.0)
        } else {
            1.0
        }
    }

    /// Whether a screen is fading out ([`View::blend`] draws it).
    pub fn turning(&self) -> bool {
        self.ghost.is_some() && self.turn.value.clamp(0.0, 1.0) < 0.999
    }

    /// The morph run `way`: from where the other way had come if it was under way (turned
    /// round part way, at the speed it had), else from its start.
    /// The slide run `way` on its own spring: turned round from where it is if the other
    /// way was under way, else from its start.
    fn run_slide(&mut self, way: Morph) {
        if self.slide_way.is_some_and(|w| w == way.back()) {
            self.slide.value = 1.0 - self.slide.value.clamp(0.0, 1.0);
            self.slide.velocity = -self.slide.velocity;
        } else {
            self.slide.snap(0.0);
        }
        self.slide.to(1.0);
        self.slide_way = Some(way);
    }

    /// No slide under way.
    fn stop_slide(&mut self) {
        self.slide.snap(1.0);
        self.slide_way = None;
        self.slide_going = None;
    }

    fn run_morph(&mut self, way: Morph) {
        if self.morph_way.is_some_and(|w| w == way.back()) {
            self.morph.value = 1.0 - self.morph.value.clamp(0.0, 1.0);
            self.morph.velocity = -self.morph.velocity;
        } else {
            self.morph.snap(0.0);
        }
        self.morph.to(1.0);
        self.morph_way = Some(way);
    }

    /// How far open the title's screen shown is (0: its hero; 1: its details), `open` its
    /// own state: where the morph has it while it runs.
    pub fn openness(&self, open: bool) -> f32 {
        let m = self.morph.value.clamp(0.0, 1.0);
        match self.morph_way {
            Some(Morph::ToDetail) => m,
            Some(Morph::ToHero) => 1.0 - m,
            Some(Morph::SlideIn | Morph::SlideOut) | None if open => 1.0,
            Some(Morph::SlideIn | Morph::SlideOut) | None => 0.0,
        }
    }

    /// The title's screen going while the morph runs backwards, and how far open it still
    /// is (1 to 0): the layout draws it there, its lower part going down out of the frame,
    /// its cluster to the hero's place (the hero's own, when held).
    pub fn closing(&self) -> Option<(&TitleScreen, f32)> {
        let screen = self.closing.as_ref()?;
        (self.morph_way == Some(Morph::ToHero))
            .then(|| (screen, 1.0 - self.morph.value.clamp(0.0, 1.0)))
    }

    /// How far a title's hero that slides ([`Morph::SlideIn`]) has come: 0 the tab as it was,
    /// 1 at the hero's place (and when nothing slides).
    pub fn slid(&self) -> f32 {
        let m = self.slide.value.clamp(0.0, 1.0);
        match self.slide_way {
            Some(Morph::SlideIn) => m,
            Some(Morph::SlideOut) => 1.0 - m,
            Some(Morph::ToDetail | Morph::ToHero) | None => 1.0,
        }
    }

    /// A title's hero that slides going (Back from it, [`Morph::SlideOut`]), and how far in
    /// it still is (1 to 0): the tab's own hero draws its cluster on its way.
    pub fn sliding_out(&self) -> Option<(&TitleScreen, f32)> {
        let screen = self.slide_going.as_ref()?;
        (self.slide_way == Some(Morph::SlideOut))
            .then(|| (screen, 1.0 - self.slide.value.clamp(0.0, 1.0)))
    }

    /// The hero's cluster held by a title's screen going back into it: the screen and how
    /// far open it still is (1 to 0).
    pub fn held_closing(&self) -> Option<(&TitleScreen, f32)> {
        self.closing().filter(|_| self.morph_held)
    }

    /// `own` with the screen before it fading out beneath it, while the change lasts. A
    /// layer both have alike stays as it is (two that hold the same key: the new one), and so
    /// does Home's bar when both have one (and the one before was fully there); the
    /// background too when both show the same pictures. The shade a hero's words lie in is one
    /// all the way, going from the old screen's to the new one's; while a title's screen moves
    /// it is the new one's alone, which begins where the old one's was. While a title's screen morphs, what
    /// of it moves ([`Layer::rises`]) is drawn where the morph has it, by the screen coming
    /// or (going) by [`View::closing`]: none of it is kept from the frame before.
    pub fn blend(&self, mut own: Scene) -> Scene {
        let t = self.turn.value.clamp(0.0, 1.0);
        let Some(ghost) = self.ghost.as_ref().filter(|_| t < 0.999) else {
            return own;
        };
        let moving = self.morph_way.is_some() || self.slide_way.is_some();
        let bar = own.layers.iter().any(|l| l.steady)
            && ghost.layers.iter().any(|l| l.steady && l.alpha >= 0.999);
        let mut under: Vec<Layer> = Vec::new();
        let mut same = vec![false; own.layers.len()];
        for g in &ghost.layers {
            if g.steady && bar {
                continue;
            }
            if let Some(i) = own
                .layers
                .iter()
                .position(|l| l == g || (g.hold != 0 && l.hold == g.hold))
            {
                same[i] = true;
                continue;
            }
            if g.rises && moving {
                continue;
            }
            let mut g = g.clone();
            g.alpha *= 1.0 - t;
            if g.alpha > 0.001 {
                under.push(g);
            }
        }
        for (l, same) in own.layers.iter_mut().zip(same) {
            if !same && !(l.steady && bar) && !(l.rises && moving) {
                l.alpha *= t;
            }
        }
        under.append(&mut own.layers);
        own.layers = under;
        let pics = |b: &[Shape]| -> Vec<_> {
            let mut shown: Vec<_> = b
                .iter()
                // one asked ahead, unseen, isn't part of what shows
                .filter(|s| s.opacity > 0.0)
                .filter_map(|s| s.pic.map(|p| p.key.picture))
                .collect();
            // the same one over itself (a series' over its hero's) shows once
            shown.dedup();
            shown
        };
        let (before, now) = (pics(&ghost.background), pics(&own.background));
        if moving {
            // its place is the motion's; how dark it is goes on from what it was
            let was = ghost.shade;
            own.shade.strength = was.strength + (own.shade.strength - was.strength) * t;
            // (gone a little before the fade rests, which is short of its end)
            own.shade.bars = own.shade.bars.max(was.bars * (1.0 - t * 1.1));
        } else if !before.is_empty() {
            own.shade = if own.shade.shows() || !now.is_empty() {
                ghost.shade.toward(&own.shade, t)
            } else {
                // nothing comes for it to lie over: the picture going goes under its own
                ghost.shade
            };
        }
        // (a collection's own is held whole, its film's coming over it: `View::sync`)
        let held =
            self.shown_tab == Tab::Collection && !before.is_empty() && now.starts_with(&before);
        if before != now && !held {
            let mut back: Vec<Shape> = ghost
                .background
                .iter()
                .map(|s| s.opacity(s.opacity * (1.0 - t)))
                .collect();
            back.extend(own.background.iter().map(|s| s.opacity(s.opacity * t)));
            own.background = back;
        }
        own
    }

    /// The targets for Home as it is now.
    pub fn sync(&mut self, home: &Home, now: Duration) {
        let screen = Screen::of(home);
        let open = TitleScreen::open_in(home);
        // whether the screen changes by a cross-fade alone
        let mut faded = false;
        if screen != self.screen {
            // a title's screen opened by a hero's Details, or going back into it: it morphs;
            // any other change cross-fades (a title's hero opened from a tile, and left)
            let on_hero = matches!(home.focus, Focus::Hero(_));
            // (one opened from the tile the tab's hero followed slides in, and out)
            let tab = matches!(screen, Screen::Tab(..));
            let way = if screen.titled() && self.screen.opens_titles() {
                let coming = TitleScreen::of(home);
                let held = coming.as_ref().is_some_and(|t| t.by_hero());
                let slides = coming.as_ref().is_some_and(|t| t.slides() && !t.open());
                if held && on_hero {
                    Some(Morph::ToDetail)
                } else {
                    slides.then_some(Morph::SlideIn)
                }
            } else if self.screen.titled() && screen.opens_titles() {
                let going = self.shown_title.as_ref();
                let held = going.is_some_and(|t| t.by_hero() && t.open());
                let slides = going.is_some_and(|t| t.slides() && !t.open());
                if held && on_hero && tab {
                    Some(Morph::ToHero)
                } else {
                    (slides && tab).then_some(Morph::SlideOut)
                }
            } else {
                None
            };
            match way {
                Some(way @ (Morph::SlideIn | Morph::SlideOut)) => {
                    self.run_slide(way);
                    self.slide_going = if way == Morph::SlideOut {
                        self.shown_title.clone()
                    } else {
                        None
                    };
                    // (its details still closing go on closing: over the tab's hero, which
                    // holds the cluster then, or over its own again)
                    if self.morph_way == Some(Morph::ToHero) {
                        self.morph_held = way == Morph::SlideOut;
                        self.closing = self.slide_going.clone();
                    } else {
                        self.morph.snap(1.0);
                        self.morph_way = None;
                        self.closing = None;
                    }
                }
                Some(way) => {
                    self.run_morph(way);
                    self.morph_held = true;
                    self.closing = if way == Morph::ToHero {
                        self.shown_title.take()
                    } else {
                        None
                    };
                    self.stop_slide();
                }
                // a title's screen's menu opening or closing: the morph goes on
                None if screen.titled() && self.screen.titled() => {}
                None => {
                    self.morph.snap(1.0);
                    self.morph_way = None;
                    self.closing = None;
                    self.stop_slide();
                }
            }
            // a film's versions shown don't follow it to another screen (one chosen plays):
            // they fade with the screen they were on
            self.picker.snap(0.0);
            self.picker_shown = None;
            // a hero that slides is the tab's own hero moving, drawn whole all the way:
            // nothing cross-fades
            let still = matches!(way, Some(Morph::SlideIn | Morph::SlideOut));
            faded = way.is_none();
            // what is on screen now is what fades out: the front end gives it
            self.screen = screen;
            self.ghost = None;
            self.leaving = !still;
            if still {
                self.turn.snap(1.0);
            } else {
                self.turn.snap(0.0);
                self.turn.to(1.0);
            }
        } else {
            if self.turn.settled() {
                self.ghost = None;
            }
            // the same title's screen: its details opening (Details) or shutting (Back to
            // its hero) morph in place, nothing cross-fading
            if let (Some(now), Some(was)) = (open, self.shown_open)
                && now != was
            {
                self.run_morph(if now { Morph::ToDetail } else { Morph::ToHero });
                self.morph_held = false;
                self.closing = None;
            }
        }
        self.shown_open = open;
        if self.morph.settled() {
            self.morph_way = None;
            self.closing = None;
        }
        if self.slide.settled() {
            self.slide_way = None;
            self.slide_going = None;
        }
        // the title's screen shown, copied when it changed
        if !self.shown_title.as_ref().is_some_and(|t| t.same(home)) {
            self.shown_title = TitleScreen::of(home);
        }
        let in_bar = match home.focus {
            Focus::Bar(i) => Some(i),
            Focus::Hero(_)
            | Focus::Row { .. }
            | Focus::Window
            | Focus::Explore(_)
            | Focus::Search => None,
        };
        let menu_open = matches!(home.overlay, Some(Overlay::Power(_)));
        for item in Item::ALL {
            let i = item.index();
            let lit =
                in_bar == Some(item) && home.all.is_none() && (home.overlay.is_none() || menu_open);
            target(&mut self.bar_open[i], lit);
            target(&mut self.bar_lit[i], lit);
            target(
                &mut self.bar_active[i],
                !lit && item.tab() == Some(home.bar_tab()),
            );
        }
        // the same springs for the hero's buttons and a title's screen's, which are the same
        // bubbles while one becomes the other; a screen that cross-fades comes with its own
        let lit = home.lit_button();
        for b in [HeroButton::Play, HeroButton::More, HeroButton::Details] {
            let s = &mut self.hero[b.index()];
            target(s, lit == Some(b));
            if faded {
                s.snap(if lit == Some(b) { 1.0 } else { 0.0 });
            }
        }
        // a title's hero that slides: the tab's page as Up leaves it (the page at its top,
        // the hero at its place) for as long as the title's hero shows, so OK moves it as Up
        // does and Back as Down does (`layout::film_slide`)
        if home.slid_down() {
            self.page.to(0.0);
            self.peek.to(layout::ROWS_PEEK);
        } else {
            self.page.to(layout::page_scroll(home));
            self.peek.to(layout::rows_peek(home));
        }
        let (above, below) = layout::more(home);
        target(&mut self.more[0], above);
        target(&mut self.more[1], below);
        if home.collection.is_none() {
            // the next one opened has a hero of its own to show, not a change from this one's
            self.hero_now[COLLECTION] = None;
        }
        // a collection's films come (with its view, or once the core told them): each where it
        // is, nothing gliding there
        let came = home.collection.is_some() && self.hero_now[COLLECTION].is_none();
        for k in 0..PAGES {
            let Some(c) = home.page(k) else {
                continue;
            };
            for (r, row) in c.rows.iter().enumerate().take(ROWS) {
                self.rows[k][r].to(layout::row_scroll(row));
            }
            if c.hero != self.hero_now[k] {
                // a new hero: the change from the one shown begins
                self.hero_was[k] = self.hero_now[k];
                self.hero_now[k] = c.hero;
                self.hero_mix[k].snap(0.0);
                self.hero_mix[k].to(1.0);
            }
        }
        // a list's scroll bar has the focus: none of its tiles does
        let bar = home.bar_on();
        for (i, s) in self.bars.iter_mut().enumerate() {
            target(s, bar.is_some_and(|l| l.index() == i));
        }
        let browsing = home.browser.as_ref().and_then(|b| {
            let depth = b.levels.len();
            b.level().map(|l| (BROWSER, depth, l.focus))
        });
        let listing = home.all.as_ref().and_then(|a| {
            (a.chooser.is_none() && !a.items.is_empty()).then_some((FULL, 0, a.focus))
        });
        let episodes = home.show.as_ref().and_then(|v| {
            (!v.chooser && !v.bubble && !v.more && !v.episodes().is_empty())
                .then_some((EPISODES, v.season, v.focus))
        });
        let focused = browsing
            .or(episodes)
            .or(listing)
            .or(match (home.focus, home.tab.shelf()) {
                (Focus::Row { row, col }, Some(k)) if home.overlay.is_none() => Some((k, row, col)),
                (Focus::Explore(ExploreAt::Tile { row, col }), _) if home.overlay.is_none() => {
                    Some((EXPLORE, row, col))
                }
                (Focus::Search, _) if home.overlay.is_none() => match home.search.at {
                    crate::search::At::Result(i) => Some((SEARCH, 0, i)),
                    crate::search::At::Keys => None,
                },
                (
                    Focus::Row { .. }
                    | Focus::Window
                    | Focus::Bar(_)
                    | Focus::Hero(_)
                    | Focus::Explore(_)
                    | Focus::Search,
                    _,
                ) => None,
            });
        let focused = focused.filter(|_| bar.is_none());
        for (id, s) in self.tiles.iter_mut() {
            target(s, Some(*id) == focused);
        }
        if let Some(id) = focused {
            self.tiles
                .entry(id)
                .or_insert_with(|| Spring::new(0.0, speed::MOVE))
                .to(1.0);
        }
        self.tiles.retain(|_, s| !(s.settled() && s.target == 0.0));
        if came {
            let tiles = self.tiles.iter_mut().filter(|(id, _)| id.0 == COLLECTION);
            for s in tiles.map(|(_, s)| s).chain(&mut self.rows[COLLECTION]) {
                s.snap(s.target);
            }
        }
        // Explore: each half's rows' scroll and window, the chooser, the switch, the hero's
        // change of title
        for (h, half) in home.explore.halves.iter().enumerate() {
            for (r, s) in self.explore_rows[h].iter_mut().enumerate() {
                s.to(half.rows[r].first as f32 * layout::COL);
            }
            self.window_lens[h].to(crate::explore::window_index(half.window) as f32);
        }
        target(
            &mut self.window_focus,
            home.focus == Focus::Explore(ExploreAt::Window) && home.overlay.is_none(),
        );
        for (k, w) in home.top.iter().enumerate() {
            self.top_lens[k].to(crate::explore::window_index(*w) as f32);
        }
        target(
            &mut self.top_focus,
            home.focus == Focus::Window && home.overlay.is_none(),
        );
        self.switch_lens.to(home.explore.half as f32);
        target(
            &mut self.switch_focus,
            home.focus == Focus::Explore(ExploreAt::Switch) && home.overlay.is_none(),
        );
        if home.explore.half != self.shown_half {
            // the half's content comes in sliding up a little
            self.shown_half = home.explore.half;
            self.half_in.snap(0.0);
            self.half_in.to(1.0);
        }
        let hero = home
            .explore
            .shown_half()
            .hero
            .map(|t| (home.explore.half, t));
        if hero != self.explore_now {
            self.explore_was = self.explore_now;
            self.explore_now = hero;
            self.explore_mix.snap(0.0);
            self.explore_mix.to(1.0);
        }
        self.sync_told(home);
        let going = self.sliding_out().is_some() || self.closing().is_some();
        self.overviews.sync(home, going);
        if home.tab != self.shown_tab {
            // one tab fades out and the other in (the turn), each where it is: nothing of a
            // page moves (the user, 2026-12-29)
            let was = std::mem::replace(&mut self.shown_tab, home.tab);
            self.page.snap(self.page.target);
            self.peek.snap(self.peek.target);
            // a collection's view, and what it was opened from as it closes, comes with the
            // focus on a tile already
            if was == Tab::Collection || home.tab == Tab::Collection {
                for s in self.tiles.values_mut().chain(&mut self.more) {
                    s.snap(s.target);
                }
            }
            if let Some(v) = &home.collection {
                // the collection's own backdrop (its card's hero's) stays until its film's is
                // there to come over it
                let mem = &self.backdrops[COLLECTION];
                mem.held.set(layout::backdrop_of(Some(&v.entry)));
                mem.now.set(None);
                mem.shown.set(0.0);
            }
        }
        self.search.sync(home);
        let part_came = self.wiz.sync(home);
        target(&mut self.menu, menu_open);
        // a wizard's part on the TV shows Settings' rows on the wizard's own pane: Settings'
        // stays away
        let on_tv = home.wizard.as_ref().is_some_and(|w| w.on_tv());
        let open = home.overlay == Some(Overlay::Settings) && !on_tv;
        let was_closed = self.settings.target == 0.0 && self.settings.value <= 0.01;
        target(&mut self.settings, open);
        if on_tv {
            self.settings.snap(0.0);
        }
        if open || on_tv || self.settings.value > 0.01 {
            self.set.sync(home);
            if (open && was_closed) || part_came {
                // Settings opens where it is, nothing gliding into place
                for s in self.set.all_mut() {
                    s.snap(s.target);
                }
            }
        }
        match home.notices.shown() {
            Some(n) => {
                self.notice_text.clone_from(n);
                self.notice.to(1.0);
            }
            None => self.notice.to(0.0),
        }
        match &home.toast {
            Some(t) => {
                self.toast_text.clone_from(&t.text);
                self.toast.to(1.0);
            }
            None => self.toast.to(0.0),
        }
        self.play.sync(home, now);
        self.sync_picker(home);
        let depth = home.browser.as_ref().map_or(0, |b| b.levels.len());
        if depth != self.shown_depth {
            // a folder opened or left: it comes in where it is, its grid at its place
            self.shown_depth = depth;
            if depth > 0 {
                self.grid.snap(home.list_scroll(ListId::Browser));
            }
        }
        self.grid.to(home.list_scroll(ListId::Browser));
        match &home.all {
            Some(a) => {
                let lens = crate::all::sort_index(a.chooser.unwrap_or(a.sort)) as f32;
                let scroll = home.list_scroll(ListId::Full);
                if !self.full_open {
                    // opened: it comes in where it is
                    self.full_open = true;
                    self.full_grid.snap(scroll);
                    self.sort_lens.snap(lens);
                }
                self.full_grid.to(scroll);
                self.sort_lens.to(lens);
                target(&mut self.sort_focus, a.chooser.is_some());
            }
            None => {
                self.full_open = false;
                self.sort_focus.to(0.0);
            }
        }
        match &home.show {
            Some(v) => {
                let scroll = home.list_scroll(ListId::Episodes);
                if !self.show_open {
                    // opened: it comes in where it is
                    self.show_open = true;
                    self.show_list.snap(scroll);
                    self.season_lens.snap(v.season as f32);
                }
                self.show_list.to(scroll);
                self.season_lens.to(v.season as f32);
                target(&mut self.season_focus, v.chooser);
                target(&mut self.bubble_focus, v.bubble);
                let options = v.menu.as_ref().filter(|m| m.scope == Scope::Episode);
                let of = options.and_then(|m| Some((v.episodes().get(v.focus)?.id, m.clone())));
                target(&mut self.aside, of.is_some());
                if let Some(now) = of {
                    if self
                        .aside_shown
                        .as_ref()
                        .is_some_and(|(id, _)| *id != now.0)
                    {
                        // another's, the last one's still sliding back
                        self.aside.snap(0.0);
                        self.aside.to(1.0);
                    }
                    self.aside_shown = Some(now);
                }
                let more = home.show_more();
                target(&mut self.more_shown, more);
                target(&mut self.more_focus, more && v.more);
            }
            None => {
                self.show_open = false;
                self.season_focus.to(0.0);
                self.bubble_focus.to(0.0);
                self.aside.snap(0.0);
                self.aside_shown = None;
                self.more_shown.snap(0.0);
                self.more_focus.snap(0.0);
            }
        }
        if screen == Screen::Player {
            self.rest_shelves();
        }
        self.sync_busy(home, screen);
    }

    /// The clock bar's circles: moving only where that bar is, so that a scan draws nothing
    /// over a film or under Settings; elsewhere they are as they stand once it comes back.
    fn sync_busy(&mut self, home: &Home, screen: Screen) {
        let bars = match screen {
            Screen::Tab(tab, _) => tab != Tab::Collection,
            Screen::Full | Screen::Browser(_) => true,
            Screen::Down
            | Screen::Player
            | Screen::Chooser
            | Screen::Detail(_)
            | Screen::ExploreDetail
            | Screen::Show => false,
        };
        let moves = bars && home.overlay.is_none() && home.wizard.is_none();
        for r in Ring::ALL {
            let (shown, done) = home.busy.ring(r);
            let (there, full) = (&mut self.busy[r.index()], &mut self.busy_done[r.index()]);
            if there.value == 0.0 {
                // not there: it comes as full as it is, and nothing moves unseen meanwhile
                full.snap(done);
            }
            target(there, shown);
            full.to(done);
            if !moves {
                there.snap(there.target);
                full.snap(full.target);
            }
        }
    }

    /// The words of a title not in the library as its fuller details come: with it when they
    /// were here before it showed, else in place over a short fade.
    fn sync_told(&mut self, home: &Home) {
        let (title, known) = match &home.explore_detail {
            Some(d) => (Some((d.item.kind, d.item.tmdb_id)), d.details.is_some()),
            None => {
                let e = home
                    .explore
                    .hero_item()
                    .filter(|_| home.tab == Tab::Explore);
                let title = e.map(|e| (e.kind, e.tmdb_id));
                let told = title.and_then(|(k, t)| home.explore.told.of(k, t));
                (title, told.is_some())
            }
        };
        if title != self.told_now || !known {
            self.told_now = title;
            self.told.snap(if known { 1.0 } else { 0.0 });
        } else {
            self.told.to(1.0);
        }
    }

    /// A film's versions: unfolding while Home offers them, folding back once it doesn't
    /// (the list kept to draw until it is the capsule again).
    fn sync_picker(&mut self, home: &Home) {
        match &home.versions {
            Some(p) => {
                let scroll = home.list_scroll(ListId::Versions);
                if self.picker_shown.is_none() {
                    // unfolding: its rows where they are
                    self.picker_scroll.snap(scroll);
                }
                self.picker_scroll.to(scroll);
                self.picker_shown = Some(p.clone());
                self.picker.to(1.0);
            }
            None => {
                self.picker.to(0.0);
                if self.picker.settled() {
                    self.picker_shown = None;
                }
            }
        }
    }

    /// The clock the springs last moved at, set: the next step moves them from `at`.
    pub fn restart(&mut self, at: Duration) {
        self.last = Some(at);
    }

    /// The springs moved on to `now`, a frame's time.
    pub fn step(&mut self, now: Duration) {
        let dt = self
            .last
            .map_or(0.0, |l| now.saturating_sub(l).as_secs_f32());
        self.last = Some(now.max(self.last.unwrap_or(now)));
        let all = self
            .bar_open
            .iter_mut()
            .chain(&mut self.bar_lit)
            .chain(&mut self.bar_active)
            .chain(&mut self.busy)
            .chain(&mut self.busy_done)
            .chain(&mut self.hero)
            .chain(&mut self.more)
            .chain(self.rows.iter_mut().flatten())
            .chain(self.tiles.values_mut())
            .chain([
                &mut self.page,
                &mut self.peek,
                &mut self.told,
                &mut self.overviews.mix,
                &mut self.menu,
                &mut self.settings,
                &mut self.toast,
                &mut self.notice,
                &mut self.grid,
                &mut self.full_grid,
                &mut self.sort_lens,
                &mut self.sort_focus,
                &mut self.show_list,
                &mut self.season_lens,
                &mut self.season_focus,
                &mut self.bubble_focus,
                &mut self.aside,
                &mut self.more_shown,
                &mut self.more_focus,
                &mut self.turn,
                &mut self.morph,
                &mut self.slide,
                &mut self.window_focus,
                &mut self.top_focus,
                &mut self.switch_lens,
                &mut self.switch_focus,
                &mut self.half_in,
                &mut self.explore_mix,
                &mut self.picker,
                &mut self.picker_scroll,
            ])
            .chain(&mut self.bars)
            .chain(&mut self.window_lens)
            .chain(&mut self.top_lens)
            .chain(self.explore_rows.iter_mut().flatten())
            .chain(&mut self.hero_mix)
            .chain(self.play.all_mut())
            .chain(self.set.all_mut())
            .chain(self.search.all_mut())
            .chain(self.wiz.all_mut());
        for s in all {
            s.step(dt);
        }
        self.overviews.take_up();
    }

    /// Whether anything still moves.
    pub fn animating(&self) -> bool {
        let all = self
            .bar_open
            .iter()
            .chain(&self.bar_lit)
            .chain(&self.bar_active)
            .chain(&self.busy)
            .chain(&self.busy_done)
            .chain(&self.hero)
            .chain(&self.more)
            .chain(self.rows.iter().flatten())
            .chain(self.tiles.values())
            .chain([
                &self.page,
                &self.peek,
                &self.told,
                &self.overviews.mix,
                &self.menu,
                &self.settings,
                &self.toast,
                &self.notice,
                &self.grid,
                &self.full_grid,
                &self.sort_lens,
                &self.sort_focus,
                &self.show_list,
                &self.season_lens,
                &self.season_focus,
                &self.bubble_focus,
                &self.aside,
                &self.more_shown,
                &self.more_focus,
                &self.turn,
                &self.morph,
                &self.slide,
                &self.window_focus,
                &self.top_focus,
                &self.switch_lens,
                &self.switch_focus,
                &self.half_in,
                &self.explore_mix,
                &self.picker,
                &self.picker_scroll,
            ])
            .chain(&self.bars)
            .chain(&self.window_lens)
            .chain(&self.top_lens)
            .chain(self.explore_rows.iter().flatten())
            .chain(&self.hero_mix)
            .chain(self.play.all())
            .chain(self.set.all())
            .chain(self.search.all())
            .chain(self.wiz.all());
        all.into_iter().any(|s| !s.settled())
    }

    /// How far a list's scroll bar has the focus (0 to 1).
    pub fn bar(&self, list: ListId) -> f32 {
        self.bars[list.index()].value.clamp(0.0, 1.0)
    }

    /// A film's versions' list: its scroll, in rows, and how far its scroll bar has the focus.
    pub fn versions_list(&self) -> (f32, f32) {
        (self.picker_scroll.value, self.bar(ListId::Versions))
    }

    /// A tile's focus now (0 to 1).
    pub fn tile(&self, id: TileId) -> f32 {
        self.tiles.get(&id).map_or(0.0, |s| s.value)
    }
}
