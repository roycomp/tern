// SPDX-License-Identifier: MIT
// Copyright (C) 2026-present Tern (https://github.com/roycomp/tern)

//! Tern's program, started by tern-shell.service as the image's default target. It will own
//! the display, input, CEC and audio, as Kodi did (docs/decisions/0008-tern-shell-no-kodi.md).
//! For now it only starts, logs, and waits to be stopped. Its stderr goes to the journal.

mod signals;

use std::process::ExitCode;

fn main() -> ExitCode {
    // first, before any thread starts: threads inherit the blocked mask
    let stop = match signals::StopSignals::block() {
        Ok(stop) => stop,
        Err(err) => {
            eprintln!("tern-shell: can't block the stop signals: {err}");
            return ExitCode::FAILURE;
        }
    };
    eprintln!("tern-shell {} starting", env!("CARGO_PKG_VERSION"));
    match stop.wait() {
        Ok(name) => {
            eprintln!("tern-shell stopping ({name})");
            ExitCode::SUCCESS
        }
        Err(err) => {
            eprintln!("tern-shell: waiting for a stop signal failed: {err}");
            ExitCode::FAILURE
        }
    }
}
