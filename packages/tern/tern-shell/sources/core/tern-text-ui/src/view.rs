// SPDX-License-Identifier: MIT
// Copyright (C) 2026-present Tern (https://github.com/roycomp/tern)

//! What a frame shows, as plain data: built from the model (and what the core told it of the
//! session's file), compared
//! with the last frame's, and drawn only when it differs. Times are shown to the second, so a
//! playing overlay or bar is redrawn once a second and a still screen not at all.

use std::time::Duration;

use tern_api::browse::EntryKind;
use tern_api::playback::status::{Counters, Monotonic, PlayState, Progress};
use tern_api::playback::tracks::SubtitleSelection;
use tern_api::subtitles::Content;

use crate::app::{
    App, LIBRARY_LABEL, Loading, POWER_LABEL, POWER_ROWS, ROWS_VISIBLE, SETTINGS_LABEL, Screen,
    UPDATE_LIBRARY_LABEL, scroll_top,
};
use crate::format;
use crate::library::{self as shelves, EXPLORE, MENU, Page};
use crate::media;
use crate::settings::{self, Catalogue, SETTINGS_ROWS, Style};
use crate::subtitles::{self, Menu};

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum View {
    Files(FilesView),
    /// The video and, when shown, the overlay over it.
    Playback(Option<Overlay>),
    /// The video and the thin bar over it: a skip's, with nothing else.
    Bar(Bar),
    /// The video, darkened, and the subtitles' list over it.
    Subtitles(FilesView),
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
    /// (key, what it does): a legend, not buttons; the overlay has no focus.
    pub keys: Vec<(String, String)>,
    /// (label, value): the video, the display as set, the audio, the counters.
    pub details: Vec<(String, String)>,
}

/// The thin bar a skip brings up: where playback goes, of how long.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Bar {
    pub position: String,
    pub duration: String,
    /// How far, in thousandths, when the duration is known.
    pub progress: Option<u16>,
    /// "Chapter 3/12 · Title", after a chapter step in a file with chapters.
    pub chapter: Option<String>,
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
            // lists, drawn as the file list is
            Screen::Library => View::Files(library_view(app)),
            Screen::Settings => View::Settings(settings_view(app)),
            // a short list, drawn as the file list is
            Screen::Power => View::Files(power_view(app)),
            Screen::Playback if let Some(menu) = &app.subtitles => {
                View::Subtitles(subtitles_view(app, menu))
            }
            // the overlay has the bar's facts: it goes over it
            Screen::Playback if app.overlay_visible(now) => View::Playback(Some(overlay(app))),
            Screen::Playback if app.bar_visible(now) => View::Bar(bar(app)),
            Screen::Playback => View::Playback(None),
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
            label: LIBRARY_LABEL.to_string(),
            detail: "Films and TV".to_string(),
            focused: app.root_focus == app.roots.len(),
        });
        rows.push(Row {
            label: SETTINGS_LABEL.to_string(),
            detail: "Video, audio, language…".to_string(),
            focused: app.root_focus == app.roots.len() + 1,
        });
        rows.push(Row {
            label: POWER_LABEL.to_string(),
            detail: "Reboot, shut down, update library".to_string(),
            focused: app.root_focus == app.roots.len() + 2,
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

/// The power screen: its rows (the last "Update library", with the scan's counts), and the
/// core's answer over them once it came.
fn power_view(app: &App) -> FilesView {
    let mut rows: Vec<Row> = POWER_ROWS
        .iter()
        .enumerate()
        .map(|(i, &r)| {
            let (label, detail) = media::power_row(r);
            Row {
                label: label.to_string(),
                detail: detail.to_string(),
                focused: i == app.power_focus,
            }
        })
        .collect();
    rows.push(Row {
        label: UPDATE_LIBRARY_LABEL.to_string(),
        detail: shelves::scan_detail(app.shelves.scan.as_ref(), app.shelves.matching.as_ref()),
        focused: app.power_focus == POWER_ROWS.len(),
    });
    FilesView {
        title: format!("Tern › {POWER_LABEL}"),
        rows,
        scroll: None,
        notice: None,
        message: app.message.as_ref().map(|(m, _)| m.clone()),
        hint: "↑↓ move · OK do it · Back return".to_string(),
    }
}

/// The library screen: the menu of pages, a page of items, or an item's actions.
/// An item's actions, and what TMDB and MDBList say of it under them (never focused).
fn actions_view(app: &App, title: &str, item: &tern_api::library::Item, focus: usize) -> FilesView {
    let mut rows: Vec<Row> = shelves::actions(item)
        .into_iter()
        .enumerate()
        .map(|(i, a)| {
            let (label, detail) = shelves::action_label(a, item);
            Row {
                label: label.to_string(),
                detail,
                focused: i == focus,
            }
        })
        .collect();
    rows.extend(shelves::about(item).into_iter().map(|(label, detail)| Row {
        label,
        detail,
        focused: false,
    }));
    FilesView {
        title: format!("{title} › {}", shelves::item_label(item)),
        rows,
        scroll: None,
        notice: None,
        message: app.message.as_ref().map(|(m, _)| m.clone()),
        hint: "↑↓ move · OK do it · Back return".to_string(),
    }
}

/// An Explore page: its list's row, then its films (shows); a title's details over it.
fn explore_view(app: &App, page: &crate::explore::ExplorePage) -> FilesView {
    use crate::explore as ex;
    let message = app
        .message
        .as_ref()
        .map(|(m, _)| m.clone())
        .or_else(|| page.said.clone());
    let title = format!(
        "{LIBRARY_LABEL} › {} › {}",
        ex::explore_label(page.list.kind()),
        ex::list_label(page.list)
    );
    if let Some((item, focus)) = &app.shelves.actions {
        return actions_view(app, &title, item, *focus);
    }
    if let Some(f) = &page.film {
        let notice = match &f.details {
            None => None,
            Some(Ok(_)) => None,
            Some(Err(e)) => Some(ex::failure(e)),
        };
        let mut rows: Vec<Row> = ex::film_about(f)
            .into_iter()
            .map(|(label, detail)| Row {
                label,
                detail,
                focused: false,
            })
            .collect();
        if f.details.is_none() {
            rows.push(Row {
                label: "Loading…".to_string(),
                detail: String::new(),
                focused: false,
            });
        }
        rows.push(Row {
            label: tern_api::library::TMDB_NOTICE.to_string(),
            detail: tern_api::library::MDBLIST_NOTICE.to_string(),
            focused: false,
        });
        return FilesView {
            title: format!("{title} › {}", ex::item_label(&f.item)),
            rows,
            scroll: None,
            notice,
            message,
            hint: "Back return".to_string(),
        };
    }
    let notice = ex::notice(page);
    let mut all = vec![Row {
        label: ex::list_label(page.list),
        detail: ex::order_label(page),
        focused: page.focus == 0,
    }];
    if notice.is_none() {
        all.extend(page.items.iter().enumerate().map(|(i, item)| Row {
            label: ex::item_label(item),
            detail: ex::item_detail(item),
            focused: page.focus == i + 1,
        }));
    }
    let total = all.len();
    let rows = all.into_iter().skip(page.top).take(ROWS_VISIBLE).collect();
    let scroll = (total > ROWS_VISIBLE).then_some((page.top, total));
    let mut hint = "↑↓ move · OK open · Play play · Back return".to_string();
    if page.refreshing {
        hint.push_str(" · updating…");
    }
    FilesView {
        title,
        rows,
        scroll,
        // the list's row stays above a notice
        notice,
        message,
        hint,
    }
}

fn library_view(app: &App) -> FilesView {
    let s = &app.shelves;
    let message = app.message.as_ref().map(|(m, _)| m.clone());
    let back = "Back return";
    if let Some(page) = &s.explore {
        return explore_view(app, page);
    }
    let Some(open) = &s.open else {
        let rows = MENU
            .iter()
            .enumerate()
            .map(|(i, &(kind, page))| Row {
                label: format!(
                    "{} · {}",
                    shelves::kind_label(kind),
                    shelves::page_label(page)
                ),
                detail: match page {
                    Page::Resume => "In progress, last played first".to_string(),
                    Page::Recent => "Newest first".to_string(),
                    Page::Top => "Best rated of the last 12 months".to_string(),
                    Page::All => "Every one, sorted".to_string(),
                    Page::Episodes(_) => String::new(),
                },
                focused: i == s.menu_focus,
            })
            .chain(EXPLORE.iter().enumerate().map(|(i, &kind)| {
                Row {
                    label: crate::explore::explore_label(kind).to_string(),
                    detail: match kind {
                        tern_api::library::Kind::Films => "Popular films, and the best rated",
                        tern_api::library::Kind::Shows => "Popular shows, and the best rated",
                    }
                    .to_string(),
                    focused: s.menu_focus == MENU.len() + i,
                }
            }))
            .chain(std::iter::once(Row {
                // TMDB's and MDBList's terms: where their data shows, their notices
                label: tern_api::library::TMDB_NOTICE.to_string(),
                detail: tern_api::library::MDBLIST_NOTICE.to_string(),
                focused: false,
            }))
            .collect();
        return FilesView {
            title: format!("Tern › {LIBRARY_LABEL}"),
            rows,
            scroll: None,
            notice: None,
            message,
            hint: format!("↑↓ move · OK open · {back}"),
        };
    };
    let title = format!(
        "{LIBRARY_LABEL} › {} › {}",
        shelves::kind_label(open.kind),
        shelves::page_label(open.page)
    );
    if let Some((item, focus)) = &s.actions {
        return actions_view(app, &title, item, *focus);
    }
    // a notice (loading, empty, a failure) shows alone
    let notice = shelves::page_notice(open);
    let mut all: Vec<Row> = Vec::new();
    if open.head() == 1 && notice.is_none() {
        all.push(Row {
            label: format!("Sorted by {}", shelves::sort_label(open.sort)),
            detail: "OK: another order".to_string(),
            focused: open.focus == 0,
        });
    }
    if notice.is_none() {
        all.extend(open.items.iter().enumerate().map(|(i, item)| Row {
            label: shelves::item_label(item),
            detail: shelves::item_detail(item),
            focused: open.focus == i + open.head(),
        }));
    }
    let total = all.len();
    let rows = all.into_iter().skip(open.top).take(ROWS_VISIBLE).collect();
    let scroll = (total > ROWS_VISIBLE).then_some((open.top, total));
    let mut hint = format!("↑↓ move · OK play · → more · {back}");
    if open.truncated {
        hint.push_str(" · ");
        hint.push_str(&media::truncated_note(open.items.len()));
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
        settings::Place::Items { .. } | settings::Place::Choice { .. } => {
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
        settings::Place::Items { .. } => "↑↓ move · OK on/off · Back up",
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

/// The times and the bar's fill, as the overlay and the bar show them: where playback is (or
/// where the skips asked go), of the file's duration.
struct Times {
    position: String,
    duration: String,
    progress: Option<u16>,
}

fn times(app: &App) -> Times {
    let p = app.shown_position().unwrap_or(Duration::ZERO);
    let d = app
        .facts
        .media
        .as_deref()
        .and_then(|m| m.duration)
        .unwrap_or(Duration::ZERO);
    Times {
        position: format::time(p),
        duration: if d.is_zero() {
            "–:––".to_string()
        } else {
            format::time(d)
        },
        progress: (!d.is_zero()).then(|| {
            let at = p.as_secs_f64() / d.as_secs_f64();
            (at.clamp(0.0, 1.0) * 1000.0).round() as u16
        }),
    }
}

fn bar(app: &App) -> Bar {
    let t = times(app);
    let chapter = app
        .bar_shows_chapter()
        .then(|| format::chapter_label(app.facts.media.as_deref(), app.shown_chapter()))
        .flatten();
    Bar {
        position: t.position,
        duration: t.duration,
        progress: t.progress,
        chapter,
    }
}

/// The subtitles' list, or the languages one can be got in; how the last search ended as its
/// message.
fn subtitles_view(app: &App, menu: &Menu) -> FilesView {
    if let (Some(at), Some(offer)) = (&menu.languages, &menu.offer) {
        let first = Row {
            label: "Only the forced ones".to_string(),
            detail: match menu.content {
                Content::Full => "No",
                Content::ForcedOnly => "Yes: signs, foreign scenes",
            }
            .to_string(),
            focused: at.focus == 0,
        };
        let total = 1 + offer.languages.len();
        let languages = offer.languages.iter().enumerate().map(|(i, l)| Row {
            label: subtitles::language_name(l),
            detail: if i < offer.preferred {
                "Yours".to_string()
            } else {
                String::new()
            },
            focused: at.focus == i + 1,
        });
        return FilesView {
            title: format!("Subtitles › {}", subtitles::MORE),
            rows: std::iter::once(first)
                .chain(languages)
                .skip(at.top)
                .take(ROWS_VISIBLE)
                .collect(),
            scroll: (total > ROWS_VISIBLE).then_some((at.top, total)),
            notice: None,
            message: None,
            hint: "↑↓ move · OK get it · Back return".to_string(),
        };
    }
    let tracks = app
        .facts
        .media
        .as_deref()
        .map_or(&[][..], |m| m.subtitles.as_slice());
    let rows = subtitles::rows(tracks);
    let focus = menu.at(&rows);
    let shows = app.facts.subtitles.as_ref().map(|s| s.selection);
    let mark = |on: bool| if on { "Shown" } else { "" }.to_string();
    let top = scroll_top(focus.saturating_sub(ROWS_VISIBLE / 2), focus, rows.len());
    FilesView {
        title: "Subtitles".to_string(),
        rows: rows
            .iter()
            .enumerate()
            .skip(top)
            .take(ROWS_VISIBLE)
            .map(|(i, r)| {
                let (label, detail) = match *r {
                    subtitles::Row::Off => (
                        "Off".to_string(),
                        mark(shows == Some(SubtitleSelection::Off)),
                    ),
                    subtitles::Row::Forced => (
                        "Forced only".to_string(),
                        mark(matches!(shows, Some(SubtitleSelection::Forced(_)))),
                    ),
                    subtitles::Row::Track(id) => {
                        let track = tracks.iter().find(|t| t.id == id);
                        let detail = if track.is_some_and(|t| !t.playable) {
                            "Can't be shown".to_string()
                        } else {
                            mark(shows == Some(SubtitleSelection::Track(id)))
                        };
                        (track.map_or(String::new(), format::subtitle_track), detail)
                    }
                    subtitles::Row::More => (subtitles::MORE.to_string(), menu.more()),
                };
                Row {
                    label,
                    detail,
                    focused: i == focus,
                }
            })
            .collect(),
        scroll: (rows.len() > ROWS_VISIBLE).then_some((top, rows.len())),
        notice: None,
        message: menu.said.clone(),
        hint: "↑↓ move · OK choose · Back return".to_string(),
    }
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
    let t = times(app);
    // what each key does here (`App::playback_key`), the remote's first
    let ok = if p.state == PlayState::Playing {
        "Pause"
    } else {
        "Play"
    };
    let keys = [
        ("←", "−10 s"),
        ("→", "+10 s"),
        ("↑↓", "Chapter"),
        ("OK", ok),
        ("Blue", "Subtitles"),
        ("Back", "Hide"),
    ]
    .iter()
    .map(|(k, a)| (k.to_string(), a.to_string()))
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
        chapter: format::chapter_label(media, app.shown_chapter()),
        position: t.position,
        duration: t.duration,
        progress: t.progress,
        keys,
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
        /// The fake player's clock set where the tests' start (1 s), as the link's is.
        fn new() -> Rig {
            let mut core = FakeCore::new();
            core.set_clock(Monotonic::from_duration(Duration::from_secs(1)));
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
            View::Playback(_) | View::Bar(_) | View::Subtitles(_) | View::Settings(_) => {
                panic!("not the file list")
            }
        }
    }

    #[test]
    fn the_list_says_where_it_is_and_what_is_wrong() {
        let mut rig = Rig::new();
        let now = Duration::from_secs(1);
        let top = files(rig.view(now));
        assert_eq!(top.title, "Tern");
        assert_eq!(top.rows.len(), 6);
        assert_eq!(top.rows[3].label, "Library");
        assert_eq!(top.rows[4].label, "Settings");
        assert_eq!(top.rows[5].label, "Power");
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
        let keys: Vec<(&str, &str)> = o
            .keys
            .iter()
            .map(|(k, a)| (k.as_str(), a.as_str()))
            .collect();
        assert_eq!(
            keys,
            [
                ("←", "−10 s"),
                ("→", "+10 s"),
                ("↑↓", "Chapter"),
                ("OK", "Pause"),
                ("Blue", "Subtitles"),
                ("Back", "Hide")
            ]
        );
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
        // a skip with the overlay up: it skips, and the overlay says where to at once
        rig.press(Key::Right, now);
        let View::Playback(Some(o)) = rig.view(now) else {
            panic!("the overlay still shows")
        };
        assert_eq!(o.position, "0:11");
        // hidden 5 s after it came, the bar 3 s after the skip: an empty plane
        now += Duration::from_secs(5);
        rig.wait(Duration::from_secs(5), now);
        assert_eq!(rig.view(now), View::Playback(None));
        // Up: the next chapter, which the thin bar says at once, and nothing else
        rig.press(Key::Up, now);
        assert_eq!(
            rig.view(now),
            View::Bar(Bar {
                position: "10:00".into(),
                duration: "2:11:07".into(),
                progress: Some(76),
                chapter: Some("Chapter 2/13".into()),
            })
        );
        // Right: the bar, without the chapter
        rig.press(Key::Right, now);
        let View::Bar(b) = rig.view(now) else {
            panic!("the bar shows")
        };
        assert_eq!((b.position.as_str(), b.chapter), ("10:10", None));
    }
}
