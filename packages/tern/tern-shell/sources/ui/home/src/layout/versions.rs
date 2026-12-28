// SPDX-License-Identifier: MIT
// Copyright (C) 2026-present Tern (https://github.com/roycomp/tern)

//! A film's versions unfolding from its Play capsule (`crate::versions`): one piece of glass
//! that is the capsule at 0 and the list's panel at 1, its bottom left corner staying where
//! the capsule's is, growing up and to the right on the hero's morph spring
//! (`crate::view::View::picker`), its ends rounding into the panel's corners; the Play
//! icon and word fade out over the first third where they were, the panel's smoke comes in
//! under them, and the rows fade in from the bottom one up as the glass reaches them. Each
//! frame is a function of how far open the list is and nothing else, so Back (folding it)
//! draws the opening's frames in reverse order.

use crate::scene::{Kind, Layer, Shape};
use crate::scrollbar::Extent;
use crate::text::{Face, Fonts};
use crate::versions::{VISIBLE, VersionPicker, row_words};

use super::scrollbar::{Place, bar};
use super::{
    BAR_PAD, BUTTON_H, Icon, IconSize, LENS, TINT, WHITE, button, glass, grey, icon, scale, shadow,
    smooth, text,
};

/// A row's height, its words' inset, between a label and its facts (an Options menu's).
const ROW_H: f32 = 60.0;
const INSET: f32 = 34.0;
const FACT_GAP: f32 = 48.0;
/// The list's width at least, and its corners.
const MIN_W: f32 = 400.0;
const R_PANEL: f32 = 40.0;

/// The Play button's width for its word (an icon's button: `super::button_ink`'s).
pub(crate) fn play_width(fonts: &Fonts, word: &str) -> f32 {
    60.0 + fonts.measure(Face::Label, word) + 30.0
}

/// The list's panel at rest, the Play capsule's top left at `x`, `y`: its bottom left
/// corner the capsule's, as wide as its widest row needs (an Options menu's width at least).
pub(crate) fn panel_rect(fonts: &Fonts, p: &VersionPicker, x: f32, y: f32) -> [f32; 4] {
    let words = p
        .versions
        .iter()
        .map(|v| {
            let (label, facts) = row_words(v);
            let gap = if facts.is_empty() { 0.0 } else { FACT_GAP };
            fonts.measure(Face::Body, &label) + gap + fonts.measure(Face::Body, &facts)
        })
        .fold(0.0, f32::max);
    let w = MIN_W.max(words + 2.0 * INSET + 2.0 * BAR_PAD);
    let h = ROW_H * p.versions.len().min(VISIBLE) as f32 + 2.0 * BAR_PAD;
    [x, y + BUTTON_H - h, w, h]
}

/// The versions a Play capsule unfolds into, how far open they are (0 to 1), and their
/// list's scroll (in rows) and how far its scroll bar has the focus.
pub(crate) type Unfolded<'a> = (&'a VersionPicker, f32, (f32, f32));

/// The list of `n` versions as a list (`crate::scrollbar`).
pub(crate) fn extent(n: usize) -> Extent {
    Extent::items(n, VISIBLE)
}

/// The capsule grown by its focus, as `super::capsule` draws it.
fn capsule_rect(x: f32, y: f32, w: f32, focus: f32) -> [f32; 4] {
    let grow = 1.0 + 0.05 * focus;
    let (gw, gh) = (w * grow, BUTTON_H * grow);
    [x - (gw - w) * 0.5, y - (gh - BUTTON_H) * 0.5, gw, gh]
}

/// Out of the start, settling in (the panel's width leads its height).
fn ease_out(t: f32) -> f32 {
    let t = t.clamp(0.0, 1.0);
    1.0 - (1.0 - t) * (1.0 - t)
}

fn mix(a: f32, b: f32, t: f32) -> f32 {
    a + (b - a) * t
}

/// The glass's rectangle and corner, `t` of the way from the capsule to the panel.
pub(crate) fn glass_at(
    fonts: &Fonts,
    p: &VersionPicker,
    play: &str,
    x: f32,
    y: f32,
    focus: f32,
    t: f32,
) -> ([f32; 4], f32) {
    let c = capsule_rect(x, y, play_width(fonts, play), focus);
    let e = panel_rect(fonts, p, x, y);
    let (u, v) = (ease_out(t / 0.65), ease_out(t));
    let left = mix(c[0], e[0], u);
    let right = mix(c[0] + c[2], e[0] + e[2], u);
    let foot = mix(c[1] + c[3], e[1] + e[3], v);
    let top = mix(c[1], e[1], v);
    let rect = [left, top, right - left, foot - top];
    let r = mix(c[3] * 0.5, R_PANEL, t.clamp(0.0, 1.0)).min(rect[3] * 0.5);
    (rect, r)
}

/// The versions' list `t` of the way open (0: the Play capsule as the button draws it, its
/// word `play`, lit by `focus`), the capsule's top left at `x`, `y`, at opacity `a`: the
/// glass and what is on it, the lens on the focused row in a layer of its own (it fades with
/// its row) and the rows' words over it. `list`: its first row shown (its scroll, in rows) and
/// how far its scroll bar has the focus; the bar comes with the rows.
#[allow(clippy::too_many_arguments)]
pub(crate) fn picker(
    fonts: &Fonts,
    p: &VersionPicker,
    play: &str,
    x: f32,
    y: f32,
    focus: f32,
    t: f32,
    list: (f32, f32),
    a: f32,
) -> Vec<Layer> {
    let mut l = Layer {
        alpha: a,
        ..Layer::new()
    };
    if t <= 0.0 {
        // the capsule itself
        button(&mut l, fonts, Some(Icon::Play), play, x, y, focus);
        return vec![l];
    }
    let t = t.min(1.0);
    let (rect, r) = glass_at(fonts, p, play, x, y, focus, t);
    // the capsule's shadow and lit glass becoming the panel's smoked glass
    l.shapes.push(shadow(
        rect,
        r,
        mix(18.0, 30.0, t),
        mix(8.0, 14.0, t),
        grey(0.0, mix(0.28 + 0.12 * focus, 0.40, t)),
    ));
    let smoke = smooth(0.0, 0.5, t);
    if smoke > 0.0 {
        l.shapes.push(
            Shape::new(Kind::Fill, rect[0], rect[1], rect[2], rect[3], r)
                .color(grey(0.0, 0.72 * smoke)),
        );
    }
    let lit = focus * (1.0 - t);
    let tint = [0, 1, 2, 3].map(|i| TINT[i] + (LENS[i] - TINT[i]) * lit);
    l.shapes
        .push(glass(rect[0], rect[1], rect[2], rect[3], r, lit, tint));
    // the Play icon and word going where they were
    let word = 1.0 - smooth(0.0, 0.35, t);
    if word > 0.0 {
        icon(
            &mut l,
            fonts,
            Icon::Play,
            true,
            IconSize::Button,
            x + 34.0,
            y + BUTTON_H * 0.5,
            scale(WHITE, word),
        );
        text(
            &mut l,
            fonts,
            Face::Label,
            play,
            x + 60.0,
            y + BUTTON_H * 0.5 + 9.0,
            scale(WHITE, word),
        );
    }
    // the rows, from the bottom one up, each as the glass reaches it
    let shown = p.versions.len().min(VISIBLE);
    let (first, lit) = list;
    let rest = panel_rect(fonts, p, x, y);
    let mut words = Layer::new();
    let mut lens: Option<Layer> = None;
    for (i, v) in p.versions.iter().enumerate() {
        // only whole rows as the list scrolls
        let at = i as f32 - first;
        if at < -0.01 || at > (shown - 1) as f32 + 0.01 {
            continue;
        }
        let top = rest[1] + BAR_PAD + at * ROW_H;
        let k = (shown - 1) as f32 - at;
        let from = 0.3 + 0.25 * k / shown as f32;
        let covered = ((top + ROW_H - rect[1]) / ROW_H).clamp(0.0, 1.0);
        let ink = smooth(from, from + 0.45, t) * covered;
        if ink <= 0.0 {
            continue;
        }
        if i == p.row && lit < 0.99 {
            let mut on = Layer {
                alpha: a * ink * (1.0 - lit),
                ..Layer::new()
            };
            on.shapes.push(glass(
                rect[0] + BAR_PAD,
                top,
                rect[2] - 2.0 * BAR_PAD,
                ROW_H,
                ROW_H * 0.5,
                1.0,
                LENS,
            ));
            lens = Some(on);
        }
        let (label, facts) = row_words(v);
        let base = top + ROW_H * 0.5 + 9.0;
        let lw = text(
            &mut words,
            fonts,
            Face::Body,
            &label,
            rect[0] + INSET,
            base,
            grey(1.0, ink),
        );
        if !facts.is_empty() {
            // carried by the glass's right edge as it widens, never over the label
            let fw = fonts.measure(Face::Body, &facts);
            let fx = (rect[0] + rect[2] - INSET - fw).max(rect[0] + INSET + lw + FACT_GAP);
            text(
                &mut words,
                fonts,
                Face::Body,
                &facts,
                fx,
                base,
                grey(1.0, 0.66 * ink),
            );
        }
    }
    words.alpha = a;
    let e = extent(p.versions.len());
    let come = smooth(0.7, 1.0, t);
    if e.scrolls() && come > 0.0 {
        let place = Place::rim(
            rest[0] + rest[2],
            BAR_PAD,
            rest[1] + R_PANEL - 6.0,
            rest[1] + rest[3] - R_PANEL + 6.0,
        );
        let from = words.shapes.len();
        bar(&mut words.shapes, place, &e, first, lit);
        for s in &mut words.shapes[from..] {
            s.opacity *= come;
        }
    }
    let mut out = vec![l];
    out.extend(lens);
    if !words.is_empty() {
        out.push(words);
    }
    out
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use tern_api::input::Key;
    use tern_api::library::Kind as Shelf;
    use tern_api::plane::Transfer;

    use super::*;
    use crate::home::{Focus, HeroButton, Home};
    use crate::layout::{BUTTON_H, HERO_BUTTONS, MARGIN, SAID, scene};
    use crate::scene::{Kind as ShapeKind, Scene, VIEW_W};
    use crate::testing::{home_with, stock, two_versions};
    use crate::view::View;

    const NOW: Duration = Duration::from_secs(30);

    fn fonts() -> Fonts {
        Fonts::load().expect("the baked fonts")
    }

    /// Home with a film of two versions as Movies' hero, the focus on its Play.
    fn home() -> Home {
        let mut h = home_with(0, 0);
        stock(&mut h, Shelf::Films, Vec::new(), vec![two_versions()], None);
        h.focus = Focus::Hero(HeroButton::Play);
        h
    }

    fn settled(h: &Home) -> View {
        let mut v = View::new(h);
        v.sync(h, NOW);
        v.settle();
        v
    }

    /// Whether `s` has a piece of glass at `want` (to a hundredth of a pixel).
    fn has_glass(s: &Scene, want: [f32; 4]) -> bool {
        s.shapes().any(|g| {
            g.kind == ShapeKind::Glass
                && [g.x, g.y, g.w, g.h]
                    .iter()
                    .zip(want)
                    .all(|(a, b)| (a - b).abs() < 0.01)
        })
    }

    /// The view `v` stepped a millisecond a frame until it rests: each frame's openness and
    /// scene.
    fn run(h: &Home, v: &mut View, f: &Fonts, from: Duration) -> Vec<(f32, Scene)> {
        let mut out = Vec::new();
        let mut t = from;
        v.sync(h, t);
        v.restart(t);
        for _ in 0..3000 {
            t += Duration::from_millis(1);
            v.sync(h, t);
            v.step(t);
            out.push((v.picker.value, scene(h, v, f, NOW, Transfer::Sdr)));
            if !v.animating() {
                break;
            }
        }
        out
    }

    #[test]
    fn the_capsule_unfolds_into_the_list_and_back_folds_it_the_same_way() {
        let f = fonts();
        let mut h = home();
        let mut v = settled(&h);
        let play = crate::home::RESUME;
        let by = HERO_BUTTONS + v.peek.value;
        h.key(Key::Select, false, NOW);
        let p = h.versions.clone().expect("the versions");
        let open = run(&h, &mut v, &f, NOW);
        // from the capsule as the button draws it (lit), to the panel at rest
        let w = play_width(&f, play);
        let capsule = capsule_rect(MARGIN, by, w, 1.0);
        let rest = panel_rect(&f, &p, MARGIN, by);
        assert!(open.len() > 100, "it glides");
        for (pv, s) in open.iter().step_by(7).chain(open.last()) {
            let (want, _) = glass_at(&f, &p, play, MARGIN, by, 1.0, *pv);
            assert!(has_glass(s, want), "the glass where it is at {pv}");
        }
        let (first, _) = glass_at(&f, &p, play, MARGIN, by, 1.0, 0.0);
        let near = |a: [f32; 4], b: [f32; 4]| a.iter().zip(b).all(|(x, y)| (x - y).abs() < 0.01);
        assert!(near(first, capsule), "{first:?} {capsule:?}");
        assert_eq!(open.last().map(|o| o.0), Some(1.0));
        assert!(near(glass_at(&f, &p, play, MARGIN, by, 1.0, 1.0).0, rest));
        // it only grows, its bottom left the capsule's all the way (the focus's growth aside)
        let mut was = [0.0f32; 2];
        for n in 0..=100 {
            let (g, r) = glass_at(&f, &p, play, MARGIN, by, 1.0, n as f32 / 100.0);
            assert!(g[2] >= was[0] && g[3] >= was[1], "it only grows");
            assert!(r <= g[3] * 0.5);
            was = [g[2], g[3]];
        }
        assert_eq!(rest[0], MARGIN);
        assert!((rest[1] + rest[3] - (by + BUTTON_H)).abs() < 0.01);
        // inside the frame, at 1080p (2160p draws the same scene twice the size)
        assert!(rest[1] > 0.0 && rest[0] + rest[2] < VIEW_W - MARGIN);
        // Back: the opening's frames backwards, the same at the same openness
        h.key(Key::Back, false, NOW);
        assert!(h.versions.is_none());
        let close = run(&h, &mut v, &f, NOW + Duration::from_secs(10));
        for (n, (o, c)) in open.iter().zip(&close).enumerate() {
            assert!(
                (o.0 - (1.0 - c.0)).abs() < 1e-3,
                "frame {n}: the close mirrors the opening: {} {}",
                o.0,
                c.0
            );
        }
        for (pc, s) in close.iter().step_by(7) {
            if *pc <= 0.0 {
                continue;
            }
            let (want, _) = glass_at(&f, &p, play, MARGIN, by, 1.0, *pc);
            assert!(has_glass(s, want), "the glass going, as far open as {pc}");
        }
        // shut: the button again, as it was
        assert_eq!(close.last().map(|c| c.0), Some(0.0));
        v.sync(&h, NOW + Duration::from_secs(20));
        assert!(v.picker_shown.is_none());
        assert_eq!(scene(&h, &v, &f, NOW, Transfer::Sdr), {
            let v = settled(&h);
            scene(&h, &v, &f, NOW, Transfer::Sdr)
        });
    }

    #[test]
    fn the_list_names_each_version_with_its_length_and_state() {
        let f = fonts();
        let mut h = home();
        h.key(Key::Select, false, NOW);
        let v = settled(&h);
        SAID.with(|s| s.borrow_mut().clear());
        let _ = scene(&h, &v, &f, NOW, Transfer::Sdr);
        let said = SAID.with(|s| std::mem::take(&mut *s.borrow_mut()));
        for w in [
            "Film 000 (1990)",
            "Extended",
            "2 h 11 min  \u{b7}  Resumes at 30:00",
        ] {
            assert!(said.iter().any(|s| s == w), "{w}: {said:?}");
        }
        // the focused row on a lens of its own
        let s = scene(&h, &v, &f, NOW, Transfer::Sdr);
        let rest = panel_rect(
            &f,
            h.versions.as_ref().expect("open"),
            MARGIN,
            HERO_BUTTONS + v.peek.value,
        );
        let lens = s
            .layers
            .iter()
            .flat_map(|l| &l.shapes)
            .filter(|g| g.kind == ShapeKind::Glass && g.h == ROW_H)
            .count();
        assert_eq!(lens, 1);
        assert!(rest[3] > 2.0 * ROW_H);
    }

    #[test]
    fn a_film_s_information_names_its_collection_and_its_versions() {
        let f = fonts();
        let mut h = home();
        // the hero's Details: the film's details at once
        h.key(Key::Right, false, NOW);
        h.key(Key::Select, false, NOW);
        let d = h.detail.as_mut().expect("its screen");
        assert!(d.open);
        d.collection = Some("The Loft Trilogy".into());
        let v = settled(&h);
        SAID.with(|s| s.borrow_mut().clear());
        let _ = scene(&h, &v, &f, NOW, Transfer::Sdr);
        let said = SAID.with(|s| std::mem::take(&mut *s.borrow_mut()));
        for w in [
            "Collection",
            "The Loft Trilogy",
            "Versions",
            "Film 000 (1990)",
            "Extended",
            "Reading the file\u{2026}",
        ] {
            assert!(said.iter().any(|s| s == w), "{w}: {said:?}");
        }
        // one version: no such line
        let mut h = home_with(2, 0);
        h.focus = Focus::Hero(HeroButton::Details);
        h.key(Key::Select, false, NOW);
        let v = settled(&h);
        SAID.with(|s| s.borrow_mut().clear());
        let _ = scene(&h, &v, &f, NOW, Transfer::Sdr);
        let said = SAID.with(|s| std::mem::take(&mut *s.borrow_mut()));
        assert!(!said.iter().any(|s| s == "Versions" || s == "Collection"));
    }
}
