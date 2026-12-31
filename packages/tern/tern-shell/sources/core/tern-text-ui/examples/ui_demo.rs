// SPDX-License-Identifier: MIT
// Copyright (C) 2026-present Tern (https://github.com/roycomp/tern)

//! The text UI as the core runs it, with tern-api's fake core in the core's place: the front
//! end (`TextUi`) on a `ui` thread of its own over the real link (`tern_api::ui::channel`),
//! the fake core (`tern_api::fake::FakeCore`) answering its requests by the core's rules (the
//! sessions with a player model and its clock, the settings, the listings), and a plane in
//! memory whose two buffers are lent in turn, as the display's are. Keys come from stdin (a
//! word per line) or a script. Logs the requests, the keys and the frames to stderr, beside
//! the text UI's own journal lines.
//!
//! It needs nothing of the core's: like every UI's code, the text UI's examples build on
//! tern-api alone (core/tern-core/tests/layering.rs), so this is also how a UI's author tries
//! a front end without a Pi. The real input (keyboards, the TV's remote) and real folders
//! are the core's, and the program's: run `tern-shell` on the box for them.
//!
//! ```text
//! tools/tern/cargo.sh run -p tern-text-ui --example ui_demo -- [options]
//!   --seconds N      stop after N seconds (default: run until "q" or the end of stdin)
//!   --script KEYS    keys to press, comma-separated, one every 300 ms (up,down,ok,back,...)
//!   --size WxH       the plane's size (default 1920x1080, at most 7680x4320)
//!   --png FILE       write the last frame drawn, over a stand-in video, as a PNG
//! stdin words, and the script's: up down left right ok back play pause p (play/pause)
//!   stop ff rw skip+ skip- info menu pgup pgdn, any key's name in the API (`Key::name`:
//!   red, page-down, 7, ...), standby (the TV going to standby), q
//! ```
//!
//! The places are the box's, holding made-up files: the videos a film in 2160p HDR (the
//! fake player's 4K HDR10 film with chapters), a 1080p one, one that fails to open (its name
//! says "fail"), a few dozen clips and a folder of episodes; the shares one share with a film;
//! the USB drives nothing.

use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, SyncSender};
use std::sync::{Arc, Mutex, MutexGuard};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use tern_api::CoreEvent;
use tern_api::Request;
use tern_api::browse::{BrowseRequest, EntryKind, ListError, ListErrorKind, Place, RootKind};
use tern_api::fake::FakeCore;
use tern_api::input::{InputEvent, Key, KeyState};
use tern_api::plane::{Frame, Plane, PlaneError, PlaneEvent, PlaneInfo, Presented, Transfer};
use tern_api::playback::PlaybackRequest;
use tern_api::playback::status::PlayState;
use tern_api::ui::{Link, STOP_WITHIN, Start, Ui, channel};
use tern_text_ui::front::TextUi;
use tern_text_ui::snapshot::{self, video_backdrop, write_png};

/// The largest plane `--size` takes (8K): its two buffers stay a few hundred megabytes.
const MAX_WIDTH: u32 = 7680;
const MAX_HEIGHT: u32 = 4320;

/// A scripted key every this long.
const SCRIPT_STEP: Duration = Duration::from_millis(300);
/// The fake player's clock moves this often while a file opens or plays (the real player
/// tells by its events).
const PLAYER_TICK: Duration = Duration::from_millis(250);

struct Options {
    seconds: Option<f64>,
    script: Vec<Key>,
    width: u32,
    height: u32,
    png: Option<PathBuf>,
}

/// A word typed or scripted: the old short words, else a key's name in the API.
fn word_key(word: &str) -> Option<Key> {
    let name = match word {
        "u" => "up",
        "d" => "down",
        "l" => "left",
        "r" => "right",
        "ok" | "o" | "enter" => "select",
        "b" => "back",
        "p" | "playpause" => "play-pause",
        "s" => "stop",
        "ff" | "f" => "fast-forward",
        "rw" | "w" => "rewind",
        "skip+" => "skip-forward",
        "skip-" => "skip-backward",
        "i" => "info",
        "m" => "menu",
        "pgdn" => "page-down",
        "pgup" => "page-up",
        other => other,
    };
    Key::from_name(name)
}

fn parse_args() -> Result<Options, String> {
    let mut o = Options {
        seconds: None,
        script: Vec::new(),
        width: 1920,
        height: 1080,
        png: None,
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
            "--size" => {
                let v = value("--size")?;
                let (w, h) = v.split_once('x').ok_or("--size: WxH")?;
                o.width = w.parse().map_err(|e| format!("--size: {e}"))?;
                o.height = h.parse().map_err(|e| format!("--size: {e}"))?;
                if o.width == 0 || o.height == 0 || o.width > MAX_WIDTH || o.height > MAX_HEIGHT {
                    return Err(format!(
                        "--size: from 1x1 to {MAX_WIDTH}x{MAX_HEIGHT}, not {}x{}",
                        o.width, o.height
                    ));
                }
            }
            "--png" => o.png = Some(PathBuf::from(value("--png")?)),
            other => {
                return Err(format!(
                    "unknown option {other:?} (see the example's header)"
                ));
            }
        }
    }
    Ok(o)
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

/// What wakes the demo's loop, the core's loop here.
enum News {
    /// The UI asked something (its requests wait on the link).
    Asked,
    /// A line typed on stdin.
    Line(String),
    /// The end of stdin.
    End,
}

/// What a folder of the made-up places holds; none for a folder that isn't there.
fn tree(dir: &Path) -> Option<Vec<(String, EntryKind)>> {
    let video = |name: String| (name, EntryKind::Video);
    let folder = |name: &str| (name.to_string(), EntryKind::Folder);
    Some(match dir.to_str()? {
        "/storage/videos" => {
            let mut entries = vec![
                folder("Episodes"),
                video("Film 2160p HDR.mkv".to_string()),
                video("Film 1080p.mkv".to_string()),
                video("Will fail to open.mkv".to_string()),
            ];
            entries.extend((1..=30).map(|n| video(format!("Clip {n:02}.mp4"))));
            entries
        }
        "/storage/videos/Episodes" => (1..=8).map(|n| video(format!("Episode {n}.mkv"))).collect(),
        "/storage/network" => vec![folder("share")],
        "/storage/network/share" => vec![video("Film 1080p.mkv".to_string())],
        "/var/media" => Vec::new(),
        _ => return None,
    })
}

/// The fake core's answer to a listing just asked for, as the core's lister would give it.
fn list(fake: &mut FakeCore, dir: &Path, shares: &Path) -> Vec<CoreEvent> {
    match tree(dir) {
        Some(entries) => fake.answer(&entries),
        None => fake.fail(ListError {
            place: Place::of(dir, shares),
            kind: ListErrorKind::NotFound,
        }),
    }
}

/// The plane's two buffers, the one shown and the one lent.
struct Buffers {
    pixels: [Vec<u8>; 2],
    /// The buffer shown last, if any.
    front: Option<usize>,
    frames: u32,
}

/// A plane in memory, as big as the display's buffers would be, never busy.
struct MemoryPlane {
    width: u32,
    height: u32,
    buffers: Arc<Mutex<Buffers>>,
    started: Instant,
}

fn lock(buffers: &Mutex<Buffers>) -> MutexGuard<'_, Buffers> {
    buffers.lock().unwrap_or_else(|p| p.into_inner())
}

impl Plane for MemoryPlane {
    fn info(&self) -> Option<PlaneInfo> {
        Some(PlaneInfo {
            width: self.width,
            height: self.height,
            transfer: Transfer::Sdr,
        })
    }

    fn present(
        &mut self,
        draw: &mut dyn FnMut(&mut Frame<'_>) -> bool,
    ) -> Result<Presented, PlaneError> {
        let mut guard = lock(&self.buffers);
        let b = &mut *guard;
        // never the buffer being shown
        let back = b.front.map_or(0, |f| 1 - f);
        let t0 = Instant::now();
        let shown = {
            let Some(mut frame) = Frame::new(
                &mut b.pixels[back],
                self.width,
                self.height,
                self.width * 4,
                Transfer::Sdr,
            ) else {
                return Err(PlaneError::Failed { errno: None });
            };
            draw(&mut frame)
        };
        if shown {
            b.front = Some(back);
            b.frames += 1;
            eprintln!(
                "ui_demo: frame {} into buffer {back} ({:.1} ms)",
                b.frames,
                t0.elapsed().as_secs_f64() * 1e3
            );
        }
        Ok(Presented::new(shown, self.started.elapsed()))
    }

    fn hide(&mut self) -> Result<(), PlaneError> {
        eprintln!("ui_demo: plane hidden");
        Ok(())
    }
}

/// The demo's core: the link's core end, the fake core behind it.
struct Demo {
    link: Link,
    fake: FakeCore,
    shares: PathBuf,
}

impl Demo {
    fn send(&self, events: Vec<CoreEvent>) -> Result<(), String> {
        for e in events {
            self.link
                .send(e)
                .map_err(|_| "the UI stopped reading: its queue is full".to_string())?;
        }
        Ok(())
    }

    fn key(&self, key: Key) -> Result<(), String> {
        eprintln!("ui_demo: key {}", key.name());
        self.send(
            [KeyState::Pressed, KeyState::Released]
                .map(|state| InputEvent::key(key, state).into())
                .to_vec(),
        )
    }

    /// A word typed: a key, the TV's standby (with the core's policy), or the end.
    fn word(&mut self, word: &str) -> Result<bool, String> {
        match word {
            "q" | "quit" => return Ok(false),
            "" => {}
            "standby" => {
                eprintln!("ui_demo: the TV goes to standby");
                let events = self.fake.tv_standby();
                self.send(events)?;
            }
            word => match word_key(word) {
                Some(key) => self.key(key)?,
                None => eprintln!("ui_demo: unknown word {word:?}"),
            },
        }
        Ok(true)
    }

    /// The UI's requests carried out as the core's loop would, in order, each answer sent;
    /// then said done, for the UI's catch-up.
    fn pass(&mut self) -> Result<(), String> {
        for r in self.link.take_requests() {
            eprintln!("ui_demo: request: {r:?}");
            let listing = match &r {
                Request::Browse(BrowseRequest::List { dir, .. }) => Some(dir.clone()),
                Request::Playback(_)
                | Request::Settings(_)
                | Request::Power(_)
                | Request::Library(_)
                | Request::Sources(_)
                | Request::Setup(_)
                | Request::Backup(_)
                | Request::Subtitles(_) => None,
            };
            self.fake.send(r);
            let mut answers = self.fake.take_ready();
            if let Some(dir) = listing {
                answers.extend(list(&mut self.fake, &dir, &self.shares));
            }
            self.send(answers)?;
        }
        // kept by the fake for a test to look at; logged above instead
        self.fake.take_requests();
        self.link.answered();
        Ok(())
    }

    fn playing(&self) -> bool {
        self.fake.progress().is_some_and(|p| match p.state {
            PlayState::Opening | PlayState::Playing => true,
            PlayState::Paused => false,
        })
    }
}

/// Lines typed on stdin, as news; the end of stdin too. The thread ends there; one still
/// reading when the demo stops is left to end with the process.
fn read_stdin(news: SyncSender<News>) -> std::io::Result<()> {
    thread::Builder::new()
        .name("stdin".into())
        .spawn(move || {
            for line in std::io::stdin().lines() {
                let Ok(line) = line else { break };
                if news.send(News::Line(line.trim().to_string())).is_err() {
                    return;
                }
            }
            let _ = news.send(News::End);
        })
        .map(drop)
}

fn run(o: Options) -> Result<(), String> {
    let started = Instant::now();
    let (news_tx, news) = mpsc::sync_channel::<News>(64);
    let asked = news_tx.clone();
    let (link, core) = channel(
        Arc::new(move || started.elapsed()),
        Arc::new(move || {
            // one waiting is enough to wake the loop
            let _ = asked.try_send(News::Asked);
        }),
        Some(PathBuf::from("/storage/network")),
    );
    let fake = FakeCore::new();
    let roots = FakeCore::roots();
    let shares = roots
        .iter()
        .find(|r| r.kind == RootKind::Shares)
        .map_or_else(|| PathBuf::from("/storage/network"), |r| r.path.clone());
    let start = Start {
        roots,
        settings: fake.settings(),
    };
    let size = o.width as usize * 4 * o.height as usize;
    let buffers = Arc::new(Mutex::new(Buffers {
        pixels: [vec![0u8; size], vec![0u8; size]],
        front: None,
        frames: 0,
    }));
    let plane = MemoryPlane {
        width: o.width,
        height: o.height,
        buffers: buffers.clone(),
        started,
    };
    let mut demo = Demo { link, fake, shares };
    let ui: JoinHandle<()> = thread::Builder::new()
        .name("ui".into())
        .spawn(move || Box::new(TextUi::new()).run(start, core, Box::new(plane)))
        .map_err(|e| format!("can't start the UI's thread: {e}"))?;
    demo.link
        .plane(PlaneEvent::Ready)
        .map_err(|_| "the UI's queue is full".to_string())?;
    read_stdin(news_tx).map_err(|e| format!("can't read stdin: {e}"))?;
    eprintln!("ui_demo: type keys on stdin (up, down, ok, back, p, ff, rw, stop, standby, q)");

    let result = drive(&mut demo, &news, &o, started, &ui);
    // the core's stop: the current session ends (stopped), then the UI is told to stop
    if let Some(session) = demo.fake.session() {
        demo.fake.send(PlaybackRequest::Stop { session }.into());
        let ended = demo.fake.take_ready();
        demo.send(ended).ok();
    }
    demo.link.stop();
    let end = Instant::now() + STOP_WITHIN;
    while !ui.is_finished() && Instant::now() < end {
        thread::sleep(Duration::from_millis(10));
    }
    if !ui.is_finished() {
        return Err(format!(
            "the UI didn't stop within {} s",
            STOP_WITHIN.as_secs()
        ));
    }
    if ui.join().is_err() {
        return Err("the UI's thread panicked".to_string());
    }
    result?;

    let b = lock(&buffers);
    eprintln!(
        "ui_demo: {} frames drawn in {:.1} s",
        b.frames,
        started.elapsed().as_secs_f64(),
    );
    if let (Some(path), Some(f)) = (&o.png, b.front) {
        let frame = snapshot::Frame {
            px: &b.pixels[f],
            width: o.width,
            height: o.height,
            stride: o.width as usize * 4,
        };
        let rgb = frame.composite(video_backdrop(o.width, o.height));
        write_png(path, &rgb, o.width, o.height).map_err(|e| format!("{}: {e}", path.display()))?;
        eprintln!("ui_demo: last frame written to {}", path.display());
    }
    Ok(())
}

/// The demo's loop, the core's: the player's clock, the script's keys, the lines typed and
/// the UI's requests, until the time is up, "q", the end of stdin (with no time or script
/// given) or the UI's own end.
fn drive(
    demo: &mut Demo,
    news: &Receiver<News>,
    o: &Options,
    started: Instant,
    ui: &JoinHandle<()>,
) -> Result<(), String> {
    let end = o.seconds.map(|s| Duration::from_secs_f64(s.max(0.0)));
    let mut script = o.script.iter().copied();
    let mut next_key = Some(SCRIPT_STEP);
    let mut last = started.elapsed();
    loop {
        let now = started.elapsed();
        let events = demo.fake.advance(now.saturating_sub(last));
        last = now;
        demo.send(events)?;
        if next_key.is_some_and(|at| now >= at) {
            match script.next() {
                Some(key) => {
                    demo.key(key)?;
                    next_key = Some(now + SCRIPT_STEP);
                }
                None => next_key = None,
            }
        }
        demo.pass()?;
        if end.is_some_and(|e| now >= e) {
            return Ok(());
        }
        if ui.is_finished() {
            return Err("the UI ended on its own".to_string());
        }
        let wait = [next_key, end, demo.playing().then_some(now + PLAYER_TICK)]
            .into_iter()
            .flatten()
            .min()
            .map_or(Duration::from_secs(1), |at| at.saturating_sub(now));
        match news.recv_timeout(wait) {
            Ok(News::Asked) | Err(RecvTimeoutError::Timeout) => {}
            Ok(News::Line(line)) => {
                if !demo.word(&line)? {
                    return Ok(());
                }
            }
            Ok(News::End) => {
                if o.seconds.is_none() && o.script.is_empty() {
                    eprintln!("ui_demo: end of stdin");
                    return Ok(());
                }
            }
            Err(RecvTimeoutError::Disconnected) => return Ok(()),
        }
    }
}
