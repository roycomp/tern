// SPDX-License-Identifier: MIT
// Copyright (C) 2026-present Tern (https://github.com/roycomp/tern)

//! The UI loop without a display: the real input (keyboards through evdev and CEC, as far as
//! this machine has them and lets this user open them), the fake player, and frames drawn
//! into two memory buffers in turn, as the UI plane's would be. Logs every event, request and
//! frame to stderr; keys can also be typed on stdin (a word per line) or scripted.
//!
//! It stands in for the core's runtime (tern-host), which a UI can't reach: it turns the
//! input's events and its own listings into the API's (`tern_api`), as the host does, and
//! carries out the model's requests on the fake player, its own listing and the API's fake
//! settings (the box's, nothing detected; changes last until it stops).
//!
//! ```text
//! tools/tern/cargo.sh run -p tern-text-ui --example ui_demo -- [options]
//!   --seconds N      stop after N seconds (default: run until "q" or the end of stdin)
//!   --script KEYS    keys to press, comma-separated, one every 300 ms (up,down,ok,back,...)
//!   --media DIR      list DIR instead of the three media places (shown as "Videos")
//!   --size WxH       the buffers' size (default 1920x1080)
//!   --png FILE       write the last frame drawn, over a stand-in video, as a PNG
//!   --grab           grab the keyboards (off here: it would take the desktop's keyboard)
//!   --no-cec         don't look for a CEC adapter
//! stdin words: up down left right ok back play pause p (play/pause) stop ff rw
//!   skip+ skip- info menu standby (the TV going to standby) q
//! ```

use std::io::Read;
use std::os::fd::{AsFd, OwnedFd};
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::time::{Duration, Instant};

use tern_api::browse::{
    BrowseEvent, BrowseRequest, Entry, EntryKind, ListError, ListErrorKind, ListId, Listing, Place,
    Root, RootKind,
};
use tern_api::fake::{FakeCore, FakeSessions, FakeSettings};
use tern_api::input::{InputEvent, Key, KeyState};
use tern_api::playback::{Failure, FailureKind, PlaybackEvent};
use tern_api::tv::TvEvent;
use tern_api::{CoreEvent, Request};
use tern_core::browse;
use tern_core::event::Event;
use tern_core::key::Key as InputKey;
use tern_core::key::KeyState as InputKeyState;
use tern_core::status::{PlayerControl, PlayerState};
use tern_input::{CecConfig, Input, InputConfig, monotonic_now, wait_readable};
use tern_text_ui::app::App;
use tern_text_ui::draw::{Renderer, Shadow};
use tern_text_ui::fake::FakePlayer;
use tern_text_ui::snapshot::{Frame, video_backdrop, write_png};
use tern_text_ui::transfer::Transfer;
use tern_text_ui::view::View;

struct Options {
    seconds: Option<f64>,
    script: Vec<InputKey>,
    media: Option<PathBuf>,
    width: u32,
    height: u32,
    png: Option<PathBuf>,
    grab: bool,
    cec: bool,
}

fn word_key(word: &str) -> Option<InputKey> {
    Some(match word {
        "up" | "u" => InputKey::Up,
        "down" | "d" => InputKey::Down,
        "left" | "l" => InputKey::Left,
        "right" | "r" => InputKey::Right,
        "ok" | "o" | "select" | "enter" => InputKey::Select,
        "back" | "b" => InputKey::Back,
        "play" => InputKey::Play,
        "pause" => InputKey::Pause,
        "p" | "playpause" => InputKey::PlayPause,
        "stop" | "s" => InputKey::Stop,
        "ff" | "f" => InputKey::FastForward,
        "rw" | "w" => InputKey::Rewind,
        "skip+" => InputKey::SkipForward,
        "skip-" => InputKey::SkipBackward,
        "info" | "i" => InputKey::Info,
        "menu" | "m" => InputKey::Menu,
        "pgdn" => InputKey::PageDown,
        "pgup" => InputKey::PageUp,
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

/// Lists `dir` for the model, here in the demo's loop: the program's lister (a thread and a
/// deadline each, so a share that doesn't answer holds nothing) is tern-host's. The listing
/// as the host gives it, under the request's id: entries by their names' bytes, at most the
/// core's cap. (One request, one answer: the demo lists in its loop, so nothing waits.)
fn list(id: ListId, dir: &Path) -> CoreEvent {
    let listing = browse::list_dir(dir);
    match &listing {
        Ok(listed) => eprintln!(
            "ui_demo: listed {}: {} entries{}",
            dir.display(),
            listed.entries.len(),
            if listed.truncated {
                ", more not read"
            } else {
                ""
            }
        ),
        Err(err) => eprintln!("ui_demo: can't list {}: {err:?}", dir.display()),
    }
    let listing = match listing {
        Ok(listed) => {
            let entries = listed
                .entries
                .iter()
                .map(|e| {
                    let kind = if e.is_dir {
                        EntryKind::Folder
                    } else {
                        EntryKind::Video
                    };
                    Entry::new(dir, &e.file_name, kind)
                })
                .collect();
            Ok(Listing::new(entries, listed.truncated))
        }
        Err(e) => Err(list_error(e)),
    };
    BrowseEvent::Listed {
        id,
        dir: dir.to_path_buf(),
        listing,
    }
    .into()
}

/// The core's failure in the API's terms (tern-host's `api` does the same for the program).
fn list_error(e: browse::ListError) -> ListError {
    use tern_core::browse::{ListErrorKind as K, Place as P};
    let place = match e.place {
        P::Local => Place::Local,
        P::Shares => Place::Shares,
        P::Share => Place::Share,
        P::InShare => Place::InShare,
    };
    let kind = match e.kind {
        K::NoShares => ListErrorKind::NoShares,
        K::NotFound => ListErrorKind::NotFound,
        K::NotMounted => ListErrorKind::NotMounted,
        K::Unreachable { errno } => ListErrorKind::Unreachable { errno },
        K::Permission { errno } => ListErrorKind::Permission { errno },
        K::NotADirectory => ListErrorKind::NotADirectory,
        K::Other { errno } => ListErrorKind::Other { errno },
        K::TimedOut { after } => ListErrorKind::TimedOut { after },
        K::StillWaiting => ListErrorKind::StillWaiting,
        K::Busy { waiting } => ListErrorKind::Busy { waiting },
        K::NoThread { errno } => ListErrorKind::NoThread { errno },
    };
    ListError { place, kind }
}

/// The input's event in the API's terms (as tern-host's `api`); none for a digit above 9.
fn core_event(e: &Event) -> Option<CoreEvent> {
    Some(match *e {
        Event::Key { key, state } => {
            let state = match state {
                InputKeyState::Pressed => KeyState::Pressed,
                InputKeyState::Repeated => KeyState::Repeated,
                InputKeyState::Released => KeyState::Released,
            };
            InputEvent::key(api_key(key)?, state).into()
        }
        Event::TvStandby => TvEvent::Standby.into(),
        Event::TvOn => TvEvent::On.into(),
        Event::SourceSelected => TvEvent::SourceSelected.into(),
        Event::SourceLost => TvEvent::SourceLost.into(),
    })
}

fn api_key(k: InputKey) -> Option<Key> {
    Some(match k {
        InputKey::Up => Key::Up,
        InputKey::Down => Key::Down,
        InputKey::Left => Key::Left,
        InputKey::Right => Key::Right,
        InputKey::Select => Key::Select,
        InputKey::Back => Key::Back,
        InputKey::Play => Key::Play,
        InputKey::Pause => Key::Pause,
        InputKey::PlayPause => Key::PlayPause,
        InputKey::Stop => Key::Stop,
        InputKey::FastForward => Key::FastForward,
        InputKey::Rewind => Key::Rewind,
        InputKey::SkipForward => Key::SkipForward,
        InputKey::SkipBackward => Key::SkipBackward,
        InputKey::Number(n) => return Key::number(n),
        InputKey::Red => Key::Red,
        InputKey::Green => Key::Green,
        InputKey::Yellow => Key::Yellow,
        InputKey::Blue => Key::Blue,
        InputKey::ChannelUp => Key::ChannelUp,
        InputKey::ChannelDown => Key::ChannelDown,
        InputKey::PageUp => Key::PageUp,
        InputKey::PageDown => Key::PageDown,
        InputKey::Menu => Key::Menu,
        InputKey::Info => Key::Info,
        InputKey::Subtitle => Key::Subtitle,
        InputKey::Audio => Key::Audio,
        InputKey::Exit => Key::Exit,
        InputKey::Power => Key::Power,
    })
}

/// The demo's stand-ins for the core: the fake player, the fake settings and the fake
/// sessions.
struct Core {
    player: FakePlayer,
    settings: FakeSettings,
    sessions: FakeSessions,
}

/// An event to the model, and what it asks carried out as the host would: the player's to
/// the fake player and the sessions, folders listed here, a setting's change to the fake
/// settings, each answer back to the model, in order.
fn deliver(app: &mut App, core: &mut Core, event: CoreEvent, now: Duration) {
    let mut events = std::collections::VecDeque::from([event]);
    while let Some(event) = events.pop_front() {
        let requests = app.handle_event(event, &core.player.status(), now);
        if !requests.is_empty() {
            eprintln!("ui_demo: requests: {requests:?}");
        }
        for r in requests {
            match &r {
                Request::Browse(BrowseRequest::List { id, dir }) => {
                    events.push_back(list(*id, dir))
                }
                Request::Playback(p) => {
                    core.player.request(&r);
                    events.extend(core.sessions.request(p).into_iter().map(CoreEvent::from));
                }
                Request::Settings(s) => events.push_back(core.settings.request(s).into()),
            }
        }
    }
}

/// What the core says when the fake player moved from `before` (the file opened, ended or
/// failed), and the core's policy at the TV's standby (a playing file pauses).
fn player_news(core: &mut Core, before: &PlayerState, event: Option<&Event>) -> Vec<CoreEvent> {
    let now = core.player.status().state;
    let mut said: Vec<PlaybackEvent> = match (before, &now) {
        (PlayerState::Opening, PlayerState::Playing | PlayerState::Paused) => {
            core.sessions.started()
        }
        (PlayerState::Opening, PlayerState::Failed(_)) => core.sessions.failed(Failure {
            kind: FailureKind::VideoUnsupported,
            errno: None,
        }),
        (PlayerState::Playing | PlayerState::Paused, PlayerState::Ended) => {
            core.sessions.finished()
        }
        _ => Vec::new(),
    };
    if let Some(Event::TvStandby) = event {
        let paused = core.sessions.tv_standby();
        if !paused.is_empty() {
            core.player.pause();
        }
        said.extend(paused);
    }
    said.into_iter().map(CoreEvent::from).collect()
}

fn run(o: Options) -> Result<(), String> {
    let started = Instant::now();
    let roots = match &o.media {
        Some(dir) => vec![Root {
            kind: RootKind::Videos,
            path: dir.clone(),
        }],
        None => FakeCore::roots(),
    };
    let mut core = Core {
        player: FakePlayer::new(),
        settings: FakeSettings::new(),
        sessions: FakeSessions::new(),
    };
    let mut app = App::new(roots, core.settings.snapshot());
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
        let before = core.player.status().state;
        core.player.advance(now.saturating_sub(last_tick));
        last_tick = now;
        for news in player_news(&mut core, &before, None) {
            deliver(&mut app, &mut core, news, now);
        }
        let mut events: Vec<Event> = Vec::new();
        while let Some(event) = input.next_event() {
            events.push(event);
        }
        if now >= next_script {
            match script.next() {
                Some(key) => {
                    events.push(Event::Key {
                        key,
                        state: InputKeyState::Pressed,
                    });
                    events.push(Event::Key {
                        key,
                        state: InputKeyState::Released,
                    });
                    next_script = now + script_step;
                }
                None => next_script = Duration::MAX,
            }
        }
        for event in events {
            eprintln!("ui_demo: event: {event}");
            if let Some(e) = core_event(&event) {
                deliver(&mut app, &mut core, e, now);
            }
            let before = core.player.status().state;
            for news in player_news(&mut core, &before, Some(&event)) {
                deliver(&mut app, &mut core, news, now);
            }
        }
        let status = core.player.status();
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
                                    state: InputKeyState::Pressed,
                                },
                                None => {
                                    eprintln!("ui_demo: unknown word {word:?}");
                                    continue;
                                }
                            },
                        };
                        eprintln!("ui_demo: event (stdin): {event}");
                        if let Some(e) = core_event(&event) {
                            deliver(&mut app, &mut core, e, now);
                        }
                        let before = core.player.status().state;
                        for news in player_news(&mut core, &before, Some(&event)) {
                            deliver(&mut app, &mut core, news, now);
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
        core.player.calls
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
