// SPDX-License-Identifier: MIT
// Copyright (C) 2026-present Tern (https://github.com/roycomp/tern)

//! What a frame shows, as plain data: built from the model (and what the core told it of the
//! session's file), compared
//! with the last frame's, and drawn only when it differs. Times are shown to the second, so a
//! playing overlay is redrawn once a second and a still screen not at all.

use std::time::Duration;

use tern_api::browse::EntryKind;
use tern_api::playback::status::{Counters, Monotonic, PlayState, Progress};

use crate::app::{App, BUTTONS, Button, Loading, ROWS_VISIBLE, SETTINGS_LABEL, Screen};
use crate::format;
use crate::media;
use crate::settings::{self, Catalogue, SETTINGS_ROWS, Style};

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum View {
    Files(FilesView),
    /// The video and, when shown, the overlay over it.
    Playback(Option<Overlay>),
    Settings(SettingsView),
}

/// The settings screen: a list of sections, categories, settings or options.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SettingsView {
    /// "Settings › System › Display".
    pub title: String,
    /// The rows shown (at most [`SETTINGS_ROWS`]).
    pub rows: Vec<SettingsRow>,
    /// (first row shown, rows in all), when the list is longer than the screen.
    pub scroll: Option<(usize, usize)>,
    /// Shown instead of rows (nothing detected yet).
    pub notice: Option<String>,
    /// The focused row's line: why it can't be changed, or when a change applies.
    pub note: String,
    pub hint: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SettingsRow {
    pub label: String,
    pub value: String,
    pub style: Style,
    pub indent: bool,
    pub focused: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FilesView {
    /// Where the list is: "Tern", or the place and the folders below it.
    pub title: String,
    pub rows: Vec<Row>,
    /// (first row shown, rows in all), when the list is longer than the screen.
    pub scroll: Option<(usize, usize)>,
    /// Shown instead of rows: loading, empty, or why the folder can't be read.
    pub notice: Option<String>,
    /// A message over the list (playback that failed).
    pub message: Option<String>,
    pub hint: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Row {
    pub label: String,
    /// On the right: "Folder", the file type, or the place's path.
    pub detail: String,
    pub focused: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Overlay {
    pub title: String,
    pub state: String,
    /// "Chapter 3/12 · Title", when the file has chapters to move between.
    pub chapter: Option<String>,
    pub position: String,
    pub duration: String,
    /// How far, in thousandths, when the duration is known.
    pub progress: Option<u16>,
    pub buttons: Vec<(String, bool)>,
    /// (label, value): the video, the display as set, the audio, the counters.
    pub details: Vec<(String, String)>,
}

impl View {
    /// Nothing to show: playback with the overlay hidden. The display can take the UI plane
    /// off (`hide_ui`) instead of scanning out a transparent buffer.
    pub fn is_empty(&self) -> bool {
        matches!(self, View::Playback(None))
    }

    pub fn build(app: &App, now: Duration) -> View {
        match app.screen() {
            Screen::Files => View::Files(files_view(app)),
            Screen::Settings => View::Settings(settings_view(app)),
            Screen::Playback => View::Playback(app.overlay_visible(now).then(|| overlay(app))),
        }
    }
}

fn files_view(app: &App) -> FilesView {
    let message = app.message.as_ref().map(|(m, _)| m.clone());
    let Some(level) = app.levels.last() else {
        let mut rows: Vec<Row> = app
            .roots
            .iter()
            .enumerate()
            .map(|(i, r)| Row {
                label: media::place_label(r.kind).to_string(),
                detail: r.path.display().to_string(),
                focused: i == app.root_focus,
            })
            .collect();
        rows.push(Row {
            label: SETTINGS_LABEL.to_string(),
            detail: "Video, audio, language…".to_string(),
            focused: app.root_focus == app.roots.len(),
        });
        return FilesView {
            title: "Tern".to_string(),
            rows,
            scroll: None,
            notice: None,
            message,
            hint: "↑↓ move · OK open".to_string(),
        };
    };
    let mut title = level.place.clone();
    // the folders below the place
    if let Some(root) = app.roots.iter().find(|r| level.dir.starts_with(&r.path))
        && let Ok(rest) = level.dir.strip_prefix(&root.path)
    {
        for part in rest.iter() {
            title.push_str(" › ");
            title.push_str(&part.to_string_lossy());
        }
    }
    let notice = match &level.loading {
        Loading::Pending => Some("Loading…".to_string()),
        Loading::Failed(e) => {
            let own_folder = app.roots.iter().any(|r| r.path == level.dir);
            Some(media::failure_notice(e, own_folder))
        }
        Loading::Ready if level.entries.is_empty() => Some("No folders or videos here".to_string()),
        Loading::Ready => None,
    };
    let rows = if notice.is_some() {
        Vec::new()
    } else {
        level
            .entries
            .iter()
            .enumerate()
            .skip(level.top)
            .take(ROWS_VISIBLE)
            .map(|(i, e)| Row {
                label: e.name.clone(),
                detail: match e.kind {
                    EntryKind::Folder => "Folder".to_string(),
                    EntryKind::Video => file_type(&e.name),
                },
                focused: i == level.focus,
            })
            .collect()
    };
    let total = level.entries.len();
    let scroll = (notice.is_none() && total > ROWS_VISIBLE).then_some((level.top, total));
    let mut hint = "↑↓ move · OK open/play · Back up".to_string();
    if level.truncated && notice.is_none() {
        hint.push_str(" · ");
        hint.push_str(&media::truncated_note(total));
    }
    FilesView {
        title,
        rows,
        scroll,
        notice,
        message,
        hint,
    }
}

fn settings_view(app: &App) -> SettingsView {
    // the model's place made valid for the rows as they are now (a detection may have
    // changed them since the last key)
    let mut nav = app.settings.clone();
    let rows = nav.shown(app.settings(), Catalogue::builtin());
    let note = nav.note(&rows);
    let (title, focus, top, place) = match nav.levels.last() {
        Some(l) => (
            settings::title(&nav.levels),
            l.focus,
            l.top,
            l.place.clone(),
        ),
        None => ("Settings".to_string(), 0, 0, settings::Place::Sections),
    };
    let notice = rows.is_empty().then(|| match place {
        settings::Place::Modes | settings::Place::Choice { .. } => {
            "No TV detected yet: nothing to choose from".to_string()
        }
        settings::Place::Sections
        | settings::Place::Categories { .. }
        | settings::Place::View { .. } => "Nothing here".to_string(),
    });
    let hint = match place {
        settings::Place::Sections | settings::Place::Categories { .. } => {
            "↑↓ move · OK open · Back up"
        }
        settings::Place::View { .. } => "↑↓ move · OK change/open · ←→ step · Back up",
        settings::Place::Choice { .. } => "↑↓ move · OK choose · Back keep",
        settings::Place::Modes => "↑↓ move · OK on/off · Back up",
    }
    .to_string();
    SettingsView {
        title,
        scroll: (rows.len() > SETTINGS_ROWS).then_some((top, rows.len())),
        rows: rows
            .iter()
            .enumerate()
            .skip(top)
            .take(SETTINGS_ROWS)
            .map(|(i, r)| SettingsRow {
                label: r.label.clone(),
                value: r.value.clone(),
                style: r.style,
                indent: r.indent,
                focused: i == focus,
            })
            .collect(),
        notice,
        note,
        hint,
    }
}

fn file_type(name: &str) -> String {
    name.rsplit_once('.')
        .map(|(_, ext)| ext.to_ascii_uppercase())
        .unwrap_or_default()
}

fn overlay(app: &App) -> Overlay {
    let f = &app.facts;
    // until the core's first answer, the file is opening: nothing counted yet
    let opening = Progress {
        state: PlayState::Opening,
        position: Duration::ZERO,
        at: Monotonic::default(),
        advancing: false,
        chapter: None,
        counters: Counters::default(),
        av_offset_micros: 0,
    };
    let p = app.shown_progress().unwrap_or(&opening);
    let media = f.media.as_deref();
    let d = media.and_then(|m| m.duration).unwrap_or(Duration::ZERO);
    let progress = (!d.is_zero()).then(|| {
        let at = p.position.as_secs_f64() / d.as_secs_f64();
        (at.clamp(0.0, 1.0) * 1000.0).round() as u16
    });
    let focused = app.overlay_button();
    let buttons = BUTTONS
        .iter()
        .map(|&b| {
            let label = match b {
                Button::Back60 => "−60 s".to_string(),
                Button::Back10 => "−10 s".to_string(),
                Button::PlayPause if p.state == PlayState::Playing => "Pause".to_string(),
                Button::PlayPause => "Play".to_string(),
                Button::Forward10 => "+10 s".to_string(),
                Button::Forward60 => "+60 s".to_string(),
                Button::Stop => "Stop".to_string(),
            };
            (label, b == focused)
        })
        .collect();
    let mut details = vec![
        (
            "Video".to_string(),
            format::video(media, f.decoding.as_ref()),
        ),
        ("Display".to_string(), format::display(f.output.as_deref())),
        ("Audio".to_string(), format::audio(media, f.audio.as_ref())),
    ];
    // only for a file with subtitle tracks
    if let Some(s) = format::subtitles(media, f.subtitles.as_ref()) {
        details.push(("Subtitles".to_string(), s));
    }
    details.push((
        "Frames".to_string(),
        format::counters(&p.counters, p.av_offset_micros),
    ));
    Overlay {
        title: app.playing_name(),
        state: format::state(p.state).to_string(),
        chapter: format::chapter(media, Some(p)),
        position: format::time(p.position),
        duration: if d.is_zero() {
            "–:––".to_string()
        } else {
            format::time(d)
        },
        progress,
        buttons,
        details,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app::STATUS_SETTLE;
    use std::path::{Path, PathBuf};
    use tern_api::browse::{BrowseRequest, ListError, ListErrorKind, Place};
    use tern_api::fake::{FakeCore, OPEN_TIME, listed_dir};
    use tern_api::input::{InputEvent, Key, KeyState};
    use tern_api::{CoreEvent, Request};

    const DIR: EntryKind = EntryKind::Folder;
    const VIDEO: EntryKind = EntryKind::Video;

    /// The model and the fake core, wired as the host wires them: what the model asks is
    /// carried out, and the core's answers go back to it.
    struct Rig {
        app: App,
        core: FakeCore,
    }

    impl Rig {
        fn new() -> Rig {
            let core = FakeCore::new();
            Rig {
                app: App::new(FakeCore::roots(), core.settings()),
                core,
            }
        }

        /// Requests to the core; what it answers at once to the model, which asks nothing for
        /// an answer.
        fn ask(&mut self, requests: &[Request], now: Duration) {
            for r in requests {
                self.core.send(r.clone());
            }
            for answer in self.core.take_ready() {
                let asked = self.app.handle_event(answer, now);
                assert!(asked.is_empty(), "an answer asks nothing: {asked:?}");
            }
        }

        /// The model's look at the time, and what it asks then (the progress).
        fn update(&mut self, now: Duration) {
            let asked = self.app.update(now);
            self.ask(&asked, now);
        }

        fn press(&mut self, key: Key, now: Duration) -> Vec<Request> {
            let event = InputEvent::key(key, KeyState::Pressed).into();
            let requests = self.app.handle_event(event, now);
            self.ask(&requests, now);
            self.update(now);
            requests
        }

        /// The core answers the folder asked for last; the folder it was.
        fn answer(&mut self, entries: &[(&str, EntryKind)], now: Duration) -> PathBuf {
            let events = self.core.answer(entries);
            self.listed(events, now)
        }

        /// The core answers the folder asked for last with a failure of `kind`, the folder
        /// being a `place`.
        fn fail(&mut self, place: Place, kind: ListErrorKind, now: Duration) -> PathBuf {
            let events = self.core.fail(ListError { place, kind });
            self.listed(events, now)
        }

        fn listed(&mut self, events: Vec<CoreEvent>, now: Duration) -> PathBuf {
            let dir = events
                .first()
                .and_then(listed_dir)
                .expect("a listing was asked for")
                .to_path_buf();
            for event in events {
                self.app.handle_event(event, now);
            }
            dir
        }

        fn view(&self, now: Duration) -> View {
            View::build(&self.app, now)
        }

        /// Time passes, `now` at its end: the player moves on, and the core says what it did.
        fn wait(&mut self, dt: Duration, now: Duration) {
            for e in self.core.advance(dt) {
                let asked = self.app.handle_event(e, now);
                assert!(asked.is_empty(), "an event asks nothing: {asked:?}");
            }
            self.update(now);
        }
    }

    fn files(view: View) -> FilesView {
        match view {
            View::Files(f) => f,
            View::Playback(_) | View::Settings(_) => panic!("not the file list"),
        }
    }

    #[test]
    fn the_list_says_where_it_is_and_what_is_wrong() {
        let mut rig = Rig::new();
        let now = Duration::from_secs(1);
        let top = files(rig.view(now));
        assert_eq!(top.title, "Tern");
        assert_eq!(top.rows.len(), 4);
        assert_eq!(top.rows[3].label, "Settings");
        assert!(top.rows[0].focused);
        assert_eq!(top.rows[0].detail, "/storage/network");
        rig.press(Key::Select, now);
        assert_eq!(files(rig.view(now)).notice.as_deref(), Some("Loading…"));
        rig.answer(&[("Films", DIR)], now);
        rig.press(Key::Select, now);
        rig.answer(&[], now);
        let v = files(rig.view(now));
        assert_eq!(v.title, "Network share › Films");
        assert_eq!(v.notice.as_deref(), Some("No folders or videos here"));
        rig.press(Key::Back, now);
        let v = files(rig.view(now));
        assert_eq!(
            v.rows,
            vec![Row {
                label: "Films".into(),
                detail: "Folder".into(),
                focused: true
            }]
        );
        assert_eq!(v.scroll, None);
        // a folder that can't be read, and one on a share that doesn't answer
        rig.press(Key::Select, now);
        // EACCES (asm-generic/errno-base.h)
        let kind = ListErrorKind::Permission { errno: 13 };
        rig.fail(Place::Share, kind, now);
        assert_eq!(
            files(rig.view(now)).notice.as_deref(),
            Some("Not available: Permission denied (os error 13)")
        );
        rig.press(Key::Back, now);
        rig.press(Key::Select, now);
        let after = Duration::from_secs(10);
        rig.fail(Place::Share, ListErrorKind::TimedOut { after }, now);
        assert_eq!(
            files(rig.view(now)).notice.as_deref(),
            Some("Not available (no answer within 10 s)")
        );
        // a folder below a place that is gone, and a place whose folder doesn't exist
        rig.press(Key::Back, now);
        rig.press(Key::Select, now);
        rig.fail(Place::Share, ListErrorKind::NotFound, now);
        assert_eq!(
            files(rig.view(now)).notice.as_deref(),
            Some("Not available: the folder doesn't exist")
        );
        rig.press(Key::Back, now);
        rig.press(Key::Back, now);
        rig.press(Key::Select, now);
        let dir = rig.fail(Place::Shares, ListErrorKind::NotFound, now);
        assert_eq!(dir, Path::new("/storage/network"));
        assert_eq!(files(rig.view(now)).notice.as_deref(), Some("Not set up"));
        // the shares' folder with no share in it
        rig.press(Key::Back, now);
        rig.press(Key::Select, now);
        let dir = rig.fail(Place::Shares, ListErrorKind::NoShares, now);
        assert_eq!(dir, Path::new("/storage/network"));
        assert_eq!(files(rig.view(now)).notice.as_deref(), Some("Not set up"));
        // a share's folder with nothing mounted on it (or an automount that failed)
        rig.press(Key::Back, now);
        rig.press(Key::Select, now);
        rig.answer(&[("films", DIR)], now);
        rig.press(Key::Select, now);
        let dir = rig.fail(Place::Share, ListErrorKind::NotMounted, now);
        assert_eq!(dir, Path::new("/storage/network/films"));
        let v = files(rig.view(now));
        assert_eq!(v.title, "Network share › films");
        assert_eq!(
            v.notice.as_deref(),
            Some("Not available (the share isn't mounted)")
        );
        // Back: the list of shares again; entering the share again lists it again
        rig.press(Key::Back, now);
        let again = rig.press(Key::Select, now);
        assert!(
            matches!(again.as_slice(), [Request::Browse(BrowseRequest::List { dir, .. })]
                if dir == Path::new("/storage/network/films")),
            "{again:?}"
        );
    }

    /// A folder the core cut at its cap lists what came and says it is cut, after the keys.
    #[test]
    fn a_folder_cut_at_the_cap_says_so() {
        use tern_api::browse::MAX_ENTRIES;
        let mut rig = Rig::new();
        let now = Duration::from_secs(1);
        rig.press(Key::Down, now); // Videos
        rig.press(Key::Select, now);
        let names: Vec<String> = (0..=MAX_ENTRIES).map(|i| format!("{i:05}.mkv")).collect();
        let entries: Vec<(&str, EntryKind)> = names.iter().map(|n| (n.as_str(), VIDEO)).collect();
        rig.answer(&entries, now);
        let v = files(rig.view(now));
        assert_eq!(v.scroll, Some((0, MAX_ENTRIES)));
        assert_eq!(
            v.hint,
            "↑↓ move · OK open/play · Back up · only 10000 shown"
        );
        // one that wasn't cut doesn't say it
        rig.press(Key::Back, now);
        rig.press(Key::Select, now);
        rig.answer(&entries[..MAX_ENTRIES], now);
        let v = files(rig.view(now));
        assert_eq!(v.hint, "↑↓ move · OK open/play · Back up");
    }

    #[test]
    fn the_overlay_shows_the_status_and_changes_once_a_second() {
        let mut rig = Rig::new();
        let mut now = Duration::from_secs(1);
        rig.press(Key::Select, now);
        rig.answer(&[("Film 2160p.mkv", VIDEO)], now);
        rig.press(Key::Select, now);
        now += OPEN_TIME;
        rig.wait(OPEN_TIME, now);
        let View::Playback(Some(o)) = rig.view(now) else {
            panic!("the overlay shows")
        };
        assert_eq!(o.title, "Film 2160p.mkv");
        assert_eq!(o.state, "Playing");
        assert_eq!(
            (o.position.as_str(), o.duration.as_str()),
            ("0:00", "2:11:07")
        );
        assert_eq!(o.progress, Some(0));
        let labels: Vec<&str> = o.buttons.iter().map(|(l, _)| l.as_str()).collect();
        assert_eq!(
            labels,
            ["−60 s", "−10 s", "Pause", "+10 s", "+60 s", "Stop"]
        );
        assert_eq!(o.buttons.iter().filter(|(_, f)| *f).count(), 1);
        let labels: Vec<&str> = o.details.iter().map(|(l, _)| l.as_str()).collect();
        assert_eq!(labels, ["Video", "Display", "Audio", "Frames"]);
        assert!(o.details[1].1.starts_with("3840×2160 @ 23.976 Hz"));
        assert!(
            o.details[2].1.starts_with("TrueHD Atmos · eng · "),
            "{}",
            o.details[2].1
        );
        assert_eq!(o.chapter.as_deref(), Some("Chapter 1/13"));
        // one more look a little over the player's grain after the start (its position
        // surely taken), then the counters run with every frame, but the frame is the same
        // until a second has passed, or a key was pressed
        let started = rig.view(now);
        now += STATUS_SETTLE;
        rig.wait(STATUS_SETTLE, now);
        let first = rig.view(now);
        assert_ne!(first, started, "the counters moved");
        for _ in 0..3 {
            now += Duration::from_millis(250);
            rig.wait(Duration::from_millis(250), now);
            assert_eq!(rig.view(now), first);
        }
        now += Duration::from_millis(250);
        rig.wait(Duration::from_millis(250), now);
        let second = rig.view(now);
        assert_ne!(second, first);
        now += Duration::from_millis(100);
        rig.wait(Duration::from_millis(100), now);
        rig.press(Key::Right, now); // the focus moves: a new frame at once
        assert_ne!(rig.view(now), second);
        // hidden after 5 s: an empty plane
        now += Duration::from_secs(5);
        rig.wait(Duration::from_secs(5), now);
        assert_eq!(rig.view(now), View::Playback(None));
        // Up: the next chapter, which the overlay says at once
        rig.press(Key::Up, now);
        let View::Playback(Some(o)) = rig.view(now) else {
            panic!("the overlay shows")
        };
        assert_eq!(o.position, "10:00");
        assert_eq!(o.chapter.as_deref(), Some("Chapter 2/13"));
    }
}
