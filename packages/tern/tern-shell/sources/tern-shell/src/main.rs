// SPDX-License-Identifier: MIT
// Copyright (C) 2026-present Tern (https://github.com/roycomp/tern)

//! Tern's program, started by tern-shell.service as the image's default target. It owns the
//! display, input, CEC and audio, as Kodi did (docs/decisions/0008-tern-shell-no-kodi.md).
//! Its stderr goes to the journal.
//!
//! The binary reads its arguments and runs the core's runtime, `tern_host` (core/tern-host,
//! docs/decisions/0011-core-and-ui-apart.md). With no argument it runs the normal mode with
//! the front end it was built with (exactly one, a Cargo feature: `text`, the text UI, by
//! default): the file list on the TV, the keyboard and the TV's remote, the player and its
//! overlay. For milestone 0's tests on the Pi: `tern-shell --play <file>` plays one file with
//! no UI, `tern-shell --probe` prints what the display, decoder and audio paths find.

use std::path::Path;
use std::process::ExitCode;

use tern_host::StopSignals;

/// Declares the front ends the binary can be built with, a Cargo feature each and how it is
/// made, and the rule: a build has exactly one (docs/tern-shell/architecture.md, "The front
/// end"). None, or two, stops the build with a compile error that says so, never with a
/// duplicate definition: `front_end()` is the first one on. A new front end is one more line
/// in the list below, and its feature in Cargo.toml.
macro_rules! front_ends {
    ($($feature:tt => $make:expr),+ $(,)?) => {
        #[cfg(not(any($(feature = $feature),+)))]
        compile_error!(concat!(
            "tern-shell is built with exactly one front end, a Cargo feature, and none is on",
            " (its front ends:",
            $(" `", $feature, "`",)+
            ")"
        ));
        front_ends!(@pairs $($feature)+);
        front_ends!(@make [] $($feature => $make),+);
    };
    // each two of them both on
    (@pairs $first:tt $($rest:tt)*) => {
        $(
            #[cfg(all(feature = $first, feature = $rest))]
            compile_error!(concat!(
                "tern-shell is built with exactly one front end, a Cargo feature: `",
                $first,
                "` and `",
                $rest,
                "` are both on (pass `--no-default-features` with the one to build)"
            ));
        )*
        front_ends!(@pairs $($rest)*);
    };
    (@pairs) => {};
    // the first one on, and none of those before it
    (@make [$($before:tt)*] $feature:tt => $make:expr $(, $more:tt => $more_make:expr)*) => {
        /// The front end the program was built with.
        #[cfg(all(feature = $feature $(, not(feature = $before))*))]
        fn front_end() -> Box<dyn tern_api::ui::Ui> {
            Box::new($make)
        }
        front_ends!(@make [$($before)* $feature] $($more => $more_make),*);
    };
    (@make [$($before:tt)*]) => {};
}

front_ends! {
    "text" => tern_text_ui::TextUi::new(),
    "probe" => tern_probe_ui::ProbeUi::new(),
    "home" => tern_home_ui::HomeUi::new(),
}

const USAGE: &str = "usage: tern-shell [--play <file> [--exercise <seconds>] | --probe]";

fn main() -> ExitCode {
    // first, before any thread starts: threads inherit the blocked mask
    let stop = match StopSignals::block() {
        Ok(stop) => stop,
        Err(err) => {
            eprintln!("tern-shell: can't block the stop signals: {err}");
            return ExitCode::FAILURE;
        }
    };
    eprintln!("tern-shell {} starting", env!("CARGO_PKG_VERSION"));
    let args: Vec<std::ffi::OsString> = std::env::args_os().skip(1).collect();
    match args.first().and_then(|a| a.to_str()) {
        Some("--play") => {
            return match args.get(1) {
                Some(file) if args.len() == 2 => tern_host::play(Path::new(file), None, &stop),
                Some(file) if args.len() == 4 && args[2] == "--exercise" => {
                    match args[3]
                        .to_str()
                        .and_then(|v| v.parse::<u64>().ok())
                        .filter(|&v| v > 0)
                    {
                        Some(every) => tern_host::play(Path::new(file), Some(every), &stop),
                        None => {
                            eprintln!("{USAGE}");
                            ExitCode::FAILURE
                        }
                    }
                }
                _ => {
                    eprintln!("{USAGE}");
                    ExitCode::FAILURE
                }
            };
        }
        Some("--probe") => return tern_host::probe(),
        Some("--help" | "-h") => {
            eprintln!("{USAGE}");
            return ExitCode::SUCCESS;
        }
        Some(other) => {
            eprintln!("tern-shell: unknown argument {other:?}\n{USAGE}");
            return ExitCode::FAILURE;
        }
        None if !args.is_empty() => {
            eprintln!("tern-shell: an argument isn't UTF-8\n{USAGE}");
            return ExitCode::FAILURE;
        }
        None => {}
    }
    tern_host::normal(&stop, front_end())
}
