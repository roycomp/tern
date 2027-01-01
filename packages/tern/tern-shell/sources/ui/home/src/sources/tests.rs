// SPDX-License-Identifier: MIT
// Copyright (C) 2026-present Tern (https://github.com/roycomp/tern)

//! Media sources against the API's fake (its invented sources, one in each state): the list
//! and its states, adding a source, editing one (only what changed sent, the password only
//! when typed), a refusal said on the editor with nothing lost, Remove on OK twice, Back
//! discarding, and a password never in anything shown or debugged. Every host, path and name
//! here is made up.

use tern_api::fake::{FakeCore, FakeSources};

use super::*;
use crate::frost::Frost;
use crate::settings::{Control, Outcome, Pane, RowId, SettingsView};

const LIVE: Frost = Frost {
    percent: 50,
    fixed: false,
};
const T: Duration = Duration::from_secs(20);
/// A made-up password.
const SECRET: &str = "Hunter2Zebra";

/// Settings on Media sources and the fake behind it, carrying requests and answers as the
/// front does.
struct Rig {
    view: SettingsView,
    fake: FakeSources,
    sent: Vec<SourcesRequest>,
    toasts: Vec<String>,
}

impl Rig {
    fn new(fake: FakeSources) -> Rig {
        let mut view = SettingsView::new(FakeCore::new().settings());
        view.section = view
            .sections()
            .iter()
            .position(|s| s.name == SECTION)
            .expect("the section");
        let mut r = Rig {
            view,
            fake,
            sent: Vec::new(),
            toasts: Vec::new(),
        };
        r.poll(T);
        r.key(Nav::Right);
        assert_eq!(r.view.pane, Pane::Rows);
        r
    }

    fn send(&mut self, q: SourcesRequest) {
        self.sent.push(q.clone());
        for e in self.fake.request(&q) {
            if let Some(t) = self.view.sources_event(e, T, LIVE) {
                self.toasts.push(t);
            }
        }
    }

    /// The section shows at `now`: the list asked when due, and answered.
    fn poll(&mut self, now: Duration) {
        if let Some(q) = self.view.sources.poll(true, now) {
            self.send(q);
        }
    }

    fn key(&mut self, nav: Nav) -> Outcome {
        let out = self.view.key_at(nav, LIVE, T);
        if let Some(q) = out.sources.clone() {
            self.send(q);
        }
        if let Some(t) = &out.toast {
            self.toasts.push(t.clone());
        }
        out
    }

    fn rows(&self) -> Vec<crate::settings::Row> {
        self.view.rows(LIVE)
    }

    /// The focus on the row `id`, by Up and Down.
    fn go(&mut self, id: &RowId) {
        for _ in 0..20 {
            if self.rows().get(self.view.row).map(|r| &r.id) == Some(id) {
                return;
            }
            self.key(Nav::Down);
        }
        panic!("no row {id:?}");
    }

    fn editor(&self) -> &Editor {
        self.view.sources.editor.as_ref().expect("the editor")
    }

    /// The editor's focus on `field`.
    fn focus_on(&mut self, field: Field) {
        let Some(at) = self.editor().fields().iter().position(|f| *f == field) else {
            panic!("no field {field:?}");
        };
        while self.editor().focus > at {
            self.key(Nav::Up);
        }
        while self.editor().focus < at {
            self.key(Nav::Down);
        }
    }

    /// `field` typed afresh: the keyboard opened, its text cleared, `text` typed, Done.
    fn type_field(&mut self, field: Field, text: &str) {
        self.focus_on(field);
        self.key(Nav::Ok);
        // Clear: a fresh keyboard on the same layout (its own key is tested in `keyboard`)
        if let Some(ed) = self.view.sources.editor.as_mut()
            && let Some((_, kb)) = ed.entry.as_mut()
        {
            *kb = Keyboard::new(kb.layout, kb.mask, "");
        }
        for c in text.chars() {
            self.key(Nav::Char(c));
        }
        self.done();
        assert!(self.view.sources.keyboard().is_none(), "Done closed it");
    }

    /// The keyboard's Done pressed, reached by the arrows.
    fn done(&mut self) {
        for _ in 0..8 {
            self.key(Nav::Down);
        }
        for _ in 0..6 {
            let on_done = self.view.sources.keyboard().is_some_and(|kb| {
                kb.caps()
                    .iter()
                    .any(|c| c.focused && c.cap == crate::keyboard::Cap::Done)
            });
            if on_done {
                break;
            }
            self.key(Nav::Right);
        }
        self.key(Nav::Ok);
    }

    /// The kind chosen in the type's list.
    fn choose(&mut self, kind: SourceKind) {
        self.focus_on(Field::Type);
        self.key(Nav::Ok);
        assert!(self.editor().choosing.is_some());
        self.key(if kind == SourceKind::Smb {
            Nav::Down
        } else {
            Nav::Up
        });
        self.key(Nav::Ok);
        assert_eq!(self.editor().kind, kind);
    }
}

fn source(r: &Rig, name: &str) -> SourceInfo {
    r.fake
        .sources()
        .iter()
        .find(|s| s.name.as_str() == name)
        .cloned()
        .expect("the source")
}

/// A source the system hasn't set up says so: it isn't waiting to be used.
#[test]
fn a_source_not_set_up_yet_says_it_isn_t_connected() {
    assert_eq!(
        state_word(&SourceState::NotConnected),
        (Dot::Offline, "Not connected yet")
    );
    let s = SourceInfo {
        name: SourceName::new("films").expect("valid"),
        kind: SourceKind::Nfs,
        host: "nas.example.test".into(),
        path: "/srv/films".into(),
        user: None,
        password_set: false,
        state: SourceState::NotConnected,
        from_image: false,
    };
    assert_eq!(
        note(&s),
        "Not connected yet: Tern tries again by itself; if this stays, restart Tern. OK edits it"
    );
}

#[test]
fn the_list_shows_each_source_with_its_state_and_add_under_them() {
    let r = Rig::new(FakeSources::new());
    let section = &r.view.sections()[r.view.section];
    assert_eq!((section.name.as_str(), section.active), (SECTION, 4));
    let rows = r.rows();
    let shown: Vec<(String, String, Control, String)> = rows
        .iter()
        .filter(|x| matches!(x.id, RowId::Source(_)))
        .map(|x| {
            (
                x.label.clone(),
                x.value.clone(),
                x.control,
                x.detail.clone(),
            )
        })
        .collect();
    let from = "from the image".to_string();
    assert_eq!(
        shown,
        vec![
            (
                "films \u{b7} NFS nas.example.test /srv/films".into(),
                "Mounted".into(),
                Control::State(Dot::Mounted),
                from.clone()
            ),
            (
                "shows \u{b7} SMB 192.0.2.20 media/shows".into(),
                "Waiting for first use".into(),
                Control::State(Dot::Waiting),
                from.clone()
            ),
            (
                "music \u{b7} SMB files.example.test music".into(),
                "Offline".into(),
                Control::State(Dot::Offline),
                from.clone()
            ),
            (
                "old \u{b7} NFS 2001:db8::5 /srv/media/old".into(),
                "Invalid".into(),
                Control::State(Dot::Invalid),
                from
            ),
        ]
    );
    // the invalid one's reason under the rows
    let old = rows
        .iter()
        .find(|x| x.id == RowId::Source("old".into()))
        .expect("old");
    assert_eq!(old.note, "Invalid: the host can't be reached. OK edits it");
    assert_eq!(rows.last().map(|x| x.id.clone()), Some(RowId::AddSource));
    assert_eq!(rows.last().map(|x| x.label.as_str()), Some("Add a source"));
}

#[test]
fn an_empty_list_says_so_and_offers_add() {
    let r = Rig::new(FakeSources::empty());
    let rows = r.rows();
    assert_eq!(rows.len(), 2);
    assert_eq!(rows[0].label, NONE_YET);
    assert!(!rows[0].focusable());
    assert_eq!(rows[1].id, RowId::AddSource);
    assert_eq!(r.view.row, 1, "the focus on Add");
    // before the first answer: it is being read
    let mut v = SettingsView::new(FakeCore::new().settings());
    v.section = 1;
    assert_eq!(v.rows(LIVE)[0].label, LOOKING);
}

#[test]
fn a_source_is_added_through_the_editor() {
    let mut r = Rig::new(FakeSources::empty());
    r.key(Nav::Ok);
    let ed = r.editor();
    assert!(ed.original.is_none());
    assert_eq!(
        ed.fields(),
        [
            Field::Type,
            Field::Host,
            Field::Path,
            Field::Name,
            Field::Save
        ],
        "no Browse or Remove for a source not saved"
    );
    r.choose(SourceKind::Smb);
    assert_eq!(
        r.editor().fields(),
        [
            Field::Type,
            Field::Host,
            Field::Path,
            Field::User,
            Field::Name,
            Field::Save
        ],
        "a guest: no password"
    );
    r.focus_on(Field::Path);
    assert_eq!(
        r.editor().hint(),
        "The share and the folder in it, like media/films"
    );
    r.type_field(Field::Host, "nas.example.test");
    r.type_field(Field::Path, "media/films");
    r.type_field(Field::User, "viewer");
    r.type_field(Field::Password, SECRET);
    assert_eq!(
        r.editor().rows()[4],
        EditRow {
            field: Field::Password,
            label: "Password",
            value: "Set".into()
        }
    );
    r.type_field(Field::Name, "films");
    r.focus_on(Field::Save);
    r.key(Nav::Ok);
    let Some(SourcesRequest::Add { draft, .. }) = r.sent.last() else {
        panic!("an Add: {:?}", r.sent.last());
    };
    assert_eq!(draft.name.as_str(), "films");
    assert_eq!(
        (draft.kind, draft.host.as_str(), draft.path.as_str()),
        (SourceKind::Smb, "nas.example.test", "media/films")
    );
    assert_eq!(draft.user.as_deref(), Some("viewer"));
    assert_eq!(
        draft.password.as_ref().map(SecretText::expose),
        Some(SECRET)
    );
    // made: the editor closes, the list has it, it is said
    assert!(r.view.sources.editor.is_none());
    assert_eq!(r.view.sources.sources().len(), 1);
    assert!(source(&r, "films").password_set);
    assert_eq!(
        r.toasts.last().map(String::as_str),
        Some("films added: it is mounted when first used")
    );
}

#[test]
fn an_edit_sends_what_changed_and_the_password_only_when_typed() {
    let mut r = Rig::new(FakeSources::new());
    r.go(&RowId::Source("shows".into()));
    r.key(Nav::Ok);
    assert_eq!(r.editor().title(), "shows");
    assert!(
        !r.editor().fields().contains(&Field::Name),
        "the name is fixed"
    );
    // nothing changed: nothing asked
    r.focus_on(Field::Save);
    r.key(Nav::Ok);
    assert!(
        r.sent
            .iter()
            .all(|q| matches!(q, SourcesRequest::List { .. }))
    );
    assert_eq!(r.toasts.last().map(String::as_str), Some("Nothing changed"));
    // the path changed: an Update of shows, its password kept (none sent)
    r.type_field(Field::Path, "media/series");
    r.focus_on(Field::Save);
    r.key(Nav::Ok);
    let Some(SourcesRequest::Update { name, draft, .. }) = r.sent.last().cloned() else {
        panic!("an Update");
    };
    assert_eq!(name.as_str(), "shows");
    let was = SourceDraft {
        name: name.clone(),
        kind: SourceKind::Smb,
        host: "192.0.2.20".into(),
        path: "media/series".into(),
        user: Some("viewer".into()),
        password: None,
    };
    assert_eq!(draft, was);
    let now = source(&r, "shows");
    assert!(now.password_set && now.path == "media/series" && !now.from_image);
    // a password typed: sent; then cleared: sent empty
    r.go(&RowId::Source("shows".into()));
    r.key(Nav::Ok);
    r.type_field(Field::Password, SECRET);
    r.focus_on(Field::Save);
    r.key(Nav::Ok);
    let Some(SourcesRequest::Update { draft, .. }) = r.sent.last() else {
        panic!("an Update");
    };
    assert_eq!(
        draft.password.as_ref().map(SecretText::expose),
        Some(SECRET)
    );
    r.go(&RowId::Source("shows".into()));
    r.key(Nav::Ok);
    r.focus_on(Field::ClearPassword);
    r.key(Nav::Ok);
    assert_eq!(r.editor().rows()[4].value, "Not set");
    assert!(!r.editor().fields().contains(&Field::ClearPassword));
    r.focus_on(Field::Save);
    r.key(Nav::Ok);
    let Some(SourcesRequest::Update { draft, .. }) = r.sent.last() else {
        panic!("an Update");
    };
    assert_eq!(draft.password, Some(SecretText::default()));
    assert!(!source(&r, "shows").password_set);
}

#[test]
fn a_refusal_is_said_on_the_editor_and_nothing_is_lost() {
    let mut r = Rig::new(FakeSources::new());
    r.go(&RowId::AddSource);
    r.key(Nav::Ok);
    r.type_field(Field::Host, "nas.example.test");
    r.type_field(Field::Path, "/srv/more");
    r.type_field(Field::Name, "films");
    r.focus_on(Field::Save);
    r.key(Nav::Ok);
    // the core's: a source has that name
    assert!(matches!(r.sent.last(), Some(SourcesRequest::Add { .. })));
    let ed = r.editor();
    assert_eq!(
        ed.error.as_deref(),
        Some("A source has that name already: choose another")
    );
    assert_eq!(
        (ed.host.as_str(), ed.path.as_str(), ed.name.as_str()),
        ("nas.example.test", "/srv/more", "films")
    );
    // checked before asking: a host Tern doesn't take, nothing sent
    let sent = r.sent.len();
    r.type_field(Field::Name, "more");
    assert_eq!(r.editor().error, None, "an edit clears the line");
    r.type_field(Field::Host, "nas_box");
    r.focus_on(Field::Save);
    r.key(Nav::Ok);
    assert_eq!(r.sent.len(), sent);
    assert_eq!(
        r.editor().error.as_deref(),
        Some(refusal(&SourcesError::BadHost)).as_deref()
    );
    // the box's storage refuses: said, kept
    r.type_field(Field::Host, "nas.example.test");
    r.fake.fail_writes(true);
    r.focus_on(Field::Save);
    r.key(Nav::Ok);
    assert_eq!(
        r.editor().error.as_deref(),
        Some("The list couldn't be saved on the box: try again")
    );
    r.fake.fail_writes(false);
    r.key(Nav::Ok);
    assert!(r.view.sources.editor.is_none());
    assert_eq!(r.view.sources.sources().len(), 5);
}

#[test]
fn remove_needs_ok_twice_and_says_the_files_are_untouched() {
    let mut r = Rig::new(FakeSources::new());
    r.go(&RowId::Source("music".into()));
    r.key(Nav::Ok);
    r.focus_on(Field::Remove);
    assert!(
        r.editor()
            .hint()
            .contains("the files on the share are never touched")
    );
    r.key(Nav::Ok);
    assert!(r.editor().sure);
    assert_eq!(r.editor().rows().last().map(|x| x.label), Some(SURE));
    assert!(
        !r.sent
            .iter()
            .any(|q| matches!(q, SourcesRequest::Remove { .. }))
    );
    // moving off forgets it
    r.key(Nav::Up);
    r.key(Nav::Down);
    assert!(!r.editor().sure);
    r.key(Nav::Ok);
    r.key(Nav::Ok);
    assert!(matches!(
        r.sent.last(),
        Some(SourcesRequest::Remove { name, .. }) if name.as_str() == "music"
    ));
    assert!(r.view.sources.editor.is_none());
    assert_eq!(r.view.sources.sources().len(), 3);
    assert_eq!(
        r.toasts.last().map(String::as_str),
        Some("music removed from Tern; nothing on the share was touched")
    );
    assert!(
        !r.rows()
            .iter()
            .any(|x| x.id == RowId::Source("music".into()))
    );
}

#[test]
fn back_closes_the_editor_and_keeps_nothing() {
    let mut r = Rig::new(FakeSources::new());
    r.key(Nav::Ok);
    r.type_field(Field::Host, "other.example.test");
    r.key(Nav::Ok);
    assert!(r.view.sources.keyboard().is_some());
    r.key(Nav::Back);
    assert!(
        r.view.sources.keyboard().is_none(),
        "Back leaves the keyboard first"
    );
    assert!(r.view.sources.editor.is_some());
    r.key(Nav::Back);
    assert!(r.view.sources.editor.is_none());
    assert_eq!(r.view.pane, Pane::Rows);
    assert!(
        r.sent
            .iter()
            .all(|q| matches!(q, SourcesRequest::List { .. }))
    );
    assert_eq!(source(&r, "films").host, "nas.example.test");
    // opened again: as the list has it
    r.key(Nav::Ok);
    assert_eq!(r.editor().host, "nas.example.test");
    // Browse asks the browser on the source's folder
    r.focus_on(Field::Browse);
    let out = r.key(Nav::Ok);
    assert_eq!(
        out.browse.map(|n| n.folder()),
        Some("/storage/network/films".into())
    );
}

#[test]
fn the_list_is_polled_only_while_asked_to_and_changes_ask_at_once() {
    let mut v = SourcesView::new();
    assert_eq!(v.poll(false, T), None);
    let Some(SourcesRequest::List { id }) = v.poll(true, T) else {
        panic!("asked at once");
    };
    assert_eq!(
        v.poll(true, T + POLL),
        None,
        "not twice while one is on its way"
    );
    v.on_event(
        SourcesEvent::Sources {
            id,
            sources: Ok(Vec::new()),
        },
        T,
    );
    assert_eq!(v.deadline(), Some(T + POLL));
    assert_eq!(v.poll(true, T + POLL - Duration::from_millis(1)), None);
    assert!(v.poll(true, T + POLL).is_some());
    // a change said: asked at once
    let mut v = SourcesView::new();
    let Some(SourcesRequest::List { id }) = v.poll(true, T) else {
        panic!("asked");
    };
    v.on_event(
        SourcesEvent::Sources {
            id,
            sources: Ok(Vec::new()),
        },
        T,
    );
    v.on_event(SourcesEvent::Changed, T + Duration::from_secs(1));
    assert!(v.poll(true, T + Duration::from_secs(1)).is_some());
    // closed: nothing more, and no deadline
    assert_eq!(v.poll(false, T + Duration::from_secs(9)), None);
    assert_eq!(v.deadline(), None);
    assert!(!v.polling());
}

#[test]
fn a_password_is_never_in_anything_shown_or_debugged() {
    let mut r = Rig::new(FakeSources::new());
    r.go(&RowId::Source("shows".into()));
    r.key(Nav::Ok);
    r.focus_on(Field::Password);
    r.key(Nav::Ok);
    for c in SECRET.chars() {
        r.key(Nav::Char(c));
        let kb = r.view.sources.keyboard().expect("open");
        assert!(kb.shown().chars().all(|c| c == crate::keyboard::DOT));
    }
    let debug = format!("{:?}", r.view);
    assert!(!debug.contains(SECRET) && !debug.contains("Hunter"));
    r.done();
    r.focus_on(Field::Save);
    r.key(Nav::Ok);
    let q = r.sent.last().expect("an Update");
    assert!(!format!("{q:?}").contains(SECRET));
    for x in r.rows() {
        assert!(!format!("{x:?}").contains(SECRET));
    }
    assert!(r.toasts.iter().all(|t| !t.contains(SECRET)));
    assert!(!format!("{:?}", r.view).contains(SECRET));
}
