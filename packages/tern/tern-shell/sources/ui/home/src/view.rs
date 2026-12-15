// SPDX-License-Identifier: MIT
// Copyright (C) 2026-present Tern (https://github.com/roycomp/tern)

//! What moves on screen, apart from what Home decided: a spring for each value that glides
//! (a bar item widening, the focus's glow, a row's and the page's scroll, a tab's content
//! coming in, a menu, a message, the playback pill). [`View::sync`] gives them their targets
//! from Home after each change; [`View::step`] moves them to a frame's time. Home redraws
//! while any of them moves ([`View::animating`]) and not at all once they rest.

use std::collections::HashMap;
use std::time::Duration;

use crate::home::{Focus, HeroButton, Home, Item, Overlay, ROWS, Tab};
use crate::layout;
use crate::motion::{Spring, speed};

/// A tile: its shelf, row and column.
pub type TileId = (usize, usize, usize);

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
    /// The section and the list the springs last followed (a new one snaps them).
    section: usize,
    popup_key: Option<String>,
}

impl SetSprings {
    fn new() -> SetSprings {
        SetSprings {
            col_lens: Spring::new(0.0, speed::MOVE),
            col_scroll: Spring::new(0.0, speed::MOVE),
            row_lens: Spring::new(0.0, speed::MOVE),
            scroll: Spring::new(0.0, speed::MOVE),
            side: Spring::new(0.0, speed::FADE),
            popup: Spring::new(0.0, speed::FADE),
            pop_lens: Spring::new(0.0, speed::MOVE),
            pop_scroll: Spring::new(0.0, speed::MOVE),
            section: 0,
            popup_key: None,
        }
    }

    fn all_mut(&mut self) -> [&mut Spring; 8] {
        [
            &mut self.col_lens,
            &mut self.col_scroll,
            &mut self.row_lens,
            &mut self.scroll,
            &mut self.side,
            &mut self.popup,
            &mut self.pop_lens,
            &mut self.pop_scroll,
        ]
    }

    fn all(&self) -> [&Spring; 8] {
        [
            &self.col_lens,
            &self.col_scroll,
            &self.row_lens,
            &self.scroll,
            &self.side,
            &self.popup,
            &self.pop_lens,
            &self.pop_scroll,
        ]
    }

    /// The targets for Settings as it is now.
    fn sync(&mut self, home: &Home) {
        let t = layout::settings_targets(home, self.scroll.target, self.col_scroll.target);
        self.col_lens.to(t.col_lens);
        self.col_scroll.to(t.col_scroll);
        self.scroll.to(t.scroll);
        self.row_lens.to(t.row_lens);
        self.side.to(t.side);
        let s = &home.settings;
        if s.section != self.section {
            // another section's rows: shown in place, nothing glides across
            self.section = s.section;
            self.scroll.snap(t.scroll);
            self.row_lens.snap(t.row_lens);
        }
        let key = s.popup.as_ref().map(|p| p.key.clone());
        target(&mut self.popup, key.is_some());
        if key.is_some() && key != self.popup_key {
            self.pop_lens.snap(t.pop_lens);
            self.pop_scroll.snap(t.pop_scroll);
        }
        self.popup_key = key;
        self.pop_lens.to(t.pop_lens);
        self.pop_scroll.to(t.pop_scroll);
    }
}

pub struct View {
    /// Each bar item's word, shown (1) or not (0).
    pub bar_open: [Spring; 6],
    /// Each bar item's focus.
    pub bar_lit: [Spring; 6],
    /// The tab shown, marked in the bar when the focus is elsewhere.
    pub bar_active: [Spring; 6],
    pub hero: [Spring; 2],
    /// The page's scroll, down.
    pub page: Spring,
    /// Each row's scroll, right, by shelf.
    pub rows: [[Spring; ROWS]; 2],
    /// The tiles' focus, kept while one glows or fades.
    pub tiles: HashMap<TileId, Spring>,
    /// A tab's content coming in (0 to 1), at each change of tab.
    pub content: Spring,
    pub menu: Spring,
    pub settings: Spring,
    pub toast: Spring,
    /// The last message, kept while it fades out.
    pub toast_text: String,
    pub pill: Spring,
    /// Settings' motion.
    pub set: SetSprings,
    shown_tab: Tab,
    last: Option<Duration>,
}

fn springs<const N: usize>(omega: f32) -> [Spring; N] {
    [Spring::new(0.0, omega); N]
}

fn target(s: &mut Spring, on: bool) {
    s.to(if on { 1.0 } else { 0.0 });
}

impl View {
    pub fn new(home: &Home) -> View {
        let mut v = View {
            bar_open: springs(speed::WIDEN),
            bar_lit: springs(speed::WIDEN),
            bar_active: springs(speed::FADE),
            hero: springs(speed::MOVE),
            page: Spring::new(0.0, speed::MOVE),
            rows: [springs(speed::MOVE), springs(speed::MOVE)],
            tiles: HashMap::new(),
            content: Spring::new(1.0, speed::FADE),
            menu: Spring::new(0.0, speed::FADE),
            settings: Spring::new(0.0, speed::FADE),
            toast: Spring::new(0.0, speed::FADE),
            toast_text: String::new(),
            pill: Spring::new(0.0, speed::FADE),
            set: SetSprings::new(),
            shown_tab: home.tab,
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
            .chain(&mut self.hero)
            .chain(self.rows.iter_mut().flatten())
            .chain(self.tiles.values_mut())
            .chain([
                &mut self.page,
                &mut self.content,
                &mut self.menu,
                &mut self.settings,
                &mut self.toast,
                &mut self.pill,
            ])
            .chain(self.set.all_mut());
        for s in all {
            s.snap(s.target);
        }
    }

    /// The targets for Home as it is now.
    pub fn sync(&mut self, home: &Home, now: Duration) {
        let in_bar = match home.focus {
            Focus::Bar(i) => Some(i),
            Focus::Hero(_) | Focus::Row { .. } => None,
        };
        let menu_open = matches!(home.overlay, Some(Overlay::Power(_)));
        for item in Item::ALL {
            let i = item.index();
            let lit = in_bar == Some(item) && (home.overlay.is_none() || menu_open);
            target(&mut self.bar_open[i], lit);
            target(&mut self.bar_lit[i], lit);
            target(
                &mut self.bar_active[i],
                !lit && item.tab() == Some(home.tab),
            );
        }
        target(
            &mut self.hero[0],
            home.focus == Focus::Hero(HeroButton::Play),
        );
        target(
            &mut self.hero[1],
            home.focus == Focus::Hero(HeroButton::Details),
        );
        self.page.to(layout::page_scroll(home));
        for (k, c) in home.content.iter().enumerate() {
            for (r, row) in c.rows.iter().enumerate().take(ROWS) {
                self.rows[k][r].to(row.first as f32 * layout::PITCH);
            }
        }
        let focused = match (home.focus, home.tab.shelf()) {
            (Focus::Row { row, col }, Some(k)) if home.overlay.is_none() => Some((k, row, col)),
            (Focus::Row { .. } | Focus::Bar(_) | Focus::Hero(_), _) => None,
        };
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
        if home.tab != self.shown_tab {
            self.shown_tab = home.tab;
            self.content.snap(0.0);
            self.content.to(1.0);
        }
        target(&mut self.menu, menu_open);
        let open = home.overlay == Some(Overlay::Settings);
        let was_closed = self.settings.target == 0.0 && self.settings.value <= 0.01;
        target(&mut self.settings, open);
        if open || self.settings.value > 0.01 {
            self.set.sync(home);
            if open && was_closed {
                // Settings opens where it is, nothing gliding into place
                for s in self.set.all_mut() {
                    s.snap(s.target);
                }
            }
        }
        match &home.toast {
            Some(t) => {
                self.toast_text.clone_from(&t.text);
                self.toast.to(1.0);
            }
            None => self.toast.to(0.0),
        }
        if home.playing.is_some() {
            target(&mut self.pill, home.pill_visible(now));
        } else {
            self.pill.snap(0.0);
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
            .chain(&mut self.hero)
            .chain(self.rows.iter_mut().flatten())
            .chain(self.tiles.values_mut())
            .chain([
                &mut self.page,
                &mut self.content,
                &mut self.menu,
                &mut self.settings,
                &mut self.toast,
                &mut self.pill,
            ])
            .chain(self.set.all_mut());
        for s in all {
            s.step(dt);
        }
    }

    /// Whether anything still moves.
    pub fn animating(&self) -> bool {
        let all = self
            .bar_open
            .iter()
            .chain(&self.bar_lit)
            .chain(&self.bar_active)
            .chain(&self.hero)
            .chain(self.rows.iter().flatten())
            .chain(self.tiles.values())
            .chain([
                &self.page,
                &self.content,
                &self.menu,
                &self.settings,
                &self.toast,
                &self.pill,
            ])
            .chain(self.set.all());
        all.into_iter().any(|s| !s.settled())
    }

    /// A tile's focus now (0 to 1).
    pub fn tile(&self, id: TileId) -> f32 {
        self.tiles.get(&id).map_or(0.0, |s| s.value)
    }
}
