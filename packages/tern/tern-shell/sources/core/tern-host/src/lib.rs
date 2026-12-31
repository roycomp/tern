// SPDX-License-Identifier: MIT
// Copyright (C) 2026-present Tern (https://github.com/roycomp/tern)

//! The core's runtime (docs/decisions/0011-core-and-ui-apart.md): what the binary,
//! `tern-shell`, runs once it has read its arguments. See docs/tern-shell/architecture.md for
//! the crate's owners and its contracts.
//!
//! [`StopSignals::block`] comes first, before any thread starts (threads inherit the blocked
//! mask). Then one of: [`normal`], the normal mode (shell.rs): the file list on the TV, the
//! keyboard and the TV's remote, the player and its overlay; for milestone 0's tests on the
//! Pi, [`play`] (`--play`: one file with no UI) and [`probe`] (`--probe`: what the display,
//! decoder and audio paths find), in play.rs, `media-dev`'s.
//!
//! Modules: `signals` is the crate's binding module (its only `unsafe`); `shell` the main
//! loop; `api` the core's side of the boundary (`tern_api`: the core's types turned into the
//! API's and back); `front` the front end's thread and the core's end of its link; `plane`
//! the UI's plane as the front end gets it (the display's UI surface, lent); `screen` the
//! thread that opens the display, follows the TV and sets the UI mode; `wake` the loop's
//! wake-up pipe; `power` the reboot and the power-off a UI asks for (`systemctl`); `lister`
//! the threads that list folders (`tern_core::browse`) with a deadline; `settings` the
//! settings' keeper (the core holds the settings: a UI asks for changes and is
//! told of them); `persist` the settings store's writer thread; `backup` the weekly backup and
//! its restore in parts; `panic_guard` what a panic does to the display. The front end is the binary's choice (`tern_api::ui::Ui`): this crate
//! depends on none.

mod api;
mod backup;
mod front;
mod helper;
mod host_header;
mod library;
mod lister;
mod netwait;
mod nice;
mod panic_guard;
mod persist;
mod plane;
mod play;
mod power;
mod screen;
mod session;
mod settings;
mod setup;
mod shell;
mod signals;
mod sleep;
mod sources;
mod ssh;
#[cfg(test)]
mod stand_in;
mod subtitles;
mod threads;
mod timezone;
mod wake;
mod wireguard;

use std::process::ExitCode;
use std::sync::Arc;
use std::time::Duration;

use tern_api::ui::Ui;
use tern_core::prefs::Prefs;
use tern_core::settings::Settings;
use tern_core::status::PlayerControl;
use tern_core::store;
use tern_display::{Display, HotplugMonitor};
use tern_input::{CecConfig, Input, InputConfig};

pub use play::{play, probe};
pub use signals::StopSignals;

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
/// the user's store laid over them (`tern_core::prefs`), the image's keys file under the
/// library's keys, and the system's time zones offered (`timezone`). Every warning and the
/// result are logged. Returns the settings and the player's settings from them.
fn load_settings(
    time_zone: &timezone::TimeZone,
    network_wait: &netwait::NetworkWait,
) -> (Prefs, Settings) {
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
    // the library's keys the image was built with (os-dev's build writes them), under the
    // user's: never logged, only whether each is set (`describe`)
    let (keys, warning) = store::load(std::path::Path::new(store::KEYS_PATH));
    if let Some(w) = warning {
        eprintln!("tern-shell: {w}");
    }
    let (prefs, warnings) = Prefs::new(base, &|name| std::env::var(name).ok(), image, user);
    let zones = time_zone.zones();
    if zones.is_empty() {
        eprintln!("tern-shell: no time zones found in {}", timezone::ZONEINFO);
    }
    let mut prefs = prefs
        .with_keys(keys)
        .with_time_zones(zones)
        .with_suspend(sleep::can_suspend(std::path::Path::new("/sys/power")));
    // the time zone shown is the one the box goes by (its service's choice file)
    time_zone.follow_choice(&mut prefs);
    // the network wait shown is the one the box's unit goes by (its marker)
    network_wait.follow_marker(&mut prefs);
    // this version's first start: set up already if the box had settings or sources of its
    // own (docs/decisions/0017-phone-setup-first-boot-and-ssh.md, point 3)
    if prefs.first_start(std::path::Path::new(sources::CONF).exists()) {
        let path = std::path::Path::new(store::STORE_PATH);
        match store::save(path, &prefs.store_text()) {
            Ok(()) => eprintln!(
                "tern-shell: first start of setup.done: the box is {}",
                if prefs.setup_done() {
                    "set up already"
                } else {
                    "new: setup to do"
                }
            ),
            Err(e) => eprintln!(
                "tern-shell: can't keep setup.done in {}: {e}",
                path.display()
            ),
        }
    }
    for w in warnings {
        eprintln!("tern-shell: {w}");
    }
    let settings = prefs.settings();
    eprintln!("tern-shell: settings: {}", prefs.describe());
    eprintln!("tern-shell: player settings: {}", settings.describe());
    (prefs, settings)
}

/// The normal mode (shell.rs) with the front end `ui`, until a stop signal: the settings
/// loaded, the input and the TV's remote opened, the display opened (and retried) on the
/// screen thread, `ui` started on its thread, the main loop run. Success after a stop signal;
/// failure (1) when it can't start or its loop fails; 3 when the UI ended on its own (returned,
/// or panicked in a build that unwinds), 4 when it hung (`front`); 5 when the player left a
/// thread of a file behind, 6 to repair the library's store, for systemd to start the program
/// afresh (`shell`).
pub fn normal(stop: &StopSignals, ui: Box<dyn Ui>) -> ExitCode {
    let signals = match stop.fd() {
        Ok(fd) => fd,
        Err(e) => {
            eprintln!("tern-shell: no descriptor for the stop signals: {e}");
            return ExitCode::FAILURE;
        }
    };
    panic_guard::install();
    let time_zone = timezone::TimeZone::new(timezone::TimeZoneConfig::on_the_box());
    let network_wait = netwait::NetworkWait::on_the_box();
    let (prefs, settings) = load_settings(&time_zone, &network_wait);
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
    // keys are named in the log only under the debug switch: they spell out what is typed
    let (key_names, warning) = InputConfig::key_names_from_env();
    if let Some(w) = warning {
        eprintln!("tern-shell: {w}");
    }
    if key_names {
        eprintln!(
            "tern-shell: {}: keys are named in the log, what is typed on screen too",
            tern_input::TRACE_KEYS
        );
    }
    let input = match Input::open(InputConfig {
        cec: Some(cec),
        key_names,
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
    let roots = tern_core::browse::default_roots();
    let sources_cfg = sources::SourcesConfig::on_the_box();
    let folders = sources_cfg.clone();
    let shares = sources_cfg.clone();
    let cfg = shell::ShellConfig {
        library: Some(library::LibraryConfig::on_the_box(
            roots.clone(),
            Arc::new(move || folders.folders()),
        )),
        roots,
        display_retry: DISPLAY_RETRY.to_vec(),
        display_min_gap: Duration::from_secs(1),
        on_display: Some(Box::new(|d: &Arc<Display>| panic_guard::watch(d))),
        list: None,
        hotplug,
        prefs,
        save: Some(Box::new(|text: &str| {
            store::save(std::path::Path::new(store::STORE_PATH), text)
        })),
        tv: session::TvPolicy::default(),
        front: front::FrontConfig::default(),
        power: Some(power::systemctl()),
        sleep: Some(sleep::SleepConfig::on_the_box(Box::new(move || {
            shares.folders().unwrap_or_default()
        }))),
        backups: Some(backup::BackupsConfig::on_the_box(sources_cfg.clone())),
        time_zone: Some(time_zone),
        network_wait: Some(network_wait),
        sources: Some(sources::SourcesKeeper::new(sources_cfg)),
        online: Some(subtitles::OnlineConfig::on_the_box()),
        setup: Some(setup::SetupConfig::on_the_box()),
        ssh: Some(ssh::SshGate::new(Box::new(ssh::BoxHelper::on_the_box()))),
        wireguard: Some(wireguard::WireGuardGate::new(Box::new(
            wireguard::BoxWireGuard::on_the_box(),
        ))),
    };
    match shell::Shell::start(input, open, make, ui, cfg) {
        Ok(shell) => shell.run(&signals),
        Err(e) => {
            eprintln!("tern-shell: can't start the normal mode: {e}");
            ExitCode::FAILURE
        }
    }
}
