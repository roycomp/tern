// SPDX-License-Identifier: MIT
// Copyright (C) 2026-present Tern (https://github.com/roycomp/tern)

//! tern-home-ui: Tern's GPU front end, Home in glass (docs/ui/design.md; ADR-0011, ADR-0012).
//! Run by the core on the `ui` thread like any front end, it takes the GPU plane
//! (`tern_api::plane::gpu`), renders with GLES on the Pi 5's V3D into the buffers the core
//! lends, and hands each frame back with its fence; it lists the places through the browse
//! API, reads the core's library through the library API and plays through the playback API.
//! v1: the top bar, the Movies and TV tabs with the library's rows (Resume, Recently added,
//! Top of the last 12 months once the core ranks) and a hero, each shelf's full list behind
//! its icon, Search (the library and TMDB searched as typed), Explore, Settings (every setting
//! the core has, through the settings API; the media sources, through the sources API, each
//! opening the folder browser on its folder), the Power menu (Update
//! library, Reboot, Shut down), playback with the text UI's behaviour in glass (an overlay
//! with the file's facts and controls, lists for the audio, subtitles and chapters, the thin
//! bar of a skip).
//!
//! The parts: `home` (the decisions: tabs, focus, keys, messages), `player` (playback's
//! decisions and words), `all` (a shelf's full list's), `browser` (the folder browser's),
//! `settings` (Settings' decisions, words and the old settings' catalogue), `keyboard` (the
//! on-screen keyboard's), `search` (the Search tab's), `frost` (the
//! glass's one setting and how it is drawn), `library` (the core's library asked and
//! followed, its words), `pictures` (the library's pictures: asked, uploaded a few a frame,
//! kept within a budget, as data), `show` (a show's seasons and episodes, as decisions), `collection` (a
//! collection's view, as decisions), `versions` (a film's versions offered as it is played),
//! `options` (a title's Options menu: a film's, a series', a season's, an episode's),
//! `wizard` (the first-start wizard's decisions, ADR-0017), `ssh` (SSH's choice and the new
//! password typed twice, the wizard's and Settings'), `wireguard` (WireGuard's state asked
//! while it shows, and its words, ADR-0020), `store` (the library's database checked and
//! repaired: Settings' row and its words),
//! `scrollbar` (the scroll bar of a list that doesn't fit: its pages, its thumb, what is
//! remembered of the lists), `folders` (the browser's listings), `view` and `motion` (what
//! glides, on springs), `layout` (where
//! everything goes, as data: `scene`), `levels` (what each piece of glass has beneath it:
//! the captures it samples, as data), `text` (the baked fonts and icons, the atlas), `front` (the
//! loop's decisions: events, frames, pacing, the smoothness line), `paint` (what is asked of
//! the GPU), `render` and `shaders` (GL, the only GL user besides the bindings), `shot` (a
//! frame to a PNG on the build machine); and the GPU spike's (`ui/tern-gpu-spike`), included
//! by path so the programs share one copy: `sys` (the bindings, the only `unsafe`), `glass`
//! (its blur passes). Its manifest depends on `tern-api` alone (ui/README.md).

#![deny(unsafe_code)]

mod all;
mod arrivals;
// the performance audit's harness and the pixel lock: tests only
#[cfg(test)]
#[allow(clippy::print_stdout, clippy::print_stderr)]
mod audit;
mod backup;
mod browser;
mod busy;
mod candidate;
mod clock;
mod collection;
mod detail;
mod explore;
mod folders;
mod front;
mod frost;
// the spike's shaders, shared by path: Home uses the blur passes and the full-screen triangle
#[allow(dead_code)]
#[path = "../../tern-gpu-spike/src/shaders.rs"]
mod glass;
mod ground;
mod home;
mod keyboard;
mod languages;
mod layout;
mod lens;
mod levels;
mod library;
mod motion;
mod once;
mod options;
mod overlay;
mod pace;
mod paint;
mod pictures;
mod player;
mod png;
mod prepare;
mod ratings;
mod render;
mod requests;
mod rotation;
mod scene;
mod scrollbar;
mod search;
mod seasons;
mod settings;
mod shaders;
#[doc(hidden)]
pub mod shot;
mod show;
mod silhouette;
mod sources;
mod ssh;
mod stats;
mod still;
mod store;
#[allow(unsafe_code, dead_code)]
mod sys;
mod system;
#[cfg(test)]
mod testing;
mod text;
mod versions;
mod view;
mod wireguard;
mod wizard;

use std::io::Write;
use std::time::Duration;

use tern_api::plane::Plane;
use tern_api::ui::{Core, Next, Start, Ui};

use front::Front;
use paint::{NoGl, Painter};

/// The GPU front end, Home.
#[derive(Debug)]
pub struct HomeUi {
    /// Whether to load GL (off in the tests on the build machine: Home then draws nothing and
    /// follows the rest).
    gl: bool,
}

impl HomeUi {
    pub fn new() -> HomeUi {
        HomeUi { gl: true }
    }

    #[cfg(test)]
    fn without_gl() -> HomeUi {
        HomeUi { gl: false }
    }
}

impl Default for HomeUi {
    fn default() -> HomeUi {
        HomeUi::new()
    }
}

/// Writes lines to stderr (the journal); a closed stderr is ignored, never a panic.
fn emit(lines: &[String]) {
    if lines.is_empty() {
        return;
    }
    let mut err = std::io::stderr().lock();
    for l in lines {
        let _ = writeln!(err, "{l}");
    }
}

impl Ui for HomeUi {
    fn name(&self) -> &'static str {
        "home"
    }

    fn run(self: Box<Self>, start: Start, core: Core, mut plane: Box<dyn Plane>) {
        let mut lines = vec!["home-ui: start".to_string()];
        let fonts = match text::Fonts::load() {
            Ok(f) => f,
            Err(e) => {
                // the fonts are baked in: this is a broken build; Home can't word anything
                lines.push(format!("home-ui: FAILED the fonts: {e}; nothing is drawn"));
                emit(&lines);
                wait_for_stop(&core);
                return;
            }
        };
        // GL on this thread, from here to the end of `run`
        let made = if self.gl {
            render::Renderer::new(&fonts).map(|(r, l)| (Box::new(r) as Box<dyn Painter>, l))
        } else {
            Err("not loaded (no-GL route)".to_string())
        };
        let painter: Box<dyn Painter> = match made {
            Ok((p, l)) => {
                lines.extend(l.into_iter().map(|l| format!("home-ui: {l}")));
                p
            }
            Err(e) => {
                lines.push(format!(
                    "home-ui: FAILED gl: {e}: nothing is drawn; keys and playback still work"
                ));
                Box::new(NoGl)
            }
        };
        emit(&lines);
        let mut front = Front::new(&start, painter, fonts, clock::Clock::system());
        drive(&core, &mut *plane, &mut front);
        front.finish(&mut *plane);
        emit(&front.take_lines());
        // the GL objects go here, on this thread, before `run` returns
        drop(front);
    }
}

/// With nothing to show, Home still reads the link until the core stops it.
fn wait_for_stop(core: &Core) {
    while core.next(None) != Some(Next::Stop) {}
}

/// The loop: the link's events, the plane's, a frame when one is due, until the core stops
/// Home.
fn drive(core: &Core, plane: &mut dyn Plane, front: &mut Front) {
    loop {
        while let Some(next) = core.next(Some(Duration::ZERO)) {
            if next == Next::Stop {
                flush(core, front);
                return;
            }
            front.on_next(next, core.now(), plane);
        }
        if let Some(gpu) = plane.gpu() {
            while let Some(e) = gpu.next(Some(Duration::ZERO)) {
                front.on_gpu(e, core.now(), gpu);
            }
        }
        front.tick(core.now(), plane);
        flush(core, front);
        let wait = front.wait(core.now());
        if front.busy() {
            // a frame in flight or due: follow the plane closely
            if let Some(gpu) = plane.gpu() {
                if let Some(e) = gpu.next(Some(wait)) {
                    front.on_gpu(e, core.now(), gpu);
                }
                continue;
            }
        }
        // at rest: wait for the link, the plane looked at again after
        match core.next(Some(wait)) {
            Some(Next::Stop) => {
                flush(core, front);
                return;
            }
            Some(next) => front.on_next(next, core.now(), plane),
            None => {}
        }
    }
}

fn flush(core: &Core, front: &mut Front) {
    for r in front.take_requests() {
        core.ask(r);
    }
    emit(&front.take_lines());
}

#[cfg(test)]
mod tests;
