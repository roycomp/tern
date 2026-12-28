// SPDX-License-Identifier: MIT
// Copyright (C) 2026-present Tern (https://github.com/roycomp/tern)

//! A list's scroll bar as drawn (docs/ui/design.md, "Scroll bars"), the same for every list
//! (`crate::scrollbar` decides, each list's layout says where its bar is): at rest a thin
//! quiet thumb in a soft shade, so it reads over a bright picture too; with the focus a wide
//! one, lit, in a groove of smoke. It lies beside the list or in its panel's rim, over no
//! words, and takes no room from the list.
//!
//! Plain shapes, and for the lit thumb the glass that samples nothing beneath it: a bar makes
//! no capture (`crate::levels`). It has no motion of its own but widening with the focus: the
//! thumb is where the list's scroll is.

use crate::home::Home;
use crate::scene::{Kind, Shape, VIEW_W};
use crate::scrollbar::{Extent, ListId};

use super::{LENS, grey, shadow};

/// The thumb's width at rest (in a panel's rim a little less) and with the focus, and the
/// groove's round it.
const REST_W: f32 = 6.0;
const RIM_W: f32 = 5.0;
const LIT_W: f32 = 14.0;
const GROOVE: f32 = 5.0;

/// Where a bar is: its middle at rest and with the focus (in a panel's rim it widens
/// inwards), its top and its length.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Place {
    pub rest_x: f32,
    pub lit_x: f32,
    pub y: f32,
    pub h: f32,
    /// Its width at rest.
    pub rest_w: f32,
}

/// The middle of a bar in the frame's right margin.
const MARGIN_X: f32 = VIEW_W - 52.0;

impl Place {
    /// In the frame's right margin, from `top` to `bottom`.
    pub const fn margin(top: f32, bottom: f32) -> Place {
        Place::beside(MARGIN_X, top, bottom)
    }

    /// Its middle at `x`, from `top` to `bottom`.
    pub const fn beside(x: f32, top: f32, bottom: f32) -> Place {
        Place {
            rest_x: x,
            lit_x: x,
            y: top,
            h: bottom - top,
            rest_w: REST_W,
        }
    }

    /// In a panel's right rim: `right` its right edge, `pad` the rim's width, from `top` to
    /// `bottom`.
    pub fn rim(right: f32, pad: f32, top: f32, bottom: f32) -> Place {
        Place {
            rest_x: right - pad * 0.5,
            lit_x: right - pad - LIT_W * 0.5 + 2.0,
            y: top,
            h: bottom - top,
            rest_w: RIM_W,
        }
    }

    /// The same, moved down by `dy` (a pane sliding in).
    pub fn down(self, dy: f32) -> Place {
        Place {
            y: self.y + dy,
            ..self
        }
    }

    /// Everything the bar draws on, at rest and with the focus: `[x, y, w, h]`.
    #[cfg(test)]
    pub fn bounds(&self) -> [f32; 4] {
        let half = LIT_W * 0.5 + GLOW.max(GROOVE);
        let x0 = (self.rest_x - self.rest_w * 0.5 - SHADE).min(self.lit_x - half);
        let x1 = (self.rest_x + self.rest_w * 0.5 + SHADE).max(self.lit_x + half);
        [x0, self.y - GLOW, x1 - x0, self.h + 2.0 * GLOW]
    }
}

/// How far the shade under a bar at rest reaches, and the light round a lit thumb.
const SHADE: f32 = 8.0;
const GLOW: f32 = 12.0;

// Where the bars drawn are, for the tests to check them against the rest of the frame.
#[cfg(test)]
thread_local! {
    pub(crate) static DRAWN: std::cell::RefCell<Vec<Place>> =
        const { std::cell::RefCell::new(Vec::new()) };
}

/// The bar of the list `e`, now at `scroll`, `lit` as far as it has the focus (0 to 1);
/// nothing for a list that fits.
pub fn bar(shapes: &mut Vec<Shape>, at: Place, e: &Extent, scroll: f32, lit: f32) {
    if !e.scrolls() {
        return;
    }
    #[cfg(test)]
    DRAWN.with(|d| d.borrow_mut().push(at));
    let f = lit.clamp(0.0, 1.0);
    let mix = |a: f32, b: f32| a + (b - a) * f;
    let w = mix(at.rest_w, LIT_W);
    let x = mix(at.rest_x, at.lit_x) - w * 0.5;
    let (down, len) = e.thumb(at.h, scroll);
    let ty = at.y + down;
    // the groove: a hint of the whole length in a soft shade, or the smoke round the lit
    // thumb
    shapes.push(shadow(
        [x, at.y, w, at.h],
        w * 0.5,
        SHADE,
        0.0,
        grey(0.0, 0.34),
    ));
    let g = GROOVE * f;
    shapes.push(
        Shape::new(
            Kind::Fill,
            x - g,
            at.y - g,
            w + 2.0 * g,
            at.h + 2.0 * g,
            w * 0.5 + g,
        )
        .color(groove(f)),
    );
    if f > 0.01 {
        // the light round it, as the focus is lit everywhere
        shapes.push(shadow(
            [x, ty, w, len],
            w * 0.5,
            GLOW,
            0.0,
            grey(1.0, 0.30 * f),
        ));
    }
    shapes.push(Shape::new(Kind::Fill, x, ty, w, len, w * 0.5).color(grey(1.0, mix(0.55, 0.92))));
    if f > 0.01 {
        shapes.push(
            Shape::new(Kind::Glass, x, ty, w, len, w * 0.5)
                .params(f, 1.0)
                .color(LENS)
                .opacity(f),
        );
    }
}

/// The groove's colour, `f` of the way to the focus: a faint light at rest, smoke with it
/// (premultiplied).
fn groove(f: f32) -> [f32; 4] {
    let rest = grey(1.0, 0.12);
    let lit = [0.115, 0.122, 0.138, 0.66];
    [0, 1, 2, 3].map(|i| rest[i] + (lit[i] - rest[i]) * f)
}

/// The list as it is measured now (`crate::scrollbar::Extent`); none while it doesn't show.
pub fn extent(home: &Home, list: ListId) -> Option<Extent> {
    match list {
        ListId::Full => {
            let a = home.all.as_ref()?;
            let ready = a.loading == crate::all::Loading::Ready;
            ready.then(|| super::full::extent(a.items.len()))
        }
        ListId::Browser => {
            let l = home.browser.as_ref()?.level()?;
            let ready = l.loading == crate::browser::Loading::Ready;
            ready.then(|| super::browser::extent(l.entries.len()))
        }
        ListId::Search => {
            let s = &home.search;
            s.notice().is_none().then(|| super::search::extent(s))
        }
        ListId::Episodes => {
            let v = home.show.as_ref()?;
            let ready = v.loading == crate::all::Loading::Ready;
            ready.then(|| super::show::extent(v.episodes().len()))
        }
        ListId::SetRows => Some(super::settings_pane::extent(
            &home.settings.rows(home.frost_now()),
        )),
        ListId::SetPopup => home
            .settings
            .popup_list()
            .map(|l| super::settings_pane::popup_extent(&l)),
        ListId::Player(kind) => {
            let p = home.playing.as_ref()?;
            p.popup.filter(|q| q.kind == kind)?;
            Some(super::player::extent(p.items(kind).len()))
        }
        ListId::Seasons => home
            .requests
            .pick
            .as_ref()
            .map(|p| super::detail::seasons_extent(p.rows.len())),
        ListId::Versions => home
            .versions
            .as_ref()
            .map(|p| super::versions::extent(p.versions.len())),
    }
}
