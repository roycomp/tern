// SPDX-License-Identifier: MIT
// Copyright (C) 2026-present Tern (https://github.com/roycomp/tern)

use std::time::Duration;

use tern_api::input::Key;
use tern_api::plane::Transfer;

use super::*;
use crate::home::Home;
use crate::levels::{Fresh, Kept, fresh, plan};
use crate::text::Fonts;
use crate::view::View;

const NOW: Duration = Duration::from_secs(30);
const FB: (u32, u32) = (1920, 1080);
const PERIOD: Duration = Duration::from_micros(16_667);

#[test]
fn nothing_kept_at_first_then_the_part_still_since_the_frame_before() {
    let big = |n: usize| n as f32 * 0.6;
    // the first frame: nothing to compare with
    assert_eq!(choose(None, &[], &[1, 2, 3], big), Use::Draw);
    // the first two draws as before: 1.2 screens, copied
    assert_eq!(choose(None, &[1, 2, 9], &[1, 2, 3], big), Use::Make(2));
    let kept = Some(Still { draws: 2, sig: 2 });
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

/// A frame as the renderer goes through it: its captures kept or made, its still part.
struct Frames {
    caps: Vec<Option<Kept>>,
    last: Vec<u64>,
    kept: Option<Still>,
}

/// What a frame filled, in screens: the shapes and glyphs drawn into it and into its copy,
/// the ground or the copy laid.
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
    let all = area(scene, &p, p.draws.len());
    let u = choose(f.kept, &f.last, &now, |n| area(scene, &p, n));
    let filled = match u {
        // the ground laid first
        Use::Draw => 1.0 + all,
        // the copy laid in its stead
        Use::Lay(n) => 1.0 + all - area(scene, &p, n),
        Use::Make(n) => {
            f.kept = Some(Still {
                draws: n,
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
            out.push((u, filled, 1.0 + area(&s, &p, p.draws.len())));
            all.push(s);
            if !v.animating() {
                break;
            }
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
        // the copy made at most twice a move (its first frame changes more than the next:
        // the chosen section's capsule moves at once), then laid in every frame
        let made = frames
            .iter()
            .filter(|f| matches!(f.0, Use::Make(_)))
            .count();
        assert!(made <= 2 * moves.len(), "{frames:?}");
        assert!(frames.iter().all(|f| f.0 != Use::Draw), "{frames:?}");
        // a frame laid fills well under half of what it filled drawn whole (the scrim, the
        // pane's shadow and glass: nearly three screens of fill, four with the ground)
        for (u, filled, whole) in &frames {
            if let Use::Lay(_) = u {
                assert!(*whole > 3.0, "{frames:?}");
                assert!(*filled < 0.45 * whole, "{filled} of {whole}: {frames:?}");
            }
        }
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
            assert_eq!(late.len(), [0, 6, 12][i / 4], "after frame {i}: {late:?}");
        }
        let late = r.made_late();
        assert!(
            late[..6].iter().all(|(n, _)| n.starts_with("pq ")),
            "{late:?}"
        );
        assert!(
            late[6..].iter().all(|(n, _)| n.starts_with("hlg ")),
            "{late:?}"
        );
        assert!(late[..6].iter().all(|(_, f)| *f == late[0].1), "{late:?}");
        assert!(late[6..].iter().all(|(_, f)| *f == late[6].1), "{late:?}");
        out
    };
    // one given its rests after the first frame: a program a call, twelve for the two other
    // curves, then none; no frame through any curve makes one after that, and none makes a
    // target
    let (mut r, _) = crate::render::Renderer::new(&fonts).expect("a second renderer");
    r.make_frame_spares(FB);
    let mut warmed = vec![r.offscreen(&frames[0], FB).expect("the first frame")];
    let mut calls = 1;
    while r.warm_more() {
        calls += 1;
        assert!(calls <= 12, "more programs than two curves have");
    }
    assert_eq!(calls, 12);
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
