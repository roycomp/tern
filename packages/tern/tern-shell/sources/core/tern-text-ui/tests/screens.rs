// SPDX-License-Identifier: MIT
// Copyright (C) 2026-present Tern (https://github.com/roycomp/tern)

//! Both screens drawn at 1080p and 2160p and compared with small reference images: each
//! frame's luma averaged over a 48×27 grid (`tests/reference/*.txt`, one hex byte a cell).
//! A cell may differ by 2 from the reference. After a deliberate change of the look, look at
//! the new frames (`examples/render_screens.rs`) and write new references with
//! `TERN_BLESS_SCREENS=1 tools/tern/cargo.sh test -p tern-text-ui --test screens` (a
//! name apart from `TERN_UI`, the build's choice of front end).

use std::path::PathBuf;

// the scenes, made with the fake core (`tests/samples/mod.rs`)
mod samples;

use samples::{Behind, Scene, scenes};
use tern_text_ui::canvas::Canvas;
use tern_text_ui::draw::{Renderer, draw};
use tern_text_ui::snapshot::{Frame, black, signature, signature_distance, video_backdrop};
use tern_text_ui::transfer::{GreyLut, Transfer};
use tern_text_ui::view::View;

const COLS: u32 = 48;
const ROWS: u32 = 27;
const TOLERANCE: u8 = 2;

fn render(view: &View, w: u32, h: u32, transfer: Transfer) -> Vec<u8> {
    let stride = w as usize * 4;
    let mut px = vec![0u8; stride * h as usize];
    let mut canvas = Canvas::new(&mut px, w, h, stride, transfer).expect("a valid surface");
    draw(view, &mut canvas);
    px
}

fn composite(scene: &Scene, px: &[u8], w: u32, h: u32) -> Vec<u8> {
    let frame = Frame {
        px,
        width: w,
        height: h,
        stride: w as usize * 4,
    };
    match scene.behind {
        Behind::Black => frame.composite(black),
        Behind::Video => frame.composite(video_backdrop(w, h)),
    }
}

fn reference_dir() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/reference")
}

#[test]
fn screens_match_their_references() {
    let bless = std::env::var_os("TERN_BLESS_SCREENS").is_some();
    let mut failures = Vec::new();
    for scene in scenes() {
        let mut sizes = vec![
            (1920, 1080, Transfer::Sdr, "1080p"),
            (3840, 2160, Transfer::Sdr, "2160p"),
        ];
        if scene.pq {
            sizes.push((1920, 1080, Transfer::Pq, "1080p-pq"));
        }
        for (w, h, transfer, suffix) in sizes {
            let px = render(&scene.view, w, h, transfer);
            let sig = signature(&composite(&scene, &px, w, h), w, h, COLS, ROWS);
            let path = reference_dir().join(format!("{}-{suffix}.txt", scene.name));
            if bless {
                std::fs::write(&path, &sig).expect("write the reference");
                continue;
            }
            let reference = std::fs::read_to_string(&path).unwrap_or_default();
            match signature_distance(&sig, &reference) {
                Some(d) if d <= TOLERANCE => {}
                other => failures.push(format!("{}: differs by {other:?}\n{sig}", path.display())),
            }
        }
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}

#[test]
fn uhd_is_1080p_twice_as_big() {
    for scene in scenes() {
        let hd = composite(
            &scene,
            &render(&scene.view, 1920, 1080, Transfer::Sdr),
            1920,
            1080,
        );
        let uhd = composite(
            &scene,
            &render(&scene.view, 3840, 2160, Transfer::Sdr),
            3840,
            2160,
        );
        let a = signature(&hd, 1920, 1080, 96, 54);
        let b = signature(&uhd, 3840, 2160, 96, 54);
        let d = signature_distance(&a, &b).expect("same shape");
        assert!(d <= 3, "{}: 1080p and 2160p differ by {d}", scene.name);
    }
}

#[test]
fn the_list_is_opaque_and_the_hidden_overlay_clear() {
    let files = &scenes()[0];
    let px = render(&files.view, 1920, 1080, Transfer::Sdr);
    assert!(
        px.as_chunks::<4>().0.iter().all(|p| p[3] == 255),
        "the file list covers the screen"
    );
    let px = render(&View::Playback(None), 1920, 1080, Transfer::Pq);
    assert!(
        px.iter().all(|&b| b == 0),
        "no overlay: the video shows untouched"
    );
}

#[test]
fn pq_keeps_the_ui_at_reference_white() {
    let white = GreyLut::new(Transfer::Pq).map(0xf5);
    assert!(white < 148);
    let hdr: Vec<Scene> = scenes().into_iter().filter(|s| s.pq).collect();
    assert_eq!(
        hdr.iter().map(|s| s.name).collect::<Vec<_>>(),
        ["bar-chapter", "playback"]
    );
    for scene in hdr {
        let px = render(&scene.view, 1920, 1080, Transfer::Pq);
        // no pixel brighter than PQ's 203 cd/m² code (premultiplied colour ≤ 148)
        assert!(
            px.as_chunks::<4>()
                .0
                .iter()
                .all(|p| p[0] <= 148 && p[1] <= 148 && p[2] <= 148),
            "{}",
            scene.name
        );
        // and the white of the text and the bar's fill (the text token, #F5) is there, mapped
        assert!(
            px.as_chunks::<4>().0.contains(&[white, white, white, 255]),
            "{}",
            scene.name
        );
    }
}

/// The thin bar covers the bottom of the screen only: above its scrim the video shows
/// untouched, at every place a skip leaves it.
#[test]
fn the_bar_leaves_the_picture_above_it_clear() {
    let bars: Vec<Scene> = scenes()
        .into_iter()
        .filter(|s| matches!(s.view, View::Bar(_)))
        .collect();
    assert_eq!(bars.len(), 4);
    for scene in bars {
        for (w, h) in [(1920u32, 1080u32), (3840, 2160)] {
            let px = render(&scene.view, w, h, Transfer::Sdr);
            // the scrim starts 360 lines (at 1080p) above the bottom
            let clear_rows = (h - h * 360 / 1080) as usize;
            assert!(
                px[..clear_rows * w as usize * 4].iter().all(|&b| b == 0),
                "{} at {h}p",
                scene.name
            );
            assert!(
                px.iter().any(|&b| b != 0),
                "{}: something drawn",
                scene.name
            );
        }
    }
}

#[test]
fn frames_are_drawn_only_on_change() {
    let mut renderer = Renderer::new();
    let views: Vec<View> = scenes().into_iter().map(|s| s.view).collect();
    let mut px = vec![0u8; 64 * 36 * 4];
    assert!(renderer.needs_frame(&views[0], Transfer::Sdr, 64, 36));
    {
        let mut canvas = Canvas::new(&mut px, 64, 36, 256, Transfer::Sdr).expect("surface");
        renderer.draw(&views[0], &mut canvas, Transfer::Sdr);
    }
    assert!(
        !renderer.needs_frame(&views[0], Transfer::Sdr, 64, 36),
        "nothing changed"
    );
    assert!(
        renderer.needs_frame(&views[1], Transfer::Sdr, 64, 36),
        "the view changed"
    );
    assert!(
        renderer.needs_frame(&views[0], Transfer::Pq, 64, 36),
        "the output's transfer changed"
    );
    assert!(
        renderer.needs_frame(&views[0], Transfer::Sdr, 128, 72),
        "the size changed"
    );
    let hidden = View::Playback(None);
    assert!(hidden.is_empty() && !views[0].is_empty());
    renderer.remember(&hidden, Transfer::Sdr, 64, 36);
    assert!(
        !renderer.needs_frame(&hidden, Transfer::Sdr, 64, 36),
        "taken off, not drawn"
    );
    renderer.invalidate();
    assert!(
        renderer.needs_frame(&views[0], Transfer::Sdr, 64, 36),
        "after invalidate"
    );
}
