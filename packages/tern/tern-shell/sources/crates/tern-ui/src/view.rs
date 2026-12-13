// SPDX-License-Identifier: MIT
// Copyright (C) 2026-present Tern (https://github.com/roycomp/tern)

//! What a frame shows, as plain data: built from the model and the player's status, compared
//! with the last frame's, and drawn only when it differs. Times are shown to the second, so a
//! playing overlay is redrawn once a second and a still screen not at all.

use std::time::Duration;

use tern_core::chapters;
use tern_core::status::{PlayerState, PlayerStatus};

use crate::app::{App, BUTTONS, Button, Loading, ROWS_VISIBLE, SETTINGS_LABEL, Screen};
use crate::format;
use crate::media::{NO_SHARES, NO_SUCH_FOLDER};
use crate::settings::{self, SETTINGS_ROWS, Style};
use tern_core::prefs::catalogue::Catalogue;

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

    pub fn build(app: &App, status: &PlayerStatus, now: Duration) -> View {
        match app.screen() {
            Screen::Files => View::Files(files_view(app)),
            Screen::Settings => View::Settings(settings_view(app)),
            Screen::Playback => View::Playback(
                app.overlay_visible(status, now)
                    .then(|| overlay(app, app.shown_status().unwrap_or(status))),
            ),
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
                label: r.label.clone(),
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
        // a place whose folder isn't there (no share set up, a disk not plugged in), or the
        // shares' folder with no share in it
        Loading::Failed(reason)
            if reason == NO_SHARES
                || (reason == NO_SUCH_FOLDER && app.roots.iter().any(|r| r.path == level.dir)) =>
        {
            Some("Not set up".to_string())
        }
        Loading::Failed(reason) => Some(not_available(reason)),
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
                detail: if e.is_dir {
                    "Folder".to_string()
                } else {
                    file_type(&e.name)
                },
                focused: i == level.focus,
            })
            .collect()
    };
    let total = level.entries.len();
    let scroll = (notice.is_none() && total > ROWS_VISIBLE).then_some((level.top, total));
    FilesView {
        title,
        rows,
        scroll,
        notice,
        message,
        hint: "↑↓ move · OK open/play · Back up".to_string(),
    }
}

fn settings_view(app: &App) -> SettingsView {
    // the model's place made valid for the rows as they are now (a detection may have
    // changed them since the last key)
    let mut nav = app.settings.clone();
    let rows = nav.shown(&app.prefs, Catalogue::builtin());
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
        _ => "Nothing here".to_string(),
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

/// "Not available: <why>" (the lister's own reasons already start so).
fn not_available(reason: &str) -> String {
    match reason.strip_prefix("not available") {
        Some(rest) => format!("Not available{rest}"),
        None => format!("Not available: {reason}"),
    }
}

fn file_type(name: &str) -> String {
    name.rsplit_once('.')
        .map(|(_, ext)| ext.to_ascii_uppercase())
        .unwrap_or_default()
}

fn overlay(app: &App, status: &PlayerStatus) -> Overlay {
    let title = if status.name.is_empty() {
        app.playing_name()
    } else {
        status.name.clone()
    };
    let d = status.duration;
    let progress = (!d.is_zero()).then(|| {
        let p = status.position.as_secs_f64() / d.as_secs_f64();
        (p.clamp(0.0, 1.0) * 1000.0).round() as u16
    });
    let focused = app.overlay_button();
    let buttons = BUTTONS
        .iter()
        .map(|&b| {
            let label = match b {
                Button::Back60 => "−60 s".to_string(),
                Button::Back10 => "−10 s".to_string(),
                Button::PlayPause if status.state == PlayerState::Playing => "Pause".to_string(),
                Button::PlayPause => "Play".to_string(),
                Button::Forward10 => "+10 s".to_string(),
                Button::Forward60 => "+60 s".to_string(),
                Button::Stop => "Stop".to_string(),
            };
            (label, b == focused)
        })
        .collect();
    Overlay {
        title,
        state: format::state(&status.state),
        chapter: chapters::label(&status.chapters, status.position),
        position: format::time(status.position),
        duration: if d.is_zero() {
            "–:––".to_string()
        } else {
            format::time(d)
        },
        progress,
        buttons,
        details: {
            let mut d = vec![
                ("Video".to_string(), format::video(status.video.as_ref())),
                (
                    "Display".to_string(),
                    format::display(status.display.as_ref()),
                ),
                ("Audio".to_string(), format::audio(status.audio.as_ref())),
            ];
            // only for a file with subtitle streams (the player leaves it empty otherwise)
            if !status.subtitles.is_empty() {
                d.push(("Subtitles".to_string(), status.subtitles.clone()));
            }
            d.push((
                "Frames".to_string(),
                format::counters(&status.counters, status.av_offset_micros),
            ));
            d
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fake::{FakePlayer, OPEN_TIME};
    use crate::media::{Entry, default_roots};
    use tern_core::event::Event;
    use tern_core::key::{Key, KeyState};
    use tern_core::status::PlayerControl;

    fn press(
        app: &mut App,
        player: &mut FakePlayer,
        key: Key,
        now: Duration,
    ) -> Vec<std::path::PathBuf> {
        let commands = app.handle_event(
            &Event::Key {
                key,
                state: KeyState::Pressed,
            },
            &player.status(),
            now,
        );
        let lists = crate::apply(commands, player);
        app.update(&player.status(), now);
        lists
    }

    fn files(view: View) -> FilesView {
        match view {
            View::Files(f) => f,
            _ => panic!("not the file list"),
        }
    }

    #[test]
    fn the_list_says_where_it_is_and_what_is_wrong() {
        let mut app = App::new(default_roots());
        let mut player = FakePlayer::new();
        let now = Duration::from_secs(1);
        let top = files(View::build(&app, &player.status(), now));
        assert_eq!(top.title, "Tern");
        assert_eq!(top.rows.len(), 4);
        assert_eq!(top.rows[3].label, "Settings");
        assert!(top.rows[0].focused);
        assert_eq!(top.rows[0].detail, "/storage/network");
        let dir = press(&mut app, &mut player, Key::Select, now)
            .pop()
            .expect("listing");
        assert_eq!(
            files(View::build(&app, &player.status(), now))
                .notice
                .as_deref(),
            Some("Loading…")
        );
        app.listed(
            &dir,
            Ok(vec![Entry {
                name: "Films".into(),
                is_dir: true,
            }]),
        );
        let dir = press(&mut app, &mut player, Key::Select, now)
            .pop()
            .expect("listing");
        app.listed(&dir, Ok(vec![]));
        let v = files(View::build(&app, &player.status(), now));
        assert_eq!(v.title, "Network share › Films");
        assert_eq!(v.notice.as_deref(), Some("No folders or videos here"));
        press(&mut app, &mut player, Key::Back, now);
        let v = files(View::build(&app, &player.status(), now));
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
        let dir = press(&mut app, &mut player, Key::Select, now)
            .pop()
            .expect("listing");
        app.listed(&dir, Err("Permission denied (os error 13)".into()));
        assert_eq!(
            files(View::build(&app, &player.status(), now))
                .notice
                .as_deref(),
            Some("Not available: Permission denied (os error 13)")
        );
        press(&mut app, &mut player, Key::Back, now);
        let dir = press(&mut app, &mut player, Key::Select, now)
            .pop()
            .expect("listing");
        app.listed(&dir, Err("not available (no answer within 10 s)".into()));
        assert_eq!(
            files(View::build(&app, &player.status(), now))
                .notice
                .as_deref(),
            Some("Not available (no answer within 10 s)")
        );
        // a folder below a place that is gone, and a place whose folder doesn't exist
        press(&mut app, &mut player, Key::Back, now);
        let dir = press(&mut app, &mut player, Key::Select, now)
            .pop()
            .expect("listing");
        app.listed(&dir, Err(NO_SUCH_FOLDER.into()));
        assert_eq!(
            files(View::build(&app, &player.status(), now))
                .notice
                .as_deref(),
            Some("Not available: the folder doesn't exist")
        );
        press(&mut app, &mut player, Key::Back, now);
        press(&mut app, &mut player, Key::Back, now);
        let dir = press(&mut app, &mut player, Key::Select, now)
            .pop()
            .expect("listing");
        assert_eq!(dir, std::path::Path::new("/storage/network"));
        app.listed(&dir, Err(NO_SUCH_FOLDER.into()));
        assert_eq!(
            files(View::build(&app, &player.status(), now))
                .notice
                .as_deref(),
            Some("Not set up")
        );
        // the shares' folder with no share in it
        press(&mut app, &mut player, Key::Back, now);
        let dir = press(&mut app, &mut player, Key::Select, now)
            .pop()
            .expect("listing");
        assert_eq!(dir, std::path::Path::new("/storage/network"));
        app.listed(&dir, Err(NO_SHARES.into()));
        assert_eq!(
            files(View::build(&app, &player.status(), now))
                .notice
                .as_deref(),
            Some("Not set up")
        );
        // a share's folder with nothing mounted on it (or an automount that failed)
        press(&mut app, &mut player, Key::Back, now);
        let dir = press(&mut app, &mut player, Key::Select, now)
            .pop()
            .expect("listing");
        app.listed(
            &dir,
            Ok(vec![Entry {
                name: "films".into(),
                is_dir: true,
            }]),
        );
        let dir = press(&mut app, &mut player, Key::Select, now)
            .pop()
            .expect("listing");
        assert_eq!(dir, std::path::Path::new("/storage/network/films"));
        app.listed(&dir, Err(crate::media::SHARE_NOT_MOUNTED.into()));
        let v = files(View::build(&app, &player.status(), now));
        assert_eq!(v.title, "Network share › films");
        assert_eq!(
            v.notice.as_deref(),
            Some("Not available (the share isn't mounted)")
        );
        // Back: the list of shares again; entering the share again lists it again
        press(&mut app, &mut player, Key::Back, now);
        let again = press(&mut app, &mut player, Key::Select, now);
        assert_eq!(
            again,
            vec![std::path::PathBuf::from("/storage/network/films")]
        );
    }

    #[test]
    fn the_overlay_shows_the_status_and_changes_once_a_second() {
        let mut app = App::new(default_roots());
        let mut player = FakePlayer::new();
        let mut now = Duration::from_secs(1);
        let dir = press(&mut app, &mut player, Key::Select, now)
            .pop()
            .expect("listing");
        app.listed(
            &dir,
            Ok(vec![Entry {
                name: "Film 2160p.mkv".into(),
                is_dir: false,
            }]),
        );
        press(&mut app, &mut player, Key::Select, now);
        player.advance(OPEN_TIME);
        now += OPEN_TIME;
        app.update(&player.status(), now);
        let View::Playback(Some(o)) = View::build(&app, &player.status(), now) else {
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
        // the counters run with every frame, but the frame is the same until a second has
        // passed, or a key was pressed
        let first = View::build(&app, &player.status(), now);
        for _ in 0..3 {
            player.advance(Duration::from_millis(250));
            now += Duration::from_millis(250);
            app.update(&player.status(), now);
            assert_eq!(View::build(&app, &player.status(), now), first);
        }
        player.advance(Duration::from_millis(250));
        now += Duration::from_millis(250);
        app.update(&player.status(), now);
        let second = View::build(&app, &player.status(), now);
        assert_ne!(second, first);
        player.advance(Duration::from_millis(100));
        now += Duration::from_millis(100);
        press(&mut app, &mut player, Key::Right, now); // the focus moves: a new frame at once
        assert_ne!(View::build(&app, &player.status(), now), second);
        // hidden after 5 s: an empty plane
        player.advance(Duration::from_secs(5));
        now += Duration::from_secs(5);
        app.update(&player.status(), now);
        assert_eq!(
            View::build(&app, &player.status(), now),
            View::Playback(None)
        );
        // Up: the next chapter, which the overlay says at once
        press(&mut app, &mut player, Key::Up, now);
        let View::Playback(Some(o)) = View::build(&app, &player.status(), now) else {
            panic!("the overlay shows")
        };
        assert_eq!(o.position, "10:00");
        assert_eq!(o.chapter.as_deref(), Some("Chapter 2/13"));
    }
}
