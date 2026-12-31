// SPDX-License-Identifier: MIT
// Copyright (C) 2026-present Tern (https://github.com/roycomp/tern)

//! The shade a hero's words lie in (the user, 2026-12-30: "the shadow around the hero view info
//! is a pretty ugly hard cornered rectangle right now"; "just use a single shape that shifts
//! right and up to cover the whole screen in the details page"): one hill of darkness rising
//! from the frame's bottom left corner, over the backdrop and under everything else, wherever
//! the hero's cluster is drawn. At the hero it covers the cluster (its logo or title, facts,
//! overview and bubbles, the longest there can be) in full and falls off over hundreds of
//! pixels round it; as a title's details open its middle goes right and up on the same spring
//! until it covers the whole frame evenly. It moves with the cluster (up as the focus goes to
//! the rows, down again, in with a title's hero that slides), whole beneath it down to the
//! frame's foot, and goes as the cluster goes up under the bars.
//!
//! What it is depends on where the cluster is and how far open the details are, never on the
//! words of a tab's hero: a change of title leaves it as it is. On a title's own hero, whose
//! words stand higher for its whole overview, it is as much higher (`super::overview`). A change
//! of screen by the cross-fade moves the one shade from the old screen's to the new one's
//! (`crate::view::View::blend`). The
//! renderer darkens the backdrop by it in the draw that lays the backdrop
//! (`crate::scene::Shade`, `crate::shaders::GROUND_FS`).

use crate::home::{Home, Tab};
use crate::scene::{Shade, VIEW_W};
use crate::text::Fonts;
use crate::view::{TitleScreen, View};

use super::overview::{Opened, Overview, Said};
use super::{BUTTON_H, HERO_BUTTONS, LOGO, ROWS_PEEK, page_fade, smooth};

/// How much of the backdrop's light it takes where it is whole, at the hero: a little more than
/// the haze and the darkening toward the left took of it together at the frame's left edge,
/// where they were darkest, until 2026-12-30 (0.52).
pub(crate) const STRENGTH: f32 = 0.54;
/// The same with a title's details open, over the whole frame: less, for the backdrop to stay a
/// picture.
pub(crate) const OPEN_STRENGTH: f32 = 0.46;
/// Its middle at the hero (the focus on it: the cluster [`ROWS_PEEK`] below its place).
const X: f32 = 600.0;
const Y: f32 = 860.0;
/// Its reach, right and up of the middle: nine tenths as dark at 0.44 of it, half at 0.71,
/// nothing at the end.
const RIGHT: f32 = 1300.0;
const UP: f32 = 580.0;
/// Its middle over a title's details: the frame's top right corner, so all of the frame in what
/// is whole of it.
const OPEN: [f32; 2] = [VIEW_W, 0.0];
/// Under the quad-bar: how much of the backdrop's light is taken in the frame's top left corner,
/// by the hill or by the corner's own shade ([`Shade::bars`]). The bar's glass and its focused word are light, and
/// over a bright sky the word can't be read without it: it is what is left of the darkening
/// toward the left, which the backdrop had over its whole height until 2026-12-30.
const BARS: f32 = 0.30;

/// The shade with the cluster `dy` below its place in the layout and a title's details `p` of
/// the way open (0 to 1).
pub(crate) fn hill(dy: f32, p: f32) -> Shade {
    let p = p.clamp(0.0, 1.0);
    let y = Y + dy - ROWS_PEEK;
    Shade {
        x: X + (OPEN[0] - X) * p,
        y: y + (OPEN[1] - y) * p,
        right: RIGHT,
        up: UP,
        strength: STRENGTH + (OPEN_STRENGTH - STRENGTH) * p,
        bars: 0.0,
    }
}

/// `s` with what the quad-bar needs over what the hill gives it, `there` of it (0 to 1: how far
/// Home's bars show).
fn with_bars(s: Shade, there: f32) -> Shade {
    let need = (BARS - s.at(0.0, 0.0)).max(0.0);
    Shade {
        bars: need * there.clamp(0.0, 1.0),
        ..s
    }
}

/// How much of the cluster `dy` below its place, its words `up` higher ([`higher`]), still shows
/// under a page's fade (`fade`, its two heights): 1 until its top reaches the fade, 0 once its
/// bubbles' foot is through it.
fn shows(dy: f32, up: f32, fade: (f32, f32)) -> f32 {
    let (top, foot) = (LOGO[1] + dy - up, HERO_BUTTONS + BUTTON_H + dy);
    let gone = (fade.1 - top) / (foot - top + fade.1 - fade.0);
    1.0 - smooth(0.0, 1.0, gone)
}

/// How much higher over its buttons a title's hero has its words than the tab's hero has them,
/// for the rest of its overview ([`Overview::higher`]), `summary` of it: the shade is as much
/// higher.
fn higher(fonts: &Fonts, view: &View, said: Said, summary: f32) -> f32 {
    let o = Opened {
        summary,
        details: 0.0,
        own: true,
    };
    Overview::of(fonts, view, said, o).higher()
}

/// The shade of the frame for Home and its view now, before any cross-fade.
pub(crate) fn shade(fonts: &Fonts, home: &Home, view: &View) -> Shade {
    // the tab's hero's cluster, on its springs (a title's hero that slides is on them too, and
    // so is one its Details opened)
    let dy = view.peek.value - view.page.value;
    let sprung = |up: f32, p: f32| {
        let s = hill(dy - up, p);
        let there = shows(dy, up, page_fade(home));
        Shade {
            strength: s.strength * (there + (1.0 - there) * p.clamp(0.0, 1.0)),
            ..s
        }
    };
    // the quad-bar's corner: not in a collection's view, which has no bars
    let bars = if home.tab == Tab::Collection {
        0.0
    } else {
        1.0
    };
    // a title's screen: its hero, its details, or between (its artwork to choose from comes over
    // its details)
    let title = match (&home.detail, &home.explore_detail) {
        (Some(d), _) => Some((d.open, d.slides, d.from_hero, super::film_said(home, d))),
        (None, Some(e)) => {
            let said = super::explore::title_said(home, e);
            Some((e.open, e.slides, e.from_hero, said))
        }
        (None, None) => None,
    };
    if let Some((open, slides, by_hero, said)) = title {
        let p = view.openness(open);
        let up = higher(fonts, view, said, super::summary(view, by_hero, slides));
        return match (slides, by_hero) {
            (true, _) => with_bars(sprung(up, p), bars * (1.0 - view.slid())),
            (false, true) => with_bars(sprung(up, p), bars),
            (false, false) => hill(ROWS_PEEK - up, p),
        };
    }
    if home.show.is_some() {
        // a series' episodes, words all over its backdrop: as its details, which open them
        return hill(ROWS_PEEK, 1.0);
    }
    // the full list and the folders have no hero and no backdrop, nor has a tab without a title
    // (a collection's view has the collection's before its films came)
    let hero = match home.tab {
        Tab::Collection => true,
        Tab::Movies | Tab::Tv => home.hero().is_some(),
        Tab::Explore => home.explore.hero_item().is_some(),
        Tab::Search => false,
    };
    if home.all.is_some() || home.browser.is_some() || !hero {
        return Shade::NONE;
    }
    // (a title's screen going back into the tab's hero)
    let p = super::held_closing(view).map_or(0.0, |(_, p)| p);
    let (away, up) = view.sliding_out().map_or((0.0, 0.0), |(t, s)| {
        let said = match t {
            TitleScreen::Film(v) => super::film_said(home, v),
            TitleScreen::Title(v) => super::explore::title_said(home, v),
        };
        (s, higher(fonts, view, said, s))
    });
    with_bars(sprung(up, p), bars * (1.0 - away))
}
