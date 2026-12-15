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
struct Fake {
    root: PathBuf,
    files: BTreeMap<String, Stat>,
    /// Folders (below the root; "" the root) whose listing fails.
    failing: HashSet<String>,
    /// Folders whose listing is cut short.
    truncated: HashSet<String>,
    lists: usize,
}

impl Fake {
    fn new(files: &[(&str, u64, i64)]) -> Fake {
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
            lists: 0,
        }
    }

    fn rel(&self, p: &Path) -> String {
        p.strip_prefix(&self.root)
            .map(|r| r.to_string_lossy().into_owned())
            .unwrap_or_default()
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
        let mut names: BTreeMap<String, bool> = BTreeMap::new();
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
            truncated: self.truncated.contains(&rel),
        })
    }

    fn stat(&mut self, file: &Path) -> io::Result<Stat> {
        self.files
            .get(&self.rel(file))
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
