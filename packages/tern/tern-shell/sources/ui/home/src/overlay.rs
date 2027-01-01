// SPDX-License-Identifier: MIT
// Copyright (C) 2026-present Tern (https://github.com/roycomp/tern)

//! The debug overlay (the core's `ui.debug_overlay` switch, "Debug overlay" in Settings ›
//! Interface): a small block of text on plain black at the top left, under the bar, drawn
//! last over Home and over the player, its words made again twice a second (and Home drawn
//! for them: while it shows, Home is never quite still). No glass: a fill and glyphs, one
//! draw call each.
//!
//! What it says: the output (its mode, SDR or HDR) and the UI's buffers; frames shown in the
//! last second against the refresh rate, drawn, late (shown after their target) and flips
//! missed while moving; each frame's time on the CPU and on the GPU (average, 99th
//! percentile, largest over the last second, `crate::stats`) and the GPU's by pass (the
//! ground, the captures, the frame); what the last frame asked of the GPU (draw calls, those
//! laid from the still part's copy (`crate::still`), shapes, glass, captures made, blur
//! passes, sheets made: `crate::paint::FrameStats`);
//! pictures uploaded in it and the textures' memory against their budget; the glass's frost
//! and blur; the box's load (`crate::system`: CPU, GPU, temperature, clock, under-voltage,
//! memory), "n/a" where the kernel gives no figure; the library's scan and matching, as the
//! core's events give them.

use std::fmt::Write as _;
use std::time::Duration;

use tern_api::library::{MatchActivity, MatchCounts, MatchProgress, ScanCounts};
use tern_api::plane::Transfer;
use tern_api::plane::gpu::Output;

use crate::layout::text;
use crate::paint::FrameStats;
use crate::scene::{Kind, Layer, Shape};
use crate::stats::{Spread, Summary};
use crate::system::{GpuUse, System};
use crate::text::{Face, Fonts};

/// How often its words are made again.
pub const EVERY: Duration = Duration::from_millis(500);
/// Where it is (under the bar, at the left), its padding and line height.
const X: f32 = 96.0;
const Y: f32 = 120.0;
const PAD: f32 = 14.0;
const LINE: f32 = 27.0;

/// Everything it shows, gathered by the front at the moment its words are made.
pub struct Facts<'a> {
    pub summary: Summary,
    pub output: Option<Output>,
    /// The UI's buffers' size.
    pub buffers: Option<(u32, u32)>,
    /// The last frame's.
    pub frame: FrameStats,
    pub uploads: u32,
    pub picture_bytes: u64,
    pub picture_budget: u64,
    pub textures: usize,
    pub frost: u8,
    pub blur: bool,
    pub system: Option<&'a System>,
    pub scan: Option<ScanCounts>,
    pub matching: Option<MatchProgress>,
}

fn spread(s: Option<Spread>) -> String {
    s.map_or("n/a".to_string(), |s| {
        format!("avg {:.2} · p99 {:.2} · max {:.2} ms", s.avg, s.p99, s.max)
    })
}

fn pct(v: Option<f32>) -> String {
    v.map_or("n/a".to_string(), |v| format!("{v:.0}%"))
}

fn mb(bytes: u64) -> f64 {
    bytes as f64 / (1024.0 * 1024.0)
}

fn counts(name: &str, c: MatchCounts) -> String {
    format!("{} of {} {name}", c.total.saturating_sub(c.to_do), c.total)
}

/// Its lines, top first.
pub fn lines(f: &Facts) -> Vec<String> {
    let mut out = Vec::new();
    let s = &f.summary;
    let output = f.output.map_or("no output".to_string(), |o| {
        let curve = match o.transfer {
            Transfer::Sdr => "SDR",
            Transfer::Pq => "HDR (PQ)",
            Transfer::Hlg => "HDR (HLG)",
        };
        format!("{} Hz · {curve}", o.mode.text())
    });
    let buffers = f
        .buffers
        .map_or("none".to_string(), |(w, h)| format!("{w}x{h}"));
    out.push(format!("Output {output} · UI buffers {buffers}"));
    let hz = f
        .output
        .map(|o| o.period)
        .filter(|p| !p.is_zero())
        .map_or("n/a".to_string(), |p| {
            format!("{:.2}", 1.0 / p.as_secs_f64())
        });
    out.push(format!(
        "{} fps shown of {hz} Hz · {} drawn · {} late · {} flips missed",
        s.shown, s.drawn, s.late, s.missed
    ));
    out.push(format!("CPU a frame: {}", spread(s.cpu)));
    out.push(format!("GPU a frame: {}", spread(s.gpu)));
    out.push(s.passes.map_or("GPU by pass: n/a".to_string(), |p| {
        format!(
            "GPU by pass: ground {:.2} · captures {:.2} · frame {:.2} ms",
            p.ground, p.captures, p.frame
        )
    }));
    let fr = &f.frame;
    out.push(format!(
        "Last frame: {} draw calls · {} kept still · {} shapes · {} glass · {} captures made \
         · {} blur passes · {} sheets made",
        fr.draw_calls, fr.kept, fr.shapes, fr.glass, fr.captures, fr.blur_passes, fr.sheets
    ));
    out.push(format!(
        "Pictures: {} uploaded · {:.1} of {:.0} MB in {} textures · targets {:.1} MB",
        f.uploads,
        mb(f.picture_bytes),
        mb(f.picture_budget),
        f.textures,
        mb(fr.target_bytes)
    ));
    out.push(format!(
        "Glass: frost {}% · background blur {}",
        f.frost,
        if f.blur { "on" } else { "off" }
    ));
    let sys = f.system;
    let cores = sys
        .and_then(|s| s.cores)
        .map_or(String::new(), |c| format!(" ({c} cores)"));
    out.push(format!(
        "CPU busy: box {} · Tern {}{cores}",
        pct(sys.and_then(|s| s.cpu_box)),
        pct(sys.and_then(|s| s.cpu_ours))
    ));
    let gpu = match sys.map(|s| &s.gpu) {
        Some(GpuUse::Whole(q)) | Some(GpuUse::Ours(q)) if !q.is_empty() => {
            let mut t = String::new();
            for (i, (name, p)) in q.iter().filter(|(_, p)| *p >= 0.5).enumerate() {
                let _ = write!(t, "{}{name} {p:.0}%", if i > 0 { " · " } else { "" });
            }
            if t.is_empty() {
                t.push_str("idle");
            }
            let whose = match sys.map(|s| &s.gpu) {
                Some(GpuUse::Ours(_)) => " (Tern's own)",
                _ => "",
            };
            format!("{t}{whose}")
        }
        Some(GpuUse::Whole(_)) | Some(GpuUse::Ours(_)) | Some(GpuUse::NotOffered) | None => {
            "n/a".to_string()
        }
    };
    out.push(format!("GPU busy: {gpu}"));
    let temp = sys
        .and_then(|s| s.temp_c)
        .map_or("n/a".to_string(), |t| format!("{t:.1} °C"));
    let clock = sys
        .and_then(|s| s.mhz)
        .map_or("n/a".to_string(), |(c, m)| format!("{c} of {m} MHz"));
    let volts = match sys.and_then(|s| s.under_voltage) {
        Some(true) => "yes",
        Some(false) => "no",
        None => "n/a",
    };
    out.push(format!(
        "SoC {temp} · CPU clock {clock} · under-voltage {volts} · throttling n/a"
    ));
    out.push(
        match (
            sys.and_then(|s| s.mem_free_mb),
            sys.and_then(|s| s.mem_total_mb),
        ) {
            (Some(free), Some(total)) => format!("Memory: {free} MB free of {total} MB"),
            _ => "Memory: n/a".to_string(),
        },
    );
    let scan = f.scan.map_or("no scan".to_string(), |c| {
        format!(
            "scanning, {} of {} places, {} folders, {} files",
            c.places_done, c.places, c.folders, c.files
        )
    });
    let matching = f.matching.map_or("matching n/a".to_string(), |m| {
        let what = match m.activity {
            MatchActivity::Running => "matching",
            MatchActivity::Done => "matched",
            MatchActivity::NoKey => "no TMDB key",
            MatchActivity::KeyRefused => "TMDB key refused",
            MatchActivity::Offline { .. } => "TMDB offline",
        };
        format!(
            "{what} {} · {} · {} pictures, {} to fetch",
            counts("films", m.films),
            counts("shows", m.shows),
            m.pictures,
            m.pictures_to_fetch
        )
    });
    out.push(format!("Library: {scan} · {matching}"));
    out
}

/// Its layer: the lines on plain black, as wide as the longest.
pub fn layer(fonts: &Fonts, lines: &[String]) -> Layer {
    let mut l = Layer::new();
    let w = lines
        .iter()
        .map(|s| fonts.measure(Face::Small, s))
        .fold(0.0f32, f32::max);
    let h = lines.len() as f32 * LINE;
    l.shapes.push(
        Shape::new(Kind::Fill, X, Y, w + 2.0 * PAD, h + 2.0 * PAD - 6.0, 0.0)
            .color([0.0, 0.0, 0.0, 1.0]),
    );
    for (i, s) in lines.iter().enumerate() {
        let ink = if i == 0 { 1.0 } else { 0.86 };
        text(
            &mut l,
            fonts,
            Face::Small,
            s,
            X + PAD,
            Y + PAD + 18.0 + i as f32 * LINE,
            [ink, ink, ink, 1.0],
        );
    }
    l
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::paint::Passes;
    use tern_api::display::Mode;

    fn facts(system: Option<&System>) -> Facts<'_> {
        Facts {
            summary: Summary {
                drawn: 58,
                shown: 57,
                late: 1,
                missed: 2,
                cpu: Spread::of(&[1.0, 2.0]),
                gpu: Spread::of(&[6.0, 8.0]),
                passes: Some(Passes {
                    ground: 0.25,
                    captures: 0.0,
                    frame: 6.75,
                }),
            },
            output: Some(Output {
                mode: Mode {
                    width: 1920,
                    height: 1080,
                    millihertz: 60_000,
                },
                period: Duration::from_nanos(16_666_667),
                transfer: Transfer::Pq,
            }),
            buffers: Some((1920, 1080)),
            frame: FrameStats {
                draw_calls: 31,
                shapes: 90,
                glass: 4,
                captures: 0,
                blur_passes: 0,
                sheets: 0,
                kept: 5,
                target_bytes: 20 * 1024 * 1024,
            },
            uploads: 1,
            picture_bytes: 54 * 1024 * 1024,
            picture_budget: 192 * 1024 * 1024,
            textures: 12,
            frost: 30,
            blur: false,
            system,
            scan: None,
            matching: Some(MatchProgress {
                activity: MatchActivity::Running,
                films: MatchCounts {
                    total: 140,
                    matched: 100,
                    unmatched: 20,
                    to_do: 20,
                },
                shows: MatchCounts::default(),
                pictures: 300,
                picture_bytes: 0,
                pictures_to_fetch: 40,
            }),
        }
    }

    #[test]
    fn it_says_the_frames_the_gpu_and_the_output() {
        let l = lines(&facts(None));
        let all = l.join("\n");
        for want in [
            "Output 1920x1080@60",
            "HDR (PQ)",
            "UI buffers 1920x1080",
            "57 fps shown of 60.00 Hz · 58 drawn · 1 late · 2 flips missed",
            "CPU a frame: avg 1.50 · p99 2.00 · max 2.00 ms",
            "GPU by pass: ground 0.25 · captures 0.00 · frame 6.75 ms",
            "31 draw calls · 5 kept still · 90 shapes · 4 glass · 0 captures made · 0 blur passes",
            "1 uploaded · 54.0 of 192 MB in 12 textures · targets 20.0 MB",
            "background blur off",
            "matching 120 of 140 films · 0 of 0 shows · 300 pictures, 40 to fetch",
        ] {
            assert!(all.contains(want), "{want:?} in\n{all}");
        }
        // without the sampler's reading: n/a, never a made-up figure
        for want in [
            "CPU busy: box n/a · Tern n/a",
            "GPU busy: n/a",
            "SoC n/a · CPU clock n/a · under-voltage n/a · throttling n/a",
            "Memory: n/a",
        ] {
            assert!(all.contains(want), "{want:?} in\n{all}");
        }
    }

    #[test]
    fn it_says_the_boxs_load_where_the_kernel_gives_it() {
        let sys = System {
            cpu_box: Some(23.4),
            cpu_ours: Some(11.6),
            cores: Some(4),
            gpu: GpuUse::Whole(vec![
                ("bin".to_string(), 8.2),
                ("render".to_string(), 41.0),
                ("tfu".to_string(), 0.0),
            ]),
            temp_c: Some(52.14),
            mhz: Some((1500, 2400)),
            under_voltage: Some(false),
            mem_free_mb: Some(3100),
            mem_total_mb: Some(3900),
        };
        let all = lines(&facts(Some(&sys))).join("\n");
        for want in [
            "CPU busy: box 23% · Tern 12% (4 cores)",
            "GPU busy: bin 8% · render 41%",
            "SoC 52.1 °C · CPU clock 1500 of 2400 MHz · under-voltage no",
            "Memory: 3100 MB free of 3900 MB",
        ] {
            assert!(all.contains(want), "{want:?} in\n{all}");
        }
    }

    #[test]
    fn it_is_plain_black_with_its_words_and_every_glyph_is_baked() {
        let fonts = Fonts::load().expect("the baked fonts");
        let l = lines(&facts(None));
        let layer = layer(&fonts, &l);
        assert_eq!(layer.shapes.len(), 1);
        let back = layer.shapes[0];
        assert_eq!(back.kind, Kind::Fill);
        assert_eq!(back.color, [0.0, 0.0, 0.0, 1.0]);
        assert_eq!(back.radius, 0.0);
        assert!(back.y >= 104.0, "under the bar");
        // every character drawn (a missing glyph would be left out)
        let chars: usize = l
            .iter()
            .map(|s| s.chars().filter(|c| !c.is_whitespace()).count())
            .sum();
        assert_eq!(layer.glyphs.len(), chars);
        // within the frame at 1080p
        assert!(back.x + back.w <= crate::scene::VIEW_W);
        assert!(back.y + back.h <= crate::scene::VIEW_H);
    }
}
