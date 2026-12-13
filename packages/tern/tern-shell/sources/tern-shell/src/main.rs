// SPDX-License-Identifier: MIT
// Copyright (C) 2026-present Tern (https://github.com/roycomp/tern)

//! Tern's program, started by tern-shell.service as the image's default target. It owns the
//! display, input, CEC and audio, as Kodi did (docs/decisions/0008-tern-shell-no-kodi.md).
//! Its stderr goes to the journal.
//!
//! With no argument it runs the normal mode (shell.rs): the file list on the TV, the
//! keyboard and the TV's remote, the player and its overlay. For milestone 0's tests on the
//! Pi: `tern-shell --play <file>` plays one file with no UI, `tern-shell --probe` prints what
//! the display, decoder and audio paths find (play.rs).
//!
//! Modules: `signals` is the binary's binding module (its only `unsafe`); `shell` the main
//! loop; `screen` the thread that opens the display and draws; `wake` the loop's wake-up
//! pipe; `persist` the settings store's writer thread; `panic_guard` what a panic does to
//! the display.

mod panic_guard;
mod persist;
mod play;
mod screen;
mod shell;
mod signals;
mod wake;

use std::path::Path;
use std::process::ExitCode;
use std::sync::Arc;
use std::time::Duration;

use tern_core::prefs::Prefs;
use tern_core::settings::Settings;
use tern_core::status::PlayerControl;
use tern_core::store;
use tern_display::{Display, HotplugMonitor};
use tern_input::{CecConfig, Input, InputConfig};

const USAGE: &str = "usage: tern-shell [--play <file> [--exercise <seconds>] | --probe]";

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
    let args: Vec<std::ffi::OsString> = std::env::args_os().skip(1).collect();
    match args.first().and_then(|a| a.to_str()) {
        Some("--play") => {
            return match args.get(1) {
                Some(file) if args.len() == 2 => play::play(Path::new(file), None, &stop),
                Some(file) if args.len() == 4 && args[2] == "--exercise" => {
                    match args[3]
                        .to_str()
                        .and_then(|v| v.parse::<u64>().ok())
                        .filter(|&v| v > 0)
                    {
                        Some(every) => play::play(Path::new(file), Some(every), &stop),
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
        Some("--probe") => return play::probe(),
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
    normal(&stop)
}

/// The waits between attempts to open the display while it can't be (no TV, HDMI not up):
/// the program stays up meanwhile, answering CEC, so systemd's start limit (5 starts in
/// 300 s) isn't spent in the first seconds of a boot with the TV off.
const DISPLAY_RETRY: [Duration; 6] = [
    Duration::from_secs(1),
    Duration::from_secs(2),
    Duration::from_secs(3),
    Duration::from_secs(5),
    Duration::from_secs(10),
    Duration::from_secs(30),
];

/// The settings: the environment's (`TERN_*`, test overrides), the image's defaults file and
/// the user's store laid over them (`tern_core::prefs`). Every warning and the result are
/// logged. Returns the settings and the player's settings from them.
fn load_settings() -> (Prefs, Settings) {
    let (base, warnings) = Settings::from_env();
    for w in warnings {
        eprintln!("tern-shell: {w}");
    }
    let (image, warning) = store::load(std::path::Path::new(store::IMAGE_DEFAULTS_PATH));
    if let Some(w) = warning {
        eprintln!("tern-shell: {w}");
    }
    let (user, warning) = store::load(std::path::Path::new(store::STORE_PATH));
    if let Some(w) = warning {
        eprintln!("tern-shell: {w}");
    }
    let (prefs, warnings) = Prefs::new(base, &|name| std::env::var(name).ok(), image, user);
    for w in warnings {
        eprintln!("tern-shell: {w}");
    }
    let settings = prefs.settings();
    eprintln!("tern-shell: settings: {}", prefs.describe());
    eprintln!("tern-shell: player settings: {}", settings.describe());
    (prefs, settings)
}

fn normal(stop: &signals::StopSignals) -> ExitCode {
    let signals = match stop.fd() {
        Ok(fd) => fd,
        Err(e) => {
            eprintln!("tern-shell: no descriptor for the stop signals: {e}");
            return ExitCode::FAILURE;
        }
    };
    panic_guard::install();
    let (prefs, settings) = load_settings();
    let (mut cec, warnings) = CecConfig::from_env();
    for w in warnings {
        eprintln!("tern-shell: {w}");
    }
    if prefs.fixed_by(tern_core::prefs::CEC_DEVICE_TYPE).is_none() {
        let wanted = prefs.cec_device_type();
        match tern_input::DeviceType::parse(&wanted) {
            Some(t) => cec.device_type = t,
            None => eprintln!(
                "tern-shell: CEC device type {wanted:?} unknown; using {}",
                cec.device_type.name()
            ),
        }
    }
    let input = match Input::open(InputConfig {
        cec: Some(cec),
        ..InputConfig::default()
    }) {
        Ok(i) => i,
        Err(e) => {
            eprintln!("tern-shell: no input: {e}");
            return ExitCode::FAILURE;
        }
    };
    let for_display = settings.clone();
    let open: screen::OpenDisplay = Box::new(move || Display::open(&for_display));
    let make: shell::PlayerMaker = Box::new(move |display, events| {
        tern_media::hw_player(display, settings, events)
            .map(|p| Box::new(p) as Box<dyn PlayerControl + Send>)
            .map_err(|e| e.to_string())
    });
    // the TV coming on, going to standby, a new EDID: the display follows it
    let hotplug = match HotplugMonitor::open() {
        Ok(m) => Some(Box::new(m) as Box<dyn shell::HotplugSource>),
        Err(e) => {
            eprintln!(
                "tern-shell: no hot-plug events ({e}): the display keeps the TV it finds at open"
            );
            None
        }
    };
    let cfg = shell::ShellConfig {
        roots: tern_text_ui::media::default_roots(),
        display_retry: DISPLAY_RETRY.to_vec(),
        display_min_gap: Duration::from_secs(1),
        on_display: Some(Box::new(|d: &Arc<Display>| panic_guard::watch(d))),
        list: None,
        hotplug,
        prefs,
        save: Some(Box::new(|text: &str| {
            store::save(std::path::Path::new(store::STORE_PATH), text)
        })),
    };
    match shell::Shell::start(input, open, make, cfg) {
        Ok(shell) => shell.run(&signals),
        Err(e) => {
            eprintln!("tern-shell: can't start the normal mode: {e}");
            ExitCode::FAILURE
        }
    }
}
