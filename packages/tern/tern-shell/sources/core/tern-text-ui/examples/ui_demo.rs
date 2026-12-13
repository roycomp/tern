// SPDX-License-Identifier: MIT
// Copyright (C) 2026-present Tern (https://github.com/roycomp/tern)

//! The UI loop without a display: the real input (keyboards through evdev and CEC, as far as
//! this machine has them and lets this user open them), the fake player, and frames drawn
//! into two memory buffers in turn, as the UI plane's would be. Logs every event, command and
//! frame to stderr; keys can also be typed on stdin (a word per line) or scripted.
//!
//! ```text
//! tools/tern/cargo.sh run -p tern-text-ui --example ui_demo -- [options]
//!   --seconds N      stop after N seconds (default: run until "q" or the end of stdin)
//!   --script KEYS    keys to press, comma-separated, one every 300 ms (up,down,ok,back,...)
//!   --media DIR      list DIR instead of the three media places
//!   --size WxH       the buffers' size (default 1920x1080)
//!   --png FILE       write the last frame drawn, over a stand-in video, as a PNG
//!   --grab           grab the keyboards (off here: it would take the desktop's keyboard)
//!   --no-cec         don't look for a CEC adapter
//! stdin words: up down left right ok back play pause p (play/pause) stop ff rw
//!   skip+ skip- info menu standby (the TV going to standby) q
//! ```

use std::io::Read;
use std::os::fd::{AsFd, OwnedFd};
use std::path::PathBuf;
use std::process::ExitCode;
use std::sync::Arc;
use std::time::{Duration, Instant};

use tern_core::event::Event;
use tern_core::key::{Key, KeyState};
use tern_core::status::PlayerControl;
use tern_input::{CecConfig, Input, InputConfig, monotonic_now, wait_readable};
use tern_text_ui::app::App;
use tern_text_ui::draw::{Renderer, Shadow};
use tern_text_ui::fake::FakePlayer;
use tern_text_ui::media::{Lister, Root, default_roots};
use tern_text_ui::snapshot::{Frame, video_backdrop, write_png};
use tern_text_ui::transfer::Transfer;
use tern_text_ui::view::View;

struct Options {
    seconds: Option<f64>,
    script: Vec<Key>,
    media: Option<PathBuf>,
    width: u32,
    height: u32,
    png: Option<PathBuf>,
    grab: bool,
    cec: bool,
}

fn word_key(word: &str) -> Option<Key> {
    Some(match word {
        "up" | "u" => Key::Up,
        "down" | "d" => Key::Down,
        "left" | "l" => Key::Left,
        "right" | "r" => Key::Right,
        "ok" | "o" | "select" | "enter" => Key::Select,
        "back" | "b" => Key::Back,
        "play" => Key::Play,
        "pause" => Key::Pause,
        "p" | "playpause" => Key::PlayPause,
        "stop" | "s" => Key::Stop,
        "ff" | "f" => Key::FastForward,
        "rw" | "w" => Key::Rewind,
        "skip+" => Key::SkipForward,
        "skip-" => Key::SkipBackward,
        "info" | "i" => Key::Info,
        "menu" | "m" => Key::Menu,
        "pgdn" => Key::PageDown,
        "pgup" => Key::PageUp,
        _ => return None,
    })
}

fn parse_args() -> Result<Options, String> {
    let mut o = Options {
        seconds: None,
        script: Vec::new(),
        media: None,
        width: 1920,
        height: 1080,
        png: None,
        grab: false,
        cec: true,
    };
    let mut args = std::env::args().skip(1);
    while let Some(arg) = args.next() {
        let mut value = |name: &str| args.next().ok_or(format!("{name} needs a value"));
        match arg.as_str() {
            "--seconds" => {
                o.seconds = Some(
                    value("--seconds")?
                        .parse()
                        .map_err(|e| format!("--seconds: {e}"))?,
                )
            }
            "--script" => {
                for word in value("--script")?.split(',').filter(|w| !w.is_empty()) {
                    o.script.push(
                        word_key(word.trim()).ok_or(format!("--script: unknown key {word:?}"))?,
                    );
                }
            }
            "--media" => o.media = Some(PathBuf::from(value("--media")?)),
            "--size" => {
                let v = value("--size")?;
                let (w, h) = v.split_once('x').ok_or("--size: WxH")?;
                o.width = w.parse().map_err(|e| format!("--size: {e}"))?;
                o.height = h.parse().map_err(|e| format!("--size: {e}"))?;
            }
            "--png" => o.png = Some(PathBuf::from(value("--png")?)),
            "--grab" => o.grab = true,
            "--no-cec" => o.cec = false,
            other => {
                return Err(format!(
                    "unknown option {other:?} (see the example's header)"
                ));
            }
        }
    }
    Ok(o)
}

/// Lines typed on stdin, read without blocking the loop.
struct Stdin {
    file: Option<std::fs::File>,
    pending: Vec<u8>,
}

impl Stdin {
    fn open() -> Stdin {
        let file = std::io::stdin()
            .as_fd()
            .try_clone_to_owned()
            .ok()
            .map(std::fs::File::from);
        Stdin {
            file,
            pending: Vec::new(),
        }
    }

    fn fd(&self) -> Option<&std::fs::File> {
        self.file.as_ref()
    }

    /// Reads what is there (called when poll says so); None at the end of stdin.
    fn read_lines(&mut self) -> Option<Vec<String>> {
        let file = self.file.as_mut()?;
        let mut buf = [0u8; 256];
        match file.read(&mut buf) {
            Ok(0) | Err(_) => {
                self.file = None;
                return None;
            }
            Ok(n) => self.pending.extend_from_slice(&buf[..n]),
        }
        let mut lines = Vec::new();
        while let Some(i) = self.pending.iter().position(|&b| b == b'\n') {
            let line: Vec<u8> = self.pending.drain(..=i).collect();
            lines.push(String::from_utf8_lossy(&line).trim().to_string());
        }
        Some(lines)
    }
}

fn main() -> ExitCode {
    let options = match parse_args() {
        Ok(o) => o,
        Err(err) => {
            eprintln!("ui_demo: {err}");
            return ExitCode::FAILURE;
        }
    };
    match run(options) {
        Ok(()) => ExitCode::SUCCESS,
        Err(err) => {
            eprintln!("ui_demo: {err}");
            ExitCode::FAILURE
        }
    }
}

fn run(o: Options) -> Result<(), String> {
    let started = Instant::now();
    let roots = match &o.media {
        Some(dir) => vec![Root {
            label: "Media".into(),
            path: dir.clone(),
        }],
        None => default_roots(),
    };
    let mut app = App::new(roots);
    let mut player = FakePlayer::new();
    // the demo looks at the lister every pass while one runs, so it needs no wake-up
    let mut lister = Lister::new(Arc::new(|| {}));
    let (cec, warnings) = if o.cec {
        CecConfig::from_env()
    } else {
        (CecConfig::default(), Vec::new())
    };
    for w in warnings {
        eprintln!("ui_demo: {w}");
    }
    let config = InputConfig {
        keyboards: true,
        grab: o.grab,
        cec: o.cec.then_some(cec),
        ..InputConfig::default()
    };
    let mut input = Input::open(config).map_err(|e| format!("input: {e}"))?;
    eprintln!("ui_demo: keyboards in use: {:?}", input.keyboards());
    let mut stdin = Stdin::open();
    eprintln!("ui_demo: type keys on stdin (up, down, ok, back, p, ff, rw, stop, standby, q)");

    // two buffers, as the plane's: one shown, one drawn into
    let stride = o.width as usize * 4;
    let mut buffers = [
        vec![0u8; stride * o.height as usize],
        vec![0u8; stride * o.height as usize],
    ];
    let mut front: Option<usize> = None;
    let mut shadow = Shadow::new(o.width, o.height);
    let mut renderer = Renderer::new();
    let transfer = Transfer::Sdr;
    let mut frames = 0u32;

    let mut script = o.script.clone().into_iter();
    let script_step = Duration::from_millis(300);
    let mut next_script = monotonic_now() + script_step;
    let end = o
        .seconds
        .map(|s| monotonic_now() + Duration::from_secs_f64(s.max(0.0)));
    let mut last_tick = monotonic_now();
    let mut quit = false;

    while !quit {
        let now = monotonic_now();
        player.advance(now.saturating_sub(last_tick));
        last_tick = now;
        let mut events: Vec<Event> = Vec::new();
        while let Some(event) = input.next_event() {
            events.push(event);
        }
        if now >= next_script {
            match script.next() {
                Some(key) => {
                    events.push(Event::Key {
                        key,
                        state: KeyState::Pressed,
                    });
                    events.push(Event::Key {
                        key,
                        state: KeyState::Released,
                    });
                    next_script = now + script_step;
                }
                None => next_script = Duration::MAX,
            }
        }
        for event in events {
            eprintln!("ui_demo: event: {event}");
            let commands = app.handle_event(&event, &player.status(), now);
            if !commands.is_empty() {
                eprintln!("ui_demo: commands: {commands:?}");
            }
            for dir in tern_text_ui::apply(commands, &mut player) {
                lister.request(&dir, now);
            }
        }
        for (dir, listing) in lister.poll(now) {
            match &listing {
                Ok(entries) => eprintln!(
                    "ui_demo: listed {}: {} entries",
                    dir.display(),
                    entries.len()
                ),
                Err(err) => eprintln!("ui_demo: can't list {}: {err}", dir.display()),
            }
            app.listed(&dir, listing);
        }
        let status = player.status();
        app.update(&status, now);
        input.set_player_state(&status.state);

        let view = View::build(&app, &status, now);
        if renderer.needs_frame(&view, transfer, o.width, o.height) {
            // never the buffer being shown
            let back = front.map_or(0, |f| 1 - f);
            let t0 = Instant::now();
            let mut canvas = shadow
                .canvas(transfer)
                .map_err(|e| format!("canvas: {e}"))?;
            renderer.draw(&view, &mut canvas, transfer);
            shadow
                .copy_to(&mut buffers[back], stride)
                .map_err(|e| format!("copy: {e}"))?;
            front = Some(back);
            frames += 1;
            let what = match &view {
                View::Files(f) => format!("file list \"{}\"", f.title),
                View::Playback(Some(o)) => format!("overlay {} {}", o.state, o.position),
                View::Playback(None) => "playback, overlay hidden".to_string(),
                View::Settings(v) => format!("settings \"{}\"", v.title),
            };
            eprintln!(
                "ui_demo: frame {frames} into buffer {back}: {what} ({:.1} ms)",
                t0.elapsed().as_secs_f64() * 1e3
            );
        }

        // sleep until something is due or input arrives
        let mut deadline = app.next_deadline(&status, now);
        let mut consider =
            |t: Duration| deadline = Some(deadline.map_or(t, |d: Duration| d.min(t)));
        if next_script != Duration::MAX {
            consider(next_script);
        }
        if let Some(end) = end {
            consider(end);
        }
        if matches!(
            status.state,
            tern_core::status::PlayerState::Opening | tern_core::status::PlayerState::Playing
        ) {
            // the fake player's clock: a real one tells by an event
            consider(now + Duration::from_millis(250));
        }
        if lister.in_progress() > 0 {
            consider(now + Duration::from_millis(50));
        }
        let timeout = deadline.map(|d| d.saturating_sub(monotonic_now()));
        let input_fd = input.as_fd();
        let stdin_fd: Option<OwnedFd> =
            stdin.fd().and_then(|f| f.as_fd().try_clone_to_owned().ok());
        let mut fds = vec![input_fd];
        if let Some(fd) = &stdin_fd {
            fds.push(fd.as_fd());
        }
        let ready = wait_readable(&fds, timeout).map_err(|e| format!("poll: {e}"))?;
        drop(fds);
        if ready.get(1).copied().unwrap_or(false) {
            match stdin.read_lines() {
                None => {
                    if o.seconds.is_none() && o.script.is_empty() {
                        eprintln!("ui_demo: end of stdin");
                        quit = true;
                    }
                }
                Some(lines) => {
                    for line in lines {
                        let now = monotonic_now();
                        let event = match line.as_str() {
                            "q" | "quit" => {
                                quit = true;
                                continue;
                            }
                            "standby" => Event::TvStandby,
                            "" => continue,
                            word => match word_key(word) {
                                Some(key) => Event::Key {
                                    key,
                                    state: KeyState::Pressed,
                                },
                                None => {
                                    eprintln!("ui_demo: unknown word {word:?}");
                                    continue;
                                }
                            },
                        };
                        eprintln!("ui_demo: event (stdin): {event}");
                        let commands = app.handle_event(&event, &player.status(), now);
                        if !commands.is_empty() {
                            eprintln!("ui_demo: commands: {commands:?}");
                        }
                        for dir in tern_text_ui::apply(commands, &mut player) {
                            lister.request(&dir, now);
                        }
                    }
                }
            }
        }
        if end.is_some_and(|e| monotonic_now() >= e) {
            quit = true;
        }
    }

    eprintln!(
        "ui_demo: {frames} frames drawn in {:.1} s; player calls: {:?}",
        started.elapsed().as_secs_f64(),
        player.calls
    );
    if let (Some(path), Some(f)) = (&o.png, front) {
        let frame = Frame {
            px: &buffers[f],
            width: o.width,
            height: o.height,
            stride,
        };
        let rgb = frame.composite(video_backdrop(o.width, o.height));
        write_png(path, &rgb, o.width, o.height).map_err(|e| format!("{}: {e}", path.display()))?;
        eprintln!("ui_demo: last frame written to {}", path.display());
    }
    Ok(())
}
