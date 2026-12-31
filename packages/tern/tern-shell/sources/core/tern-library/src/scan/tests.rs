// SPDX-License-Identifier: MIT
// Copyright (C) 2026-present Tern (https://github.com/roycomp/tern)

//! The scanner with a fake listing (and once with the real one over a scratch tree): a first
//! scan, a rescan that writes nothing, moves that keep the user's state, a share offline.

use super::*;
use crate::recognise::Recognised;
use crate::store::State;
use crate::testutil::{Scratch, no_sqlite};
use std::collections::BTreeMap;
use tern_core::browse::{Entry, ListErrorKind, Listed, Place};

const ROOT: &str = "/storage/network/media";

/// A place in memory: files by path below the root, with their size and time.
pub(crate) struct Fake {
    pub(crate) root: PathBuf,
    files: BTreeMap<String, Stat>,
    /// Folders (below the root; "" the root) whose listing fails.
    failing: HashSet<String>,
    /// Folders whose listing is cut short.
    truncated: HashSet<String>,
    /// Folders whose listing is only part of them (a read error part of the way).
    partial: HashSet<String>,
    /// Folders that are links to another (below the root): `all` → `` loops back up.
    links: BTreeMap<String, String>,
    lists: usize,
}

impl Fake {
    pub(crate) fn new(files: &[(&str, u64, i64)]) -> Fake {
        Fake {
            root: PathBuf::from(ROOT),
            files: files
                .iter()
                .map(|&(p, size, t)| {
                    (
                        p.to_string(),
                        Stat {
                            size,
                            mtime_ns: t * 1_000_000_000,
                        },
                    )
                })
                .collect(),
            failing: HashSet::new(),
            truncated: HashSet::new(),
            partial: HashSet::new(),
            links: BTreeMap::new(),
            lists: 0,
        }
    }

    fn rel(&self, p: &Path) -> String {
        p.strip_prefix(&self.root)
            .map(|r| r.to_string_lossy().into_owned())
            .unwrap_or_default()
    }

    /// `rel` with the links on its way followed (at most a few: a fake's loop ends).
    fn resolve(&self, rel: &str) -> String {
        let mut rel = rel.to_string();
        for _ in 0..32 {
            let hit = self.links.iter().find_map(|(link, target)| {
                let rest = if rel == *link {
                    Some("")
                } else {
                    rel.strip_prefix(&format!("{link}/"))
                }?;
                Some(match (target.is_empty(), rest.is_empty()) {
                    (true, _) => rest.to_string(),
                    (false, true) => target.clone(),
                    (false, false) => format!("{target}/{rest}"),
                })
            });
            match hit {
                Some(r) => rel = r,
                None => break,
            }
        }
        rel
    }

    fn rename(&mut self, from: &str, to: &str) {
        let st = self.files.remove(from).expect("a file");
        self.files.insert(to.to_string(), st);
    }
}

impl Source for Fake {
    fn list(&mut self, dir: &Path) -> Listing {
        self.lists += 1;
        let rel = self.rel(dir);
        if self.failing.contains(&rel) {
            return Err(ListError {
                place: if rel.is_empty() {
                    Place::Share
                } else {
                    Place::InShare
                },
                kind: ListErrorKind::Unreachable {
                    errno: libc::ETIMEDOUT,
                },
            });
        }
        let shown = rel.clone();
        let rel = self.resolve(&rel);
        let mut names: BTreeMap<String, bool> = BTreeMap::new();
        for link in self.links.keys() {
            let (parent, name) = link.rsplit_once('/').unwrap_or(("", link.as_str()));
            if parent == rel {
                names.insert(name.to_string(), true);
            }
        }
        for f in self.files.keys() {
            let rest = if rel.is_empty() {
                Some(f.as_str())
            } else {
                f.strip_prefix(&format!("{rel}/"))
            };
            if let Some(rest) = rest {
                match rest.split_once('/') {
                    Some((d, _)) => names.insert(d.to_string(), true),
                    None => names.insert(rest.to_string(), false),
                };
            }
        }
        let entries = names.into_iter().map(|(n, d)| Entry::new(n, d)).collect();
        Ok(Listed {
            entries: browse::arrange(entries),
            truncated: self.truncated.contains(&shown),
            partial: self.partial.contains(&shown),
        })
    }

    fn identity(&mut self, dir: &Path) -> Option<(u64, u64)> {
        use std::hash::{Hash, Hasher};
        let mut h = std::collections::hash_map::DefaultHasher::new();
        self.resolve(&self.rel(dir)).hash(&mut h);
        Some((1, h.finish()))
    }

    fn stat(&mut self, file: &Path) -> io::Result<Stat> {
        let rel = self.resolve(&self.rel(file));
        self.files
            .get(&rel)
            .copied()
            .ok_or_else(|| io::Error::from(io::ErrorKind::NotFound))
    }
}

fn media() -> Fake {
    Fake::new(&[
        (
            "Films/Ten Lanterns (1999)/Ten Lanterns (1999).mkv",
            7000,
            300,
        ),
        ("Films/Ten Lanterns (1999)/Extras/Interview.mkv", 100, 300),
        ("Films/Ten Lanterns (1999)/Ten Lanterns (1999).srt", 10, 300),
        ("Films/Quiet Meadow (2004).mkv", 5000, 500),
        ("Films/.partial.mkv", 1, 1),
        (
            "Shows/Harbour Lights/Season 1/Harbour Lights S01E01.mkv",
            900,
            100,
        ),
        (
            "Shows/Harbour Lights/Season 1/Harbour Lights S01E02.mkv",
            901,
            200,
        ),
        ("Unsorted/[Grp] [1080p].mkv", 50, 50),
    ])
}

static STILL: AtomicBool = AtomicBool::new(false);

fn run(lib: &mut Library, fake: &mut Fake, now: i64) -> Report {
    scan(lib, fake, Path::new(ROOT), now, &STILL).expect("scan")
}

fn id_of(lib: &mut Library, rel: &str) -> Option<FileId> {
    lib.file_at(&Path::new(ROOT).join(rel)).expect("file_at")
}

#[test]
fn a_first_scan_finds_and_recognises_the_videos() {
    if no_sqlite() {
        return;
    }
    let s = Scratch::new("scan-first");
    let mut lib = Library::open(&s.0).expect("open");
    let mut fake = media();
    let r = run(&mut lib, &mut fake, 10_000);
    assert_eq!(
        (
            r.files,
            r.new,
            r.missing,
            r.unchanged,
            r.complete,
            r.cancelled
        ),
        (5, 5, 0, 0, true, false),
        "{r:?}"
    );
    // the place, Films, the film's own, Shows, the show, its season, Unsorted; Extras not
    // entered
    assert_eq!(r.folders, 7, "{r:?}");
    let films = lib.films().expect("films");
    assert_eq!(
        films.iter().map(|f| f.title.as_str()).collect::<Vec<_>>(),
        ["Quiet Meadow", "Ten Lanterns"]
    );
    let shows = lib.shows().expect("shows");
    assert_eq!(shows.len(), 1);
    assert_eq!(shows[0].episodes.len(), 2);
    assert!(matches!(
        lib.unrecognised().expect("others")[0].what,
        Recognised::Unknown { .. }
    ));
    // a first scan: recently added in the order of the files' times
    let recent: Vec<String> = lib
        .recently_added(3)
        .expect("rows")
        .iter()
        .map(|i| i.path.to_string_lossy().into_owned())
        .collect();
    assert_eq!(
        recent,
        [
            format!("{ROOT}/Films/Quiet Meadow (2004).mkv"),
            format!("{ROOT}/Films/Ten Lanterns (1999)/Ten Lanterns (1999).mkv"),
            format!("{ROOT}/Shows/Harbour Lights/Season 1/Harbour Lights S01E02.mkv"),
        ]
    );
    // a file added later comes first, dated by the scan
    fake.files.insert(
        "Films/Paper Comets (1999).mkv".to_string(),
        Stat {
            size: 1,
            mtime_ns: 1,
        },
    );
    let r = run(&mut lib, &mut fake, 20_000);
    assert_eq!((r.new, r.unchanged), (1, 5));
    let first = &lib.recently_added(1).expect("rows")[0];
    assert_eq!(first.first_seen, 20_000);
    assert!(first.path.ends_with("Paper Comets (1999).mkv"));
}

#[test]
fn an_unchanged_rescan_writes_nothing() {
    if no_sqlite() {
        return;
    }
    let s = Scratch::new("scan-unchanged");
    let mut lib = Library::open(&s.0).expect("open");
    let mut fake = media();
    run(&mut lib, &mut fake, 10_000);
    let before = lib.total_changes();
    let r = run(&mut lib, &mut fake, 20_000);
    assert_eq!(lib.total_changes(), before, "{r:?}");
    assert_eq!(
        (
            r.new,
            r.changed,
            r.moved,
            r.back,
            r.missing,
            r.rerecognised,
            r.unchanged
        ),
        (0, 0, 0, 0, 0, 0, 5)
    );
}

#[test]
fn a_moved_or_renamed_file_keeps_its_state() {
    if no_sqlite() {
        return;
    }
    let s = Scratch::new("scan-moved");
    let mut lib = Library::open(&s.0).expect("open");
    let mut fake = media();
    run(&mut lib, &mut fake, 10_000);
    let old = "Films/Quiet Meadow (2004).mkv";
    let id = id_of(&mut lib, old).expect("known");
    lib.save_progress(id, 1_234_000, Some(6_000_000), 10_500)
        .expect("progress");
    let added = lib.recently_added(10).expect("rows");
    let seen = added.iter().find(|i| i.file == id).expect("row").first_seen;

    // into a folder of its own, renamed
    let new = "Films/Quiet Meadow (2004)/Quiet.Meadow.2004.1080p.mkv";
    fake.rename(old, new);
    let r = run(&mut lib, &mut fake, 20_000);
    assert_eq!((r.moved, r.new, r.missing), (1, 0, 0), "{r:?}");
    assert_eq!(id_of(&mut lib, new), Some(id));
    assert_eq!(id_of(&mut lib, old), None);
    assert_eq!(lib.state(id).expect("state").position_ms, 1_234_000);
    let row = lib
        .in_progress(10)
        .expect("rows")
        .into_iter()
        .find(|i| i.file == id)
        .expect("still resumable");
    assert_eq!(row.first_seen, seen, "still as old as it was");
    assert!(matches!(&row.what, Recognised::Film(f) if f.title == "Quiet Meadow"));

    // a season folder renamed: every episode moves with its state
    let e1 = id_of(
        &mut lib,
        "Shows/Harbour Lights/Season 1/Harbour Lights S01E01.mkv",
    )
    .expect("known");
    lib.set_watched(e1, true, 21_000).expect("watched");
    fake.rename(
        "Shows/Harbour Lights/Season 1/Harbour Lights S01E01.mkv",
        "Shows/Harbour Lights/Season 01/Harbour Lights S01E01.mkv",
    );
    fake.rename(
        "Shows/Harbour Lights/Season 1/Harbour Lights S01E02.mkv",
        "Shows/Harbour Lights/Season 01/Harbour Lights S01E02.mkv",
    );
    let r = run(&mut lib, &mut fake, 30_000);
    assert_eq!((r.moved, r.new, r.missing), (2, 0, 0), "{r:?}");
    assert_eq!(
        id_of(
            &mut lib,
            "Shows/Harbour Lights/Season 01/Harbour Lights S01E01.mkv"
        ),
        Some(e1)
    );
    assert!(lib.state(e1).expect("state").watched);
}

#[test]
fn twins_are_told_apart_by_name_or_not_at_all() {
    let k = |id: i64, rel: &str| KnownFile {
        id: FileId(id),
        rel: rel.as_bytes().to_vec(),
        size: 10,
        mtime_ns: 5,
        missing: false,
        rules: Some(recognise::RULES),
    };
    let st = Stat {
        size: 10,
        mtime_ns: 5,
    };
    let seen = |rel: &str| Seen {
        rel: rel.as_bytes().to_vec(),
        stat: Some(st),
    };
    let known = [k(1, "a/Twin.mkv"), k(2, "a/Other.mkv")];
    let walk = Walk {
        files: vec![seen("b/Twin.mkv"), seen("b/Third.mkv")],
        complete: true,
        ..Walk::default()
    };
    let p = plan(&known, &walk);
    // the same name decides the first; the second has one candidate left
    assert_eq!(
        p.moved,
        [
            (FileId(1), b"b/Twin.mkv".to_vec(), st),
            (FileId(2), b"b/Third.mkv".to_vec(), st)
        ]
    );
    assert!(p.new.is_empty() && p.missing.is_empty());
    // two candidates and no name to choose: new, and both gone
    let walk = Walk {
        files: vec![seen("b/Third.mkv")],
        complete: true,
        ..Walk::default()
    };
    let p = plan(&known, &walk);
    assert!(p.moved.is_empty());
    assert_eq!(p.new.len(), 1);
    assert_eq!(p.missing, [FileId(1), FileId(2)]);
    // a walk cut short: no moves, nothing missing
    let walk = Walk {
        files: vec![seen("b/Twin.mkv")],
        complete: false,
        ..Walk::default()
    };
    let p = plan(&known, &walk);
    assert!(p.moved.is_empty() && p.missing.is_empty());
    assert_eq!(p.new.len(), 1);
}

#[test]
fn a_share_offline_loses_nothing() {
    if no_sqlite() {
        return;
    }
    let s = Scratch::new("scan-offline");
    let mut lib = Library::open(&s.0).expect("open");
    let mut fake = media();
    run(&mut lib, &mut fake, 10_000);
    let before = lib.total_changes();
    let films_before = lib.films().expect("films");

    // the share itself doesn't answer: an error, and nothing changes
    fake.failing.insert(String::new());
    let e = scan(&mut lib, &mut fake, Path::new(ROOT), 20_000, &STILL).expect_err("offline");
    assert!(matches!(
        e,
        ScanError::Offline(ListError {
            place: Place::Share,
            ..
        })
    ));
    assert_eq!(lib.total_changes(), before);
    assert_eq!(lib.films().expect("films"), films_before);

    // a folder inside it doesn't answer: what is below it stays
    fake.failing.clear();
    fake.failing.insert("Shows".to_string());
    let r = run(&mut lib, &mut fake, 30_000);
    assert_eq!((r.missing, r.incomplete), (0, 1), "{r:?}");
    assert_eq!(lib.shows().expect("shows")[0].episodes.len(), 2);

    // a listing cut short protects its folder too
    fake.failing.clear();
    fake.truncated.insert("Films".to_string());
    fake.files.remove("Films/Quiet Meadow (2004).mkv");
    let r = run(&mut lib, &mut fake, 40_000);
    assert_eq!(r.missing, 0, "{r:?}");

    // listed whole, the file is missing (not deleted): out of the rows, its state kept
    fake.truncated.clear();
    let r = run(&mut lib, &mut fake, 50_000);
    assert_eq!(r.missing, 1, "{r:?}");
    assert_eq!(lib.films().expect("films").len(), 1);
}

#[test]
fn a_file_gone_and_back_keeps_its_state() {
    if no_sqlite() {
        return;
    }
    let s = Scratch::new("scan-back");
    let mut lib = Library::open(&s.0).expect("open");
    let mut fake = media();
    run(&mut lib, &mut fake, 10_000);
    let rel = "Films/Quiet Meadow (2004).mkv";
    let id = id_of(&mut lib, rel).expect("known");
    lib.save_progress(id, 77_000, None, 11_000)
        .expect("progress");
    let st = fake.files.remove(rel).expect("file");
    let r = run(&mut lib, &mut fake, 20_000);
    assert_eq!(r.missing, 1);
    assert!(lib.in_progress(10).expect("rows").is_empty());
    // gone a second time: still missing since the first
    let before = lib.total_changes();
    run(&mut lib, &mut fake, 25_000);
    assert_eq!(lib.total_changes(), before);
    // back where it was
    fake.files.insert(rel.to_string(), st);
    let r = run(&mut lib, &mut fake, 30_000);
    assert_eq!((r.back, r.new), (1, 0), "{r:?}");
    assert_eq!(lib.in_progress(10).expect("rows")[0].file, id);
    // gone, then back elsewhere in a later scan: the missing row takes the new path
    fake.files.remove(rel);
    run(&mut lib, &mut fake, 40_000);
    fake.files
        .insert("Films/Old/Quiet Meadow (2004).mkv".to_string(), st);
    let r = run(&mut lib, &mut fake, 50_000);
    assert_eq!((r.moved, r.new), (1, 0), "{r:?}");
    assert_eq!(lib.state(id).expect("state").position_ms, 77_000);
    // dropped only after staying gone
    fake.files.clear();
    run(&mut lib, &mut fake, 60_000);
    assert_eq!(lib.drop_missing(60_000 - 1), Ok(0));
    assert_eq!(lib.drop_missing(60_001), Ok(5));
    assert_eq!(lib.state(id), Ok(State::default()));
}

#[test]
fn a_changed_file_is_updated_in_place() {
    if no_sqlite() {
        return;
    }
    let s = Scratch::new("scan-changed");
    let mut lib = Library::open(&s.0).expect("open");
    let mut fake = media();
    run(&mut lib, &mut fake, 10_000);
    let rel = "Films/Quiet Meadow (2004).mkv";
    let id = id_of(&mut lib, rel).expect("known");
    lib.set_watched(id, true, 11_000).expect("watched");
    if let Some(st) = fake.files.get_mut(rel) {
        st.size += 1;
    }
    let r = run(&mut lib, &mut fake, 20_000);
    assert_eq!(
        (r.changed, r.new, r.missing, r.unchanged),
        (1, 0, 0, 4),
        "{r:?}"
    );
    assert_eq!(id_of(&mut lib, rel), Some(id));
    assert!(lib.state(id).expect("state").watched);
}

#[test]
fn a_place_said_to_hold_shows_is_recognised_again() {
    if no_sqlite() {
        return;
    }
    let s = Scratch::new("scan-kind");
    let mut lib = Library::open(&s.0).expect("open");
    let mut fake = Fake::new(&[("Harbour Lights/Harbour Lights E07.mkv", 1, 1)]);
    run(&mut lib, &mut fake, 10_000);
    assert_eq!(
        lib.films().expect("films").len(),
        1,
        "a film, in an automatic place"
    );
    let place = lib.place(Path::new(ROOT)).expect("place");
    lib.set_place_kind(place, PlaceKind::Shows).expect("kind");
    let r = run(&mut lib, &mut fake, 20_000);
    assert_eq!((r.rerecognised, r.unchanged), (1, 0), "{r:?}");
    assert!(lib.films().expect("films").is_empty());
    assert_eq!(lib.shows().expect("shows")[0].episodes.len(), 1);
}

#[test]
fn cancelled_scans_write_nothing_or_whole_batches() {
    if no_sqlite() {
        return;
    }
    let s = Scratch::new("scan-cancel");
    let mut lib = Library::open(&s.0).expect("open");
    let mut fake = media();
    let stop = AtomicBool::new(true);
    let r = scan(&mut lib, &mut fake, Path::new(ROOT), 10_000, &stop).expect("scan");
    assert!(r.cancelled);
    assert_eq!(fake.lists, 0);
    assert_eq!(lib.total_changes(), 0);
    // a plan larger than a batch, cancelled before it starts: nothing; run: all of it
    let many: Vec<(String, u64, i64)> = (0..BATCH + 7)
        .map(|n| {
            (
                format!("Bulk/Clip {n}.mkv"),
                1,
                i64::try_from(n).unwrap_or(0),
            )
        })
        .collect();
    let mut bulk = Fake::new(
        &many
            .iter()
            .map(|(p, s, t)| (p.as_str(), *s, *t))
            .collect::<Vec<_>>(),
    );
    let place = lib.place(Path::new(ROOT)).expect("place");
    let walked = walk(&mut bulk, Path::new(ROOT), &STILL).expect("walk");
    let planned = plan(&[], &walked);
    let r = apply(&mut lib, place, &planned, 1, true, &stop).expect("apply");
    assert!(r.cancelled && r.new == 0);
    let r = apply(&mut lib, place, &planned, 1, true, &STILL).expect("apply");
    assert_eq!(r.new, BATCH + 7);
}

/// A scan told to stop from its `at`-th question on (counting from 0), as the program's
/// is when the place's source is removed while it runs.
struct StopsAt {
    asked: std::cell::Cell<usize>,
    at: usize,
}

impl Control for StopsAt {
    fn cancelled(&self) -> bool {
        let n = self.asked.get();
        self.asked.set(n + 1);
        n >= self.at
    }
}

/// A scan stopped at any of its questions, the last ones inside the write transactions
/// included (the place's making, a batch's): either it goes through whole, or nothing of
/// the place is written after it was told; told before the place was made, the place isn't.
#[test]
fn a_scan_told_to_stop_writes_nothing_after_even_inside_a_transaction() {
    if no_sqlite() {
        return;
    }
    let s = Scratch::new("scan-stops-at");
    // how often a whole scan asks
    let count = StopsAt {
        asked: std::cell::Cell::new(0),
        at: usize::MAX,
    };
    let walked = {
        let mut lib = Library::open(&s.0).expect("open");
        let r = scan(&mut lib, &mut media(), Path::new(ROOT), 10_000, &count).expect("scan");
        assert!(!r.cancelled && r.new > 0);
        r.folders
    };
    let asked = count.asked.get();
    // the walk asks once per folder; then the place's transaction, then a batch's check
    // outside and inside its transaction
    assert_eq!(asked, walked + 3, "one batch");
    for at in 0..=asked {
        let s = Scratch::new(&format!("scan-stops-at-{at}"));
        let mut lib = Library::open(&s.0).expect("open");
        let ctl = StopsAt {
            asked: std::cell::Cell::new(0),
            at,
        };
        let r = scan(&mut lib, &mut media(), Path::new(ROOT), 10_000, &ctl).expect("scan");
        let places = lib.places().expect("places");
        if at == asked {
            assert!(!r.cancelled && r.new > 0, "{at}");
            continue;
        }
        assert!(r.cancelled && r.new == 0, "{at}: {r:?}");
        assert_eq!(places.len(), usize::from(at > walked), "{at}");
        for p in places {
            assert!(lib.known_files(p.id).expect("files").is_empty(), "{at}");
        }
    }
}

#[test]
fn the_real_listing_reads_a_tree_and_leaves_it_as_it_was() {
    if no_sqlite() {
        return;
    }
    use std::os::unix::fs::MetadataExt;
    let tree = std::env::temp_dir().join(format!("tern-library-tree-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&tree);
    for (p, body) in [
        ("Films/Ten Lanterns (1999)/Ten Lanterns (1999).mkv", "film"),
        ("Films/Ten Lanterns (1999)/Ten Lanterns (1999).srt", "subs"),
        ("Films/Ten Lanterns (1999)/Extras/Interview.mkv", "extra"),
        (
            "Shows/Harbour Lights/Season 1/Harbour Lights S01E01.mkv",
            "ep",
        ),
        (".hidden/x.mkv", "x"),
    ] {
        let f = tree.join(p);
        std::fs::create_dir_all(f.parent().expect("parent")).expect("dir");
        std::fs::write(&f, body).expect("file");
    }
    let snapshot = |dir: &Path| {
        let mut out = Vec::new();
        let mut todo = vec![dir.to_path_buf()];
        while let Some(p) = todo.pop() {
            let m = std::fs::symlink_metadata(&p).expect("stat");
            if m.is_dir() {
                for e in std::fs::read_dir(&p).expect("list") {
                    todo.push(e.expect("entry").path());
                }
            }
            out.push((p, m.mode(), m.len(), m.mtime(), m.mtime_nsec()));
        }
        out.sort();
        out
    };
    let before = snapshot(&tree);
    let s = Scratch::new("scan-real");
    let mut lib = Library::open(&s.0).expect("open");
    let mut src = ReadOnly::with_shares(&tree.join("no-shares-here"));
    let r = scan(&mut lib, &mut src, &tree, 10_000, &STILL).expect("scan");
    assert_eq!((r.files, r.new), (2, 2), "{r:?}");
    let film = &lib.films().expect("films")[0];
    assert_eq!(film.title, "Ten Lanterns");
    assert_eq!(film.files[0].size, 4);
    let r = scan(&mut lib, &mut src, &tree, 20_000, &STILL).expect("scan");
    assert_eq!(r.unchanged, 2);
    assert_eq!(snapshot(&tree), before, "the tree changed");
    let gone = scan(&mut lib, &mut src, &tree.join("missing"), 30_000, &STILL);
    assert!(matches!(gone, Err(ScanError::Offline(_))));
    let _ = std::fs::remove_dir_all(&tree);
}

#[test]
fn a_link_back_up_the_tree_is_listed_once() {
    let mut fake = media();
    fake.links.insert("Films/all".into(), "Films".into());
    fake.links.insert("Shows/up".into(), String::new());
    let walked = walk(&mut fake, Path::new(ROOT), &STILL).expect("walk");
    let mut plain = media();
    let alone = walk(&mut plain, Path::new(ROOT), &STILL).expect("walk");
    assert_eq!(walked.files, alone.files, "no file twice");
    assert!(walked.complete && walked.incomplete.is_empty());
    // the links themselves listed (and found to be folders seen), nothing more
    assert_eq!(fake.lists, plain.lists + 2);
}

#[test]
fn a_folder_read_only_in_part_marks_nothing_below_it_missing() {
    if no_sqlite() {
        return;
    }
    let s = Scratch::new("scan-partial");
    let mut lib = Library::open(&s.0).expect("open");
    let mut fake = media();
    run(&mut lib, &mut fake, 10_000);
    let season = "Shows/Harbour Lights/Season 1";
    fake.files
        .remove(&format!("{season}/Harbour Lights S01E02.mkv"));
    fake.partial.insert(season.into());
    let r = run(&mut lib, &mut fake, 20_000);
    assert_eq!((r.missing, r.incomplete), (0, 1), "{r:?}");
    // read whole again: now it is gone
    fake.partial.clear();
    let r = run(&mut lib, &mut fake, 30_000);
    assert_eq!(r.missing, 1, "{r:?}");
}

/// A first scan stopped after its first batch: the next scan still dates the rest of the
/// import by their own times, not by its own.
#[test]
fn an_interrupted_first_scan_dates_the_rest_by_their_times() {
    if no_sqlite() {
        return;
    }
    /// Cancels at the third step: the walk's one folder, the first batch, then stop.
    struct AfterOneBatch(std::sync::atomic::AtomicUsize);
    impl Control for AfterOneBatch {
        fn cancelled(&self) -> bool {
            self.0.load(Ordering::Relaxed) >= 3
        }
        fn step(&self) {
            self.0.fetch_add(1, Ordering::Relaxed);
        }
    }
    let s = Scratch::new("scan-first-cut");
    let mut lib = Library::open(&s.0).expect("open");
    let many: Vec<(String, u64, i64)> = (0..BATCH + 7)
        .map(|n| {
            (
                format!("Clip {n:04}.mkv"),
                1,
                1000 + i64::try_from(n).unwrap_or(0),
            )
        })
        .collect();
    let mut bulk = Fake::new(
        &many
            .iter()
            .map(|(p, s, t)| (p.as_str(), *s, *t))
            .collect::<Vec<_>>(),
    );
    let ctl = AfterOneBatch(std::sync::atomic::AtomicUsize::new(0));
    let r = scan(&mut lib, &mut bulk, Path::new(ROOT), 50_000, &ctl).expect("scan");
    assert!(r.cancelled && r.new == BATCH, "{r:?}");
    let place = lib.place(Path::new(ROOT)).expect("place");
    assert_eq!(lib.place_scanned(place), Ok(false));
    let r = run(&mut lib, &mut bulk, 60_000);
    assert_eq!(r.new, 7, "{r:?}");
    assert_eq!(lib.place_scanned(place), Ok(true));
    let items = lib.recently_added(BATCH + 7).expect("rows");
    assert!(
        items.iter().all(|i| i.first_seen < 2000),
        "every file dated by its own time"
    );
    // from now on new files are dated by the scan
    bulk.files.insert(
        "New.mkv".into(),
        Stat {
            size: 9,
            mtime_ns: 5_000_000_000,
        },
    );
    run(&mut lib, &mut bulk, 70_000);
    assert_eq!(lib.recently_added(1).expect("rows")[0].first_seen, 70_000);
}

#[test]
fn moves_are_paired_by_name_both_ways() {
    let k = |id: i64, rel: &str| KnownFile {
        id: FileId(id),
        rel: rel.as_bytes().to_vec(),
        size: 10,
        mtime_ns: 5,
        missing: false,
        rules: Some(recognise::RULES),
    };
    let st = Stat {
        size: 10,
        mtime_ns: 5,
    };
    let seen = |rel: &str| Seen {
        rel: rel.as_bytes().to_vec(),
        stat: Some(st),
    };
    let known = [k(1, "a/Twin.mkv")];
    // one row gone, two paths with its size and time: the one with its name takes it,
    // whichever the walk finds first
    let walk = Walk {
        files: vec![seen("b/Copy.mkv"), seen("c/Twin.mkv")],
        complete: true,
        ..Walk::default()
    };
    let p = plan(&known, &walk);
    assert_eq!(p.moved, [(FileId(1), b"c/Twin.mkv".to_vec(), st)]);
    assert_eq!(p.new, [(b"b/Copy.mkv".to_vec(), st)]);
    // no name to choose by: both new, the row gone
    let walk = Walk {
        files: vec![seen("b/Copy.mkv"), seen("c/Other.mkv")],
        complete: true,
        ..Walk::default()
    };
    let p = plan(&known, &walk);
    assert!(p.moved.is_empty());
    assert_eq!(p.new.len(), 2);
    assert_eq!(p.missing, [FileId(1)]);
    // the name twice: no choice either
    let walk = Walk {
        files: vec![seen("b/Twin.mkv"), seen("c/Twin.mkv")],
        complete: true,
        ..Walk::default()
    };
    let p = plan(&known, &walk);
    assert!(p.moved.is_empty() && p.new.len() == 2);
}

#[test]
fn a_sample_is_told_by_its_size_beside_the_film() {
    let mut fake = Fake::new(&[
        ("Ten Lanterns (1999)/Ten Lanterns (1999).mkv", 100_000, 1),
        ("Ten Lanterns (1999)/Ten.Lanterns.1999.sample.mkv", 4_999, 1),
        (
            "Ten Lanterns (1999)/Ten Lanterns (1999)-sample.mkv",
            1_000,
            1,
        ),
        // over 5 % of the film: not a sample by its size
        ("Ten Lanterns (1999)/Ten Lanterns sample cut.mkv", 5_000, 1),
        // a title with the word, alone in its folder
        (
            "The Sample Collector (2010)/The Sample Collector (2010).mkv",
            3_000,
            1,
        ),
        ("Quiet Meadow (2004)/Sample/qm.mkv", 1, 1),
    ]);
    let walked = walk(&mut fake, Path::new(ROOT), &STILL).expect("walk");
    let found: Vec<String> = walked
        .files
        .iter()
        .map(|f| String::from_utf8_lossy(&f.rel).into_owned())
        .collect();
    assert_eq!(
        found,
        [
            "Ten Lanterns (1999)/Ten Lanterns (1999).mkv",
            "Ten Lanterns (1999)/Ten Lanterns sample cut.mkv",
            "The Sample Collector (2010)/The Sample Collector (2010).mkv",
        ]
    );
}

#[test]
fn a_file_whose_size_changed_in_place_loses_its_resume_point() {
    if no_sqlite() {
        return;
    }
    let s = Scratch::new("scan-resized");
    let mut lib = Library::open(&s.0).expect("open");
    let mut fake = media();
    run(&mut lib, &mut fake, 10_000);
    let rel = "Films/Quiet Meadow (2004).mkv";
    let id = id_of(&mut lib, rel).expect("known");
    lib.save_progress(id, 600_000, Some(5_400_000), 11_000)
        .expect("progress");
    // only its time: the same file (touched), the point kept
    if let Some(st) = fake.files.get_mut(rel) {
        st.mtime_ns += 1_000_000_000;
    }
    run(&mut lib, &mut fake, 20_000);
    assert_eq!(lib.state(id).expect("state").position_ms, 600_000);
    // its size: another file
    if let Some(st) = fake.files.get_mut(rel) {
        st.size += 1;
    }
    run(&mut lib, &mut fake, 30_000);
    let state = lib.state(id).expect("state");
    assert_eq!((state.position_ms, state.duration_ms), (0, None));
    assert_eq!(
        state.last_played,
        Some(11_000),
        "the rest of its state stays"
    );
}

#[test]
fn what_a_place_holds_is_counted_after_a_whole_scan() {
    if no_sqlite() {
        return;
    }
    let s = Scratch::new("scan-detect");
    let mut lib = Library::open(&s.0).expect("open");
    let mut fake = Fake::new(&[
        ("Harbour Lights/Season 1/Harbour Lights S01E01.mkv", 1, 1),
        ("Harbour Lights/Season 1/Harbour Lights S01E02.mkv", 2, 1),
        ("Ten Lanterns (1999).mkv", 3, 1),
    ]);
    run(&mut lib, &mut fake, 10_000);
    let place = lib.place(Path::new(ROOT)).expect("place");
    assert_eq!(lib.detect_kind(place), Ok(PlaceKind::Shows));
    // a trailing separator names the same place
    assert_eq!(lib.place(Path::new("/storage/network/media/")), Ok(place));
    assert_eq!(lib.place(Path::new("/storage/network//media")), Ok(place));
}

/// A scan's plan made before a file played from the browser was adopted (`Library::adopt`),
/// written after it: the row adopted (new, or the old row moved there) is that file; nothing
/// fails on the path being taken, and the row moved isn't marked missing.
#[test]
fn a_plan_made_before_a_file_was_adopted_takes_its_row() {
    if no_sqlite() {
        return;
    }
    let s = Scratch::new("scan-adopted");
    let mut lib = Library::open(&s.0).expect("open");
    let mut fake = media();
    run(&mut lib, &mut fake, 10_000);
    let place = lib.place(Path::new(ROOT)).expect("place");
    let st = Stat {
        size: 4000,
        mtime_ns: 600 * 1_000_000_000,
    };
    let there = &mut |_: &Path| true;

    // new to the plan, adopted meanwhile
    let boat = "Films/Paper Boat (2009).mkv";
    let adopted = lib
        .adopt(place, Path::new(boat), st.size, st.mtime_ns, 11_000, there)
        .expect("adopt")
        .expect("adopted");
    let plan = Plan {
        new: vec![(boat.as_bytes().to_vec(), st)],
        ..Plan::default()
    };
    let r = apply(&mut lib, place, &plan, 12_000, false, &STILL).expect("apply");
    assert_eq!((r.new, r.changed), (0, 1), "{r:?}");
    assert_eq!(id_of(&mut lib, boat), Some(adopted));

    // moved in the plan, but adopted meanwhile as a new row: the adopted row is the file
    let meadow = "Films/Quiet Meadow (2004).mkv";
    let old = id_of(&mut lib, meadow).expect("known");
    let moved_to = "Films/Quiet Meadow (2004)/Quiet Meadow.mkv";
    let fresh = lib
        .adopt(
            place,
            Path::new(moved_to),
            5000,
            500 * 1_000_000_000,
            13_000,
            there,
        )
        .expect("adopt")
        .expect("adopted");
    assert_ne!(
        fresh, old,
        "its old path said to be there still: not paired"
    );
    let plan = Plan {
        moved: vec![(
            old,
            moved_to.as_bytes().to_vec(),
            Stat {
                size: 5000,
                mtime_ns: 500 * 1_000_000_000,
            },
        )],
        ..Plan::default()
    };
    apply(&mut lib, place, &plan, 14_000, false, &STILL).expect("apply");
    assert_eq!(id_of(&mut lib, moved_to), Some(fresh));
    assert!(
        lib.item(old)
            .expect("read")
            .is_some_and(|(_, missing)| missing)
    );

    // missing in the plan (and new at its other path), but adopted there meanwhile as the
    // old row moved: there, not missing
    let e1 = "Shows/Harbour Lights/Season 1/Harbour Lights S01E01.mkv";
    let ep = id_of(&mut lib, e1).expect("known");
    let e1_moved = "Shows/Harbour Lights/S1/Harbour Lights S01E01.mkv";
    let ep_st = Stat {
        size: 900,
        mtime_ns: 100 * 1_000_000_000,
    };
    let gone = &mut |p: &Path| !p.ends_with(e1);
    let paired = lib
        .adopt(
            place,
            Path::new(e1_moved),
            ep_st.size,
            ep_st.mtime_ns,
            15_000,
            gone,
        )
        .expect("adopt");
    assert_eq!(paired, Some(ep));
    let plan = Plan {
        new: vec![(e1_moved.as_bytes().to_vec(), ep_st)],
        missing: vec![ep],
        ..Plan::default()
    };
    let r = apply(&mut lib, place, &plan, 16_000, false, &STILL).expect("apply");
    assert_eq!((r.new, r.missing), (0, 0), "{r:?}");
    assert!(
        lib.item(ep)
            .expect("read")
            .is_some_and(|(_, missing)| !missing)
    );
}

/// "Remove from library": the box forgets the file (its marks too); the next scan finds it
/// again, as new.
#[test]
fn a_forgotten_file_is_gone_until_the_next_scan_finds_it_as_new() {
    if no_sqlite() {
        return;
    }
    let s = Scratch::new("scan-forgotten");
    let mut lib = Library::open(&s.0).expect("open");
    let mut fake = media();
    run(&mut lib, &mut fake, 10_000);
    let rel = "Films/Quiet Meadow (2004).mkv";
    let id = id_of(&mut lib, rel).expect("known");
    lib.set_watched(id, true, 11_000).expect("watched");
    lib.forget_file(id).expect("forgotten");
    assert_eq!(id_of(&mut lib, rel), None);
    assert_eq!(lib.item(id).expect("read").map(|i| i.0.file), None);
    assert_eq!(lib.state(id), Ok(State::default()));
    let r = run(&mut lib, &mut fake, 20_000);
    assert_eq!((r.new, r.missing, r.unchanged), (1, 0, 4), "{r:?}");
    let back = id_of(&mut lib, rel).expect("back");
    assert_ne!(back, id);
    assert_eq!(lib.state(back), Ok(State::default()));
}

#[test]
fn a_folder_alone_is_scanned_with_the_instance_s_ids() {
    if no_sqlite() {
        return;
    }
    let s = Scratch::new("scan-folder");
    let mut lib = Library::open(&s.0).expect("open");
    let mut fake = media();
    run(&mut lib, &mut fake, 10_000);
    let folder = "Films/Ten Lanterns (1999)";
    fake.files.insert(
        format!("{folder}/Ten Lanterns (1999) 2160p.mkv"),
        Stat {
            size: 9000,
            mtime_ns: 900_000_000_000,
        },
    );
    // elsewhere in the place: neither found nor marked missing by the folder's scan
    fake.files.insert(
        "Films/Other (2010)/Other (2010).mkv".into(),
        Stat {
            size: 1,
            mtime_ns: 1,
        },
    );
    fake.files.remove("Films/Quiet Meadow (2004).mkv");
    let lists = fake.lists;
    let hint = Hint {
        film: true,
        tmdb: Some(77),
        tvdb: Some(5),
    };
    let r = scan_folder(
        &mut lib,
        &mut fake,
        Path::new(ROOT),
        folder.as_bytes(),
        20_000,
        &STILL,
        Some(&hint),
    )
    .expect("scanned");
    assert_eq!((r.new, r.missing, r.unchanged), (1, 0, 1), "{r:?}");
    assert_eq!(
        fake.lists - lists,
        1,
        "the folder alone listed (its Extras left out)"
    );
    assert!(id_of(&mut lib, "Films/Other (2010)/Other (2010).mkv").is_none());
    let new = id_of(&mut lib, &format!("{folder}/Ten Lanterns (1999) 2160p.mkv")).expect("added");
    let film = lib
        .films()
        .expect("films")
        .into_iter()
        .flat_map(|t| t.files)
        .find(|i| i.file == new)
        .expect("a film");
    match &film.what {
        Recognised::Film(f) => {
            assert_eq!(f.ids.tmdb, Some(77));
            assert_eq!(f.ids.tvdb, None, "a film has none");
        }
        other => panic!("{other:?}"),
    }
    assert_eq!(
        film.first_seen, 20_000,
        "dated by the scan, the place scanned whole before"
    );
    // re-encoded in place: recognised again, the instance's id kept
    if let Some(st) = fake
        .files
        .get_mut(&format!("{folder}/Ten Lanterns (1999) 2160p.mkv"))
    {
        st.size += 1;
    }
    fake.files.insert(
        "Films/Quiet Meadow (2004).mkv".into(),
        Stat {
            size: 5000,
            mtime_ns: 500_000_000_000,
        },
    );
    fake.files.remove("Films/Other (2010)/Other (2010).mkv");
    let r = run(&mut lib, &mut fake, 25_000);
    assert_eq!(r.changed, 1, "{r:?}");
    let again = lib
        .films()
        .expect("films")
        .into_iter()
        .flat_map(|t| t.files)
        .find(|i| i.file == new)
        .expect("a film");
    assert!(matches!(&again.what, Recognised::Film(f) if f.ids.tmdb == Some(77)));
    assert!(
        lib.recently_added(10)
            .expect("rows")
            .iter()
            .any(|i| i.file == new)
    );
    // the folder failing to list changes nothing
    fake.failing.insert(folder.to_string());
    let before = lib.total_changes();
    assert!(matches!(
        scan_folder(
            &mut lib,
            &mut fake,
            Path::new(ROOT),
            folder.as_bytes(),
            30_000,
            &STILL,
            None
        ),
        Err(ScanError::Offline(_))
    ));
    assert_eq!(lib.total_changes(), before);
}

#[test]
fn a_hint_fills_only_what_the_name_left_open() {
    let film = Hint {
        film: true,
        tmdb: Some(77),
        tvdb: None,
    };
    let show = Hint {
        film: false,
        tmdb: Some(1399),
        tvdb: Some(81189),
    };
    let named = recognise::recognise("Films/A Film (2020) {tmdb-12}/a.mkv", PlaceKind::Auto);
    assert_eq!(film.on(named.clone()), named, "the name's id kept");
    let plain = recognise::recognise("Films/A Film (2020)/a.mkv", PlaceKind::Auto);
    assert!(matches!(film.on(plain.clone()), Recognised::Film(f) if f.ids.tmdb == Some(77)));
    assert_eq!(
        show.on(plain.clone()),
        plain,
        "a film isn't given a show's ids"
    );
    let ep = recognise::recognise("Shows/A Show/Season 1/A Show S01E02.mkv", PlaceKind::Auto);
    assert!(matches!(
        show.on(ep.clone()),
        Recognised::Episode(e) if e.ids.tmdb == Some(1399) && e.ids.tvdb == Some(81189)
    ));
    assert_eq!(film.on(ep.clone()), ep);
    assert_eq!(format!("{show:?}"), "Hint { film: false }");
}

/// A whole scan's plan made before an import an instance told was scanned on its own
/// (`scan_folder`, the told thread's, while the whole scan waited): its row, added since the
/// whole scan began, isn't marked missing by it; a later scan that doesn't find it does.
#[test]
fn a_row_added_since_a_scan_began_is_not_missing_by_it() {
    if no_sqlite() {
        return;
    }
    let s = Scratch::new("scan-told-meanwhile");
    let mut lib = Library::open(&s.0).expect("open");
    let mut fake = media();
    run(&mut lib, &mut fake, 10_000);
    let place = lib.place(Path::new(ROOT)).expect("place");
    // the told thread's row, added at 20 000 while a whole scan begun at 19 999 waited
    let rel = "Films/Paper Boat (2009).mkv";
    let id = lib
        .add_file(place, rel.as_bytes(), 4000, 600 * 1_000_000_000, 20_000)
        .expect("added");
    let plan = Plan {
        missing: vec![id],
        ..Plan::default()
    };
    let r = apply(&mut lib, place, &plan, 19_999, false, &STILL).expect("apply");
    assert_eq!(r.missing, 0);
    assert!(lib.item(id).expect("read").is_some_and(|(_, m)| !m));
    let r = apply(&mut lib, place, &plan, 20_001, false, &STILL).expect("apply");
    assert_eq!(r.missing, 1, "a scan begun after it, not finding it");
}
