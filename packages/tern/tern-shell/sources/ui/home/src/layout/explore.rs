// SPDX-License-Identifier: MIT
// Copyright (C) 2026-present Tern (https://github.com/roycomp/tern)

//! The Explore tab on the 1080p frame (`crate::explore`), laid out as the Movies and TV tabs
//! are: just under the quad-bar (the top-left bar: Search, Movies, TV, Explore), at a fixed
//! place, the switch between its halves, **Movies** and **TV** (a small glass capsule, the
//! half shown on a faint fill, a lens of brighter glass while it has the focus); the page
//! under it fades out before reaching it as it rises; over the hero title's backdrop its
//! words (logo or title, facts and ratings, overview) and its buttons: Play and Details for
//! a title in the library, else where its request stands ([`title_row`]: Request, Request
//! more, Details, "Not in your library" and the request's line), the same row as on the
//! title's own screen ([`title_screen`]). The cluster is low while the rows peek and up with
//! them as the Movies tab's; then two rows of plain posters, **Popular** and **Top rated**,
//! the second with its window chooser at its title (a capsule as the switch) and a note of
//! the score it is ordered by. A list loading shows placeholders; one that can't be had a
//! line saying what to do.

use tern_api::library::{self as lib, ExploreItem, Kind as Of, PictureId};

use crate::explore::{self, HALVES, Shelf, half_word, window_word};
use crate::home::{ExploreAt, Focus, HeroButton, Home, Tab, VISIBLE};
use crate::library::words;
use crate::scene::{Kind, Layer, Shape, VIEW_H, VIEW_W};
use crate::text::{Face, Fonts};
use crate::view::{EXPLORE, View};

use super::{
    Art, BOTTOM_ROOM, BUTTON_GAP, BUTTON_H, CAPTION, COL, DIMMED, HERO_BUTTONS, HeroShows, LENS,
    MARGIN, POSTER_ASK, POSTER_H, POSTER_W, ROW_GAP, ROWS_PEEK, Row, TILE_GROW, TINT, WHITE, Words,
    below_alpha, button_ink, button_width, dim_since, glass, grey, plain_ground_seeded,
    plain_picture, shadow, text, tile_state,
};

/// The switch's top: a small gap under the quad-bar (whose glass ends at 120), just wider
/// than the reach at which two glasses bend each other (`crate::levels::TOUCH`), so it costs
/// no capture of its own. It stays there, whatever has the focus.
const SWITCH_TOP: f32 = 146.0;
/// Where the page fades out as it rises (`crate::scene::Layer::fade`): fully hidden at the
/// switch's foot, so nothing of it runs under the switch, and whole by the hero's logo with
/// the focus on Popular, which stands clear of it.
pub const PAGE_FADE: (f32, f32) = (SWITCH_TOP + CAP_H, SWITCH_TOP + CAP_H + 20.0);
const _: () = assert!(super::LOGO[1] >= PAGE_FADE.1);
/// The key the switch's layer holds while the half changes (`crate::scene::Layer::hold`).
const SWITCH_HOLD: u8 = 1;
/// The rows: Popular's top (its title between the line under the hero's buttons and the
/// first poster, grown), each row's title band above its tiles (Top rated's with room for
/// the window chooser), and from
/// Popular's top to Top rated's: below the frame while Popular has the focus, so nothing of
/// it shows at the foot.
const ROW_TOP: f32 = 627.0;
const TILE_TOP: [f32; explore::ROWS] = [58.0, 62.0];
const PITCH: f32 = TILE_TOP[0] + POSTER_H + CAPTION + ROW_GAP;
const _: () = assert!(ROW_TOP + PITCH > VIEW_H);
/// A row with no titles to show (a line saying why instead) is only this tall.
const SHORT: f32 = TILE_TOP[1] + 64.0 + ROW_GAP;
/// The line under a title's buttons: its baseline below their foot (clear of the focused
/// one, grown, and of Popular's title under it).
const HINT: f32 = 32.0;
/// A capsule (the switch, the window chooser): its height, a choice's, the room round a
/// choice's word; the chooser's left after the row's title.
const CAP_H: f32 = 46.0;
const CHOICE_H: f32 = 36.0;
const CHOICE_PAD: f32 = 18.0;
pub(super) const CAP_GAP: f32 = 26.0;

/// Whether no row shows posters (both lists refused or empty): no hero, the rows go up,
/// nothing peeks.
pub fn bare(home: &Home) -> bool {
    !(0..explore::ROWS).any(|r| tall(home, r))
}

/// Whether a row shows posters (or their stand-ins while it loads), not a line.
fn tall(home: &Home, row: usize) -> bool {
    match home.explore.shelf(row) {
        Shelf::Loading => true,
        Shelf::Ready(e) => !e.items.is_empty(),
        Shelf::Failed(_) => false,
    }
}

/// A row's top (Popular 0, Top rated 1), before the page's scroll and the peek.
fn row_top(home: &Home, row: usize) -> f32 {
    // with no title to show at all (both lists refused) there is no hero: the rows go up
    let first = if bare(home) {
        super::HERO_TOP + 52.0
    } else {
        ROW_TOP
    };
    (0..row.min(explore::ROWS)).fold(first, |y, r| y + if tall(home, r) { PITCH } else { SHORT })
}

/// What a row that can't be had says: its why, unless the row above said the same.
fn refusal_line(home: &Home, row: usize) -> Option<String> {
    let Shelf::Failed(e) = home.explore.shelf(row) else {
        return None;
    };
    let above = row
        .checked_sub(1)
        .map(|r| home.explore.shelf(r))
        .is_some_and(|s| *s == Shelf::Failed(*e));
    (!above).then(|| words::explore_refusal(home.explore.kind(), *e))
}

/// Whether a row's focused poster has its caption (its title, year, and that the library has
/// it): not Popular's, which the hero over it says already (the user, 2026-12-28); Top
/// rated's, whose page has scrolled the hero away.
fn captioned(row: usize) -> bool {
    row != explore::POPULAR
}

/// The page's scroll for the focus on Explore: none on the switch and the hero; on a row,
/// enough for its tiles (the focused one grown) and its caption, if it has one, to end above
/// the frame's bottom: none on Popular, so the hero stays clear of the switch.
pub fn page_scroll(home: &Home) -> f32 {
    let foot = |row: usize| {
        let caption = if captioned(row) { CAPTION } else { 0.0 };
        row_top(home, row) + TILE_TOP[row.min(1)] + POSTER_H * (1.0 + TILE_GROW * 0.5) + caption
    };
    let bottom = match home.focus {
        Focus::Explore(ExploreAt::Tile { row, .. }) => foot(row),
        Focus::Explore(ExploreAt::Window) if tall(home, explore::TOP) => foot(explore::TOP),
        Focus::Explore(ExploreAt::Window) => row_top(home, explore::TOP) + SHORT,
        Focus::Explore(ExploreAt::Switch)
        | Focus::Bar(_)
        | Focus::Hero(_)
        | Focus::Row { .. }
        | Focus::Window
        | Focus::Search => {
            return 0.0;
        }
    };
    (bottom - BOTTOM_ROOM * 0.5 - (VIEW_H - BOTTOM_ROOM)).max(0.0)
}

/// What an Explore title's words say: the library item's when it is one (its state among its
/// facts), else what the list carried and its fuller details once they came, its logo among
/// them (`told` of the way in, `View::told`). The list's overview stays when it had one, so
/// nothing under the title moves as the details come.
fn title_words<'a>(
    home: &'a Home,
    e: &'a ExploreItem,
    details: Option<&'a lib::Details>,
    told: f32,
) -> Words<'a> {
    if let Some(item) = home.explore.library_item(e) {
        let mut w = Words::of(item);
        if w.ratings.is_none_or(|r| r.is_empty()) {
            w.ratings = Some(&e.ratings);
        }
        return w;
    }
    let details = details.or_else(|| home.explore.told.of(e.kind, e.tmdb_id));
    Words {
        logo: details.and_then(|d| d.logo),
        title: e.title.clone(),
        facts: words::explore_facts(e.kind, e.year, details),
        ratings: details
            .map(|d| &d.ratings)
            .filter(|r| !r.is_empty())
            .or(Some(&e.ratings)),
        overview: listed(e).or(some(details.and_then(|d| d.overview.as_deref()))),
        card: None,
        before: details.map(|_| super::Before {
            facts: words::explore_facts(e.kind, e.year, None),
            ratings: Some(&e.ratings),
            overview: listed(e).is_some(),
            told,
        }),
    }
}

/// An overview, if it says anything.
fn some(overview: Option<&str>) -> Option<&str> {
    overview.filter(|o| !o.trim().is_empty())
}

/// The overview the list carried.
fn listed(e: &ExploreItem) -> Option<&str> {
    some(e.overview.as_deref())
}

/// What the title's screen `v` says of its story, its hero and its details alike: the overview
/// of [`title_words`].
pub(super) fn title_said<'a>(
    home: &'a Home,
    v: &'a crate::explore::ExploreDetail,
) -> super::overview::Said<'a> {
    let e = &v.item;
    let says = match home.explore.library_item(e) {
        Some(item) => words::overview(item),
        None => listed(e).or_else(|| {
            let known = home.explore.told.of(e.kind, e.tmdb_id);
            some(v.details.as_deref().or(known)?.overview.as_deref())
        }),
    };
    (says, says)
}

/// A hero title's backdrop: its half's and TMDB id's.
fn title_backdrop(home: &Home, hero: Option<(usize, u64)>) -> Option<PictureId> {
    let (half, tmdb) = hero?;
    home.explore.find_in(half, tmdb)?.backdrop
}

/// The hero's backdrop over Home's background, cross-fading from the title before it
/// (`view.explore_mix`) as the Movies tab's does; all at opacity `a`; the next hero's asked
/// ahead, unseen.
pub fn backdrop(home: &Home, view: &View, art: Art, a: f32) -> Vec<Shape> {
    let mix = view.explore_mix.value.clamp(0.0, 1.0);
    let hero = home
        .explore
        .shown_half()
        .hero
        .map(|t| (home.explore.half, t));
    let now = title_backdrop(home, hero);
    let mem = &view.backdrops[crate::view::EXPLORE_BACKDROP];
    let mut out = super::follow_backdrop(mem, art, now, mix, a);
    // the next hero's asked ahead, unseen
    let h = home.explore.half;
    if let Some(id) = title_backdrop(home, home.upcoming_explore_hero(h).map(|t| (h, t))) {
        out.push(super::backdrop(id, 0.0));
    }
    out
}

/// A library film's words on its own screen: with the focus on Explore's title for it, as
/// Explore's hero says them (its scores where the library has none), so nothing of them
/// changes as the one becomes the other.
pub(super) fn film_words<'a>(home: &'a Home, item: &'a lib::Item) -> Words<'a> {
    let mut w = Words::of(item);
    if home.tab == Tab::Explore
        && w.ratings.is_none_or(|r| r.is_empty())
        && let Some(e) = home.explore.hero_item()
        && e.in_library == Some(item.id)
    {
        w.ratings = Some(&e.ratings);
    }
    w
}

/// What stands under a title's words that the library hasn't: its request's button as it
/// stands and the line under it (`crate::requests`), and whether it has Request more.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct TitleRow {
    button: crate::requests::Button,
    more: bool,
}

impl TitleRow {
    fn of(home: &Home, e: &ExploreItem) -> TitleRow {
        TitleRow {
            button: home.requests.button(e.kind, e.tmdb_id),
            more: home.requests.more(e.kind, e.tmdb_id),
        }
    }

    /// The left edge of the button its seasons' list hangs from: Request more, else Request.
    fn list_x(&self, fonts: &Fonts) -> f32 {
        if self.more {
            MARGIN + button_width(fonts, &self.button.label) + BUTTON_GAP
        } else {
            MARGIN
        }
    }
}

/// The row under the words of a title not in the library, its buttons' top at `y`, on
/// Explore's hero and on the title's own screen alike (`p` of the way to its details, where
/// Details is Options and the pane says the line): Request, its word the title's state on
/// its instance (dimmed while it takes no OK), Request more for a show with seasons not all
/// there, Details, a dark capsule saying it isn't in the library; under them the state's
/// line.
pub(super) fn title_row(l: &mut Layer, fonts: &Fonts, view: &View, row: &TitleRow, y: f32, p: f32) {
    let TitleRow { button: b, more } = row;
    let on = |b| super::lit(view, b);
    let ink = if b.active { 1.0 } else { DIMMED };
    let ask = on(HeroButton::Play);
    let mut x = MARGIN + button_ink(l, fonts, None, &b.label, MARGIN, y, ask, ink) + BUTTON_GAP;
    if *more {
        let on = on(HeroButton::More);
        x += button_ink(l, fonts, None, REQUEST_MORE, x, y, on, 1.0) + BUTTON_GAP;
    }
    let details = on(HeroButton::Details);
    x += super::morph_button(l, fonts, super::DETAILS, super::OPTIONS, x, y, details, p)
        + BUTTON_GAP;
    super::said(l, fonts, "Not in your library", x, y);
    let hint = super::go_out(p);
    if hint > 0.0 {
        let line = fonts.fit(Face::Body, &b.hint, 1500.0);
        let base = y + BUTTON_H + HINT;
        text(
            l,
            fonts,
            Face::Body,
            &line,
            MARGIN,
            base,
            grey(1.0, 0.72 * hint),
        );
    }
}

/// The seasons to request open on Explore's hero: over its words, above the button they were
/// opened from where it stands with the focus on the hero (the rows peeking).
pub fn hero_seasons(fonts: &Fonts, home: &Home, view: &View) -> Option<Layer> {
    let pick = home.requests.pick.as_ref()?;
    if home.explore_detail.is_some() || home.show.is_some() {
        return None;
    }
    let e = home
        .explore
        .hero_item()
        .filter(|e| e.in_library.is_none())?;
    let x = TitleRow::of(home, e).list_x(fonts);
    let (_, h) = super::detail::seasons_size(fonts, pick);
    let y = HERO_BUTTONS + ROWS_PEEK - LIST_GAP - h;
    Some(super::detail::seasons_menu(
        fonts, home, view, pick, x, y, 1.0,
    ))
}

/// Between a button and the list hung over or under it.
const LIST_GAP: f32 = 16.0;

/// What the hero shows: the shown title's words and buttons, cross-fading from the one
/// before (of the same half). None with no hero.
pub(super) fn hero_shows<'a>(home: &'a Home, view: &View) -> Option<HeroShows<'a>> {
    let half = home.explore.half;
    let h = home.explore.hero_item()?;
    let was = view
        .explore_was
        .filter(|(half, t)| *half == home.explore.half && Some(*t) != Some(h.tmdb_id))
        .and_then(|(_, t)| home.explore.find(t));
    Some(HeroShows {
        now: title_words(home, h, None, view.told.value),
        was: was.map(|w| title_words(home, w, None, 1.0)),
        mix: view.explore_mix.value.clamp(0.0, 1.0),
        // asked ahead with its backdrop, unseen
        upcoming_logo: home
            .upcoming_explore_hero(half)
            .and_then(|t| home.explore.find(t))
            .and_then(|e| title_words(home, e, None, 1.0).logo),
        row: hero_row(home, h),
        row_was: was.map(|w| hero_row(home, w)),
    })
}

/// The bubbles of the title `e` in the hero.
fn hero_row(home: &Home, e: &ExploreItem) -> Row {
    if e.in_library.is_some() {
        match (home.explore.library_item(e), home.explore_waits(e)) {
            (_, Some(line)) => Row::Waits(line),
            (Some(item), None) => super::library_row(home, item),
            (None, None) => Row::Play(crate::home::PLAY),
        }
    } else {
        Row::Ask(TitleRow::of(home, e))
    }
}

/// The switch between the halves, just under the quad-bar at a fixed place: its own layer
/// (glass over the page, held while the half changes, so it stays as it is).
pub fn switch(fonts: &Fonts, home: &Home, view: &View) -> Layer {
    let words = HALVES.map(half_word);
    let mut l = capsule(
        fonts,
        &words,
        home.explore.half,
        view.switch_lens.value,
        view.switch_focus.value,
        switch_left(fonts),
        SWITCH_TOP + CAP_H * 0.5,
    )
    .0;
    l.hold = SWITCH_HOLD;
    l
}

/// The switch's left: its middle under the quad-bar's resting glass's middle (the bar as it
/// is with nothing in it focused), so it stays put as the bar's items open and close.
pub fn switch_left(fonts: &Fonts) -> f32 {
    let (x, w) = super::quad_rest();
    x + w * 0.5 - capsule_width(fonts, &HALVES.map(half_word)) * 0.5
}

/// A capsule's width for its `words`.
fn capsule_width(fonts: &Fonts, words: &[&str]) -> f32 {
    let choices: f32 = words
        .iter()
        .map(|w| fonts.measure(Face::Label, w) + 2.0 * CHOICE_PAD)
        .sum();
    choices + (CAP_H - CHOICE_H)
}

/// The Explore tab drawn into `layer` (the content, which scrolls); the layers that scroll
/// with it (the window chooser: glass over the content). The switch is apart ([`switch`]).
pub fn content(layer: &mut Layer, fonts: &Fonts, home: &Home, view: &View, art: Art) -> Vec<Layer> {
    let peek = super::rows_down(view);
    let half = home.explore.half.min(1);
    let mut riders = Vec::new();
    // the hero in a layer of its own, held through the change to the screen its Details
    // opens; it sits just above the rows, and moves up with them
    riders.extend(super::tab_hero(fonts, home, view, art));
    riders.extend(super::hero_picker(fonts, view));
    let focused = match home.focus {
        Focus::Explore(ExploreAt::Tile { row, col }) if home.overlay.is_none() => Some((row, col)),
        Focus::Explore(_)
        | Focus::Bar(_)
        | Focus::Hero(_)
        | Focus::Row { .. }
        | Focus::Window
        | Focus::Search => None,
    };
    // the row the page is at: the focused one (Top rated's with its chooser), else the first
    let anchor = match home.focus {
        Focus::Explore(ExploreAt::Tile { row, .. }) => row,
        Focus::Explore(ExploreAt::Window) => explore::TOP,
        Focus::Explore(ExploreAt::Switch)
        | Focus::Bar(_)
        | Focus::Hero(_)
        | Focus::Row { .. }
        | Focus::Window
        | Focus::Search => 0,
    };
    for row in 0..explore::ROWS {
        let ry = row_top(home, row) + peek;
        // a row below it shows only as it comes up whole, as on Movies
        let a = if row > anchor {
            let h = if tall(home, row) {
                TILE_TOP[row] + POSTER_H
            } else {
                SHORT
            };
            below_alpha(ry - view.page.value + h)
        } else {
            1.0
        };
        if a <= 0.0 {
            continue;
        }
        let (shapes0, glyphs0) = (layer.shapes.len(), layer.glyphs.len());
        let tw = text(
            layer,
            fonts,
            Face::Heading,
            explore::row_title(row),
            MARGIN,
            ry + 32.0,
            WHITE,
        );
        let mut note_x = MARGIN + tw + 22.0;
        if row == explore::TOP {
            let (mut l, end) = chooser(fonts, home, view, MARGIN + tw + CAP_GAP, ry + 22.0);
            l.fade = Some(PAGE_FADE);
            l.alpha *= a;
            riders.push(l);
            note_x = end + 20.0;
            let by = match home.explore.by() {
                Some(s) => crate::ratings::source_word(s),
                None => "TMDB",
            };
            let note = format!("by {by}");
            note_x += text(
                layer,
                fonts,
                Face::Small,
                &note,
                note_x,
                ry + 30.0,
                grey(1.0, 0.62),
            );
            note_x += 18.0;
        }
        if home.explore.refreshing(row) {
            text(
                layer,
                fonts,
                Face::Small,
                "Updating\u{2026}",
                note_x,
                ry + 30.0,
                grey(1.0, 0.5),
            );
        }
        let ty = ry + TILE_TOP[row];
        match home.explore.shelf(row) {
            Shelf::Loading => placeholders(layer, ty),
            Shelf::Failed(_) => {
                if let Some(why) = refusal_line(home, row) {
                    text(
                        layer,
                        fonts,
                        Face::Body,
                        &why,
                        MARGIN,
                        ty + 30.0,
                        grey(1.0, 0.82),
                    );
                }
            }
            Shelf::Ready(list) if list.items.is_empty() => {
                let none = match home.explore.kind() {
                    Of::Films => "No films here yet.",
                    Of::Shows => "No shows here yet.",
                };
                text(
                    layer,
                    fonts,
                    Face::Body,
                    none,
                    MARGIN,
                    ty + 30.0,
                    grey(1.0, 0.82),
                );
            }
            Shelf::Ready(list) => {
                let scroll = view.explore_rows[half][row].value;
                let mut last = None;
                for (col, e) in list.items.iter().enumerate() {
                    let x = MARGIN + col as f32 * COL - scroll;
                    // only the tiles on screen: their pictures alone are asked for
                    if x + POSTER_W < 0.0 || x > VIEW_W {
                        continue;
                    }
                    let f = view.tile((EXPLORE, row, col));
                    // the focused tile (or the one fading) last, over its neighbours
                    if focused == Some((row, col)) || (f > 0.01 && last.is_none()) {
                        if let Some((lc, lx)) = last.replace((col, x)) {
                            poster(
                                layer,
                                fonts,
                                art,
                                home,
                                &list.items[lc],
                                lx,
                                ty,
                                row,
                                lc,
                                view,
                            );
                        }
                        continue;
                    }
                    poster(layer, fonts, art, home, e, x, ty, row, col, view);
                }
                if let Some((lc, lx)) = last {
                    poster(
                        layer,
                        fonts,
                        art,
                        home,
                        &list.items[lc],
                        lx,
                        ty,
                        row,
                        lc,
                        view,
                    );
                }
            }
        }
        if a < 1.0 {
            dim_since(layer, shapes0, glyphs0, a);
        }
    }
    riders
}

/// A row's stand-ins while its list loads: plain dim posters.
fn placeholders(layer: &mut Layer, ty: f32) {
    for col in 0..VISIBLE {
        let x = MARGIN + col as f32 * COL;
        let a = 0.10 * (1.0 - col as f32 / (VISIBLE as f32 + 2.0));
        layer
            .shapes
            .push(Shape::new(Kind::Fill, x, ty, POSTER_W, POSTER_H, 0.0).color(grey(0.6, a)));
    }
}

/// An Explore film as a plain poster (as the rows' are: no ratings on it): its picture over
/// the generated pattern, its name on the pattern until the picture is there; a library
/// film's resume bar and watched mark; under it, while focused, its name and its year (and
/// that the library has it), in a row whose hero is out of sight ([`captioned`]).
#[allow(clippy::too_many_arguments)]
fn poster(
    layer: &mut Layer,
    fonts: &Fonts,
    art: Art,
    home: &Home,
    e: &ExploreItem,
    x: f32,
    y: f32,
    row: usize,
    col: usize,
    view: &View,
) {
    let focus = view.tile((EXPLORE, row, col));
    let grow = 1.0 + TILE_GROW * focus;
    let place = plain_ground_seeded(layer, e.tmdb_id, [x, y, POSTER_W, POSTER_H], focus);
    let inner = place.0;
    let shown = match e.poster {
        Some(id) => plain_picture(layer, art, id, POSTER_ASK, place, 0.0),
        None => 0.0,
    };
    let words_a = 1.0 - shown;
    if words_a > 0.01 {
        let pad = 16.0 * grow;
        let lines = fonts.wrap(Face::Small, &e.title, inner[2] - 2.0 * pad, 3);
        let line_h = 27.0;
        let mut base =
            inner[1] + inner[3] - pad - 18.0 * grow - lines.len().saturating_sub(1) as f32 * line_h;
        for l in &lines {
            text(
                layer,
                fonts,
                Face::Small,
                l,
                inner[0] + pad,
                base,
                grey(1.0, 0.96 * words_a),
            );
            base += line_h;
        }
    }
    let item = home.explore.library_item(e);
    if let Some(item) = item {
        tile_state(layer, item, inner, grow);
    }
    if focus > 0.01 && captioned(row) {
        let left = x - POSTER_W * (grow - 1.0) * 0.5;
        let below = y + POSTER_H * (1.0 + (grow - 1.0) * 0.5) + 32.0;
        let room = 2.0 * COL - (COL - POSTER_W);
        let t = fonts.fit(Face::Label, &e.title, room);
        text(
            layer,
            fonts,
            Face::Label,
            &t,
            left + 4.0,
            below,
            grey(1.0, focus),
        );
        let year = e.year.map(|y| y.to_string());
        let detail = match (year, e.in_library.is_some()) {
            (Some(y), true) => Some(format!("{y}  \u{b7}  In your library")),
            (None, true) => Some("In your library".to_string()),
            (y, false) => y,
        };
        if let Some(d) = detail {
            let d = fonts.fit(Face::Small, &d, room);
            text(
                layer,
                fonts,
                Face::Small,
                &d,
                left + 4.0,
                below + 27.0,
                grey(1.0, 0.68 * focus),
            );
        }
    }
}

/// The window chooser of the half shown at (`x`, centred on `cy`): its own layer (glass
/// over the content) and where it ends.
fn chooser(fonts: &Fonts, home: &Home, view: &View, x: f32, cy: f32) -> (Layer, f32) {
    let half = home.explore.half.min(1);
    let words = lib::Window::ALL.map(window_word);
    capsule(
        fonts,
        &words,
        explore::window_index(home.explore.window()),
        view.window_lens[half].value,
        view.window_focus.value,
        x,
        cy,
    )
}

/// A capsule of choices at (`x`, centred on `cy`), `words` left to right, the one `shown`
/// on a faint fill; while it has the focus (`focus`, 0 to 1) a lens of brighter glass at
/// `lens` (a choice's index, gliding between them). Its own layer and where it ends.
pub(super) fn capsule(
    fonts: &Fonts,
    words: &[&str],
    shown: usize,
    lens: f32,
    focus: f32,
    x: f32,
    cy: f32,
) -> (Layer, f32) {
    let mut l = Layer::new();
    let inset = (CAP_H - CHOICE_H) * 0.5;
    let mut choices = Vec::with_capacity(words.len());
    let mut cx = x + inset;
    for w in words {
        let cw = fonts.measure(Face::Label, w) + 2.0 * CHOICE_PAD;
        choices.push((cx, cw));
        cx += cw;
    }
    let total = cx + inset - x;
    let y = cy - CAP_H * 0.5;
    l.shapes.push(shadow(
        [x, y, total, CAP_H],
        CAP_H * 0.5,
        18.0,
        6.0,
        grey(0.0, 0.28),
    ));
    l.shapes
        .push(glass(x, y, total, CAP_H, CAP_H * 0.5, 0.0, TINT));
    let f = focus.clamp(0.0, 1.0);
    let top = y + inset;
    if let Some((sx, sw)) = choices.get(shown) {
        l.shapes.push(
            Shape::new(Kind::Fill, *sx, top, *sw, CHOICE_H, CHOICE_H * 0.5)
                .color(grey(1.0, 0.14 * (1.0 - f))),
        );
    }
    let last = choices.len().saturating_sub(1);
    if f > 0.01 && !choices.is_empty() {
        let t = lens.clamp(0.0, last as f32);
        let i = t.floor() as usize;
        let j = (i + 1).min(last);
        let u = t - i as f32;
        let (ax, aw) = choices[i];
        let (bx, bw) = choices[j];
        let (lx, lw) = (ax + (bx - ax) * u, aw + (bw - aw) * u);
        l.shapes.push(shadow(
            [lx, top, lw, CHOICE_H],
            CHOICE_H * 0.5,
            12.0,
            3.0,
            grey(0.0, 0.25 * f),
        ));
        l.shapes
            .push(glass(lx, top, lw, CHOICE_H, CHOICE_H * 0.5, f, LENS).opacity(f));
    }
    for (n, ((cx, cw), word)) in choices.iter().zip(words).enumerate() {
        let ww = fonts.measure(Face::Label, word);
        let ink = if n == shown { 1.0 } else { 0.66 + 0.2 * f };
        text(
            &mut l,
            fonts,
            Face::Label,
            word,
            (cx + (cw - ww) * 0.5).round(),
            cy + 9.0,
            grey(1.0, ink),
        );
    }
    (l, x + total)
}

/// An Explore title not in the library, on its own screen (`crate::explore::ExploreDetail`),
/// at opacity `a`, laid out as a film's screen ([`title_screen`]).
pub fn detail_layers(fonts: &Fonts, home: &Home, view: &View, art: Art, a: f32) -> Vec<Layer> {
    let Some(v) = &home.explore_detail else {
        return Vec::new();
    };
    let drop = super::slide_drop(view, v.slides);
    let p = view.openness(v.open);
    let mut out = title_screen(fonts, home, view, art, v, p, a, true, drop);
    if super::film_slide(view).is_some()
        && let Some(cluster) = out.first_mut()
    {
        cluster.fade = Some(super::page_fade(home));
    }
    out
}

/// An Explore title's screen `v`, `p` of the way open (as a film's screen's,
/// `super::detail::screen`), at opacity `a`: in the top half its cluster (its title, facts
/// and ratings on the content's width, its whole overview) over its row ([`title_row`]); in
/// the bottom half a pane: the title (who made it and is in it, its length or seasons and
/// years, its certification and ratings) and where its request stands (the instance's state
/// and what it means). Opened by the hero's Details the hero's cluster is held: its words and
/// row, the same as these, carried up. Going back (`View::closing`) the same backwards: the
/// hero draws the cluster, so only the pane is drawn here (without its `cluster`). The
/// cluster sits `drop` below its place (above it, negative: Explore's hero coming down to
/// it, `super::film_slide`).
#[allow(clippy::too_many_arguments)]
pub fn title_screen(
    fonts: &Fonts,
    home: &Home,
    view: &View,
    art: Art,
    v: &crate::explore::ExploreDetail,
    p: f32,
    a: f32,
    cluster: bool,
    drop: f32,
) -> Vec<Layer> {
    use super::detail::{DOWN, REST_DY, panel_top};
    let p = p.clamp(0.0, 1.0);
    let mut l = Layer {
        alpha: a,
        hold: if v.from_hero { super::HERO_HOLD } else { 0 },
        rises: true,
        ..Layer::new()
    };
    let dy = DOWN + (REST_DY - DOWN) * p + drop;
    let w = title_words(home, &v.item, v.details.as_deref(), view.told.value);
    let o = super::Opened {
        summary: super::summary(view, v.from_hero, v.slides),
        details: p,
        own: true,
    };
    let mono = home.ratings_mono;
    let lower = super::hero_text(&mut l, fonts, view, art, &w, 1.0, dy, mono, o);
    let y = HERO_BUTTONS + dy + lower;
    let row = TitleRow::of(home, &v.item);
    title_row(&mut l, fonts, view, &row, y, p);
    let mut out = Vec::new();
    if cluster {
        out.push(l);
    }
    if p > 0.0 {
        out.push(title_pane(fonts, home, v, &row.button, panel_top(p), a));
    }
    // the seasons to request: over the words above the buttons on the title's hero, under
    // them over the pane once open
    if let Some(pick) = home.requests.pick.as_ref().filter(|_| cluster) {
        let (_, h) = super::detail::seasons_size(fonts, pick);
        let my = if p < 0.5 {
            y - LIST_GAP - h
        } else {
            y + BUTTON_H + LIST_GAP
        };
        let x = row.list_x(fonts);
        out.push(super::detail::seasons_menu(
            fonts, home, view, pick, x, my, a,
        ));
    }
    out
}

/// An Explore title's pane at `top`: on the left what TMDB says of it (or that it is being
/// asked, or why it can't be), its ratings under; on the right where its request stands, the
/// instance's state and the line saying what it means.
fn title_pane(
    fonts: &Fonts,
    home: &Home,
    v: &crate::explore::ExploreDetail,
    b: &crate::requests::Button,
    top: f32,
    a: f32,
) -> Layer {
    use super::detail::{FACT_LINES, FACT_PITCH, LABEL_W, Pane, facts, pane};
    let mut l = Layer {
        alpha: a,
        rises: true,
        ..Layer::new()
    };
    let shows = v.item.kind == Of::Shows;
    let heads = [if shows { "The show" } else { "The film" }, "Your request"];
    let Pane {
        x: [x0, x1],
        col_w,
        first,
    } = pane(&mut l, fonts, top, heads);
    let d = v
        .details
        .as_deref()
        .or_else(|| home.explore.told.of(v.item.kind, v.item.tmdb_id));
    let rows = d
        .map(|d| crate::detail::words::title_facts(shows, d))
        .unwrap_or_default();
    let used = facts(&mut l, fonts, &rows, x0, first, col_w, FACT_LINES - 1);
    let ratings = d
        .map(|d| &d.ratings)
        .filter(|r| !r.is_empty())
        .or(Some(&v.item.ratings).filter(|r| !r.is_empty()));
    if let Some(r) = ratings {
        let base = first + used as f32 * FACT_PITCH;
        text(
            &mut l,
            fonts,
            Face::Small,
            "Ratings",
            x0,
            base,
            grey(1.0, 0.6),
        );
        super::ratings(
            &mut l,
            fonts,
            r,
            home.ratings_mono,
            Face::Body,
            x0 + LABEL_W,
            base,
            1.0,
        );
    }
    if rows.is_empty() {
        // asked, or why it can't be had
        let why = match v.failed {
            Some(e) => words::explore_refusal(v.item.kind, e),
            None => "Asking TMDB\u{2026}".to_string(),
        };
        let at = first + if ratings.is_some() { FACT_PITCH } else { 0.0 };
        for (n, line) in fonts.wrap(Face::Body, &why, col_w, 3).iter().enumerate() {
            let y = at + n as f32 * FACT_PITCH;
            text(&mut l, fonts, Face::Body, line, x0, y, grey(1.0, 0.72));
        }
    }
    let arr = crate::requests::Arr::of(v.item.kind).name();
    let state = [(arr, b.label.clone())];
    let n = facts(&mut l, fonts, &state, x1, first, col_w, 1);
    for (i, line) in fonts.wrap(Face::Body, &b.hint, col_w, 3).iter().enumerate() {
        let y = first + (n + i) as f32 * FACT_PITCH + 10.0;
        text(&mut l, fonts, Face::Body, line, x1, y, grey(1.0, 0.72));
    }
    l
}

/// The button of a show with seasons not all there.
pub(super) const REQUEST_MORE: &str = "Request more";
