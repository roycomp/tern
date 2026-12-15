// SPDX-License-Identifier: MIT
// Copyright (C) 2026-present Tern (https://github.com/roycomp/tern)

//! A frame of Home as a PNG, drawn with this machine's GL (EGL surfaceless): to look at the
//! look without a Pi. Stand-in titles, made up.
//!
//! ```text
//! tools/tern/cargo.sh run -p tern-home-ui --example shot -- \
//!     [row|bar|power|playing|settings|settings-choice|settings-system] [out.png] [frost percent]
//! ```
//!
//! By default the Movies tab with the focus on a tile, the glass at the setting's default
//! frost, written to the system's temporary folder as `tern-home-<scene>.png`. The settings
//! are the API's fake core's, with a made-up TV connected.

use std::path::PathBuf;
use std::process::ExitCode;

use tern_api::display::Mode;
use tern_api::fake::FakeCore;
use tern_api::settings::Snapshot;
use tern_api::settings::fake::FakeTv;
use tern_home_ui::shot::{Shot, png};

/// The fake core's settings with a made-up TV connected.
fn settings() -> Snapshot {
    let m = |width, height, millihertz| Mode {
        width,
        height,
        millihertz,
    };
    let mut core = FakeCore::new();
    core.connect(FakeTv {
        sink: "Example TV".into(),
        modes: vec![
            m(3840, 2160, 60_000),
            m(3840, 2160, 23_976),
            m(1920, 1080, 60_000),
        ],
        preferred: Some(m(3840, 2160, 60_000)),
        pq: true,
        hlg: true,
        formats: vec!["ac3".into(), "eac3".into(), "truehd".into()],
        channels: 8,
    });
    core.settings()
}

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let name = args.first().map_or("row", String::as_str);
    let Some(shot) = Shot::parse(name) else {
        eprintln!(
            "usage: shot [row|bar|power|playing|settings|settings-choice|settings-system] [out.png] [frost percent]"
        );
        return ExitCode::from(2);
    };
    let frost = match args.get(2).map(|a| a.parse::<u8>()) {
        None => None,
        Some(Ok(p)) if p <= 100 => Some(p),
        Some(_) => {
            eprintln!("shot: the frost is a percent, 0 to 100");
            return ExitCode::from(2);
        }
    };
    let out = args
        .get(1)
        .map(PathBuf::from)
        .unwrap_or_else(|| std::env::temp_dir().join(format!("tern-home-{name}.png")));
    let written = png(shot, frost, settings()).and_then(|bytes| {
        std::fs::write(&out, bytes).map_err(|e| format!("writing the picture: {e}"))
    });
    match written {
        Ok(()) => {
            println!("{}", out.display());
            ExitCode::SUCCESS
        }
        Err(e) => {
            eprintln!("shot: {e}");
            ExitCode::FAILURE
        }
    }
}
