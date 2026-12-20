// SPDX-License-Identifier: MIT
// Copyright (C) 2026-present Tern (https://github.com/roycomp/tern)

use std::time::Duration;

use tern_api::input::Key;
use tern_api::plane::Transfer;

use super::*;
use crate::home::Home;
use crate::levels::{Draw, Fresh, Kept, What, fresh, plan};
use crate::text::Fonts;
use crate::view::View;

const NOW: Duration = Duration::from_secs(30);
const FB: (u32, u32) = (1920, 1080);
const PERIOD: Duration = Duration::from_micros(16_667);

#[test]
fn nothing_kept_at_first_then_the_part_still_since_the_frame_before() {
    let big = |n: usize| n as f32 * 1.2;
    // the first frame: nothing to compare with
    assert_eq!(choose(None, &[], &[1, 2, 3], big), Use::Draw);
    // the first two steps as before: what 2.4 plain screens cost, copied
    assert_eq!(choose(None, &[1, 2, 9], &[1, 2, 3], big), Use::Make(2));
    let kept = Some(Still { steps: 2, sig: 2 });
    // kept while they stay so, whatever follows
    assert_eq!(choose(kept, &[1, 2, 3], &[1, 2, 4], big), Use::Lay(2));
    // grown by less than it is worth: laid as it is
    assert_eq!(choose(kept, &[1, 2, 3], &[1, 2, 3], big), Use::Lay(2));
    // grown by enough: copied again
    let more = [1, 2, 3, 4, 5];
    assert_eq!(choose(kept, &[1, 2, 3, 4, 6], &more, big), Use::Make(4));
    // one of its draws changed: drawn whole
    assert_eq!(choose(kept, &[1, 7, 3], &[1, 7, 3], |_| 0.5), Use::Draw);
    // a frame with fewer draws than the copy holds
    assert_eq!(choose(kept, &[1], &[1], big), Use::Draw);
    // a still part too small to be worth a copy
    assert_eq!(
        choose(None, &[1, 2, 9], &[1, 2, 3], |n| n as f32 * 0.2),
        Use::Draw
    );
}

#[test]
fn a_copy_at_rest_through_the_last_big_shape_and_no_further() {
    let cost = |n: usize| n as f32 * 0.8;
    let now = [1, 2, 3, 4, 5];
    // nothing big: nothing copied, a copy kept stays
    assert_eq!(settle(None, &now, 0, cost), None);
    // through the third step, worth it
    assert_eq!(settle(None, &now, 3, cost), Some(3));
    // not worth laying
    assert_eq!(settle(None, &now, 1, cost), None);
    // held already
    assert_eq!(
        settle(Some(Still { steps: 3, sig: 3 }), &now, 3, cost),
        None
    );
    // a copy that holds more, or less, or another frame's: made again
    assert_eq!(
        settle(Some(Still { steps: 5, sig: 5 }), &now, 3, cost),
        Some(3)
    );
    assert_eq!(
        settle(Some(Still { steps: 2, sig: 2 }), &now, 3, cost),
        Some(3)
    );
    assert_eq!(
        settle(Some(Still { steps: 3, sig: 9 }), &now, 3, cost),
        Some(3)
    );
}

#[test]
fn a_step_is_a_shape_or_a_call_s_glyphs_and_a_part_ends_inside_a_call() {
    let (scenes, _) = scenes(&INTO_ROWS, &[]);
    let scene = &scenes[0];
    let p = plan(scene);
    let st = steps(&p);
    let shapes: usize = p
        .draws
        .iter()
        .map(|d| match d.what {
            What::Shapes { start, end } => end - start,
            What::Glyphs => 1,
        })
        .sum();
    assert_eq!(st.len(), shapes);
    assert_eq!(
        running(scene, &p, &vec![0; p.captures.len()], FB).len(),
        shapes
    );
    let sz = sizes(scene, &p);
    assert_eq!(sz.cost.len(), shapes + 1);
    // Settings' pane: the scrim, its shadow, its glass; the last of them big, and not the
    // end of its draw call (the chosen section's capsule follows in it)
    assert!(sz.big > 0 && sz.big < shapes, "{sz:?}");
    let (whole, more) = cut(&st, sz.big);
    assert!(more > 0, "the pane's glass ends its draw call: {st:?}");
    // the two parts are the frame: every shape once, in order
    let (a, b) = (span(&p, &st, 0, sz.big), span(&p, &st, sz.big, st.len()));
    assert_eq!(a.last().map(|d| d.0), Some(whole));
    assert_eq!(b.first().map(|d| d.0), Some(whole));
    let count = |part: &[(usize, Draw)]| -> usize {
        part.iter()
            .map(|(_, d)| match d.what {
                What::Shapes { start, end } => end - start,
                What::Glyphs => 1,
            })
            .sum()
    };
    assert_eq!(count(&a), sz.big);
    assert_eq!(count(&a) + count(&b), shapes);
    match (a.last().map(|d| d.1.what), b.first().map(|d| d.1.what)) {
        (Some(What::Shapes { end, .. }), Some(What::Shapes { start, .. })) => {
            assert_eq!(end, start);
        }
        other => panic!("{other:?}"),
    }
    // nothing and everything
    assert_eq!(span(&p, &st, 0, 0), []);
    assert_eq!(span(&p, &st, st.len(), st.len()), []);
    let all: Vec<Draw> = span(&p, &st, 0, st.len()).iter().map(|d| d.1).collect();
    assert_eq!(all, p.draws);
}

/// A frame as the renderer goes through it: its captures kept or made, its still part.
struct Frames {
    caps: Vec<Option<Kept>>,
    last: Vec<u64>,
    kept: Option<Still>,
}

/// What a frame cost, in screens of a plain picture (`weight`): the shapes and glyphs drawn
/// into it and into its copy, the ground or the copy laid.
fn frame(f: &mut Frames, scene: &Scene) -> (Use, f32) {
    let p = plan(scene);
    let mut sigs = Vec::new();
    let mut caps = Vec::new();
    for k in 0..p.captures.len() {
        match fresh(f.caps.get(k).copied().flatten(), scene, &p, k, &sigs) {
            Fresh::Keep(sig) => {
                sigs.push(sig);
                caps.push(f.caps.get(k).copied().flatten());
            }
            Fresh::Capture(c) => {
                sigs.push(c.sig);
                caps.push(Some(c));
            }
        }
    }
    f.caps = caps;
    let now = running(scene, &p, &sigs, FB);
    let sz = sizes(scene, &p);
    let all = sz.cost(now.len());
    let u = choose(f.kept, &f.last, &now, |n| sz.cost(n));
    let filled = match u {
        // the ground laid first
        Use::Draw => 1.0 + all,
        // the copy laid in its stead
        Use::Lay(n) => 1.0 + all - sz.cost(n),
        Use::Make(n) => {
            f.kept = Some(Still {
                steps: n,
                sig: now[n - 1],
            });
            // the ground and the still part into the copy, the copy laid, the rest
            1.0 + all + 1.0
        }
    };
    if u == Use::Draw {
        f.kept = None;
    }
    f.last = now;
    (u, filled)
}

/// Nothing moves after `scene` was drawn: the copy made at rest, as the renderer makes it.
fn rest(f: &mut Frames, scene: &Scene) {
    let p = plan(scene);
    let sz = sizes(scene, &p);
    if let Some(n) = settle(f.kept, &f.last, sz.big, |n| sz.cost(n)) {
        f.kept = Some(Still {
            steps: n,
            sig: f.last[n - 1],
        });
    }
}

/// The frames of Home after `setup`, while `moves` glide the focus: each frame's use and
/// fill, and its fill drawn whole as before (the ground and every draw).
fn glide(setup: &[Key], moves: &[Key]) -> Vec<(Use, f32, f32)> {
    scenes(setup, moves).1
}

/// The scenes of [`glide`] (the one before the moves first), and its frames.
fn scenes(setup: &[Key], moves: &[Key]) -> (Vec<Scene>, Vec<(Use, f32, f32)>) {
    let fonts = Fonts::load().expect("the baked fonts");
    let mut h: Home = crate::testing::home_with(12, 12);
    for k in setup {
        h.key(*k, false, NOW);
    }
    let mut v = View::new(&h);
    v.sync(&h, NOW);
    v.settle();
    let mut f = Frames {
        caps: Vec::new(),
        last: Vec::new(),
        kept: None,
    };
    let s = crate::layout::scene(&h, &v, &fonts, NOW, Transfer::Sdr);
    frame(&mut f, &s);
    rest(&mut f, &s);
    let mut all = vec![s];
    let mut out = Vec::new();
    let mut t = NOW;
    for k in moves {
        t += Duration::from_millis(5);
        h.key(*k, false, t);
        v.sync(&h, t);
        v.restart(t);
        for _ in 0..60 {
            t += PERIOD;
            v.step(t);
            let s = crate::layout::scene(&h, &v, &fonts, t, Transfer::Sdr);
            let (u, filled) = frame(&mut f, &s);
            let p = plan(&s);
            let whole = 1.0 + sizes(&s, &p).cost.last().copied().unwrap_or(0.0);
            out.push((u, filled, whole));
            all.push(s);
            if !v.animating() {
                break;
            }
        }
        if let Some(s) = all.last() {
            rest(&mut f, s);
        }
    }
    (all, out)
}

const INTO_ROWS: [Key; 6] = [
    Key::Up,
    Key::Right,
    Key::Right,
    Key::Right,
    Key::Select,
    Key::Right,
];

#[test]
fn settings_draws_its_pane_once_while_its_focus_glides() {
    let sections = [Key::Up, Key::Right, Key::Right, Key::Right, Key::Select];
    let rows = INTO_ROWS;
    let moves = [Key::Down, Key::Down, Key::Down];
    for setup in [&sections[..], &rows[..]] {
        let frames = glide(setup, &moves);
        assert!(frames.len() > 20, "{frames:?}");
        // the copy was made while nothing moved: every frame lays it, the first of a move
        // too, and none draws the pane (the scrim, the pane's shadow and its glass: what
        // six screens of a plain picture cost, with the ground)
        assert!(frames.iter().all(|f| f.0 != Use::Draw), "{frames:?}");
        for (u, filled, whole) in &frames {
            assert!(*whole > 6.0, "{frames:?}");
            assert!(
                *filled < 0.45 * whole,
                "{u:?} {filled} of {whole}: {frames:?}"
            );
        }
        // and none makes a copy: the one made at rest serves the whole move
        assert!(
            frames.iter().all(|f| !matches!(f.0, Use::Make(_))),
            "{frames:?}"
        );
    }
}

#[test]
fn home_s_rows_draw_as_before() {
    // the tiles move under the focus: nothing still worth a copy, nothing made
    let frames = glide(&[], &[Key::Right, Key::Right, Key::Right]);
    assert!(frames.len() > 20, "{frames:?}");
    for (u, filled, whole) in &frames {
        assert!(
            *filled <= *whole + 1e-3,
            "{u:?} {filled} of {whole}: {frames:?}"
        );
    }
}

#[test]
fn a_frame_laid_from_the_copy_is_the_frame_drawn_whole() {
    let fonts = Fonts::load().expect("the baked fonts");
    let mut r = match crate::render::Renderer::new(&fonts) {
        Ok((r, _)) => r,
        Err(e) => {
            eprintln!("no GL on this machine, the copy's pixels unchecked: {e}");
            return;
        }
    };
    let (mut scenes, _) = scenes(&INTO_ROWS, &[Key::Down]);
    scenes.truncate(12);
    let mut laid = 0;
    let mut with = Vec::new();
    for s in &scenes {
        with.push(r.offscreen(s, FB).expect("drawn with the copy"));
        laid += r.last_kept();
    }
    assert!(laid > 0, "no frame laid its copy");
    for (i, s) in scenes.iter().enumerate() {
        r.forget_still();
        let whole = r.offscreen(s, FB).expect("drawn whole");
        assert_eq!(r.last_kept(), 0);
        let differ = with[i].iter().zip(&whole).filter(|(x, y)| x != y).count();
        assert_eq!(differ, 0, "frame {i}: {differ} bytes differ");
    }
}

#[test]
fn a_move_s_first_frame_lays_the_copy_made_at_rest_and_is_the_frame_drawn_whole() {
    use crate::paint::Painter;
    let fonts = Fonts::load().expect("the baked fonts");
    let mut r = match crate::render::Renderer::new(&fonts) {
        Ok((r, _)) => r,
        Err(e) => {
            eprintln!("no GL on this machine, the copy's pixels unchecked: {e}");
            return;
        }
    };
    r.make_frame_spares(FB);
    // into Settings' rows and down them: the pane stays
    let before = &INTO_ROWS[..INTO_ROWS.len() - 1];
    let (mut scenes, _) = scenes(before, &[Key::Right, Key::Down]);
    scenes.truncate(40);
    let held = r.held_bytes();
    let mut with = Vec::new();
    for (i, s) in scenes.iter().enumerate() {
        with.push(r.offscreen(s, FB).expect("drawn with the copy"));
        if i == 0 {
            // nothing moves after the first: the copy is made here, no frame's work
            assert_eq!(r.last_kept(), 0);
            r.at_rest(s).expect("the copy at rest");
        } else {
            assert!(r.last_kept() > 0, "frame {i} did not lay the copy");
        }
    }
    assert_eq!(r.held_bytes(), held, "a target was made for the copy");
    for (i, s) in scenes.iter().enumerate() {
        r.forget_still();
        let whole = r.offscreen(s, FB).expect("drawn whole");
        assert_eq!(r.last_kept(), 0);
        let differ = with[i].iter().zip(&whole).filter(|(x, y)| x != y).count();
        assert_eq!(differ, 0, "frame {i}: {differ} bytes differ");
    }
}

#[test]
fn the_targets_a_move_first_needs_are_made_before_it() {
    let fonts = Fonts::load().expect("the baked fonts");
    let (mut r, lines) = match crate::render::Renderer::new(&fonts) {
        Ok(made) => made,
        Err(e) => {
            eprintln!("no GL on this machine, the targets unchecked: {e}");
            return;
        }
    };
    // every program of the first frame's was drawn before it
    assert!(
        lines
            .iter()
            .any(|l| l.contains("each sRGB program drawn once")),
        "{lines:?}"
    );
    // as the buffers' import does
    r.make_frame_spares(FB);
    let held = r.held_bytes();
    // Home's ground (a sheet's blurred copy), captures, and the still part copied
    let (mut scenes, _) = scenes(&INTO_ROWS, &[Key::Down]);
    scenes.truncate(12);
    let mut laid = 0;
    for s in &scenes {
        r.offscreen(s, FB).expect("drawn");
        laid += r.last_kept();
    }
    assert!(laid > 0, "no frame laid its copy");
    assert_eq!(r.held_bytes(), held, "a target was made inside a frame");
}

#[test]
fn no_program_is_made_by_a_frame_once_the_painter_was_given_its_rests() {
    use crate::paint::Painter;
    let fonts = Fonts::load().expect("the baked fonts");
    let through = |scenes: &[Scene], t: Transfer| -> Vec<Scene> {
        scenes
            .iter()
            .map(|s| {
                let mut s = s.clone();
                s.transfer = t;
                s
            })
            .collect()
    };
    let (scenes, _) = scenes(&INTO_ROWS, &[Key::Down]);
    let mut frames = scenes[..4].to_vec();
    frames.extend(through(&scenes[..4], Transfer::Pq));
    frames.extend(through(&scenes[..4], Transfer::Hlg));
    // a renderer that never came to rest: sRGB's programs came with it; the first frame
    // through PQ makes PQ's, every one of them, the first through HLG likewise, and no
    // other frame makes any
    let made = {
        let Ok((mut r, _)) = crate::render::Renderer::new(&fonts) else {
            eprintln!("no GL on this machine, the programs unchecked");
            return;
        };
        r.make_frame_spares(FB);
        let mut out = Vec::new();
        for (i, s) in frames.iter().enumerate() {
            out.push(r.offscreen(s, FB).expect("drawn"));
            let late = r.made_late();
            assert_eq!(late.len(), [0, 7, 14][i / 4], "after frame {i}: {late:?}");
        }
        let late = r.made_late();
        assert!(
            late[..7].iter().all(|(n, _)| n.starts_with("pq ")),
            "{late:?}"
        );
        assert!(
            late[7..].iter().all(|(n, _)| n.starts_with("hlg ")),
            "{late:?}"
        );
        assert!(late[..7].iter().all(|(_, f)| *f == late[0].1), "{late:?}");
        assert!(late[7..].iter().all(|(_, f)| *f == late[7].1), "{late:?}");
        out
    };
    // one given its rests after the first frame: a program a call, fourteen for the two other
    // curves, then none; no frame through any curve makes one after that, and none makes a
    // target
    let (mut r, _) = crate::render::Renderer::new(&fonts).expect("a second renderer");
    r.make_frame_spares(FB);
    let mut warmed = vec![r.offscreen(&frames[0], FB).expect("the first frame")];
    let mut calls = 1;
    while r.warm_more() {
        calls += 1;
        assert!(calls <= 14, "more programs than two curves have");
    }
    assert_eq!(calls, 14);
    assert!(!r.warm_more(), "none left");
    let held = r.held_bytes();
    for s in &frames[1..] {
        warmed.push(r.offscreen(s, FB).expect("drawn"));
    }
    assert_eq!(r.made_late(), [], "a frame made a program after the rests");
    assert_eq!(r.held_bytes(), held, "a target was made inside a frame");
    // the frames are the same whichever way the programs came
    for (i, (a, b)) in made.iter().zip(&warmed).enumerate() {
        let differ = a.iter().zip(b).filter(|(x, y)| x != y).count();
        assert_eq!(differ, 0, "frame {i}: {differ} bytes differ");
    }
}
