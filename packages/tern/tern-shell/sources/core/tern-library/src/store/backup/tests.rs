// SPDX-License-Identifier: MIT
// Copyright (C) 2026-present Tern (https://github.com/roycomp/tern)

//! The marks and the choices taken from one library and put back on it, on what became of it,
//! and on another whose scans find the files under other ids and another folder.

use std::collections::BTreeMap;
use std::sync::atomic::AtomicBool;

use super::*;
use crate::scan;
use crate::scan::tests::Fake;
use crate::store::MIGRATIONS;
use crate::store::meta::{PictureRef, TitleRecord};
use crate::testutil::{Scratch, no_sqlite};

const A: &str = "/media/a";
const B: &str = "/storage/network/b";

/// A library, and the folders it scans.
struct Rig {
    lib: Library,
    folders: BTreeMap<String, BTreeMap<String, u64>>,
    now: i64,
    _scratch: Scratch,
}

/// The files of the folder most tests have: films (one of two versions, one of two parts),
/// episodes (one file of two, two known by date, two by their files' names only), and one that
/// is nothing.
const FILES: [(&str, u64); 14] = [
    (
        "Films/Ten Lanterns (1999)/Ten Lanterns (1999) 1080p.mkv",
        10,
    ),
    (
        "Films/Ten Lanterns (1999)/Ten Lanterns (1999) 2160p HDR.mkv",
        11,
    ),
    ("Films/Salt Road (2004)/Salt Road (2004) cd1.avi", 12),
    ("Films/Salt Road (2004)/Salt Road (2004) cd2.avi", 13),
    ("Films/Low Water (2011).mkv", 14),
    ("TV/Harbour/Season 1/Harbour S01E01.mkv", 20),
    ("TV/Harbour/Season 1/Harbour S01E02.mkv", 21),
    ("TV/Harbour/Season 1/Harbour S01E03E04.mkv", 22),
    ("TV/Harbour/Season 2/Harbour S02E01.mkv", 23),
    ("TV/Evening Talk/Evening.Talk.2026.03.04.mkv", 30),
    ("TV/Evening Talk/Evening.Talk.2026.03.05.mkv", 31),
    ("TV/Evening Talk/Evening Talk - Pilot.mkv", 32),
    ("TV/Evening Talk/Evening Talk - Reunion.mkv", 33),
    ("holiday clip.mp4", 40),
];

fn state(position: i64, watched: bool, last: Option<i64>, plays: i64) -> State {
    State {
        position_ms: position,
        duration_ms: (position > 0).then_some(position * 2 + 1),
        watched,
        last_played: last,
        play_count: plays,
    }
}

impl Rig {
    fn new(tag: &str) -> Option<Rig> {
        if no_sqlite() {
            return None;
        }
        let scratch = Scratch::new(&format!("backup-{tag}"));
        Some(Rig {
            lib: Library::open(&scratch.0).expect("open"),
            folders: BTreeMap::new(),
            now: 1_000_000,
            _scratch: scratch,
        })
    }

    /// The common files at `root`, scanned.
    fn filled(tag: &str, root: &str) -> Option<Rig> {
        let mut rig = Rig::new(tag)?;
        for (path, size) in FILES {
            rig.put(root, path, size);
        }
        rig.scan();
        Some(rig)
    }

    fn put(&mut self, root: &str, path: &str, size: u64) {
        let files = self.folders.entry(root.into()).or_default();
        files.insert(path.into(), size);
    }

    fn take(&mut self, root: &str, path: &str) {
        let files = self.folders.get_mut(root).expect("a folder");
        assert!(files.remove(path).is_some(), "{path}");
    }

    /// Every folder scanned, a day later.
    fn scan(&mut self) {
        self.now += 86_400;
        for (root, files) in &self.folders {
            let files: Vec<(&str, u64, i64)> = files
                .iter()
                .map(|(path, size)| (path.as_str(), *size, *size as i64))
                .collect();
            let mut disk = Fake::new(&files);
            disk.root = PathBuf::from(root);
            let ctl = AtomicBool::new(false);
            scan::scan(&mut self.lib, &mut disk, Path::new(root), self.now, &ctl).expect("a scan");
        }
    }

    fn file(&mut self, root: &str, path: &str) -> FileId {
        self.lib
            .file_at(&Path::new(root).join(path))
            .expect("asked")
            .unwrap_or_else(|| panic!("no {path}"))
    }

    fn mark(&mut self, root: &str, path: &str, state: State) {
        let file = self.file(root, path);
        self.lib.put_state(file, &state).expect("marked");
    }

    fn state(&mut self, root: &str, path: &str) -> State {
        let file = self.file(root, path);
        self.lib.state(file).expect("read")
    }

    /// The group of the file at `path` matched to TMDB's `tmdb`, as the matcher does it.
    fn matched(&mut self, root: &str, path: &str, tmdb: i64, title: &str, year: u16) -> i64 {
        let file = self.file(root, path);
        let (item, _) = self.lib.item(file).expect("read").expect("there");
        let (group, _) = item.group.expect("in a group");
        let kind = match item.what {
            crate::recognise::Recognised::Film(_) => TitleKind::Film,
            _ => TitleKind::Show,
        };
        let id = self
            .lib
            .put_title(kind, &record(tmdb, title, year), "en", self.now)
            .expect("kept");
        self.lib.set_matched(group, id, self.now).expect("matched");
        id
    }

    /// The common films and shows matched, but for Low Water and what has no name.
    fn match_all(&mut self, root: &str) {
        self.matched(root, FILES[0].0, 71, "Ten Lanterns", 1999);
        self.matched(root, FILES[2].0, 72, "The Salt Road", 2004);
        self.matched(root, FILES[5].0, 81, "Harbour", 2015);
        self.matched(root, FILES[9].0, 82, "Evening Talk", 2020);
    }

    /// Different marks on every second file, and one kind of each.
    fn mark_some(&mut self, root: &str) {
        for (i, (path, _)) in FILES.iter().enumerate() {
            let i = i as i64;
            let to = match i % 4 {
                0 => state(0, true, Some(5_000 + i), 1 + i),
                1 => state(60_000 + i, false, Some(6_000 + i), 0),
                2 => continue,
                _ => state(0, false, Some(7_000 + i), 2),
            };
            self.mark(root, path, to);
        }
    }

    /// Every file there with its marks, by its path below its folder.
    fn all(&mut self) -> BTreeMap<String, State> {
        let (now, _) = self.lib.transaction(Library::marks_now).expect("read");
        let below = |path: &[u8]| {
            let path = String::from_utf8(path.to_vec()).expect("text");
            let root = [A, B].into_iter().find(|r| path.starts_with(r));
            path[root.expect("a folder").len() + 1..].to_string()
        };
        now.into_iter()
            .filter(|n| n.there)
            .map(|n| (below(&n.mark.path), n.mark.state))
            .collect()
    }

    fn waiting(&mut self) -> usize {
        self.count("SELECT count(*) FROM waiting_marks")
    }

    fn count(&mut self, sql: &'static str) -> usize {
        usize::try_from(self.lib.pragma_int(sql).expect("counted")).expect("a count")
    }

    /// Restored, after a look that says the same and changes nothing.
    fn restore(&mut self, marks: &[Mark]) -> (u32, u32, u32) {
        let (before, waiting) = (self.all(), self.waiting());
        let look = self.lib.look_marks(marks).expect("looked");
        assert_eq!((self.all(), self.waiting()), (before.clone(), waiting));
        let did = self.lib.restore_marks(marks).expect("restored");
        assert_eq!(look, did);
        let again = self.lib.look_marks(marks).expect("looked");
        assert_eq!((again.changed, again.gone), (0, did.gone), "{did:?}");
        (did.changed, did.gone, did.since)
    }
}

fn record(tmdb: i64, title: &str, year: u16) -> TitleRecord {
    let picture = |path: String, size| Some(PictureRef { path, size });
    TitleRecord {
        tmdb,
        title: title.into(),
        year: Some(year),
        poster: picture(format!("/poster{tmdb}.jpg"), POSTER),
        backdrop: picture(format!("/backdrop{tmdb}.jpg"), "w1280"),
        ..TitleRecord::default()
    }
}

#[test]
fn each_title_is_as_it_was_and_those_since_keep_theirs() {
    let Some(mut rig) = Rig::filled("exact", A) else {
        return;
    };
    rig.match_all(A);
    rig.mark_some(A);
    let before = rig.all();
    let marks = rig.lib.marks().expect("taken");
    assert_eq!(marks.len(), FILES.len());
    assert_eq!(rig.restore(&marks), (0, 0, 0), "nothing changed since");
    assert_eq!(rig.all(), before);

    // watched since, begun again, no longer watched, all of it lost
    rig.mark(A, FILES[2].0, state(0, true, Some(9_000), 1));
    rig.mark(A, FILES[0].0, state(1_000, false, Some(9_001), 1));
    rig.mark(A, FILES[4].0, State::default());
    rig.mark(A, FILES[8].0, state(0, true, Some(9_002), 7));
    // added since: a film, and an episode of a show there was
    rig.put(A, "Films/Paper Boats (2020).mkv", 50);
    rig.put(A, "TV/Harbour/Season 2/Harbour S02E02.mkv", 51);
    rig.put(A, "TV/Harbour/Season 2/Harbour S02E03.mkv", 52);
    rig.scan();
    let since = state(0, true, Some(9_003), 1);
    rig.mark(A, "Films/Paper Boats (2020).mkv", since);
    rig.mark(A, "TV/Harbour/Season 2/Harbour S02E02.mkv", since);
    assert_eq!(rig.restore(&marks), (4, 0, 2));
    let mut wanted = before.clone();
    wanted.insert("Films/Paper Boats (2020).mkv".into(), since);
    wanted.insert("TV/Harbour/Season 2/Harbour S02E02.mkv".into(), since);
    wanted.insert(
        "TV/Harbour/Season 2/Harbour S02E03.mkv".into(),
        State::default(),
    );
    assert_eq!(rig.all(), wanted);
    assert_eq!(rig.waiting(), 0);

    // every mark lost, as a damaged database loses them
    rig.lib
        .conn
        .execute_batch("DELETE FROM user_state")
        .expect("lost");
    // the two versions of the one film are one title
    assert_eq!(rig.restore(&marks).0, 10);
    assert!(before.iter().all(|(path, s)| rig.all()[path] == *s));
}

/// Another box: every file under another id and another folder, the marks restored before the
/// scan (they wait), or after it.
#[test]
fn another_box_with_another_folder_gets_them_all() {
    for (tag, first, matched) in [
        ("after", false, true),
        ("before", true, true),
        ("before-names", true, false),
        ("after-names", false, false),
    ] {
        let Some(mut old) = Rig::filled("old", A) else {
            return;
        };
        old.match_all(A);
        old.mark_some(A);
        let (before, marks) = (old.all(), old.lib.marks().expect("taken"));
        let titles = marks.iter().filter(|m| m.state.marked()).count() as u32;

        let Some(mut new) = Rig::new(tag) else {
            return;
        };
        // ids of their own
        new.put(B, "Films/Another (1980).mkv", 5);
        new.scan();
        if first {
            // the two versions of the one film are one title
            assert_eq!(new.restore(&marks), (0, titles - 1, 0), "{tag}");
            assert_eq!(new.waiting(), titles as usize, "{tag}");
        }
        for (path, size) in FILES.iter().rev() {
            new.put(B, path, *size);
        }
        new.scan();
        if matched {
            new.match_all(B);
        }
        if !first {
            assert_eq!(new.restore(&marks), (titles - 1, 0, 0), "{tag}");
        }
        assert_eq!(new.waiting(), 0, "{tag}");
        let mut after = new.all();
        assert_eq!(
            after.remove("Films/Another (1980).mkv"),
            Some(State::default())
        );
        assert_eq!(after, before, "{tag}");
        // and they are its own: a scan changes nothing more
        new.scan();
        assert_eq!(new.waiting(), 0, "{tag}");
    }
}

/// A film under another name than then, known by TMDB's id alone; not a film of the same name
/// with another id.
#[test]
fn a_title_is_known_by_its_id_before_its_name() {
    let Some(mut rig) = Rig::new("ids") else {
        return;
    };
    rig.put(A, "Lanterns (1999).mkv", 1);
    rig.put(A, "Crossing (2010).mkv", 2);
    rig.scan();
    rig.matched(A, "Lanterns (1999).mkv", 71, "Ten Lanterns", 1999);
    rig.matched(A, "Crossing (2010).mkv", 73, "Crossing", 2010);
    let (one, two) = (state(0, true, Some(10), 1), state(500, false, Some(20), 0));
    rig.mark(A, "Lanterns (1999).mkv", one);
    rig.mark(A, "Crossing (2010).mkv", two);
    let marks = rig.lib.marks().expect("taken");

    let Some(mut new) = Rig::new("ids-new") else {
        return;
    };
    assert_eq!(new.restore(&marks), (0, 2, 0));
    new.put(B, "Zehn Laternen (1999).mkv", 7);
    new.scan();
    assert_eq!(new.waiting(), 2, "not known yet");
    new.matched(B, "Zehn Laternen (1999).mkv", 71, "Ten Lanterns", 1999);
    assert_eq!(new.waiting(), 1);
    assert_eq!(new.state(B, "Zehn Laternen (1999).mkv"), one);
    // the name of the one, the id of no other: matched before its marks are looked for
    new.put(B, "Kreuzung (2010).mkv", 8);
    new.scan();
    new.matched(B, "Kreuzung (2010).mkv", 74, "Crossing", 2010);
    assert_eq!(new.state(B, "Kreuzung (2010).mkv"), State::default());
    assert_eq!(new.waiting(), 1);
    assert_eq!(new.restore(&marks), (0, 1, 0));
}

#[test]
fn marks_wait_until_their_title_is_back_and_yield_to_its_own() {
    let Some(mut rig) = Rig::filled("wait", A) else {
        return;
    };
    rig.match_all(A);
    rig.mark_some(A);
    let marks = rig.lib.marks().expect("taken");
    let (harbour, water, clip) = (FILES[5].0, FILES[4].0, FILES[13].0);
    let was = [harbour, water, clip].map(|p| rig.state(A, p));
    assert!(was.iter().all(State::marked));
    for path in [harbour, water, clip] {
        rig.take(A, path);
    }
    rig.scan();
    assert_eq!(rig.restore(&marks), (0, 3, 0));
    assert_eq!(rig.waiting(), 3);
    // the rows of the missing go after a while; what waits doesn't
    rig.lib.drop_missing(i64::MAX).expect("dropped");
    assert_eq!(rig.waiting(), 3);
    // a backup made now has them too, and another box gets them from that
    let later = rig.lib.marks().expect("taken");
    assert_eq!(later.iter().filter(|m| m.waiting).count(), 3);
    assert_eq!(rig.restore(&later), (0, 3, 0));

    // back at its path; back elsewhere; back with marks of its own by then
    rig.put(A, harbour, 20);
    rig.put(B, "Low Water (2011) 2160p.mkv", 99);
    rig.scan();
    assert_eq!(rig.state(A, harbour), was[0]);
    let elsewhere = State {
        duration_ms: None,
        ..was[1]
    };
    assert_eq!(rig.state(B, "Low Water (2011) 2160p.mkv"), elsewhere);
    assert_eq!(rig.waiting(), 1);
    // played before the scan finds it: the row is made as the scan makes it, then marked
    rig.put(A, clip, 40);
    rig.scan();
    assert_eq!((rig.state(A, clip), rig.waiting()), (was[2], 0));

    // a title that waited when the backup was made, with marks of its own now
    let own = state(0, true, Some(99_999), 3);
    rig.mark(A, harbour, own);
    let (changed, gone, since) = rig.restore(&later);
    assert_eq!((changed, gone, since), (0, 0, 1));
    assert_eq!(rig.state(A, harbour), own);
}

/// A file that comes with a row of marks before what waits is looked for keeps its own; not
/// watched, said by the user, is its own too.
#[test]
fn what_the_user_did_since_isn_t_undone_by_what_waits() {
    let Some(mut rig) = Rig::filled("own", A) else {
        return;
    };
    let path = FILES[4].0;
    rig.mark(A, path, state(0, true, Some(10), 1));
    let marks = rig.lib.marks().expect("taken");
    rig.take(A, path);
    rig.scan();
    rig.lib.drop_missing(i64::MAX).expect("dropped");
    assert_eq!(rig.restore(&marks), (0, 1, 0));
    rig.lib
        .conn
        .execute_batch("UPDATE waiting_marks SET path = x'2f78', path_only = 1")
        .expect("another path's only");
    rig.put(A, path, 14);
    rig.scan();
    assert_eq!(rig.state(A, path), State::default(), "not by its name");
    let file = rig.file(A, path);
    rig.lib.set_watched(file, false, 20).expect("said");
    rig.lib
        .conn
        .execute_batch("UPDATE waiting_marks SET path_only = 0")
        .expect("by its name again");
    rig.lib.settle(file).expect("settled");
    assert_eq!(rig.state(A, path), State::default());
    assert_eq!(rig.waiting(), 0);
}

#[test]
fn a_film_s_versions_come_and_go() {
    let (hd, uhd) = (FILES[0].0, FILES[1].0);
    let (watched, begun) = (
        state(0, true, Some(900), 2),
        state(700, false, Some(100), 0),
    );
    let none = State::default();
    let other = "Films/Ten Lanterns (1999)/Ten Lanterns (1999) 720p.mkv";
    let without = |s: State| State {
        duration_ms: None,
        ..s
    };
    // what each had then; which of the two are there now; each's marks after
    for (n, (then, hd_there, uhd_there, want)) in [
        ([watched, begun], true, true, [watched, begun]),
        // the one played last is gone: the other had marks of its own
        ([watched, begun], false, true, [none, begun]),
        // or had none: the film was watched, so it is
        ([watched, none], false, true, [none, without(watched)]),
        ([none, watched], true, false, [without(watched), none]),
    ]
    .into_iter()
    .enumerate()
    {
        let Some(mut rig) = Rig::filled(&format!("versions-{n}"), A) else {
            return;
        };
        rig.match_all(A);
        rig.mark(A, hd, then[0]);
        rig.mark(A, uhd, then[1]);
        let marks = rig.lib.marks().expect("taken");
        // a version come since shows nothing the film didn't
        rig.put(A, other, 9);
        for (path, there) in [(hd, hd_there), (uhd, uhd_there)] {
            if !there {
                rig.take(A, path);
            }
        }
        rig.scan();
        rig.lib.drop_missing(i64::MAX).expect("dropped");
        rig.mark(A, other, state(0, true, Some(9_999), 1));
        let (_, gone, since) = rig.restore(&marks);
        assert_eq!((gone, since), (0, 0), "{n}");
        let marked: Vec<State> = [hd, uhd, other]
            .iter()
            .filter_map(|p| rig.all().get(*p).copied())
            .filter(State::marked)
            .collect();
        for (path, there, want) in [(hd, hd_there, want[0]), (uhd, uhd_there, want[1])] {
            if there && n != 2 && n != 3 {
                assert_eq!(rig.state(A, path), want, "{n}: {path}");
            }
        }
        match n {
            0 => assert_eq!(rig.state(A, other), none),
            // the version gone, or what is there of the film: its marks on one
            1 => {
                let mut had = marked.clone();
                had.sort_by_key(|s| s.last_played);
                assert_eq!(had, [begun, without(watched)]);
            }
            _ => assert_eq!(marked, [without(watched)], "{n}"),
        }
    }
}

#[test]
fn a_replaced_file_has_the_old_one_s_marks_without_its_length() {
    let Some(mut rig) = Rig::filled("replaced", A) else {
        return;
    };
    let (old, new) = (FILES[4].0, "Films/Low Water (2011) 2160p Remux.mkv");
    let was = state(90_000, false, Some(50), 1);
    rig.mark(A, old, was);
    let marks = rig.lib.marks().expect("taken");
    rig.take(A, old);
    rig.put(A, new, 5_000);
    rig.scan();
    assert_eq!(rig.restore(&marks), (1, 0, 0));
    let after = rig.state(A, new);
    assert_eq!((after.position_ms, after.duration_ms), (90_000, None));
    // the old one's wait for the old path alone
    assert_eq!(rig.waiting(), 1);
    rig.put(A, "Films/Low Water (2011) 720p.mkv", 5_001);
    rig.scan();
    assert_eq!(
        rig.state(A, "Films/Low Water (2011) 720p.mkv"),
        State::default()
    );
    rig.put(A, old, 14);
    rig.scan();
    assert_eq!((rig.state(A, old), rig.waiting()), (was, 0));
}

/// What was missing when the backup was made wasn't what the library showed.
#[test]
fn a_file_missing_then_says_nothing_of_its_title() {
    let Some(mut rig) = Rig::filled("missing", A) else {
        return;
    };
    let (old, new) = (FILES[4].0, "Low Water (2011).mkv");
    rig.mark(A, old, state(0, true, Some(50), 1));
    rig.take(A, old);
    rig.put(B, new, 14);
    rig.scan();
    assert_eq!(rig.state(B, new), State::default());
    let marks = rig.lib.marks().expect("taken");
    assert_eq!(rig.restore(&marks), (0, 0, 0));
    rig.mark(B, new, state(0, true, Some(60), 1));
    assert_eq!(rig.restore(&marks), (1, 0, 0));
    assert_eq!(rig.state(B, new), State::default());
}

#[test]
fn the_choices_are_put_back_and_wait_too() {
    let Some(mut rig) = Rig::filled("choices", A) else {
        return;
    };
    rig.match_all(A);
    let place = rig.lib.place(Path::new(A)).expect("there");
    rig.lib
        .set_place_kind(place, PlaceKind::Films)
        .expect("said");
    rig.scan();
    rig.lib.use_backdrop_size("w1280", 1).expect("sized");
    let pick = |lib: &mut Library, id: i64, poster: &str, backdrop: &str| {
        lib.pick(
            id,
            &Picked {
                film: true,
                tmdb: 0,
                poster: (!poster.is_empty()).then(|| poster.into()),
                backdrop: (!backdrop.is_empty()).then(|| backdrop.into()),
            },
        )
        .expect("picked");
    };
    let film = |lib: &mut Library, tmdb: i64| {
        lib.stmt("SELECT id FROM titles WHERE kind = 1 AND tmdb = ?1")
            .expect("prepared")
            .query_one(&[Value::Int(tmdb)], |r| r.int(0))
            .expect("read")
            .expect("a film")
    };
    let (lanterns, road) = (film(&mut rig.lib, 71), film(&mut rig.lib, 72));
    pick(&mut rig.lib, lanterns, "/mine.jpg", "/wide.jpg");
    let old = rig.lib.choices().expect("taken");
    assert_eq!(old.made(), 2);
    assert_eq!(old.added.len(), FILES.len());
    assert!(!format!("{old:?}").contains("Films"));
    let all = |lib: &mut Library| lib.choices().expect("taken");

    // changed since: another picture, one picked for a film that had none, the folder's kind,
    // the dates; a folder come since
    pick(&mut rig.lib, lanterns, "/other.jpg", "");
    pick(&mut rig.lib, road, "", "/road.jpg");
    rig.lib
        .set_place_kind(place, PlaceKind::Shows)
        .expect("said");
    rig.lib
        .conn
        .execute_batch("UPDATE files SET first_seen = 1; UPDATE groups SET tried = 5")
        .expect("dated");
    rig.put(B, "New (2025).mkv", 3);
    rig.scan();
    let fresh = |r: &mut Rig| r.count("SELECT count(*) FROM titles WHERE fetched = 0");
    assert_eq!(fresh(&mut rig), 1, "Ten Lanterns' backdrop");
    // a failure of what goes with them undoes them all
    let changed = all(&mut rig.lib);
    let no: std::result::Result<bool, super::super::Error> = rig.lib.restore_choices(&old, || {
        Err(super::super::Error::Refused {
            path: PathBuf::new(),
            why: "no",
        })
    });
    assert!(no.is_err());
    assert_eq!(all(&mut rig.lib), changed);
    let ok = |lib: &mut Library, old: &Choices| {
        lib.restore_choices(old, || Ok::<(), super::super::Error>(()))
            .expect("restored")
    };
    assert!(ok(&mut rig.lib, &old), "recognised again");
    assert_eq!(fresh(&mut rig), 2, "Salt Road's chosen anew");
    let mut after = all(&mut rig.lib);
    after.added.retain(|a| a.0.starts_with(A.as_bytes()));
    after.folders.retain(|f| f.0 == A.as_bytes());
    assert_eq!(after, old);
    assert!(!ok(&mut rig.lib, &old), "nothing to say again");

    // a new box: all of it waits, then comes with the folder, the files and the titles
    let Some(mut new) = Rig::new("choices-new") else {
        return;
    };
    new.lib.use_backdrop_size("w1280", 1).expect("sized");
    assert!(!ok(&mut new.lib, &old));
    let picked: Vec<Picked> = old.titles.iter().filter(|t| t.any()).cloned().collect();
    let waiting = all(&mut new.lib);
    assert_eq!(
        (&waiting.added, &waiting.folders),
        (&old.added, &old.folders)
    );
    assert_eq!(waiting.titles, picked, "in a backup made now too");
    // all but one of the files, that one being gone for good
    for (path, size) in &FILES[1..] {
        new.put(A, path, *size);
    }
    new.scan();
    new.matched(A, FILES[1].0, 71, "Ten Lanterns", 1999);
    let mut after = all(&mut new.lib);
    assert_eq!(new.count("SELECT count(*) FROM waiting_choices"), 0);
    assert_eq!(after.titles, picked);
    assert_eq!(after.folders, old.folders);
    let gone = format!("{A}/{}", FILES[0].0).into_bytes();
    after.added.push((
        gone.clone(),
        old.added.iter().find(|a| a.0 == gone).expect("one").1,
    ));
    after.added.sort();
    assert_eq!(after.added, old.added);
    // a file that comes there later is new
    let later = new.now + 86_400;
    new.put(A, FILES[0].0, 10);
    new.scan();
    let file = new.file(A, FILES[0].0);
    assert_eq!(new.lib.first_seen(file), Ok(Some(later)));
}

/// A folder taken out by a restore of the sources, and back with a later one: what the user
/// left there is there again.
#[test]
fn a_folder_forgotten_and_back_has_what_it_had() {
    let Some(mut rig) = Rig::filled("forgotten", A) else {
        return;
    };
    rig.match_all(A);
    rig.mark_some(A);
    let place = rig.lib.place(Path::new(A)).expect("there");
    rig.lib
        .set_place_kind(place, PlaceKind::Films)
        .expect("said");
    rig.scan();
    let (before, choices) = (rig.all(), rig.lib.choices().expect("taken"));
    let gone = rig
        .lib
        .forget_place_keeping(Path::new("/media/"))
        .expect("forgotten");
    assert_eq!(gone, FILES.len());
    assert_eq!(rig.count("SELECT count(*) FROM files"), 0);
    let marked = before.values().filter(|s| s.marked()).count();
    assert_eq!(rig.waiting(), marked);
    assert_eq!(rig.lib.choices().expect("taken"), choices);
    rig.scan();
    assert_eq!((rig.all(), rig.waiting()), (before, 0));
    assert_eq!(rig.lib.choices().expect("taken"), choices);
    assert_eq!(rig.count("SELECT count(*) FROM waiting_choices"), 0);
}

/// Libraries that change at random between the backup and its restore: a look says what the
/// restore does, a second one finds nothing to do, no mark is lost, and a title there with
/// all its versions is as it was.
#[test]
fn whatever_changed_a_restore_does_what_it_says() {
    let mut seed = 20_261_231u64;
    let mut any = |n: u64| {
        seed ^= seed << 13;
        seed ^= seed >> 7;
        seed ^= seed << 17;
        seed % n
    };
    for round in 0..40 {
        let Some(mut rig) = Rig::new("random") else {
            return;
        };
        let films = |n: u64, v: u64| {
            format!(
                "Film {n} (20{:02}) {}.mkv",
                n % 30,
                ["720p", "1080p", "2160p"][v as usize]
            )
        };
        let shows = |s: u64, e: u64| format!("Show {s}/Show {s} S01E{:02}.mkv", e + 1);
        let mut shuffle = |rig: &mut Rig, n: u64| {
            for _ in 0..n {
                let root = if any(3) == 0 { B } else { A };
                let path = match any(2) {
                    0 => films(any(12), any(3)),
                    _ => shows(any(3), any(8)),
                };
                let size = any(1_000) + 1;
                let there = rig.folders.get(root).is_some_and(|f| f.contains_key(&path));
                if there && any(3) == 0 {
                    rig.take(root, &path);
                } else {
                    rig.put(root, &path, size);
                }
            }
            rig.scan();
            for root in [A, B] {
                for path in rig
                    .folders
                    .get(root)
                    .map(|f| f.keys().cloned().collect::<Vec<_>>())
                    .unwrap_or_default()
                {
                    if any(6) == 0 {
                        let last = any(1_000_000) as i64;
                        let to = [
                            state(0, true, Some(last), 1),
                            state(5_000 + last, false, Some(last), 0),
                            State::default(),
                        ];
                        rig.mark(root, &path, to[any(3) as usize]);
                    }
                    if any(8) == 0 {
                        let digits: i64 = path
                            .split(' ')
                            .nth(1)
                            .and_then(|n| n.split('/').next())
                            .and_then(|n| n.parse().ok())
                            .expect("a number");
                        rig.matched(root, &path, 100 + digits, "Something else", 1990);
                    }
                }
            }
            if any(4) == 0 {
                rig.lib.drop_missing(i64::MAX).expect("dropped");
            }
        };
        shuffle(&mut rig, 40);
        let marks = rig.lib.marks().expect("taken");
        shuffle(&mut rig, 30);
        rig.restore(&marks);
        // every mark of the backup's is on a file, or waits
        let (now, waiting) = rig.lib.transaction(Library::marks_now).expect("read");
        let had: Vec<State> = now
            .iter()
            .map(|n| n.mark.state)
            .chain(waiting.iter().map(|w| w.state))
            .collect();
        for m in marks.iter().filter(|m| m.state.marked() && !m.waiting) {
            assert!(had.iter().any(|s| s.same_marks(&m.state)), "round {round}");
        }
        for n in now.iter().filter(|n| n.there) {
            if let Some(m) = marks
                .iter()
                .find(|m| m.path == n.mark.path && !m.waiting && m.state.marked())
            {
                assert!(n.mark.state.same_marks(&m.state), "round {round}");
            }
        }
    }
}

#[test]
fn a_library_of_the_step_before_gets_the_tables() {
    if no_sqlite() {
        return;
    }
    let s = Scratch::new("backup-19");
    let mut lib = Library::connect(&s.0).expect("open");
    lib.migrate(0, 19).expect("as it was");
    lib.conn
        .execute_batch(
            "INSERT INTO places (root) VALUES (x'2f61');
             INSERT INTO files (place, path, size, mtime, first_seen) VALUES (1, x'62', 1, 1, 7);
             INSERT INTO user_state (file, watched) VALUES (1, 1);",
        )
        .expect("rows");
    drop(lib);
    let mut lib = Library::open(&s.0).expect("open");
    assert_eq!(lib.schema_version(), Ok(MIGRATIONS.len() as i64));
    let marks = lib.marks().expect("taken");
    assert_eq!((marks.len(), marks[0].path.as_slice()), (1, &b"/a/b"[..]));
    assert!(marks[0].state.watched && !format!("{marks:?}").contains("/a"));
}
