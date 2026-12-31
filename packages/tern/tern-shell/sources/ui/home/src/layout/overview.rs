// SPDX-License-Identifier: MIT
// Copyright (C) 2026-present Tern (https://github.com/roycomp/tern)

//! A title's overview under its facts, wherever its cluster is drawn (docs/ui/design.md, "The
//! whole overview"): two lines on a tab's hero, cut with "…"; all of it on the title's own hero
//! ([`SUMMARY_LINES`] at most); on its details the whole width's ([`detail::plot_lines`]).
//!
//! The title's hero has the buttons where the tab's has them, so the words above them are as
//! much higher as the overview is longer ([`Opened::summary`] of it while the hero slides): on
//! their way down they make room for the rest, which comes in line by line where there is room
//! for it. Everything here is a function of how far the hero has slid, how far open the details
//! are and how far a change of the words has come ([`Overviews`]), so each motion backwards is
//! the same frames again. Letters two of the texts share where they stand stay as they are;
//! where they differ the one is gone before the other comes: never two lines over each other.

use std::cell::RefCell;
use std::sync::Arc;

use crate::home::Home;
use crate::motion::{Spring, speed};
use crate::scene::Layer;
use crate::text::{Face, Fonts};
use crate::view::View;

use super::{MARGIN, OVERVIEW_LINE, OVERVIEW_W, ROWS_PEEK, detail, grey, smooth, text_inked};

/// The overview's lines on a tab's hero.
pub(super) const HERO_LINES: usize = 2;
/// Its lines at most on a title's own hero, the last cut with "…" past them: as many as leave
/// its logo no higher than it is over the rows, so the words only ever come down as the hero
/// does. TMDB's longest, a thousand characters, fit.
pub(super) const SUMMARY_LINES: usize = HERO_LINES + (ROWS_PEEK / OVERVIEW_LINE) as usize;
/// How much of a line's room above the buttons is there before anything of the line shows: from
/// there on the buttons are clear of its letters.
const CLEAR: f32 = 0.6;
/// How much of the way in one line takes to come.
const COMES: f32 = 0.4;
/// How much of the way in the end of the second line takes, "…" gone from its place first.
const TAIL: f32 = 0.6;
/// The overview's ink.
const INK: f32 = 0.68;

/// How much of its overview a title's cluster shows.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(crate) struct Opened {
    /// Of the way from the two lines to the whole on the title's hero (0 to 1).
    pub summary: f32,
    /// Of the way from there to the details (0 to 1).
    pub details: f32,
    /// The title's own screen, or it going back into the tab's hero: a change of its words
    /// comes in over a moment ([`Overviews`]).
    pub own: bool,
}

/// An overview's lines: the tab's hero's, the title's hero's, and its details' (with whether
/// those are cut).
#[derive(Debug, Default, PartialEq, Eq)]
struct Laid {
    cut: Vec<String>,
    whole: Vec<String>,
    page: (Vec<String>, bool),
}

/// What a title's hero says of its story, and what its details do (a series' episode's and its
/// own).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
struct Texts {
    hero: Option<String>,
    page: Option<String>,
}

impl Texts {
    fn is(&self, (hero, page): Said) -> bool {
        self.hero.as_deref() == hero && self.page.as_deref() == page
    }

    fn said(&self) -> Said<'_> {
        (self.hero.as_deref(), self.page.as_deref())
    }
}

/// [`Texts`] as a title has them.
pub(super) type Said<'a> = (Option<&'a str>, Option<&'a str>);

/// Which title's screen it is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Of {
    Film(u64),
    Series(u64),
    Listed(tern_api::library::Kind, u64),
}

/// The words of the title's screen shown, kept for a change of them while it is open (its
/// details come, or come in another language) to settle without a jump; and the last few
/// overviews' lines, which every frame of a motion asks for.
#[derive(Debug)]
pub(crate) struct Overviews {
    of: Option<Of>,
    was: Option<Texts>,
    now: Texts,
    /// What it says by now: taken up once the change under way has come.
    next: Texts,
    pub mix: Spring,
    laid: RefCell<Vec<(Texts, Arc<Laid>)>>,
}

/// How many overviews' lines are kept: a hero's and the one before's, a title's screen's and
/// what it said before.
const KEPT: usize = 4;

impl Overviews {
    pub(crate) fn new() -> Overviews {
        Overviews {
            of: None,
            was: None,
            now: Texts::default(),
            next: Texts::default(),
            mix: Spring::fraction(1.0, speed::HERO_MOVE),
            laid: RefCell::new(Vec::new()),
        }
    }

    /// The words as `home` has them now; `going`: a title's screen goes back into the tab's
    /// hero, which still says them.
    pub(crate) fn sync(&mut self, home: &Home, going: bool) {
        let (of, said) = match (&home.detail, &home.explore_detail) {
            (Some(v), _) => {
                let of = match (&v.series, v.item.show) {
                    (Some(_), Some(show)) => Of::Series(show.0),
                    _ => Of::Film(v.item.id.0),
                };
                (of, super::film_said(home, v))
            }
            (None, Some(v)) => (
                Of::Listed(v.item.kind, v.item.tmdb_id),
                super::explore::title_said(home, v),
            ),
            (None, None) => {
                if !going {
                    self.of = None;
                }
                return;
            }
        };
        if !self.next.is(said) {
            self.next = Texts {
                hero: said.0.map(str::to_string),
                page: said.1.map(str::to_string),
            };
        }
        if self.of != Some(of) {
            self.of = Some(of);
            self.rest();
        }
        self.take_up();
    }

    /// The words that wait taken up, if none are on their way.
    pub(crate) fn take_up(&mut self) {
        if !self.mix.settled() {
            return;
        }
        self.was = None;
        if self.now != self.next {
            self.was = Some(std::mem::replace(&mut self.now, self.next.clone()));
            self.mix.snap(0.0);
            self.mix.to(1.0);
        }
    }

    /// The words as they are, nothing coming.
    pub(crate) fn rest(&mut self) {
        self.was = None;
        self.now = self.next.clone();
        self.mix.snap(1.0);
    }

    /// The change under way: what was said, what is now, how far it has come.
    fn change(&self) -> Option<(&Texts, &Texts, f32)> {
        let was = self.was.as_ref()?;
        Some((was, &self.now, self.mix.value.clamp(0.0, 1.0)))
    }

    fn laid(&self, fonts: &Fonts, said: Said) -> Arc<Laid> {
        let mut kept = self.laid.borrow_mut();
        if let Some((_, l)) = kept.iter().find(|(t, _)| t.is(said)) {
            return l.clone();
        }
        let wrap = |lines| {
            said.0
                .map_or_else(Vec::new, |o| fonts.wrap(Face::Body, o, OVERVIEW_W, lines))
        };
        let laid = Arc::new(Laid {
            cut: wrap(HERO_LINES),
            whole: wrap(SUMMARY_LINES),
            page: said
                .1
                .map_or_else(Default::default, |o| detail::plot_lines(fonts, o)),
        });
        if kept.len() >= KEPT {
            kept.remove(0);
        }
        let texts = Texts {
            hero: said.0.map(str::to_string),
            page: said.1.map(str::to_string),
        };
        kept.push((texts, laid.clone()));
        laid
    }
}

/// An overview's lines as they are drawn: how much of the title's hero's part of it is there,
/// and of its details' (a change of the words: none of what was before what is comes).
struct Part {
    laid: Arc<Laid>,
    hero: f32,
    page: f32,
}

/// The overview to draw: what it says, what it said before while that changes, and how far the
/// change has come.
pub(super) struct Overview {
    parts: Vec<Part>,
    /// The lines past the hero's two on the title's hero, and on its details.
    more: (f32, f32),
    o: Opened,
}

/// The lines past the hero's two.
fn past(lines: &[String]) -> f32 {
    lines.len().saturating_sub(HERO_LINES) as f32
}

impl Overview {
    pub(super) fn of(fonts: &Fonts, view: &View, said: Said, o: Opened) -> Overview {
        let o = Opened {
            summary: o.summary.clamp(0.0, 1.0),
            details: o.details.clamp(0.0, 1.0),
            ..o
        };
        let kept = &view.overviews;
        let Some((was, now, q)) = kept.change().filter(|_| o.own) else {
            let laid = kept.laid(fonts, said);
            return Overview {
                more: (past(&laid.whole), past(&laid.page.0)),
                parts: vec![Part {
                    laid,
                    hero: 1.0,
                    page: 1.0,
                }],
                o,
            };
        };
        let (a, b) = (kept.laid(fonts, was.said()), kept.laid(fonts, now.said()));
        let mid = |x: f32, y: f32| x + (y - x) * q;
        let more = (
            mid(past(&a.whole), past(&b.whole)),
            mid(past(&a.page.0), past(&b.page.0)),
        );
        // what stays the same stays
        let (goes, comes) = (1.0 - smooth(0.0, 0.5, q), smooth(0.5, 1.0, q));
        let ink = |same: bool| if same { (0.0, 1.0) } else { (goes, comes) };
        let (hero, page) = (ink(was.hero == now.hero), ink(was.page == now.page));
        Overview {
            parts: vec![
                Part {
                    laid: a,
                    hero: hero.0,
                    page: page.0,
                },
                Part {
                    laid: b,
                    hero: hero.1,
                    page: page.1,
                },
            ],
            more,
            o,
        }
    }

    /// How much higher than on the tab's hero the words over the buttons stand on the title's
    /// hero, before its details open.
    pub(super) fn higher(&self) -> f32 {
        self.more.0 * self.o.summary * OVERVIEW_LINE
    }

    /// How much lower the buttons are, for the details' lines.
    pub(super) fn lower(&self) -> f32 {
        self.more.1 * self.o.details * OVERVIEW_LINE
    }

    /// Drawn with the first line's baseline at `y`, at opacity `a`.
    pub(super) fn draw(&self, layer: &mut Layer, fonts: &Fonts, y: f32, a: f32) {
        let p = self.o.details;
        let hero = self.more.0 * self.o.summary;
        let room = HERO_LINES as f32 + hero + (self.more.1 - hero) * p;
        for part in &self.parts {
            part.draw(layer, fonts, y, INK * a, self.o, room);
        }
    }
}

/// The letters `a` and `b` begin with alike: they stand in the same places.
fn alike(a: &str, b: &str) -> usize {
    a.chars().zip(b.chars()).take_while(|(a, b)| a == b).count()
}

/// Line `i` of `lines`, empty past their end.
fn line(lines: &[String], i: usize) -> &str {
    lines.get(i).map_or("", String::as_str)
}

impl Part {
    /// Its lines from `y` on, over `room` lines' room.
    fn draw(&self, layer: &mut Layer, fonts: &Fonts, y: f32, ink: f32, o: Opened, room: f32) {
        let Opened {
            summary: s,
            details: p,
            ..
        } = o;
        let Laid { cut, whole, page } = self.laid.as_ref();
        let (page, page_cut) = (&page.0, page.1);
        let whole = if s > 0.0 { whole } else { cut };
        let past = past(whole);
        let last = page.len().saturating_sub(1);
        // a line's way in, as far as the hero has come
        let way = |n: f32| {
            let from = (n + CLEAR) / past;
            smooth(from, (from + COMES).min(1.0), s)
        };
        // the end of the hero's second line, which "…" gives way to
        let tail = (s / (1.0 / past.max(1.0)).max(TAIL)).min(1.0);
        let (cut_ends, whole_ends) = (1.0 - smooth(0.0, 0.5, tail), smooth(0.5, 1.0, tail));
        // the lines whose words differ on the details, wider, change one after another from
        // the top down, each over as much of the way: how far line `i` has
        let differ = whole.len().min(page.len()).saturating_sub(1);
        let turned = |i: usize| {
            if (1..=differ).contains(&i) {
                let share = 1.0 / (differ + 1) as f32;
                let from = (i - 1) as f32 * share;
                ((p - from) / (2.0 * share)).clamp(0.0, 1.0)
            } else {
                p
            }
        };
        // the lines past the details' last go one after another from the last up, each gone as
        // the buttons, coming up, get to it
        let (lines, left) = (whole.len(), page.len().max(HERO_LINES));
        let leaves = |i: usize| {
            let gone = ((lines - i) as f32 - CLEAR) / (lines - left) as f32;
            1.0 - smooth((gone - COMES).max(0.0), gone, p)
        };
        for i in 0..whole.len().max(page.len()) {
            let (cut, whole, page) = (line(cut, i), line(whole, i), line(page, i));
            let there = ((room - i as f32 - CLEAR) / (1.0 - CLEAR)).clamp(0.0, 1.0);
            let y = y + i as f32 * OVERVIEW_LINE;
            let first = i < HERO_LINES;
            let shared = alike(cut, whole);
            let of_whole = |k: usize| match (first, k < shared) {
                (true, true) => 1.0,
                (true, false) => whole_ends,
                (false, _) => way((i - HERO_LINES) as f32).min(there),
            };
            let of_cut = |k: usize| if k < shared { 1.0 } else { cut_ends };
            let mut run = |line: &str, at: &dyn Fn(usize) -> f32| {
                text_inked(
                    layer,
                    fonts,
                    Face::Body,
                    line,
                    MARGIN,
                    y,
                    grey(1.0, ink),
                    at,
                );
            };
            if p > 0.0 {
                // the details' line: what the hero's begins with too stays, the rest once the
                // hero's is gone
                let (in_whole, in_cut) = (alike(page, whole), alike(page, cut));
                // cut: its last two lines fading, to say there is more
                let fade = match (page_cut, last.saturating_sub(i)) {
                    (true, 0) => 0.35,
                    (true, 1) => 0.7,
                    _ => 1.0,
                } * self.page
                    * there;
                let r = turned(i);
                let begins =
                    in_whole == whole.chars().count() && (!first || in_cut == cut.chars().count());
                let alone = match (first || !whole.is_empty(), begins) {
                    (false, _) => smooth(0.0, 0.3, p),
                    (true, true) => smooth(0.3, 1.0, r),
                    (true, false) => smooth(0.5, 1.0, r),
                };
                run(page, &|k| {
                    let had = match (k < in_whole, first && k < in_cut) {
                        (true, _) => of_whole(k),
                        (false, true) => of_cut(k),
                        (false, false) => return alone * fade,
                    } * self.hero;
                    had + (fade - had) * p
                });
                if p < 1.0 {
                    let goes = 1.0 - smooth(0.0, 0.5, r);
                    let of = goes * self.hero;
                    run(whole, &|k| {
                        if i >= left {
                            of_whole(k).min(leaves(i)) * self.hero
                        } else if k < in_whole {
                            0.0
                        } else {
                            of_whole(k) * of
                        }
                    });
                    if first && s < 1.0 {
                        let from = shared.max(in_cut);
                        run(cut, &|k| if k < from { 0.0 } else { of_cut(k) * of });
                    }
                }
            } else {
                run(whole, &|k| of_whole(k) * self.hero);
                if first && s < 1.0 {
                    run(cut, &|k| {
                        if k < shared {
                            0.0
                        } else {
                            cut_ends * self.hero
                        }
                    });
                }
            }
        }
    }
}
