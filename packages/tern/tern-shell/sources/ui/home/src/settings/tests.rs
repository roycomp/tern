// SPDX-License-Identifier: MIT
// Copyright (C) 2026-present Tern (https://github.com/roycomp/tern)

//! Settings against the API's fake core: every setting shown once, every row reachable and
//! left by Back, each kind changed by OK as it should be (a number by adjusting it), Left and
//! Right never changing a setting outside adjusting, the locks kept, a change made elsewhere
//! followed.

use std::collections::BTreeSet;

use tern_api::display::Mode;
use tern_api::fake::FakeCore;
use tern_api::settings::fake::FakeTv;
use tern_api::settings::{SettingsEvent, SettingsRequest};
use tern_api::{CoreEvent, Request};

use super::*;

const LIVE: Frost = Frost {
    percent: 50,
    fixed: false,
};

fn tv() -> FakeTv {
    let m = |width, height, millihertz| Mode {
        width,
        height,
        millihertz,
    };
    FakeTv {
        sink: "Example TV".into(),
        modes: vec![
            m(3840, 2160, 60_000),
            m(3840, 2160, 23_976),
            m(1920, 1080, 60_000),
        ],
        preferred: Some(m(3840, 2160, 60_000)),
        pq: true,
        hlg: false,
        formats: vec!["ac3".into(), "eac3".into()],
        channels: 8,
    }
}

/// A view and the fake core behind it, carrying requests and answers as the front does.
struct Rig {
    core: FakeCore,
    view: SettingsView,
    next: u64,
    toasts: Vec<String>,
}

impl Rig {
    fn new() -> Rig {
        let core = FakeCore::new();
        Rig {
            view: SettingsView::new(core.settings()),
            core,
            next: 1,
            toasts: Vec::new(),
        }
    }

    fn feed(&mut self, events: Vec<CoreEvent>) {
        for e in events {
            if let CoreEvent::Settings(e) = e {
                match e {
                    SettingsEvent::Changed { by, settings, .. } => {
                        self.view.follow(settings, by, LIVE)
                    }
                    SettingsEvent::Unchanged { id } => {
                        self.view.answered(id);
                    }
                    SettingsEvent::Refused { id, refusal } => {
                        if self.view.answered(id) {
                            self.toasts.push(refused(&refusal));
                        }
                    }
                }
            }
        }
    }

    /// A key; a change asked goes to the core, its answer comes back. The request sent.
    fn key(&mut self, nav: Nav) -> Option<SettingsRequest> {
        let out = self.view.key(nav, LIVE);
        self.toasts.extend(out.toast);
        let ask = out.ask?;
        let id = SettingsId(self.next);
        self.next += 1;
        let request = match &ask {
            Ask::Set { key, value } => SettingsRequest::Set {
                id,
                key: key.clone(),
                value: value.clone(),
            },
            Ask::Auto { group, on } => SettingsRequest::Auto {
                id,
                group: *group,
                on: *on,
            },
            Ask::Frost(p) => SettingsRequest::Set {
                id,
                key: SettingKey::new(frost::KEY),
                value: Value::Number(i64::from(*p)),
            },
        };
        self.view.asked(id, &ask);
        self.core.send(Request::Settings(request.clone()));
        let answers = self.core.take_ready();
        self.feed(answers);
        Some(request)
    }

    fn rows(&self) -> Vec<Row> {
        self.view.rows(LIVE)
    }

    fn focused(&self) -> Option<Row> {
        self.rows().get(self.view.row).cloned()
    }

    /// To the section named, into its rows, onto the row of `key`.
    fn go(&mut self, section: &str, id: &RowId) {
        while self.view.popup.is_some() || self.view.pane == Pane::Rows {
            self.view.key(Nav::Back, LIVE);
        }
        let at = self
            .view
            .sections()
            .iter()
            .position(|s| s.name == section)
            .expect("the section");
        while self.view.section > at {
            self.view.key(Nav::Up, LIVE);
        }
        while self.view.section < at {
            self.view.key(Nav::Down, LIVE);
        }
        self.view.key(Nav::Right, LIVE);
        assert_eq!(self.view.pane, Pane::Rows);
        // from the top: the rows keep their focus from the last visit
        let mut last = usize::MAX;
        while self.view.row != last {
            last = self.view.row;
            self.view.key(Nav::Up, LIVE);
        }
        for _ in 0..500 {
            if self.focused().is_some_and(|r| r.id == *id) {
                return;
            }
            self.view.key(Nav::Down, LIVE);
        }
        panic!("{id:?} not reached in {section}");
    }

    fn value(&self, key: &str) -> Option<Value> {
        self.core.settings().get(key).map(|s| s.value.clone())
    }
}

fn setting(key: &str) -> RowId {
    RowId::Setting(key.to_string())
}

#[test]
fn every_setting_of_the_core_shows_once_and_every_old_one_under_inactive() {
    let mut r = Rig::new();
    let e = r.core.connect(tv());
    r.feed(e);
    let mut seen = Vec::new();
    let mut old = 0;
    let sections = r.view.sections();
    assert_eq!(sections.len(), 12, "the catalogue's, nothing of Tern's own");
    for (i, sec) in sections.iter().enumerate() {
        r.view.section = i;
        let rows = r.rows();
        let active = rows
            .iter()
            .filter(|x| x.kind == RowKind::Setting || x.kind == RowKind::Auto)
            .count();
        let inactive = rows.iter().filter(|x| x.kind == RowKind::Old).count();
        assert_eq!(
            (active, inactive),
            (sec.active, sec.inactive),
            "{}",
            sec.name
        );
        // the active ones first, then "Inactive" and the old ones only
        let split = rows
            .iter()
            .position(|x| x.label == "Inactive" && x.kind == RowKind::Heading);
        if let Some(at) = split {
            assert!(
                rows[at..]
                    .iter()
                    .all(|x| !matches!(x.kind, RowKind::Setting | RowKind::Auto))
            );
            assert!(rows[..at].iter().all(|x| x.kind != RowKind::Old));
        }
        assert_eq!(split.is_some(), inactive > 0);
        for x in &rows {
            match &x.id {
                RowId::Setting(k) => seen.push(k.clone()),
                RowId::Old(_) => {
                    old += 1;
                    assert!(x.dim, "an old row is dimmed");
                    assert!(x.note.starts_with("Not in Tern yet"));
                }
                RowId::Auto(_) | RowId::Heading(_) => {}
            }
        }
    }
    let keys: Vec<String> = r
        .core
        .settings()
        .pages()
        .settings
        .iter()
        .map(|s| s.key.as_str().to_string())
        .collect();
    let mut sorted = seen.clone();
    sorted.sort();
    let mut want = keys.clone();
    want.sort();
    assert_eq!(sorted, want, "each of the core's settings exactly once");
    // the catalogue's rows the core's settings don't stand for: as the text UI counts them
    assert_eq!(old, 430 - 17);
    // the frost in its place: Interface, under Skin
    assert_eq!(words::place(frost::KEY), ("Interface", "Skin"));
    // a key Home doesn't know still shows, in a section of its own
    let mut snap = r.core.settings();
    let mut extra = snap.settings[0].clone();
    extra.key = SettingKey::new("new.thing");
    extra.group = None;
    snap.settings.push(extra);
    r.view.follow(snap, None, LIVE);
    let names: Vec<String> = r.view.sections().into_iter().map(|s| s.name).collect();
    assert_eq!(names.last().map(String::as_str), Some("Tern"));
}

#[test]
fn every_row_is_reached_and_back_goes_up_then_out() {
    let mut r = Rig::new();
    let n = r.view.sections().len();
    for i in 0..n {
        assert_eq!(r.view.section, i);
        let out = r.view.key(Nav::Right, LIVE);
        assert_eq!(out, Outcome::default());
        assert_eq!(r.view.pane, Pane::Rows);
        let rows = r.rows();
        let focusable: BTreeSet<usize> = (0..rows.len()).filter(|&j| rows[j].focusable()).collect();
        let mut reached = BTreeSet::new();
        reached.insert(r.view.row);
        for _ in 0..rows.len() {
            r.view.key(Nav::Down, LIVE);
            reached.insert(r.view.row);
        }
        assert_eq!(reached, focusable, "{}", i);
        for _ in 0..rows.len() {
            r.view.key(Nav::Up, LIVE);
        }
        assert_eq!(Some(r.view.row), focusable.first().copied());
        // Back: to the column, on the same section
        assert_eq!(r.view.key(Nav::Back, LIVE), Outcome::default());
        assert_eq!((r.view.pane, r.view.section), (Pane::Sections, i));
        r.view.key(Nav::Down, LIVE);
    }
    assert_eq!(r.view.section, n - 1, "Down stops at the last");
    // Back from the column leaves Settings; so does Left
    assert!(r.view.key(Nav::Back, LIVE).leave);
    assert!(r.view.key(Nav::Left, LIVE).leave);
    for _ in 0..n {
        r.view.key(Nav::Up, LIVE);
    }
    assert_eq!(r.view.section, 0);
    // a list: Back closes it, then the rows, then the column
    r.go("Player", &setting("player.subtitles"));
    r.view.key(Nav::Ok, LIVE);
    assert!(r.view.popup.is_some());
    assert!(!r.view.key(Nav::Back, LIVE).leave);
    assert!(r.view.popup.is_none());
    assert_eq!(r.view.pane, Pane::Rows);
    r.view.key(Nav::Back, LIVE);
    assert!(r.view.key(Nav::Back, LIVE).leave);
}

#[test]
fn each_kind_changes_by_ok_through_the_core() {
    let mut r = Rig::new();
    let e = r.core.connect(tv());
    r.feed(e);
    // a switch: OK toggles; Right leaves it be
    r.go("System", &RowId::Auto(AutoGroup::Audio));
    assert!(r.key(Nav::Right).is_none());
    assert!(r.core.settings().auto(AutoGroup::Audio));
    r.key(Nav::Ok);
    assert!(!r.core.settings().auto(AutoGroup::Audio));
    r.go("System", &setting("audio.dts"));
    assert_eq!(r.value("audio.dts"), Some(Value::Switch(false)));
    assert!(r.key(Nav::Right).is_none());
    assert!(r.key(Nav::Ok).is_some());
    assert_eq!(r.value("audio.dts"), Some(Value::Switch(true)));
    r.key(Nav::Ok);
    assert_eq!(r.value("audio.dts"), Some(Value::Switch(false)));
    assert_eq!(r.focused().map(|x| x.control), Some(Control::Switch(false)));
    // a number: OK adjusts it; Left and Right step within its range; OK ends it
    r.go("System", &setting("audio.offset_ms"));
    assert!(r.key(Nav::Right).is_none(), "not adjusted yet");
    assert!(r.key(Nav::Ok).is_none());
    assert!(r.view.adjust);
    r.key(Nav::Right);
    r.key(Nav::Right);
    assert_eq!(r.value("audio.offset_ms"), Some(Value::Number(50)));
    assert_eq!(r.focused().map(|x| x.value), Some("+50 ms".to_string()));
    for _ in 0..100 {
        r.key(Nav::Left);
    }
    assert_eq!(r.value("audio.offset_ms"), Some(Value::Number(-1000)));
    assert!(r.key(Nav::Left).is_none(), "nothing under its minimum");
    assert!(r.view.adjust && r.view.pane == Pane::Rows);
    r.key(Nav::Ok);
    assert!(!r.view.adjust);
    assert!(r.key(Nav::Right).is_none(), "done: Right changes nothing");
    assert_eq!(r.value("audio.offset_ms"), Some(Value::Number(-1000)));
    // a choice: OK opens its list on the choice held, OK there picks; Right steps nothing
    r.go("Player", &setting("player.subtitles"));
    assert_eq!(
        r.focused().map(|x| x.value),
        Some("Forced only".to_string())
    );
    assert!(r.key(Nav::Right).is_none());
    assert!(r.view.popup.is_none());
    assert!(r.key(Nav::Ok).is_none());
    assert_eq!(r.view.popup_list().map(|l| l.focus), Some(1));
    r.key(Nav::Down);
    assert!(r.key(Nav::Ok).is_some());
    assert_eq!(
        r.value("player.subtitles"),
        Some(Value::Choice("on".into()))
    );
    assert!(r.key(Nav::Ok).is_none());
    let list = r.view.popup_list().expect("the list open");
    assert_eq!(
        list.items
            .iter()
            .map(|i| (i.label.as_str(), i.on))
            .collect::<Vec<_>>(),
        [("Off", false), ("Forced only", false), ("On", true)]
    );
    assert_eq!(list.focus, 2, "on the choice held");
    r.key(Nav::Up);
    r.key(Nav::Up);
    r.key(Nav::Ok);
    assert!(r.view.popup.is_none(), "a pick closes the list");
    assert_eq!(
        r.value("player.subtitles"),
        Some(Value::Choice("off".into()))
    );
    // a text with suggestions: picked from them
    r.go("Player", &setting("player.audio_language"));
    r.key(Nav::Ok);
    let list = r.view.popup_list().expect("the languages");
    assert_eq!(list.items.len(), 37);
    let english = list
        .items
        .iter()
        .position(|i| i.label == "English")
        .expect("English");
    for _ in 0..english {
        r.key(Nav::Down);
    }
    r.key(Nav::Ok);
    assert_eq!(
        r.value("player.audio_language"),
        Some(Value::Text("eng".into()))
    );
    // the allowed modes: a list of switches, each switched on its own, the list kept open
    r.go("System", &RowId::Auto(AutoGroup::Video));
    assert!(r.core.settings().auto(AutoGroup::Video));
    r.key(Nav::Ok);
    assert!(!r.core.settings().auto(AutoGroup::Video));
    r.go("System", &setting("video.modes"));
    assert_eq!(r.focused().map(|x| x.value), Some("All 3".to_string()));
    r.key(Nav::Ok);
    r.key(Nav::Down);
    let asked = r.key(Nav::Ok);
    assert!(
        matches!(asked, Some(SettingsRequest::Set { value: Value::List(ref items), .. }) if items.len() == 3)
    );
    assert!(r.view.popup.is_some(), "kept open");
    assert_eq!(r.focused().map(|x| x.value), Some("2 of 3".to_string()));
    let list = r.view.popup_list().expect("open");
    assert_eq!(list.items.iter().filter(|i| i.on).count(), 2);
    assert!(list.switches && list.items[1].label.contains("23.976 Hz"));
}

#[test]
fn auto_members_are_greyed_with_the_detected_values_and_open_once_auto_is_off() {
    let mut r = Rig::new();
    let e = r.core.connect(tv());
    r.feed(e);
    r.go("System", &setting("audio.eac3"));
    let row = r.focused().expect("the row");
    assert!(row.dim && row.indent);
    assert_eq!(row.value, "On", "the TV lists E-AC-3");
    assert_eq!(row.note, "Set by Auto from Example TV");
    // the group's heading says where the values come from
    let rows = r.rows();
    assert!(
        rows.iter().any(|x| x.kind == RowKind::Group
            && x.label == "Audio"
            && x.detail == "from Example TV")
    );
    // OK on it changes nothing and says why
    assert!(r.key(Nav::Ok).is_none());
    assert_eq!(
        r.toasts.last().map(String::as_str),
        Some("Set by Auto from Example TV")
    );
    assert!(r.core.requests().is_empty());
    // Auto off: the same values, now open
    r.go("System", &RowId::Auto(AutoGroup::Audio));
    r.key(Nav::Ok);
    r.go("System", &setting("audio.eac3"));
    let row = r.focused().expect("the row");
    assert!(!row.dim);
    assert_eq!(row.value, "On");
    assert!(r.key(Nav::Ok).is_some());
    assert_eq!(r.value("audio.eac3"), Some(Value::Switch(false)));
    // the allowed modes open while Auto governs them, to be seen, never changed
    r.go("System", &setting("video.modes"));
    assert_eq!(r.focused().map(|x| x.control), Some(Control::Opens));
    r.key(Nav::Ok);
    let list = r.view.popup_list().expect("open");
    assert!(list.dim);
    let before = r.core.requests().len();
    assert!(r.key(Nav::Ok).is_none());
    assert_eq!(r.core.requests().len(), before);
    // information: shown, nothing to set
    r.go("System", &setting("audio.channels"));
    let row = r.focused().expect("the row");
    assert_eq!((row.value.as_str(), row.dim), ("8", true));
    assert!(r.key(Nav::Ok).is_none() && r.key(Nav::Right).is_none());
}

#[test]
fn a_setting_fixed_by_the_configuration_is_shown_and_never_asked() {
    let mut r = Rig::new();
    let mut snap = r.core.settings();
    for s in &mut snap.settings {
        let (value, variable) = match s.key.as_str() {
            "player.subtitles" => (Value::Choice("on".into()), "TERN_SUBTITLES"),
            "audio.offset_ms" => (Value::Number(100), "TERN_AUDIO_OFFSET_MS"),
            _ => continue,
        };
        s.value = value;
        s.lock = Lock::Fixed {
            variable: variable.into(),
            value: "fixed".into(),
        };
    }
    r.view.follow(snap, None, LIVE);
    r.go("Player", &setting("player.subtitles"));
    let row = r.focused().expect("the row");
    assert!(row.dim);
    assert_eq!(row.value, "On");
    assert_eq!(row.control, Control::Text, "no list to open");
    assert!(row.note.contains("TERN_SUBTITLES"));
    for nav in [Nav::Ok, Nav::Right] {
        assert!(r.key(nav).is_none());
    }
    assert!(r.view.popup.is_none());
    assert_eq!(r.toasts.len(), 1, "OK says why");
    // a number fixed: OK says why and doesn't adjust it
    r.go("System", &setting("audio.offset_ms"));
    let row = r.focused().expect("the row");
    assert!(row.dim && row.note.contains("TERN_AUDIO_OFFSET_MS"));
    for nav in [Nav::Ok, Nav::Right] {
        assert!(r.key(nav).is_none());
        assert!(!r.view.adjust);
    }
    assert_eq!(r.toasts.len(), 2);
    assert!(r.toasts.iter().all(|t| t.contains("configuration")));
    assert!(r.core.requests().is_empty());
    // the frost fixed: its row dimmed, OK says why and doesn't adjust it
    let fixed = Frost {
        percent: 20,
        fixed: true,
    };
    r.go("Interface", &setting(frost::KEY));
    let out = r.view.key(Nav::Ok, fixed);
    assert!(out.ask.is_none() && out.toast.is_some_and(|t| t.contains("configuration")));
    assert!(!r.view.adjust);
    assert_eq!(r.view.key(Nav::Right, fixed), Outcome::default());
    let row = r
        .view
        .rows(fixed)
        .get(r.view.row)
        .cloned()
        .expect("the row");
    assert!(row.dim);
    assert_eq!(
        (row.value.as_str(), row.control),
        ("20%", Control::Slider(0.2))
    );
    // fixed while it is adjusted: a step says why, and asks nothing
    r.view.key(Nav::Ok, LIVE);
    assert!(r.view.adjust);
    let out = r.view.key(Nav::Right, fixed);
    assert!(out.ask.is_none() && out.toast.is_some());
}

#[test]
fn the_frost_steps_on_home_s_own_path_while_adjusted() {
    let mut r = Rig::new();
    r.go("Interface", &setting(frost::KEY));
    let row = r.focused().expect("the row");
    assert_eq!(
        (row.label.as_str(), row.value.as_str()),
        ("Glass frost", "50%")
    );
    assert_eq!(r.view.key(Nav::Right, LIVE), Outcome::default());
    assert_eq!(r.view.key(Nav::Ok, LIVE), Outcome::default());
    assert!(r.view.adjust);
    assert_eq!(r.view.key(Nav::Right, LIVE).ask, Some(Ask::Frost(60)));
    assert_eq!(r.view.key(Nav::Left, LIVE).ask, Some(Ask::Frost(40)));
    let full = Frost {
        percent: 100,
        fixed: false,
    };
    assert_eq!(r.view.key(Nav::Right, full).ask, None);
    assert_eq!(r.view.key(Nav::Ok, LIVE).ask, None);
    assert!(!r.view.adjust);
    assert_eq!(r.view.key(Nav::Right, LIVE).ask, None);
}

#[test]
fn a_refusal_goes_back_and_says_why() {
    let mut r = Rig::new();
    r.go("System", &setting("audio.offset_ms"));
    r.view.key(Nav::Ok, LIVE);
    // asked, then refused (the configuration fixed it meanwhile)
    let out = r.view.key(Nav::Right, LIVE);
    let Some(ask) = out.ask else {
        panic!("a change asked");
    };
    r.view.asked(SettingsId(77), &ask);
    assert_eq!(
        r.focused().map(|x| x.value),
        Some("+25 ms".to_string()),
        "shown at once"
    );
    // a held key steps on from what is shown
    let next = r.view.key(Nav::Right, LIVE).ask;
    assert_eq!(
        next,
        Some(Ask::Set {
            key: SettingKey::new("audio.offset_ms"),
            value: Value::Number(50)
        })
    );
    r.feed(vec![CoreEvent::Settings(SettingsEvent::Refused {
        id: SettingsId(77),
        refusal: Refusal::Fixed {
            variable: "TERN_AUDIO_OFFSET_MS".into(),
        },
    })]);
    assert_eq!(
        r.focused().map(|x| x.value),
        Some("0 ms".to_string()),
        "back to the core's"
    );
    assert_eq!(
        r.toasts.last().map(String::as_str),
        Some("Set by this box's configuration (TERN_AUDIO_OFFSET_MS)")
    );
    // someone else's refusal is none of Settings'
    r.feed(vec![CoreEvent::Settings(SettingsEvent::Refused {
        id: SettingsId(4242),
        refusal: Refusal::Backlog,
    })]);
    assert_eq!(r.toasts.len(), 1);
    assert_eq!(
        refused(&Refusal::Auto {
            group: AutoGroup::Video
        }),
        "Switch Video's Auto off first to change this"
    );
}

#[test]
fn left_from_any_row_goes_to_the_sections_and_right_does_nothing() {
    let mut r = Rig::new();
    let e = r.core.connect(tv());
    r.feed(e);
    let before = r.core.settings();
    let mut seen = BTreeSet::new();
    for i in 0..r.view.sections().len() {
        r.view.section = i;
        r.view.pane = Pane::Sections;
        r.view.key(Nav::Right, LIVE);
        let rows = r.rows();
        for (j, row) in rows.iter().enumerate().filter(|(_, x)| x.focusable()) {
            r.view.row = j;
            seen.insert(format!("{:?}/{:?}", row.kind, row.control));
            // Right: nothing at all, whatever the row (a switch, a choice, a number, a list)
            assert_eq!(r.view.key(Nav::Right, LIVE), Outcome::default());
            assert_eq!((r.view.pane, r.view.row), (Pane::Rows, j));
            assert!(r.view.popup.is_none() && !r.view.adjust);
            // Left: back to the column, on the same section; Right comes back to the row
            assert_eq!(r.view.key(Nav::Left, LIVE), Outcome::default());
            assert_eq!((r.view.pane, r.view.section), (Pane::Sections, i));
            r.view.key(Nav::Right, LIVE);
            assert_eq!((r.view.pane, r.view.row), (Pane::Rows, j));
        }
    }
    // every kind of control was tried
    for want in [
        "Setting/Switch(false)",
        "Setting/Opens",
        "Setting/Slider",
        "Auto/Switch(true)",
        "Old/Text",
    ] {
        assert!(seen.iter().any(|s| s.starts_with(want)), "{want}: {seen:?}");
    }
    assert!(r.core.requests().is_empty());
    assert_eq!(r.core.settings(), before);
}

#[test]
fn adjusting_starts_on_ok_and_ends_with_ok_back_up_or_down() {
    let mut r = Rig::new();
    r.go("System", &setting("audio.offset_ms"));
    let at = r.view.row;
    let note = r.view.note(&r.rows());
    assert_ne!(note, ADJUSTING);
    // OK starts it: the line under the rows says how
    assert_eq!(r.view.key(Nav::Ok, LIVE), Outcome::default());
    assert!(r.view.adjust);
    assert_eq!(r.view.note(&r.rows()), ADJUSTING);
    // OK ends it, and the row's own note is back
    r.view.key(Nav::Ok, LIVE);
    assert!(!r.view.adjust);
    assert_eq!(r.view.note(&r.rows()), note);
    // Back ends it and stays on the row; the next Back goes to the column
    r.view.key(Nav::Ok, LIVE);
    assert_eq!(r.view.key(Nav::Back, LIVE), Outcome::default());
    assert!(!r.view.adjust);
    assert_eq!((r.view.pane, r.view.row), (Pane::Rows, at));
    r.view.key(Nav::Back, LIVE);
    assert_eq!(r.view.pane, Pane::Sections);
    // Up and Down end it and move
    r.go("System", &setting("audio.offset_ms"));
    r.view.key(Nav::Ok, LIVE);
    r.view.key(Nav::Down, LIVE);
    assert!(!r.view.adjust);
    assert_ne!(r.view.row, at);
    r.view.key(Nav::Up, LIVE);
    assert_eq!((r.view.row, r.view.adjust), (at, false));
    r.view.key(Nav::Ok, LIVE);
    r.view.key(Nav::Up, LIVE);
    assert!(!r.view.adjust);
    assert_ne!(r.view.row, at);
    // a change made elsewhere keeps it; Settings opened again starts without it
    r.go("System", &setting("audio.offset_ms"));
    r.view.key(Nav::Ok, LIVE);
    r.core.send(Request::Settings(SettingsRequest::Set {
        id: SettingsId(900),
        key: SettingKey::new("audio.offset_ms"),
        value: Value::Number(-75),
    }));
    let e = r.core.take_ready();
    r.feed(e);
    assert!(r.view.adjust);
    r.view.open();
    assert!(!r.view.adjust);
    // OK on anything but a number never adjusts
    r.go("System", &setting("audio.dts"));
    r.key(Nav::Ok);
    assert!(!r.view.adjust);
    r.go("Player", &setting("player.subtitles"));
    r.key(Nav::Ok);
    assert!(!r.view.adjust && r.view.popup.is_some());
}

#[test]
fn a_change_made_elsewhere_is_followed_with_the_focus_kept() {
    let mut r = Rig::new();
    r.go("System", &setting("audio.offset_ms"));
    let before = r.view.row;
    // another front end (or the core) changes it; a TV connects and the rows above change
    r.core.send(Request::Settings(SettingsRequest::Set {
        id: SettingsId(900),
        key: SettingKey::new("audio.offset_ms"),
        value: Value::Number(-75),
    }));
    let e = r.core.take_ready();
    r.feed(e);
    assert_eq!(r.focused().map(|x| x.value), Some("-75 ms".to_string()));
    assert_eq!(r.view.row, before);
    let e = r.core.connect(tv());
    r.feed(e);
    assert_eq!(r.focused().map(|x| x.id), Some(setting("audio.offset_ms")));
    let rows = r.rows();
    assert!(rows.iter().any(|x| x.detail == "from Example TV"));
    // the TV gone: its values stay, as the last detected
    let e = r.core.disconnect();
    r.feed(e);
    assert!(
        r.rows()
            .iter()
            .any(|x| x.detail.starts_with("last from Example TV"))
    );
}

#[test]
fn tmdb_s_notice_stands_under_the_library_s_settings_and_a_key_shows_only_its_end() {
    let mut r = Rig::new();
    let at = r
        .view
        .sections()
        .iter()
        .position(|s| s.name == words::place("library.tmdb_key").0)
        .expect("the library's section");
    r.view.section = at;
    let rows = r.rows();
    let notice = rows
        .iter()
        .position(|x| x.kind == RowKind::Notice)
        .expect("the notice");
    assert_eq!(rows[notice].label, tern_api::library::TMDB_NOTICE);
    assert!(!rows[notice].focusable());
    // after the library's last row, once
    let last = rows
        .iter()
        .rposition(|x| matches!(&x.id, RowId::Setting(k) if k.starts_with("library.")))
        .expect("the library's rows");
    assert!(notice > last);
    assert_eq!(rows[notice + 1].kind, RowKind::Notice);
    assert_eq!(rows[notice + 1].label, tern_api::library::MDBLIST_NOTICE);
    assert_eq!(rows.iter().filter(|x| x.kind == RowKind::Notice).count(), 2);
    // a key: set or not, never itself
    let key = rows
        .iter()
        .find(|x| x.id == setting("library.tmdb_key"))
        .expect("the key's row");
    assert!(
        key.value == "Not set" || key.value.starts_with("Set"),
        "{}",
        key.value
    );
}
