// SPDX-License-Identifier: MIT
// Copyright (C) 2026-present Tern (https://github.com/roycomp/tern)

//! IntroDB's data with a few invented rows, packed here, and a network that is a list of
//! answers.

use super::gunzip::tests::pack;
use super::*;
use crate::tmdb::http::Response;

const HEADER: &str = "imdb_id,is_movie,season,episode,segment,start_ms,end_ms,confidence,submission_count,updated_at";

/// Three shows and a film, by their ids.
const ROWS: &str = "\
tt0000001,t,0,0,outro,4341718,4348576,1.000,1,2026-09-24T12:12:20Z
tt0000002,f,1,1,intro,95000,150000,0.950,4,2026-09-24T12:12:20Z
tt0000002,f,1,1,outro,2640000,2700000,0.950,4,2026-09-24T12:12:20Z
tt0000002,f,1,1,recap,0,60000,0.950,4,2026-09-24T12:12:20Z
tt0000002,f,1,2,post-credits,2700000,2730000,0.950,4,2026-09-24T12:12:20Z
tt0000002,f,2,10,outro,2650500,2700000,0.950,4,2026-09-24T12:12:20Z
tt0000002,f,many,1,outro,1,2,0.950,4,2026-09-24T12:12:20Z
tt00000025,f,1,1,intro,1000,31000,1.000,1,2026-09-24T12:12:20Z
tt0000003,f,1,1,intro,0,89500,1.000,1,2026-09-24T12:12:20Z
";

fn data(rows: &str) -> Vec<u8> {
    pack(format!("{HEADER}\n{rows}").as_bytes())
}

fn at(season: u16, episode: u16, part: Part, start: u64, end: u64) -> Segment {
    Segment {
        season,
        episode,
        part,
        start: Duration::from_millis(start),
        end: Duration::from_millis(end),
    }
}

fn second() -> [Segment; 3] {
    [
        at(1, 1, Part::Intro, 95_000, 150_000),
        at(1, 1, Part::Credits, 2_640_000, 2_700_000),
        at(2, 10, Part::Credits, 2_650_500, 2_700_000),
    ]
}

#[test]
fn a_show_s_times_are_found_by_its_id() {
    let file = data(ROWS);
    for sorted in [true, false] {
        let of = |id: &str| look_up(&file[..], id, sorted).expect("read");
        assert_eq!(of("tt0000002"), second());
        assert_eq!(of("tt00000025"), [at(1, 1, Part::Intro, 1000, 31_000)]);
        assert_eq!(of("tt0000003"), [at(1, 1, Part::Intro, 0, 89_500)]);
        // a film's rows are no show's; an id nobody has, one past them all, none
        for none in ["tt0000001", "tt0000004", "tt000000", "zz", ""] {
            assert_eq!(of(none), [], "{none}");
        }
    }
}

/// Out of order, everything is read; in order, nothing past the show's own.
#[test]
fn the_reading_stops_early_only_in_a_sorted_file() {
    let lines: Vec<&str> = ROWS.lines().collect();
    let late = format!("{ROWS}{}\n", lines[2]);
    let file = data(&late);
    assert!(!check(&file).expect("whole").sorted);
    assert_eq!(
        look_up(&file[..], "tt0000002", false).expect("read").len(),
        4
    );
    // said to be sorted: the late row isn't reached, nor damage after the show's
    assert_eq!(
        look_up(&file[..], "tt0000002", true).expect("read").len(),
        3
    );
    let many: String = (0..5000)
        .map(|n| format!("tt9{n:07},f,1,1,intro,0,9000,1,1,x\n"))
        .collect();
    let whole = data(&format!("{ROWS}{many}"));
    let cut = &whole[..whole.len() / 2];
    assert_eq!(look_up(cut, "tt0000002", true).expect("read"), second());
    assert!(look_up(cut, "tt0000002", false).is_err());
}

/// The columns by their names, wherever they are; lines of any ending and across pieces.
#[test]
fn the_columns_are_known_by_name() {
    let other = "imdb_id,note,end_ms,start_ms,segment,episode,season,is_movie\r\n\
                 tt0000002,x,150000,95000,intro,1,1,f\r\n\
                 tt0000002,x,2700000,2640000,outro,1,1,f";
    let file = pack(other.as_bytes());
    assert_eq!(
        look_up(&file[..], "tt0000002", true).expect("read"),
        second()[..2]
    );
    for bad in [
        "",
        "season,episode\n1,1\n",
        "is_movie,imdb_id,season,episode,segment,start_ms,end_ms\n",
        "imdb_id,is_movie,season,episode,segment,start_ms\n",
        "\u{1f}\n",
    ] {
        let file = pack(bad.as_bytes());
        assert!(look_up(&file[..], "tt0000002", true).is_err(), "{bad}");
        assert!(check(&file).is_err(), "{bad}");
    }
    // a row longer than any is no row, one that isn't text neither
    let long = data(&"x".repeat(200_000));
    assert!(look_up(&long[..], "tt0000002", false).is_err());
    let mut bytes = format!("{HEADER}\n").into_bytes();
    bytes.extend(b"tt0000002,f,1,1,intro,\xff\xfe,2\n");
    assert_eq!(
        look_up(&pack(&bytes)[..], "tt0000002", true).ok(),
        Some(vec![])
    );
    assert!(check(&pack(&bytes)).is_err(), "no rows to use");
}

#[test]
fn a_file_is_checked_through() {
    assert_eq!(
        check(&data(ROWS)).ok(),
        Some(Checked {
            used: 5,
            rows: 9,
            sorted: true
        })
    );
    let file = data(ROWS);
    assert!(check(&file[..file.len() - 1]).is_err(), "cut");
    let mut flipped = file.clone();
    flipped[400] ^= 1;
    assert!(check(&flipped).is_err(), "its checksum");
    assert!(check(b"not a gzip file").is_err());
}

#[test]
fn it_is_due_a_week_after_and_a_day_after_a_failure() {
    const NOW: i64 = 1_900_000_000;
    let never = Standing::default();
    assert!(never.due(NOW, None));
    let fetched = Standing {
        fetched: Some(NOW),
        bytes: 700,
        sorted: true,
        failed: None,
    };
    let table = [
        (fetched, NOW + 1, Some(700), false),
        (fetched, NOW + WEEK - 1, Some(700), false),
        (fetched, NOW + WEEK, Some(700), true),
        // the file gone, or another: at once
        (fetched, NOW + 1, None, true),
        (fetched, NOW + 1, Some(699), true),
        // the clock behind: not yet, unless by more than the wait
        (fetched, NOW - DAY, Some(700), false),
        (fetched, NOW - 2 * WEEK, Some(700), true),
    ];
    for (s, now, kept, due) in table {
        assert_eq!(s.due(now, kept), due, "{} {kept:?}", now - NOW);
        assert_eq!(Standing::parse(&s.text()), s);
        // failed since: a day on, whatever else
        let failed = Standing {
            failed: Some(now - DAY + 1),
            ..s
        };
        assert!(!failed.due(now, kept));
        assert_eq!(failed.due(now + 1, kept), s.due(now + 1, kept));
        assert_eq!(Standing::parse(&failed.text()), failed);
    }
    for odd in ["", "x", "- - - -", "1 2"] {
        assert!(!Standing::parse(odd).sorted, "{odd}");
    }
    assert_eq!(Standing::parse(&never.text()), never);
}

type Answer = Result<Response, NetError>;

/// Answers in order, and what was asked.
struct Net {
    answers: Vec<Answer>,
    asked: Vec<String>,
}

impl Net {
    fn new(answers: Vec<Answer>) -> Net {
        Net {
            answers,
            asked: Vec::new(),
        }
    }
}

impl Transport for Net {
    fn get(&mut self, req: &Request) -> Result<Response, NetError> {
        assert!(req.bearer.is_none() && req.api_key.is_none() && req.body.is_none());
        self.asked.push(format!("{req:?}"));
        self.answers.remove(0)
    }
}

fn ok(body: impl Into<Vec<u8>>) -> Answer {
    Ok(Response {
        status: 200,
        body: body.into(),
        ..Response::default()
    })
}

fn hex(bytes: &[u8]) -> String {
    sha256::digest(bytes)
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

fn manifest(bytes: usize, sha: &str) -> String {
    format!(
        r#"{{"schema_version": 1, "files": [
            {{"name": "other.csv.gz", "rows": 1, "bytes": 1, "sha256": ""}},
            {{"name": "segments.csv.gz", "rows": 9, "bytes": {bytes}, "sha256": "{sha}"}}]}}"#
    )
}

/// A folder of the test's own, gone with it.
struct Folder(PathBuf);

impl Folder {
    fn new(tag: &str) -> Folder {
        let real = std::fs::canonicalize(std::env::temp_dir()).expect("temp");
        let dir = real.join(format!("tern-introdb-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        Folder(dir)
    }

    fn kept(&self) -> Kept {
        Kept::new(self.0.join("introdb").join(SEGMENTS))
    }
}

impl Drop for Folder {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

#[test]
fn a_fetch_keeps_what_the_manifest_says() {
    let dir = Folder::new("fetch");
    let kept = dir.kept();
    // nothing kept: nothing found, no error
    assert_eq!(kept.len(), None);
    let none = Standing::default();
    assert_eq!(kept.look_up("tt0000002", &none).ok(), Some(vec![]));
    let file = data(ROWS);
    let mut net = Net::new(vec![
        ok(manifest(file.len(), &hex(&file).to_uppercase())),
        ok(file.clone()),
    ]);
    let (checked, bytes) = fetch(&mut net, &kept, &mut || true)
        .expect("fetched")
        .expect("not stopped");
    assert_eq!((checked.used, checked.sorted), (5, true));
    assert_eq!(
        net.asked,
        [
            "https://data.introdb.app/latest/manifest.json",
            "https://data.introdb.app/latest/segments.csv.gz"
        ]
    );
    assert_eq!(kept.len(), Some(bytes));
    let standing = Standing {
        fetched: Some(1),
        bytes,
        sorted: checked.sorted,
        failed: None,
    };
    assert_eq!(
        kept.look_up("tt0000002", &standing).ok(),
        Some(second().into())
    );
}

/// Anything wrong leaves the file kept as it is.
#[test]
fn a_fetch_that_fails_changes_nothing() {
    let dir = Folder::new("fails");
    let kept = dir.kept();
    let old = data(&ROWS[..ROWS.len() / 2]);
    tern_core::store::save_bytes(&kept.path, &old).expect("kept");
    let file = data(ROWS);
    let (len, sha) = (file.len(), hex(&file));
    let status = |status| {
        Ok(Response {
            status,
            ..Response::default()
        })
    };
    let bad = b"\x1f\x8b not what it says".to_vec();
    let table: Vec<(&str, Vec<Answer>, &str)> = vec![
        ("no network", vec![Err(NetError::Timeout)], "timed out"),
        ("no manifest", vec![status(404)], "answered 404"),
        ("no JSON", vec![ok("<html>")], "its manifest: not JSON"),
        (
            "not listed",
            vec![ok(r#"{"files": [{"name": "x"}]}"#)],
            "its manifest: the file isn't in it",
        ),
        (
            "too large",
            vec![ok(manifest(MAX_PACKED + 1, &sha))],
            "its manifest: the file is too large",
        ),
        (
            "no checksum",
            vec![ok(manifest(len, "abc"))],
            "its manifest: no checksum of the file",
        ),
        (
            "a large manifest",
            vec![ok(vec![b' '; MAX_MANIFEST + 1])],
            "its manifest: too large",
        ),
        (
            "no file",
            vec![ok(manifest(len, &sha)), status(503)],
            "answered 503",
        ),
        (
            "cut",
            vec![ok(manifest(len, &sha)), ok(&file[..len - 1])],
            "its file: ",
        ),
        (
            "another file",
            vec![ok(manifest(len, &hex(b"x"))), ok(file.clone())],
            "its file: not the manifest's checksum",
        ),
        (
            "not a file known",
            vec![ok(manifest(bad.len(), &hex(&bad))), ok(bad.clone())],
            "its file: ",
        ),
    ];
    for (why, answers, says) in table {
        let e = fetch(&mut Net::new(answers), &kept, &mut || true).expect_err(why);
        assert!(e.to_string().starts_with(says), "{why}: {e}");
        assert_eq!(kept.len(), Some(old.len() as u64), "{why}");
    }
    // told to stop before either request, or before the file is replaced
    for goes in 0..3 {
        let mut net = Net::new(vec![ok(manifest(len, &sha)), ok(file.clone())]);
        let mut left = goes;
        let mut go_on = || {
            left -= 1;
            left >= 0
        };
        let done = fetch(&mut net, &kept, &mut go_on).expect("no failure");
        assert_eq!(done, None);
        assert_eq!(net.asked.len(), usize::try_from(goes).unwrap_or(0));
        assert_eq!(kept.len(), Some(old.len() as u64));
    }
    // a place under the shares is refused
    let share = Kept::new("/storage/network/x/segments.csv.gz");
    let mut net = Net::new(vec![ok(manifest(len, &sha)), ok(file)]);
    let e = fetch(&mut net, &share, &mut || true).expect_err("refused");
    assert!(matches!(e, Failure::Keep(_)), "{e}");
}

/// By hand, on the real export (`TERN_INTRODB=<segments.csv.gz>`, `TERN_INTRODB_ID=<an IMDb
/// id>`): what it is, and how long a look-up takes.
#[test]
#[ignore = "takes IntroDB's export, which isn't kept with the sources"]
fn the_real_file_by_hand() {
    let path = std::env::var("TERN_INTRODB").expect("TERN_INTRODB");
    let id = std::env::var("TERN_INTRODB_ID").expect("TERN_INTRODB_ID");
    let packed = std::fs::read(&path).expect("the file");
    let time = |what: &str, f: &mut dyn FnMut() -> String| {
        let began = std::time::Instant::now();
        let said = f();
        eprintln!("{what}: {:?} ({said})", began.elapsed());
    };
    for _ in 0..3 {
        time("sha256", &mut || hex(&packed)[..8].to_string());
        time("check", &mut || format!("{:?}", check(&packed)));
        for (what, sorted) in [("whole file", false), ("up to the show", true)] {
            time(what, &mut || {
                let file = std::fs::File::open(&path).expect("the file");
                let found = look_up(file, &id, sorted).expect("read");
                format!("{} rows", found.len())
            });
        }
    }
}
