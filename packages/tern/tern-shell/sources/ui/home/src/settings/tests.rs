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
    assert_eq!(
        sections.len(),
        15,
        "the catalogue's, Media sources, Requests and Network"
    );
    assert_eq!(sections[1].name, crate::sources::SECTION, "before Media");
    assert_eq!(
        sections[2].name,
        crate::requests::SECTION,
        "after Media sources"
    );
    assert_eq!(sections[3].name, "Media");
    assert_eq!(sections[5].name, words::NETWORK, "before Interface");
    assert_eq!(sections[6].name, "Interface");
    assert!(
        sections.iter().all(|s| s.name != "Tern"),
        "nothing unplaced"
    );
    for (i, sec) in sections.iter().enumerate() {
        if sec.name == crate::sources::SECTION {
            continue;
        }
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
                RowId::Auto(_)
                | RowId::Heading(_)
                | RowId::Source(_)
                | RowId::AddSource
                | RowId::ResetArtwork
                | RowId::Store
                | RowId::ArrState(_)
                | RowId::Hook(_)
                | RowId::SetupWizard
                | RowId::BackUpNow
                | RowId::Backups
                | RowId::BackupPart(_)
                | RowId::BackupRestore
                | RowId::Ssh
                | RowId::SshPassword
                | RowId::WireGuard
                | RowId::WireGuardAdd
                | RowId::WireGuardServer
                | RowId::WireGuardRemove
                | RowId::WizardNext => {}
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
    // the catalogue's rows the core's settings don't stand for (the text UI's 18, and
    // LibreELEC's old Timezone, which Home's time zone stands for, the next video's automatic
    // start, which Up next does, what CEC did when the TV was switched off, and the skips' steps
    // and delay; SSH's two, which Home's own SSH rows replaced, are gone from the catalogue, and
    // so are the discs', the music's and the pictures')
    assert_eq!(old, 362 - 23);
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
fn up_next_and_the_skip_intro_button_are_switches_beside_the_skip_without_chapters() {
    let mut r = Rig::new();
    r.go("Player", &setting("player.up_next"));
    let rows = r.rows();
    let at = |key: &str| rows.iter().position(|x| x.id == setting(key));
    let skip = at("player.skip_without_chapters").expect("its row");
    // the skips' steps and delay come between
    assert_eq!(at("player.up_next"), Some(skip + 3));
    assert_eq!(at("player.skip_intro"), Some(skip + 4));
    for (key, label, note) in [
        (
            "player.up_next",
            "Up next",
            "Applies from the next video; offers the next episode when the credits start, and \
             plays it when this one ends",
        ),
        (
            "player.skip_intro",
            "Skip intro button",
            "Applies from the next video; shows a button that skips an episode's opening \
             titles, when Tern knows where they are",
        ),
    ] {
        r.go("Player", &setting(key));
        let row = r.focused().expect("its row");
        assert_eq!((row.label.as_str(), row.value.as_str()), (label, "On"));
        assert_eq!(row.note, note);
        let ask = r.key(Nav::Ok).expect("switched");
        assert!(
            matches!(
                &ask,
                SettingsRequest::Set { key: k, value: Value::Switch(false), .. }
                    if k.as_str() == key
            ),
            "{ask:?}"
        );
        assert_eq!(r.focused().map(|x| x.value), Some("Off".to_string()));
    }
    // what stood for it among the old settings is no longer under Inactive
    let old = "Play next video automatically";
    assert!(r.rows().iter().all(|x| x.label != old));
}

#[test]
fn the_skip_without_chapters_is_picked_in_minutes_among_player_s_active_rows() {
    let mut r = Rig::new();
    let key = "player.skip_without_chapters";
    r.go("Player", &setting(key));
    let row = r.focused().expect("its row");
    assert_eq!(
        (row.label.as_str(), row.value.as_str()),
        ("Skip without chapters", "5 minutes")
    );
    assert_eq!(
        row.note,
        "Applies from the next video; how far Up and Down skip in a video without chapters"
    );
    assert_eq!(words::place(key), ("Player", "Videos"));
    let rows = r.view.rows(LIVE);
    let inactive = rows.iter().position(|x| x.label == "Inactive");
    assert!(inactive.is_some_and(|i| r.view.row < i), "among the active");
    assert!(r.key(Nav::Ok).is_none());
    let list = r.view.popup_list().expect("the list open");
    let labels: Vec<&str> = list.items.iter().map(|i| i.label.as_str()).collect();
    assert_eq!(
        labels,
        [
            "1 minute",
            "2 minutes",
            "5 minutes",
            "10 minutes",
            "15 minutes",
            "30 minutes"
        ]
    );
    assert_eq!(list.focus, 2, "on the one held");
    r.key(Nav::Up);
    r.key(Nav::Up);
    assert!(r.key(Nav::Ok).is_some());
    assert_eq!(r.value(key), Some(Value::Choice("1".into())));
    assert_eq!(r.focused().map(|x| x.value), Some("1 minute".to_string()));
}

#[test]
fn the_skip_steps_are_switched_in_a_list_in_words_and_the_delay_is_adjusted() {
    let mut r = Rig::new();
    let (steps, delay) = ("player.skip_steps", "player.skip_delay");
    r.go("Player", &setting(steps));
    let row = r.focused().expect("its row");
    assert_eq!(
        (row.label.as_str(), row.value.as_str()),
        ("Skip steps", "10 s back, 10 s forward")
    );
    assert_eq!(
        row.note,
        "Applies at once; how far Left, Right, Rewind and Fast forward skip. Each press goes to \
         the next longer step that is on; after the longest, that one is added again"
    );
    // just after the skip without chapters
    let rows = r.rows();
    let at = |key: &str| rows.iter().position(|x| x.id == setting(key));
    let before = at("player.skip_without_chapters").expect("its row");
    assert_eq!((at(steps), at(delay)), (Some(before + 1), Some(before + 2)));
    // what stood for them among the old settings is no longer under Inactive
    let old = |x: &&Row| x.kind == RowKind::Old && x.label.starts_with("Skip");
    assert_eq!(rows.iter().filter(old).count(), 0);
    // the list: switches, from the longest back to the longest on, on the first that is on
    assert!(r.key(Nav::Ok).is_none());
    let list = r.view.popup_list().expect("the list open");
    assert!(list.switches);
    let labels: Vec<&str> = list.items.iter().map(|i| i.label.as_str()).collect();
    assert_eq!(labels.len(), 26);
    assert_eq!(
        labels[..3],
        ["1 hour back", "30 minutes back", "15 minutes back"]
    );
    assert_eq!(
        labels[7..18],
        [
            "1 minute back",
            "45 seconds back",
            "30 seconds back",
            "15 seconds back",
            "10 seconds back",
            "5 seconds back",
            "5 seconds forward",
            "10 seconds forward",
            "15 seconds forward",
            "30 seconds forward",
            "45 seconds forward",
        ]
    );
    assert_eq!(labels[25], "1 hour forward");
    assert_eq!(list.focus, 11);
    let on: Vec<usize> = (0..26).filter(|i| list.items[*i].on).collect();
    assert_eq!(on, [11, 14]);
    // each switched on its own, the list kept open; the row says how long, or how many
    let value = |r: &Rig| r.focused().map(|x| x.value).unwrap_or_default();
    assert!(r.key(Nav::Ok).is_some());
    assert_eq!(value(&r), "10 s forward");
    for _ in 0..3 {
        r.key(Nav::Down);
    }
    r.key(Nav::Ok);
    assert_eq!(value(&r), "None");
    assert!(r.view.popup.is_some());
    r.key(Nav::Down);
    r.key(Nav::Down);
    r.key(Nav::Down);
    r.key(Nav::Down);
    r.key(Nav::Ok);
    assert_eq!(value(&r), "1 min forward");
    r.key(Nav::Down);
    r.key(Nav::Ok);
    assert_eq!(value(&r), "2 forward");
    for _ in 0..30 {
        r.key(Nav::Up);
    }
    r.key(Nav::Ok);
    assert_eq!(value(&r), "1 back, 2 forward");
    // opened again on the first that is on; with none on, on the first
    r.key(Nav::Back);
    r.key(Nav::Ok);
    assert_eq!(r.view.popup_list().map(|l| l.focus), Some(0));
    r.key(Nav::Ok);
    r.key(Nav::Back);
    r.key(Nav::Ok);
    assert_eq!(r.view.popup_list().map(|l| l.focus), Some(18));
    r.key(Nav::Back);
    // the delay: a number, adjusted as the others
    r.go("Player", &setting(delay));
    let row = r.focused().expect("its row");
    assert_eq!(
        (row.label.as_str(), row.value.as_str()),
        ("Skip delay", "750 ms")
    );
    assert_eq!(
        row.note,
        "Applies at once; how long a skip waits for another press before the video jumps, so \
         several presses make one jump. None: it jumps at each press"
    );
    r.key(Nav::Ok);
    assert!(r.view.adjust);
    r.key(Nav::Right);
    assert_eq!(value(&r), "1000 ms");
    for _ in 0..5 {
        r.key(Nav::Left);
    }
    assert_eq!(value(&r), "None");
    assert_eq!(r.value(delay), Some(Value::Number(0)));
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
    assert_eq!(r.focused().map(|x| x.value), Some("Off".to_string()));
    assert!(r.key(Nav::Right).is_none());
    assert!(r.view.popup.is_none());
    assert!(r.key(Nav::Ok).is_none());
    assert_eq!(r.view.popup_list().map(|l| l.focus), Some(0));
    r.key(Nav::Down);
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
fn the_library_s_settings_carry_no_notice_and_a_key_shows_only_its_end() {
    let mut r = Rig::new();
    let at = r
        .view
        .sections()
        .iter()
        .position(|s| s.name == words::place("library.tmdb_key").0)
        .expect("the library's section");
    r.view.section = at;
    let rows = r.rows();
    // the data's credits are in the source, not on screen
    assert!(
        rows.iter()
            .all(|x| x.label != tern_api::library::TMDB_NOTICE
                && x.label != tern_api::library::MDBLIST_NOTICE
                && x.label != tern_api::library::INTRODB_NOTICE)
    );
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

/// Types `s` on the keyboard open, as a remote would: Shift for a letter's case, the arrows to
/// each key, OK; then the requests sent (none until Done).
fn type_in(r: &mut Rig, s: &str) -> Vec<SettingsRequest> {
    let mut sent = Vec::new();
    for ch in s.chars() {
        let shift = r.view.keyboard.as_ref().is_some_and(|e| e.kb.shift);
        let label = if ch.is_ascii_alphabetic() && ch.is_ascii_uppercase() != shift {
            "Shift".to_string()
        } else {
            ch.to_string()
        };
        sent.extend(tap(r, &label));
        if label == "Shift" {
            sent.extend(tap(r, &ch.to_string()));
        }
    }
    sent
}

/// The arrows to the key showing `label`, then OK; the request sent, if any.
fn tap(r: &mut Rig, label: &str) -> Option<SettingsRequest> {
    let kb = &r.view.keyboard.as_ref().expect("the keyboard").kb;
    let cap = kb
        .caps()
        .into_iter()
        .find(|c| c.label == label)
        .unwrap_or_else(|| panic!("no key {label}"));
    for _ in 0..10 {
        let kb = &r.view.keyboard.as_ref().expect("the keyboard").kb;
        let nav = match kb.row.cmp(&cap.row) {
            std::cmp::Ordering::Greater => Nav::Up,
            std::cmp::Ordering::Less => Nav::Down,
            std::cmp::Ordering::Equal => break,
        };
        r.key(nav);
    }
    for _ in 0..12 {
        let kb = &r.view.keyboard.as_ref().expect("the keyboard").kb;
        if kb.focus_span().0 == cap.col {
            break;
        }
        r.key(Nav::Right);
    }
    r.key(Nav::Ok)
}

/// A key made up for the tests.
const MADE_UP_KEY: &str = "Ab12cd34Ef56-x_Y";

#[test]
fn ok_on_a_key_opens_the_keyboard_masked_and_done_sets_it() {
    let mut r = Rig::new();
    let key = "library.tmdb_key";
    r.go(words::place(key).0, &setting(key));
    let row = r.focused().expect("the key's row");
    assert_eq!(
        (row.value.as_str(), row.control),
        ("Not set", Control::Opens)
    );
    // OK opens it, empty and masked; the line under the rows says how
    assert_eq!(r.key(Nav::Ok), None);
    let e = r.view.keyboard.clone().expect("the keyboard");
    assert!(e.kb.mask && e.kb.text().is_empty());
    assert_eq!(r.view.note(&r.rows()), KEY_NOTE);
    // Back leaves it, nothing asked, nothing kept
    assert!(type_in(&mut r, "ab").is_empty());
    assert_eq!(r.key(Nav::Back), None);
    assert!(r.view.keyboard.is_none());
    assert_eq!(
        r.view.pane,
        Pane::Rows,
        "back on the row, not in the column"
    );
    assert_eq!(
        r.value(key),
        Some(Value::Secret {
            set: false,
            last4: String::new()
        })
    );
    // so does its Cancel
    r.key(Nav::Ok);
    assert_eq!(tap(&mut r, "Cancel"), None);
    assert!(r.view.keyboard.is_none());
    // Done with nothing typed keeps the key and the keyboard, and says so
    r.key(Nav::Ok);
    assert_eq!(tap(&mut r, "Done"), None);
    assert!(r.view.keyboard.is_some());
    assert_eq!(r.toasts.last().map(String::as_str), Some(NOTHING_TYPED));
    // typed (shown as dots), then Done: set as text
    assert!(type_in(&mut r, MADE_UP_KEY).is_empty());
    let shown = r
        .view
        .keyboard
        .as_ref()
        .map(|e| e.kb.shown())
        .unwrap_or_default();
    assert_eq!(shown.chars().count(), MADE_UP_KEY.len());
    assert!(
        shown
            .chars()
            .take(MADE_UP_KEY.len() - 1)
            .all(|c| c == keyboard::DOT)
    );
    let Some(SettingsRequest::Set { key: k, value, .. }) = tap(&mut r, "Done") else {
        panic!("the key not sent");
    };
    assert_eq!(k.as_str(), key);
    assert_eq!(value, Value::Text(MADE_UP_KEY.to_string()));
    // never in a request's Debug
    assert!(!format!("{value:?}").contains("cd34"));
    assert!(r.view.keyboard.is_none());
    assert_eq!(
        r.focused().map(|x| x.value),
        Some(format!("Set (…{})", &MADE_UP_KEY[MADE_UP_KEY.len() - 4..]))
    );
}

#[test]
fn opensubtitles_rows_stand_beside_the_other_keys_its_account_optional() {
    let mut r = Rig::new();
    let (key, user, password) = (
        "library.opensubtitles_key",
        "library.opensubtitles_user",
        "library.opensubtitles_password",
    );
    r.go(words::place(key).0, &setting(key));
    // right under TMDB's and MDBList's, each saying what it is for
    let rows = r.rows();
    let at = r.view.row;
    let ids: Vec<&RowId> = rows[at - 2..at + 3].iter().map(|x| &x.id).collect();
    let keys = [
        "library.tmdb_key",
        "library.mdblist_key",
        key,
        user,
        password,
    ];
    assert_eq!(ids, keys.map(setting).iter().collect::<Vec<_>>());
    assert!(rows[at..at + 3].iter().all(|x| x.value == "Not set"));
    assert!(rows[at].note.contains("Get more subs") && rows[at].note.contains("phone"));
    assert!(rows[at + 1].note.contains("Optional"));
    // the key as the others: masked, set, its end shown
    r.key(Nav::Ok);
    type_in(&mut r, MADE_UP_KEY);
    assert!(tap(&mut r, "Done").is_some());
    assert!(r.focused().is_some_and(|x| x.value.starts_with("Set (")));
    // the name as typed, though it reads as a language's code
    r.key(Nav::Down);
    r.key(Nav::Ok);
    assert!(r.view.keyboard.as_ref().is_some_and(|e| !e.kb.mask));
    type_in(&mut r, "eng");
    tap(&mut r, "Done");
    assert_eq!(r.focused().map(|x| x.value), Some("eng".to_string()));
    // the password: characters a password has, none ever in the clear
    r.key(Nav::Down);
    r.key(Nav::Ok);
    assert_eq!(r.view.note(&r.rows()), PASSWORD_NOTE);
    assert_eq!(tap(&mut r, "Done"), None);
    assert_eq!(r.toasts.last().map(String::as_str), Some(NO_PASSWORD_TYPED));
    type_in(&mut r, "a!b");
    let e = r.view.keyboard.as_ref().expect("the keyboard");
    assert!(e.kb.shown().chars().all(|c| c == keyboard::DOT));
    let Some(SettingsRequest::Set { key: k, value, .. }) = tap(&mut r, "Done") else {
        panic!("not sent");
    };
    assert_eq!((k.as_str(), &value), (password, &Value::Text("a!b".into())));
    assert_eq!(r.focused().map(|x| x.value), Some("Set".to_string()));
}

#[test]
fn a_key_on_its_way_shows_as_set_never_as_its_text() {
    let mut r = Rig::new();
    let key = "library.mdblist_key";
    let id = SettingsId(99);
    r.view.asked(
        id,
        &Ask::Set {
            key: SettingKey::new(key),
            value: Value::Text(MADE_UP_KEY.to_string()),
        },
    );
    let shown = r.view.shown(key).map(|s| s.value);
    assert_eq!(
        shown,
        Some(Value::Secret {
            set: true,
            last4: String::new()
        })
    );
    r.view.section = r
        .view
        .sections()
        .iter()
        .position(|s| s.name == words::place(key).0)
        .expect("its section");
    let row = r.rows().into_iter().find(|x| x.id == setting(key));
    assert_eq!(row.map(|x| x.value), Some("Set".to_string()));
    assert!(r.view.answered(id));
}

#[test]
fn a_text_with_nothing_to_suggest_is_typed_from_its_value() {
    let mut r = Rig::new();
    let key = "library.language";
    // the core offers no suggestions for it here
    let mut snap = r.core.settings();
    for s in &mut snap.settings {
        if s.key.as_str() == key
            && let Kind::Text { suggestions, .. } = &mut s.kind
        {
            suggestions.clear();
        }
    }
    r.view.follow(snap, None, LIVE);
    r.go(words::place(key).0, &setting(key));
    let Some(Value::Text(was)) = r.value(key) else {
        panic!("a text");
    };
    r.key(Nav::Ok);
    let e = r.view.keyboard.clone().expect("the keyboard");
    assert!(!e.kb.mask);
    assert_eq!(e.kb.text(), was);
    assert_eq!(e.kb.shown(), was, "a text shows as it is");
    assert_eq!(r.view.note(&r.rows()), TEXT_NOTE);
    // Delete twice, two letters, Done: asked as text
    tap(&mut r, "Delete");
    tap(&mut r, "Delete");
    assert!(type_in(&mut r, "JP").is_empty(), "typing asks nothing");
    let want = format!("{}JP", &was[..was.len() - 2]);
    let Some(SettingsRequest::Set { key: k, value, .. }) = tap(&mut r, "Done") else {
        panic!("the text not sent");
    };
    assert_eq!((k.as_str(), value), (key, Value::Text(want)));
    assert!(r.view.keyboard.is_none());
}

#[test]
fn a_digit_types_only_while_the_keyboard_is_open() {
    let mut r = Rig::new();
    let key = "library.tmdb_key";
    r.go(words::place(key).0, &setting(key));
    let row = r.view.row;
    assert_eq!(r.view.key(Nav::Char('5'), LIVE), Outcome::default());
    assert_eq!(r.view.row, row);
    r.key(Nav::Ok);
    r.view.key_at(Nav::Char('5'), LIVE, Duration::from_secs(3));
    let kb = &r.view.keyboard.as_ref().expect("the keyboard").kb;
    assert_eq!((kb.text().as_str(), kb.shown().as_str()), ("5", "5"));
    assert_eq!(
        r.view.deadline(),
        Some(Duration::from_secs(3) + keyboard::REVEAL)
    );
    assert!(r.view.tick(Duration::from_secs(3) + keyboard::REVEAL));
    let kb = &r.view.keyboard.as_ref().expect("the keyboard").kb;
    assert_eq!(kb.shown(), keyboard::DOT.to_string());
    // leaving Settings closes it
    r.view.open();
    assert!(r.view.keyboard.is_none());
}

/// Made-up zones, as the core lists them (sorted, `UTC` among them).
fn zones() -> Vec<String> {
    [
        "Africa/Cairo",
        "America/Argentina/Buenos_Aires",
        "America/New_York",
        "Asia/Tokyo",
        "Europe/Berlin",
        "Europe/Lisbon",
        "Europe/Paris",
        "UTC",
    ]
    .iter()
    .map(|z| z.to_string())
    .collect()
}

#[test]
fn the_time_zone_is_picked_in_two_steps_regions_then_zones() {
    use tern_api::settings::fake::FakeSettings;
    let key = "interface.time_zone";
    let mut core = FakeSettings::new().with_time_zones(zones());
    let mut view = SettingsView::new(core.snapshot());
    assert_eq!(words::place(key), ("Interface", "Regional"));
    view.section = view
        .sections()
        .iter()
        .position(|s| s.name == "Interface")
        .expect("Interface");
    view.pane = Pane::Rows;
    view.row = view
        .rows(LIVE)
        .iter()
        .position(|x| x.id == setting(key))
        .expect("the time zone's row");
    let row = &view.rows(LIVE)[view.row];
    assert_eq!(
        (row.value.as_str(), row.control),
        ("Automatic", Control::Opens)
    );
    // the first step: Automatic (held), the zone of no region, the regions
    view.key(Nav::Ok, LIVE);
    let list = view.popup_list().expect("the list");
    let labels: Vec<&str> = list.items.iter().map(|i| i.label.as_str()).collect();
    assert_eq!(
        labels,
        ["Automatic", "UTC", "Africa", "America", "Asia", "Europe"]
    );
    assert_eq!((list.focus, list.items[0].on), (0, true));
    // Down to Europe, OK: its zones
    for _ in 0..5 {
        view.key(Nav::Down, LIVE);
    }
    assert_eq!(view.key(Nav::Ok, LIVE).ask, None);
    let list = view.popup_list().expect("Europe's zones");
    assert_eq!(list.title, "Time zone: Europe");
    let labels: Vec<&str> = list.items.iter().map(|i| i.label.as_str()).collect();
    assert_eq!(labels, ["Berlin", "Lisbon", "Paris"]);
    // Back: the regions again, on Europe; Right opens it as OK does
    view.key(Nav::Back, LIVE);
    let list = view.popup_list().expect("the regions");
    assert_eq!((list.focus, list.title.as_str()), (5, "Time zone"));
    view.key(Nav::Right, LIVE);
    view.key(Nav::Down, LIVE);
    view.key(Nav::Down, LIVE);
    view.key(Nav::Down, LIVE);
    assert_eq!(view.popup_list().map(|l| l.focus), Some(2), "no further");
    // OK picks Paris: asked, the list closes
    let out = view.key(Nav::Ok, LIVE);
    assert!(view.popup.is_none());
    let Some(Ask::Set { key: k, value }) = out.ask else {
        panic!("{out:?}");
    };
    assert_eq!(
        (k.as_str(), &value),
        (key, &Value::Text("Europe/Paris".into()))
    );
    let id = SettingsId(1);
    view.asked(
        id,
        &Ask::Set {
            key: k.clone(),
            value: value.clone(),
        },
    );
    let event = core.request(&SettingsRequest::Set { id, key: k, value });
    let SettingsEvent::Changed { by, settings, .. } = event else {
        panic!("{event:?}");
    };
    view.follow(settings, by, LIVE);
    assert_eq!(view.rows(LIVE)[view.row].value, "Europe / Paris");
    // opened again: on Europe; inside it, on Paris; a deeper name keeps its parts
    view.key(Nav::Ok, LIVE);
    assert_eq!(view.popup_list().map(|l| l.focus), Some(5));
    assert!(
        view.popup_list()
            .is_some_and(|l| l.items[5].on && !l.items[0].on)
    );
    view.key(Nav::Ok, LIVE);
    assert_eq!(view.popup_list().map(|l| l.focus), Some(2));
    view.key(Nav::Left, LIVE);
    view.key(Nav::Up, LIVE);
    view.key(Nav::Up, LIVE);
    view.key(Nav::Ok, LIVE);
    let list = view.popup_list().expect("America's zones");
    let labels: Vec<&str> = list.items.iter().map(|i| i.label.as_str()).collect();
    assert_eq!(labels, ["Argentina / Buenos Aires", "New York"]);
    // Back twice: closed, nothing asked; back to Automatic from the first step
    assert_eq!(view.key(Nav::Back, LIVE).ask, None);
    assert_eq!(view.key(Nav::Back, LIVE).ask, None);
    assert!(view.popup.is_none());
    view.key(Nav::Ok, LIVE);
    for _ in 0..6 {
        view.key(Nav::Up, LIVE);
    }
    let out = view.key(Nav::Ok, LIVE);
    assert_eq!(
        out.ask,
        Some(Ask::Set {
            key: SettingKey::new(key),
            value: Value::Text(String::new())
        })
    );
}

#[test]
fn network_ends_with_the_wait_for_it_and_says_it_means_the_next_boot() {
    let mut r = Rig::new();
    let key = "network.wait_at_boot";
    assert_eq!(words::place(key), ("Network", "At start"));
    r.go("Network", &setting(key));
    // WireGuard's first, then SSH's, then this; nothing inactive
    let rows = r.rows();
    let categories: Vec<&str> = rows
        .iter()
        .filter(|x| x.kind == RowKind::Category)
        .map(|x| x.label.as_str())
        .collect();
    assert_eq!(categories, ["WireGuard", "SSH", "At start"]);
    assert_eq!(rows.last().map(|x| &x.id), Some(&setting(key)));
    assert!(!rows.iter().any(|x| x.kind == RowKind::Old));
    let row = r.focused().expect("the switch");
    assert_eq!(row.label, "Wait for the network at start");
    assert_eq!(row.control, Control::Switch(true), "on by default");
    assert!(row.note.contains("the box next boots"), "{}", row.note);
    assert!(row.note.contains("restarting Tern isn't enough"));
    // LibreELEC's old row stands for it, so it isn't also among the inactive ones
    r.view.section = r
        .view
        .sections()
        .iter()
        .position(|s| s.name == "LibreELEC: Network")
        .expect("the section");
    assert!(
        !r.rows()
            .iter()
            .any(|x| x.label == "Wait for network before starting Kodi")
    );
    r.go("Network", &setting(key));
    let Some(SettingsRequest::Set { value, .. }) = r.key(Nav::Ok) else {
        panic!("the switch not asked");
    };
    assert_eq!(value, Value::Switch(false));
}

/// Sleeping with the TV: a switch under System, just after the CEC device type; on a box that
/// can't sleep a dimmed line that says so.
#[test]
fn suspend_with_cec_is_a_switch_or_says_that_the_box_can_t_sleep() {
    use tern_api::settings::fake::FakeSettings;
    let key = "power.suspend_with_cec";
    assert_eq!(words::place(key), ("System", "Power saving"));
    let mut r = Rig::new();
    r.go("System", &setting(key));
    let row = r.focused().expect("the row");
    assert_eq!(
        (row.label.as_str(), row.control, row.dim),
        ("Suspend with CEC", Control::Switch(true), false),
        "on by default"
    );
    assert_eq!(
        row.note,
        "The box sleeps when the TV is switched off and wakes with it; while asleep it can't be \
         reached over the network"
    );
    // after the CEC device type, its category's heading between them
    let rows = r.rows();
    assert_eq!(rows[r.view.row - 2].id, setting("cec.device_type"));
    // what the old setting did is this one's now
    assert!(
        rows.iter()
            .all(|x| x.label != "When the TV is switched off")
    );
    let Some(SettingsRequest::Set { value, .. }) = r.key(Nav::Ok) else {
        panic!("the switch not asked");
    };
    assert_eq!(value, Value::Switch(false));
    let row = r.focused().expect("the row");
    assert_eq!(row.control, Control::Switch(false));
    // a box that can't: read, never asked
    let snap = FakeSettings::new().without_suspend().snapshot();
    r.view.follow(snap, None, LIVE);
    r.go("System", &setting(key));
    let row = r.focused().expect("the row");
    assert_eq!(
        (row.value.as_str(), row.control, row.dim),
        ("Not available", Control::Text, true)
    );
    let why = "This box can't sleep: it stays on when the TV is switched off";
    assert_eq!(row.note, why);
    assert!(r.key(Nav::Ok).is_none());
    assert_eq!(r.toasts, [why]);
}

#[test]
fn explore_s_switch_and_country_are_in_media_library_with_their_words() {
    let mut r = Rig::new();
    for key in ["explore.english_only", "explore.region"] {
        assert_eq!(words::place(key), ("Media", "Library"), "{key}");
    }
    r.go("Media", &setting("explore.english_only"));
    let row = r.focused().expect("the switch");
    assert_eq!(row.label, "English-language titles only");
    assert_eq!(row.control, Control::Switch(true));
    assert_eq!(
        row.note,
        "Explore shows only titles whose original language is English"
    );
    let Some(SettingsRequest::Set { value, .. }) = r.key(Nav::Ok) else {
        panic!("the switch not asked");
    };
    assert_eq!(value, Value::Switch(false));
    // the country: empty is Automatic; its list ends with the keyboard's item
    r.go("Media", &setting("explore.region"));
    let row = r.focused().expect("the country");
    assert_eq!(
        (row.value.as_str(), row.control),
        ("Automatic", Control::Opens)
    );
    assert!(
        row.note
            .starts_with("The country whose streaming, rental and purchase")
    );
    r.key(Nav::Ok);
    let list = r.view.popup_list().expect("the suggestions");
    assert_eq!(
        list.items.first().map(|i| i.label.as_str()),
        Some("Automatic")
    );
    assert!(list.items[0].on);
    assert!(list.items.iter().any(|i| i.label == "Japan (JP)"));
    assert_eq!(
        list.items.last().map(|i| i.label.as_str()),
        Some(words::ANOTHER_COUNTRY)
    );
    // a suggestion picked
    let at = list
        .items
        .iter()
        .position(|i| i.label == "Japan (JP)")
        .expect("a suggestion");
    for _ in 0..at {
        r.key(Nav::Down);
    }
    let Some(SettingsRequest::Set { value, .. }) = r.key(Nav::Ok) else {
        panic!("the country not asked");
    };
    assert_eq!(value, Value::Text("JP".into()));
    assert_eq!(r.focused().map(|x| x.value), Some("Japan (JP)".to_string()));
    // another, typed: two letters, kept by the core in upper case
    r.key(Nav::Ok);
    let n = r.view.popup_list().expect("the suggestions").items.len();
    for _ in 0..n {
        r.key(Nav::Down);
    }
    assert!(r.key(Nav::Ok).is_none());
    assert!(r.view.popup.is_none());
    let kb = &r.view.keyboard.as_ref().expect("the keyboard").kb;
    assert_eq!(kb.text(), "JP", "typed from its value");
    tap(&mut r, "Delete");
    tap(&mut r, "Delete");
    type_in(&mut r, "zz");
    let Some(SettingsRequest::Set { value, .. }) = tap(&mut r, "Done") else {
        panic!("the text not sent");
    };
    assert_eq!(value, Value::Text("zz".into()));
    assert_eq!(r.value("explore.region"), Some(Value::Text("ZZ".into())));
    assert_eq!(r.focused().map(|x| x.value), Some("ZZ".to_string()));
}

#[test]
fn reset_artwork_needs_ok_twice_sends_once_and_says_a_refusal_under_the_rows() {
    let mut r = Rig::new();
    r.go("Media", &RowId::ResetArtwork);
    let row = r.focused().expect("the reset's row");
    assert_eq!(row.label, RESET_LABEL);
    assert_eq!(row.note, RESET_NOTE);
    assert!(!row.dim);
    // the last of Media, Library
    let rows = r.rows();
    let at = rows
        .iter()
        .position(|x| x.id == RowId::ResetArtwork)
        .expect("the row");
    assert!(
        rows[at + 1..].iter().all(
            |x| !matches!(&x.id, RowId::Setting(k) if words::place(k) == ("Media", "Library"))
        )
    );
    assert_eq!(rows[at - 1].kind, RowKind::Setting);
    // OK once: asks for OK again; any other key lets it be
    assert!(!r.view.key(Nav::Ok, LIVE).reset_artwork);
    assert_eq!(r.focused().map(|x| x.label), Some(RESET_SURE.to_string()));
    r.view.key(Nav::Up, LIVE);
    r.view.key(Nav::Down, LIVE);
    assert_eq!(r.view.reset, Reset::Idle);
    assert!(!r.view.key(Nav::Ok, LIVE).reset_artwork);
    assert!(r.view.key(Nav::Ok, LIVE).reset_artwork, "OK twice resets");
    let row = r.focused().expect("the reset's row");
    assert_eq!((row.label.as_str(), row.dim), (RESETTING, true));
    // while it runs: nothing more is asked
    for _ in 0..3 {
        assert!(!r.view.key(Nav::Ok, LIVE).reset_artwork);
    }
    // refused: said under the rows, and it can be asked again
    r.view.reset_refused("Tern is busy, try again in a moment");
    assert_eq!(
        r.view.note(&r.rows()),
        "The artwork couldn't be reset: Tern is busy, try again in a moment"
    );
    assert_eq!(r.focused().map(|x| x.label), Some(RESET_LABEL.to_string()));
    r.view.key(Nav::Ok, LIVE);
    assert!(r.view.key(Nav::Ok, LIVE).reset_artwork);
    r.view.reset_done();
    assert_eq!(r.focused().map(|x| x.label), Some(RESET_LABEL.to_string()));
}

#[test]
fn the_database_s_row_is_the_library_s_last_checks_at_once_and_repairs_after_ok_twice() {
    use crate::store::{CHECK, CHECK_NOTE, CHECKING, REPAIR, REPAIRING, SURE};
    use tern_api::library::StoreHealth;
    let mut r = Rig::new();
    r.go("Media", &RowId::Store);
    let row = r.focused().expect("the database's row");
    assert_eq!((row.label.as_str(), row.dim), (CHECK, false));
    assert_eq!(r.view.note(&r.rows()), CHECK_NOTE);
    // after Reset artwork, the last of Media, Library
    let rows = r.rows();
    let at = r.view.row;
    assert_eq!(rows[at - 1].id, RowId::ResetArtwork);
    assert!(
        rows.get(at + 1).is_none_or(|x| !x.focusable()
            || matches!(&x.id, RowId::Setting(k) if words::place(k) != RESET_PLACE))
    );
    assert_eq!(rows.iter().filter(|x| x.id == RowId::Store).count(), 1);
    // OK checks at once; nothing more while it runs, whatever is pressed
    let out = r.view.key(Nav::Ok, LIVE);
    assert_eq!(out.store, Some(LibraryRequest::CheckStore));
    let row = r.focused().expect("the database's row");
    assert_eq!((row.label.as_str(), row.dim), (CHECKING, true));
    for nav in [Nav::Ok, Nav::Up, Nav::Down, Nav::Ok] {
        assert_eq!(r.view.key(nav, LIVE).store, None);
    }
    // sound: said, and OK checks again
    r.view.store.checked(StoreHealth::Sound);
    assert_eq!(r.view.note(&r.rows()), "No problems found.");
    assert_eq!(
        r.view.key(Nav::Ok, LIVE).store,
        Some(LibraryRequest::CheckStore)
    );
    // damaged: OK asks for OK again; every other key lets it be
    r.view.store.checked(StoreHealth::Damaged { marks: true });
    let label = |r: &Rig| r.focused().map(|x| x.label);
    assert_eq!(label(&r), Some(REPAIR.to_string()));
    for (away, back) in [
        (Nav::Up, Nav::Down),
        (Nav::Left, Nav::Right),
        (Nav::Back, Nav::Right),
        (Nav::Right, Nav::Right),
    ] {
        assert_eq!(r.view.key(Nav::Ok, LIVE).store, None);
        assert_eq!(label(&r), Some(SURE.to_string()));
        r.view.key(away, LIVE);
        r.view.key(back, LIVE);
        assert_eq!(label(&r), Some(REPAIR.to_string()), "{away:?}");
    }
    assert_eq!(r.view.key(Nav::Ok, LIVE).store, None);
    assert_eq!(
        r.view.key(Nav::Ok, LIVE).store,
        Some(LibraryRequest::RepairStore)
    );
    let row = r.focused().expect("the database's row");
    assert_eq!((row.label.as_str(), row.dim), (REPAIRING, true));
    assert_eq!(r.view.note(&r.rows()), "Tern restarts in a moment.");
    assert_eq!(r.view.key(Nav::Ok, LIVE).store, None);
}

#[test]
fn the_sections_names_alone_are_the_sections_and_name_the_one_shown() {
    let names = |v: &SettingsView| -> Vec<String> {
        v.sections().into_iter().map(|s| s.name).collect::<Vec<_>>()
    };
    let mut r = Rig::new();
    // as the core's settings are: every section in its place, the one shown by its name
    assert_eq!(r.view.section_names(), names(&r.view));
    assert!(r.view.section_names().len() > 3);
    for i in 0..r.view.section_names().len() + 1 {
        r.view.section = i;
        let name = r.view.sections().get(i).map(|s| s.name.clone());
        assert_eq!(r.view.on_sources(), name.as_deref() == Some(media::SECTION));
        assert_eq!(
            r.view.on_requests(),
            name.as_deref() == Some(requests::SECTION)
        );
        assert_eq!(r.view.on_ssh(), name.as_deref() == Some(ssh::SECTION));
        assert_eq!(
            r.view.on_wireguard(),
            name.as_deref() == Some(wireguard::SECTION)
        );
        // its rows are that section's
        let rows = name.map_or_else(Vec::new, |n| r.view.rows_of(&n, LIVE));
        assert_eq!(r.view.rows(LIVE), rows, "section {i}");
    }
    assert!((0..20).any(|i| {
        r.view.section = i;
        r.view.on_sources()
    }));
    // without the core's settings: the catalogue's sections and Media sources
    let mut bare = r.view.clone();
    bare.snap.settings.clear();
    assert_eq!(bare.section_names(), names(&bare));
    assert!(bare.section_names().len() < r.view.section_names().len());
    // a wizard's part: its one section
    for part in [TvPart::Sources, TvPart::Keys, TvPart::Arr] {
        r.view.enter_scope(part, LIVE);
        assert_eq!(r.view.section_names(), names(&r.view));
        assert_eq!(r.view.section_names(), [part.section()]);
        assert!(!r.view.on_ssh() && !r.view.on_wireguard());
        r.view.leave_scope();
    }
}

/// What works in LibreELEC's old sections as `v` shows them: a section that counts something
/// active, a row that is more than an old one or its headings.
fn works_in_libreelec(v: &SettingsView) -> Vec<String> {
    let mut found = Vec::new();
    for s in v.sections() {
        if !s.name.starts_with(words::LIBREELEC) {
            continue;
        }
        if s.active != 0 {
            found.push(format!("{}: {} active", s.name, s.active));
        }
        for row in v.rows_of(&s.name, LIVE) {
            let old = match row.kind {
                RowKind::Old | RowKind::Category | RowKind::Group => true,
                RowKind::Heading => row.label == "Inactive",
                RowKind::Setting | RowKind::Auto | RowKind::Warn | RowKind::Info => false,
            };
            if !old {
                found.push(format!("{}: {}", s.name, row.label));
            }
        }
    }
    found
}

/// The user, 2026-12-22: what works is never in a section named after LibreELEC, whatever
/// the state of SSH and WireGuard; a setting of the core's placed in one fails here.
#[test]
fn libreelec_s_sections_hold_inactive_rows_only_in_every_state() {
    use tern_api::setup::{
        SshPassword, SshSharing, WireGuardError, WireGuardProblem, WireGuardState, WireGuardTrouble,
    };
    for (key, section) in words::placed() {
        assert!(!section.starts_with(words::LIBREELEC), "{key}: {section}");
    }
    let mut r = Rig::new();
    let e = r.core.connect(tv());
    r.feed(e);
    let old = |v: &SettingsView| {
        let names = v.section_names();
        names
            .iter()
            .filter(|n| n.starts_with(words::LIBREELEC))
            .count()
    };
    assert_eq!(old(&r.view), 7, "they are there, to look into");
    let mut ssh = vec![SshView::default()];
    for on in [false, true] {
        for password in [
            SshPassword::Default,
            SshPassword::Changed,
            SshPassword::Unknown,
        ] {
            ssh.push(SshView {
                status: Some(SshStatus {
                    on,
                    password,
                    sharing: SshSharing::PasswordNeeded,
                }),
                ..SshView::default()
            });
        }
    }
    for change in [
        Change::Switch(true),
        Change::Switch(false),
        Change::Password,
    ] {
        ssh.push(SshView {
            pending: Some((SetupId(1), change)),
            ..ssh[4].clone()
        });
    }
    ssh.push(SshView {
        failed: Some(ssh::error(&SshError::Unavailable)),
        ..SshView::default()
    });
    let mut wg = vec![WireGuardView::default()];
    let mut say = |s: Result<WireGuardStatus, WireGuardError>| {
        let mut v = WireGuardView::default();
        v.answered(SetupId(1), &s, Duration::ZERO);
        wg.push(v);
    };
    say(Ok(WireGuardStatus::none()));
    say(Err(WireGuardError::Unavailable));
    let configs = [
        WireGuardConfig::Ok,
        WireGuardConfig::Invalid(WireGuardProblem::BadEndpoint),
    ];
    for (config, enabled) in configs.into_iter().flat_map(|c| [(c, false), (c, true)]) {
        for state in [
            WireGuardState::Off,
            WireGuardState::Connecting,
            WireGuardState::Connected,
            WireGuardState::Failed,
        ] {
            for trouble in [None, Some(WireGuardTrouble::NoHandshake)] {
                say(Ok(WireGuardStatus {
                    config,
                    enabled,
                    state,
                    trouble,
                    endpoint: Some("vpn.example.com:51820".to_string()),
                    handshake: None,
                    ignored: vec!["PostUp".to_string()],
                }));
            }
        }
    }
    let set_up = wg[3].clone();
    for change in [
        wireguard::Change::Switch(true),
        wireguard::Change::Switch(false),
        wireguard::Change::Remove,
    ] {
        let mut v = set_up.clone();
        v.pending = Some((SetupId(1), change));
        wg.push(v);
    }
    let mut v = set_up;
    v.sure = true;
    wg.push(v);
    for s in &ssh {
        for w in &wg {
            r.view.ssh = s.clone();
            r.view.wireguard = w.clone();
            assert_eq!(
                works_in_libreelec(&r.view),
                Vec::<String>::new(),
                "{s:?} {w:?}"
            );
            // Tern's own section has them all, and nothing inactive
            let own = r.view.rows_of(words::NETWORK, LIVE);
            for id in [
                RowId::WireGuard,
                RowId::Ssh,
                setting("network.wait_at_boot"),
            ] {
                assert!(own.iter().any(|x| x.id == id), "{id:?}: {s:?} {w:?}");
            }
            assert!(own.iter().all(|x| x.kind != RowKind::Old));
        }
    }
    // the core without its settings (an older one): Network is there with Tern's own rows
    r.view.snap.settings.clear();
    assert!(works_in_libreelec(&r.view).is_empty());
    assert!(r.view.section_names().contains(&words::NETWORK));
}

#[test]
fn a_setting_is_shown_with_the_change_on_its_way_and_as_it_is_without_one() {
    let mut r = Rig::new();
    // a text of the core's, as the fake has it
    let own = r
        .view
        .snap
        .settings
        .iter()
        .find(|s| matches!(s.value, Value::Text(_)))
        .expect("a text setting")
        .clone();
    let key = own.key.as_str();
    // nothing on its way: the snapshot's own, not a copy of it
    assert!(matches!(r.view.shown_of(&own), Cow::Borrowed(_)));
    assert_eq!(r.view.shown(key), Some(own.clone()));
    // changes asked: shown with the last of them, the snapshot as it was
    for (id, text) in [(98, "first"), (99, "second")] {
        r.view.asked(
            SettingsId(id),
            &Ask::Set {
                key: SettingKey::new(key),
                value: Value::Text(text.to_string()),
            },
        );
    }
    let shown = r.view.shown_of(&own);
    assert!(matches!(shown, Cow::Owned(_)));
    assert_eq!(shown.value, Value::Text("second".to_string()));
    assert_eq!(
        r.view.shown(key).map(|s| s.value),
        Some(shown.value.clone())
    );
    assert_eq!(r.view.snap.get(key), Some(&own));
    // and its row says so
    let row = r
        .view
        .core_rows(words::place(key).0, words::place(key).1, Some(LIVE))
        .into_iter()
        .find(|row| row.id == setting(key))
        .expect("its row");
    assert_eq!(row.value, words::value(&shown, &r.view.snap));
}

/// The picture cache's row: the size given after its slider, what the cache holds before it,
/// once the core said so.
#[test]
fn the_picture_cache_s_row_says_how_full_it_is() {
    let mut r = Rig::new();
    r.go("Media", &setting(CACHE_KEY));
    let row = r.focused().expect("the row");
    assert_eq!((row.value.as_str(), row.detail.as_str()), ("2048 MB", ""));
    let Control::Level { at, full: None } = row.control else {
        panic!("{:?}", row.control);
    };
    assert!((at - 0.125_f32.sqrt()).abs() < 1e-6);
    assert!(r.view.cache_used(512 << 20), "its words come");
    assert!(!r.view.cache_used((512 << 20) + 1000), "they read the same");
    let row = r.focused().expect("the row");
    assert_eq!(row.detail, "512 MB");
    assert_eq!(
        row.control,
        Control::Level {
            at,
            full: Some(512.0 / 2048.0 + 1000.0 / (2048.0 * 1_048_576.0))
        }
    );
    // next to nothing isn't nothing
    assert_eq!(
        (words::cached(0), words::cached(10)),
        ("0 MB".into(), "1 MB".into())
    );
}
