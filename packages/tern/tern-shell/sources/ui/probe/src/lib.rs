// SPDX-License-Identifier: MIT
// Copyright (C) 2026-present Tern (https://github.com/roycomp/tern)

//! tern-probe-ui: the GPU path's measuring front end (ADR-0012, point 6, phase 2b). Run by
//! the core like any front end, on the `ui` thread, it takes the GPU plane and the video tap
//! (`tern_api::plane::gpu`, `tern_api::plane::tap`), draws glass panels at the display's rate,
//! plays about 20 s of a file it finds itself, measures what only the box can show and writes
//! it to the journal as `gpu-probe:` lines; then it gives everything back and returns from
//! `run` before the core's stop. A probe, not the real UI: no screen, no key, no word for a
//! user.
//!
//! The parts: `probe` (the course, as decisions), `walk` (finding a file), `paint` (what is
//! asked of the GPU), `gles` (the GL painter, the only GL user besides the bindings),
//! `shaders` (its own GLSL); and the GPU spike's (`ui/tern-gpu-spike`), included by path so the
//! two share one copy: `sys` (the bindings, the only `unsafe`), `scene` and `blur` (the
//! panels, the blur chains, as data), `glass` (the spike's shaders), `procinfo` (memory).
//! Its manifest depends on `tern-api` alone (ui/README.md).

#![deny(unsafe_code)]

// the spike's own modules, shared by path; the probe uses part of each
#[allow(dead_code)]
#[path = "../../tern-gpu-spike/src/blur.rs"]
mod blur;
#[allow(dead_code)]
#[path = "../../tern-gpu-spike/src/shaders.rs"]
mod glass;
mod gles;
mod paint;
mod probe;
#[allow(dead_code)]
#[path = "../../tern-gpu-spike/src/procinfo.rs"]
mod procinfo;
mod report;
#[allow(dead_code)]
#[path = "../../tern-gpu-spike/src/scene.rs"]
mod scene;
mod shaders;
#[allow(unsafe_code, dead_code)]
mod sys;
mod walk;

use std::path::PathBuf;
use std::time::Duration;

use tern_api::plane::Plane;
use tern_api::plane::gpu::GpuPlane;
use tern_api::ui::{Core, Next, Start, Ui};

use paint::{NoGl, Painter};
use probe::Probe;

pub use probe::FILE_VAR;

/// How long the loop waits for the plane's next event between its passes: short, so the
/// link's events are read promptly and the frames follow the flips.
const WAIT: Duration = Duration::from_millis(4);

/// The probe front end.
#[derive(Debug)]
pub struct ProbeUi {
    /// Whether to load GL (off in the tests on the build machine, as the spike's no-display
    /// route: the probe then draws nothing and measures the rest).
    gl: bool,
}

impl ProbeUi {
    pub fn new() -> ProbeUi {
        ProbeUi { gl: true }
    }

    #[cfg(test)]
    fn without_gl() -> ProbeUi {
        ProbeUi { gl: false }
    }
}

impl Default for ProbeUi {
    fn default() -> ProbeUi {
        ProbeUi::new()
    }
}

impl Ui for ProbeUi {
    fn name(&self) -> &'static str {
        "probe"
    }

    fn run(self: Box<Self>, start: Start, core: Core, mut plane: Box<dyn Plane>) {
        // GL on this thread, from here to the end of `run`
        let made = if self.gl {
            gles::Gles::new()
        } else {
            Err("not loaded (no-GL route)".to_string())
        };
        let (painter, mut lines): (Box<dyn Painter>, Vec<String>) = match made {
            Ok((g, lines)) => (Box::new(g), lines),
            Err(e) => (
                Box::new(NoGl),
                vec![format!(
                    "FAILED gl: {e}: nothing is drawn; playback and the tap are still measured"
                )],
            ),
        };
        let file = std::env::var_os(FILE_VAR)
            .filter(|v| !v.is_empty())
            .map(PathBuf::from);
        let mut probe = Probe::new(painter, &start.roots, file, core.now());
        lines.insert(0, "start: the GPU path's probe (phase 2b)".to_string());
        for l in &lines {
            probe.say(l);
        }
        let stopped = match plane.gpu() {
            Some(gpu) => drive(&core, gpu, &mut probe),
            None => {
                probe.say("FAILED plane: the core offers no GPU path");
                report::emit(&probe.take_lines());
                false
            }
        };
        let hidden = plane.hide();
        if !stopped {
            probe.say(&format!(
                "end: the plane taken off ({}); returning before the core's stop, for the \
                 host to follow with the text UI",
                if hidden.is_ok() { "ok" } else { "refused" }
            ));
        }
        report::emit(&probe.take_lines());
    }
}

/// The loop: the link's events, the plane's, a frame when one is due, until the probe is
/// done (false) or the core stops it (true).
fn drive(core: &Core, gpu: &mut dyn GpuPlane, probe: &mut Probe) -> bool {
    loop {
        while let Some(next) = core.next(Some(Duration::ZERO)) {
            if next == Next::Stop {
                probe.finish(core.now(), gpu);
                flush(core, probe);
                return true;
            }
            probe.on_next(next, core.now(), gpu);
        }
        while let Some(e) = gpu.next(Some(Duration::ZERO)) {
            probe.on_gpu(e, core.now(), gpu);
        }
        probe.tick(core.now(), gpu);
        flush(core, probe);
        if probe.done() {
            probe.finish(core.now(), gpu);
            flush(core, probe);
            return false;
        }
        if let Some(e) = gpu.next(Some(WAIT)) {
            probe.on_gpu(e, core.now(), gpu);
        }
    }
}

fn flush(core: &Core, probe: &mut Probe) {
    for r in probe.take_requests() {
        core.ask(r);
    }
    report::emit(&probe.take_lines());
}

#[cfg(test)]
mod tests {
    use super::*;

    use std::sync::Arc;

    use tern_api::fake::{FakeCore, FakeDisplay};
    use tern_api::plane::Transfer;
    use tern_api::plane::fake::output;
    use tern_api::ui::channel;

    /// The front end as the core runs it: on its own thread, with a link and the fake
    /// display's plane, no GL on the build machine (the painter that draws nothing), stopped
    /// by the core; it returns in time and leaves the tap off.
    #[test]
    fn it_runs_as_a_front_end_and_stops_when_told() {
        let display = FakeDisplay::new(output(
            tern_api::display::Mode {
                width: 1920,
                height: 1080,
                millihertz: 60_000,
            },
            Transfer::Sdr,
        ));
        let clock_display = display.clone();
        let clock: tern_api::ui::Clock = Arc::new(move || clock_display.now());
        let (link, core) = channel(clock, Arc::new(|| {}), None);
        let start = Start {
            roots: FakeCore::roots(),
            settings: FakeCore::new().settings(),
        };
        let ui: Box<dyn Ui> = Box::new(ProbeUi::without_gl());
        assert_eq!(ui.name(), "probe");
        let plane = Box::new(display.plane());
        let t = std::thread::spawn(move || ui.run(start, core, plane));
        link.plane(tern_api::plane::PlaneEvent::Ready)
            .expect("the queue has room");
        // the probe lends and turns the tap on before anything plays
        let deadline = std::time::Instant::now() + Duration::from_secs(5);
        while !display.tap_on() && std::time::Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(5));
        }
        assert!(display.tap_on(), "the tap is on once a set is lent");
        // a listing is asked for (no answer: the walk waits)
        let deadline = std::time::Instant::now() + Duration::from_secs(5);
        let mut asked = Vec::new();
        while asked.is_empty() && std::time::Instant::now() < deadline {
            asked = link.take_requests();
            std::thread::sleep(Duration::from_millis(5));
        }
        assert!(matches!(asked.first(), Some(tern_api::Request::Browse(_))));
        link.stop();
        let started = std::time::Instant::now();
        t.join().expect("the probe's thread ends");
        assert!(started.elapsed() < tern_api::ui::STOP_WITHIN);
        assert!(!display.tap_on(), "the tap is off at the end");
    }
}
