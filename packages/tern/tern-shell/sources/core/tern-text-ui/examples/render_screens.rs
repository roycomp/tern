// SPDX-License-Identifier: MIT
// Copyright (C) 2026-present Tern (https://github.com/roycomp/tern)

//! Draws both screens at 1080p and 2160p, as the UI plane would hold them, and writes them as
//! PNG files to look at on this machine: over black for the file list, over a stand-in for
//! the video for the playback overlay and the thin bar. One more of the overlay and of a bar
//! as a PQ output gets them (the code values sent to the TV, so they look dim on an SDR
//! screen: white at 148 of 255).
//!
//! ```text
//! tools/tern/cargo.sh run -p tern-text-ui --example render_screens [-- <directory>]
//! ```
//!
//! The directory defaults to `.work/text-ui/` at the top of the repository.

use std::path::PathBuf;
use std::process::ExitCode;

// the reference screens' scenes, made with the fake core (test code, not the library's)
#[path = "../tests/samples/mod.rs"]
mod samples;

use samples::{Behind, scenes};
use tern_text_ui::canvas::Canvas;
use tern_text_ui::draw::Renderer;
use tern_text_ui::snapshot::{Frame, black, video_backdrop, write_png};
use tern_text_ui::transfer::Transfer;

fn main() -> ExitCode {
    let dir = std::env::args()
        .nth(1)
        .map(PathBuf::from)
        .unwrap_or_else(|| {
            // the crate is packages/tern/tern-shell/sources/core/tern-text-ui in the repository
            let manifest = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
            let top = manifest
                .ancestors()
                .nth(6)
                .map(PathBuf::from)
                .unwrap_or(manifest);
            top.join(".work/text-ui")
        });
    let mut failed = false;
    for scene in scenes() {
        let sizes: &[(u32, u32, Transfer, &str)] = if scene.pq {
            &[
                (1920, 1080, Transfer::Sdr, "1080p"),
                (3840, 2160, Transfer::Sdr, "2160p"),
                (1920, 1080, Transfer::Pq, "1080p-pq"),
            ]
        } else {
            &[
                (1920, 1080, Transfer::Sdr, "1080p"),
                (3840, 2160, Transfer::Sdr, "2160p"),
            ]
        };
        for &(w, h, transfer, suffix) in sizes {
            let stride = w as usize * 4;
            let mut px = vec![0u8; stride * h as usize];
            match Canvas::new(&mut px, w, h, stride, transfer) {
                Ok(mut canvas) => Renderer::new().draw(&scene.view, &mut canvas, transfer),
                Err(err) => {
                    eprintln!("render_screens: {}: {err}", scene.name);
                    failed = true;
                    continue;
                }
            }
            let frame = Frame {
                px: &px,
                width: w,
                height: h,
                stride,
            };
            let rgb = match scene.behind {
                Behind::Black => frame.composite(black),
                Behind::Video => frame.composite(video_backdrop(w, h)),
            };
            let path = dir.join(format!("{}-{suffix}.png", scene.name));
            match write_png(&path, &rgb, w, h) {
                Ok(()) => println!("{}", path.display()),
                Err(err) => {
                    eprintln!("render_screens: {}: {err}", path.display());
                    failed = true;
                }
            }
        }
    }
    if failed {
        ExitCode::FAILURE
    } else {
        ExitCode::SUCCESS
    }
}
