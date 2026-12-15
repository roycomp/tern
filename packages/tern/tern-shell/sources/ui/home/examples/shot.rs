// SPDX-License-Identifier: MIT
// Copyright (C) 2026-present Tern (https://github.com/roycomp/tern)

//! A frame of Home as a PNG, drawn with this machine's GL (EGL surfaceless): to look at the
//! look without a Pi. Stand-in titles, made up.
//!
//! ```text
//! tools/tern/cargo.sh run -p tern-home-ui --example shot -- [row|bar|power|playing] [out.png]
//! ```
//!
//! By default the Movies tab with the focus on a tile, written to the system's temporary
//! folder as `tern-home-<scene>.png`.

use std::path::PathBuf;
use std::process::ExitCode;

use tern_home_ui::shot::{Shot, png};

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let name = args.first().map_or("row", String::as_str);
    let Some(shot) = Shot::parse(name) else {
        eprintln!("usage: shot [row|bar|power|playing] [out.png]");
        return ExitCode::from(2);
    };
    let out = args
        .get(1)
        .map(PathBuf::from)
        .unwrap_or_else(|| std::env::temp_dir().join(format!("tern-home-{name}.png")));
    let written = png(shot).and_then(|bytes| {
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
