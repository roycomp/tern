// SPDX-License-Identifier: MIT
// Copyright (C) 2026-present Tern (https://github.com/roycomp/tern)

use std::io::Cursor;

use super::*;

/// An element: its id, a size of the shortest length, its data.
fn el(id: u32, data: &[u8]) -> Vec<u8> {
    let mut out: Vec<u8> = id
        .to_be_bytes()
        .into_iter()
        .skip_while(|b| *b == 0)
        .collect();
    let n = data.len() as u64;
    let len = (1..=8).find(|l| n < (1 << (7 * l)) - 1).expect("a size");
    let raw = n | 1 << (7 * len);
    out.extend(&raw.to_be_bytes()[8 - len..]);
    out.extend(data);
    out
}

fn num(id: u32, v: u64) -> Vec<u8> {
    let bytes = v.to_be_bytes();
    let skip = bytes.iter().take(7).take_while(|b| **b == 0).count();
    el(id, &bytes[skip..])
}

fn cat(parts: &[Vec<u8>]) -> Vec<u8> {
    parts.concat()
}

struct Track {
    number: u64,
    kind: u64,
    codec: &'static str,
    extra: Vec<u8>,
}

fn entry(t: &Track) -> Vec<u8> {
    el(
        id::TRACK_ENTRY,
        &cat(&[
            num(id::TRACK_NUMBER, t.number),
            num(id::TRACK_TYPE, t.kind),
            el(id::CODEC_ID, t.codec.as_bytes()),
            t.extra.clone(),
        ]),
    )
}

fn sub(number: u64, codec: &'static str, lang: &str, extra: Vec<u8>) -> Track {
    Track {
        number,
        kind: 0x11,
        codec,
        extra: cat(&[el(id::LANGUAGE, lang.as_bytes()), extra]),
    }
}

/// A cue point at `time` for `tracks`.
fn point(time: u64, tracks: &[u64]) -> Vec<u8> {
    let mut parts = vec![num(id::CUE_TIME, time)];
    parts.extend(tracks.iter().map(|t| {
        // the cluster's position (0xF1), as every one has
        el(
            id::CUE_TRACK_POSITIONS,
            &cat(&[num(id::CUE_TRACK, *t), num(0xF1, 4096)]),
        )
    }));
    el(id::CUE_POINT, &cat(&parts))
}

fn ebml(kind: &str) -> Vec<u8> {
    el(id::EBML, &el(id::DOC_TYPE, kind.as_bytes()))
}

fn seek_entry(id: u32, at: u64) -> Vec<u8> {
    let raw: Vec<u8> = id
        .to_be_bytes()
        .into_iter()
        .skip_while(|b| *b == 0)
        .collect();
    // the position in 8 bytes, so that the SeekHead's own size doesn't depend on it
    el(
        id::SEEK,
        &cat(&[
            el(id::SEEK_ID, &raw),
            el(id::SEEK_POSITION, &at.to_be_bytes()),
        ]),
    )
}

/// A segment of unknown size, as a program that streams writes it.
fn segment(body: &[u8]) -> Vec<u8> {
    let mut out = id::SEGMENT.to_be_bytes().to_vec();
    out.extend([0x01, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff]);
    out.extend(body);
    out
}

fn info(scale: u64) -> Vec<u8> {
    el(id::INFO, &num(id::TIMESTAMP_SCALE, scale))
}

fn tracks(list: &[Track]) -> Vec<u8> {
    el(
        id::TRACKS,
        &cat(&list.iter().map(entry).collect::<Vec<_>>()),
    )
}

/// A film as mkvmerge lays it out: a SeekHead, the headers, the clusters (`clusters` bytes),
/// the cues at the end.
fn film(scale: u64, list: &[Track], cues: &[Vec<u8>], clusters: usize) -> Vec<u8> {
    let (info, tracks) = (info(scale), tracks(list));
    let cluster = el(id::CLUSTER, &vec![0x55; clusters]);
    let head = |cues_at: u64, tracks_at: u64| {
        el(
            id::SEEK_HEAD,
            &cat(&[
                seek_entry(id::TRACKS, tracks_at),
                seek_entry(id::CUES, cues_at),
            ]),
        )
    };
    let n = head(0, 0).len();
    let tracks_at = n + info.len();
    let cues_at = tracks_at + tracks.len() + cluster.len();
    let body = cat(&[
        head(cues_at as u64, tracks_at as u64),
        info,
        tracks,
        cluster,
        el(id::CUES, &cues.concat()),
    ]);
    cat(&[ebml("matroska"), segment(&body)])
}

const VIDEO: u64 = 1;

fn video() -> Track {
    Track {
        number: VIDEO,
        kind: 1,
        codec: "V_MPEGH/ISO/HEVC",
        extra: Vec::new(),
    }
}

fn get(file: &[u8]) -> Result<Vec<TrackTimes>, Unavailable> {
    read_from(Cursor::new(file), Limits::default())
}

/// A reader that counts what is read, and takes its time.
struct Counted<'a> {
    r: Cursor<&'a [u8]>,
    bytes: &'a std::cell::Cell<u64>,
    wait: Duration,
}

impl Read for Counted<'_> {
    fn read(&mut self, b: &mut [u8]) -> io::Result<usize> {
        std::thread::sleep(self.wait);
        let n = self.r.read(b)?;
        self.bytes.set(self.bytes.get() + n as u64);
        Ok(n)
    }
}

impl Seek for Counted<'_> {
    fn seek(&mut self, p: SeekFrom) -> io::Result<u64> {
        self.r.seek(p)
    }
}

#[test]
fn every_subtitle_track_s_times_come_from_the_index_alone() {
    let forced = cat(&[num(id::FLAG_FORCED, 1), el(id::NAME, b"Signs")]);
    let list = [
        video(),
        sub(3, "S_TEXT/UTF8", "ger", Vec::new()),
        sub(4, "S_HDMV/PGS", "eng", num(id::FLAG_HEARING_IMPAIRED, 1)),
        sub(5, "S_TEXT/ASS", "und", forced),
        // not in the index
        sub(6, "S_VOBSUB", "fre", Vec::new()),
    ];
    // out of order, one time twice, points shared by tracks
    let cues = [
        point(0, &[VIDEO]),
        point(1_500, &[VIDEO, 3]),
        point(1_600, &[4]),
        point(9_000, &[3, 5]),
        point(4_250, &[3]),
        point(4_250, &[3, 4]),
    ];
    let file = film(1_000_000, &list, &cues, 3 << 20);
    let read = std::cell::Cell::new(0);
    let r = Counted {
        r: Cursor::new(&file),
        bytes: &read,
        wait: Duration::ZERO,
    };
    let got = read_from(r, Limits::default()).expect("times");
    assert_eq!(
        got,
        [
            TrackTimes {
                language: "deu".into(),
                starts_us: vec![1_500_000, 4_250_000, 9_000_000],
                ..TrackTimes::default()
            },
            TrackTimes {
                language: "eng".into(),
                hearing_impaired: true,
                pictures: true,
                starts_us: vec![1_600_000, 4_250_000],
                ..TrackTimes::default()
            },
            TrackTimes {
                title: "Signs".into(),
                forced: true,
                starts_us: vec![9_000_000],
                ..TrackTimes::default()
            },
        ]
    );
    assert!(read.get() < 1024, "{} bytes of {}", read.get(), file.len());
}

#[test]
fn other_layouts_read_too() {
    let list = [video(), sub(2, "S_TEXT/UTF8", "eng", Vec::new())];
    let cues = el(id::CUES, &point(90, &[2]));
    let cluster = el(id::CLUSTER, &[0; 64]);
    // the cues before the clusters and no SeekHead; ticks of 0.1 ms; an element passed over
    let front = cat(&[
        ebml("webm"),
        segment(&cat(&[
            el(0xEC, &[0; 300]),
            info(100_000),
            tracks(&list),
            cues.clone(),
            cluster.clone(),
        ])),
    ]);
    assert_eq!(get(&front).unwrap()[0].starts_us, [9_000]);
    // no Info: milliseconds; no language: English, by the format's default
    let bare = Track {
        extra: Vec::new(),
        ..sub(2, "S_TEXT/UTF8", "", Vec::new())
    };
    let plain = cat(&[
        ebml("matroska"),
        segment(&cat(&[tracks(&[bare]), cues.clone(), cluster.clone()])),
    ]);
    let got = get(&plain).unwrap();
    assert_eq!(
        (got[0].language.as_str(), &got[0].starts_us[..]),
        ("eng", &[90_000][..])
    );
    // a first SeekHead that names a second, at the end, that names the cues
    let (i, t) = (info(1_000_000), tracks(&list));
    let first = |at: u64| el(id::SEEK_HEAD, &seek_entry(id::SEEK_HEAD, at));
    let cues_at = first(0).len() + i.len() + t.len() + cluster.len();
    let second = el(id::SEEK_HEAD, &seek_entry(id::CUES, cues_at as u64));
    let two = cat(&[
        ebml("matroska"),
        segment(&cat(&[
            first((cues_at + cues.len()) as u64),
            i,
            t,
            cluster,
            cues,
            second,
        ])),
    ]);
    assert_eq!(get(&two).unwrap()[0].starts_us, [90_000]);
    // a language as BCP 47 goes before the older one
    let tag = sub(2, "S_TEXT/UTF8", "eng", el(id::LANGUAGE_BCP47, b"pt-BR"));
    let file = film(1_000_000, &[tag], &[point(1, &[2])], 8);
    assert_eq!(get(&file).unwrap()[0].language, "por");
}

#[test]
fn no_times_is_a_plain_answer() {
    for file in [
        &b""[..],
        b"\x1a",
        b"not a film at all, just some text in a file",
        b"\0\0\0\x20ftypisom\0\0\x02\0isomiso2mp41",
        &ebml("something else"),
    ] {
        let got = get(file);
        assert!(matches!(got, Err(Unavailable::NotMatroska)), "{got:?}");
    }
    let text = || sub(2, "S_TEXT/UTF8", "eng", Vec::new());
    for (file, what) in [
        // only the video in the index, as older programs wrote it; no cues; no subtitles
        (
            film(1_000_000, &[video(), text()], &[point(5, &[VIDEO])], 8),
            "video",
        ),
        (
            cat(&[ebml("matroska"), segment(&tracks(&[text()]))]),
            "no index",
        ),
        (
            film(1_000_000, &[video()], &[point(5, &[2])], 8),
            "no track",
        ),
        // times in the wrong unit
        (
            film(1_000_000, &[text()], &[point(1 << 50, &[2])], 8),
            "unit",
        ),
    ] {
        let got = get(&file);
        assert!(matches!(got, Err(Unavailable::NoIndex)), "{what}: {got:?}");
    }
}

#[test]
fn the_limits_hold() {
    let list = [sub(2, "S_TEXT/UTF8", "eng", Vec::new())];
    let points: Vec<Vec<u8>> = (0..5000).map(|i| point(i * 1000, &[2])).collect();
    let file = film(1_000_000, &list, &points, 8);
    let few = Limits {
        bytes: 20_000,
        ..Limits::default()
    };
    let got = read_from(Cursor::new(&file), few);
    assert!(matches!(got, Err(Unavailable::TooMuch)), "{got:?}");
    // a share that answers slowly
    let read = std::cell::Cell::new(0);
    let r = Counted {
        r: Cursor::new(&file),
        bytes: &read,
        wait: Duration::from_millis(20),
    };
    let short = Limits {
        time: Duration::from_millis(50),
        ..Limits::default()
    };
    let t0 = Instant::now();
    let got = read_from(r, short);
    assert!(matches!(got, Err(Unavailable::TooMuch)), "{got:?}");
    assert!(t0.elapsed() < Duration::from_secs(1));
}

/// What a file says of itself is never believed past its end or the limits, and never loops.
#[test]
fn hostile_files_end_in_an_answer() {
    let list = [video(), sub(2, "S_TEXT/UTF8", "eng", Vec::new())];
    let points: Vec<Vec<u8>> = (0..50).map(|i| point(i * 1000, &[VIDEO, 2])).collect();
    let good = film(1_000_000, &list, &points, 64);
    assert_eq!(get(&good).unwrap()[0].starts_us.len(), 50);
    // cut anywhere
    for n in 0..good.len() {
        let _ = get(&good[..n]);
    }
    // a SeekHead that names itself, or a place past the end
    for at in [0, u64::MAX, u64::MAX - 40, 1 << 40] {
        for id in [id::SEEK_HEAD, id::CUES, id::TRACKS] {
            let head = el(id::SEEK_HEAD, &seek_entry(id, at));
            let file = cat(&[ebml("matroska"), segment(&head)]);
            assert!(get(&file).is_err());
        }
    }
    // an index that says it is huge
    let mut huge = cat(&[ebml("matroska"), segment(&tracks(&list))]);
    huge.extend(id::CUES.to_be_bytes());
    huge.extend([0x01, 0, 0xff, 0xff, 0xff, 0xff, 0xff, 0xfe]);
    huge.extend([0; 64]);
    assert!(matches!(
        get(&huge),
        Err(Unavailable::TooMuch | Unavailable::Damaged)
    ));
    // elements without end before the first cluster
    let many = cat(&[ebml("matroska"), segment(&el(0xEC, &[]).repeat(100_000))]);
    assert!(matches!(get(&many), Err(Unavailable::NoIndex)));
    // bytes changed at random (the same ones each run)
    let mut x = 0x2545_f491_4f6c_dd1du64;
    let mut next = || {
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
        x
    };
    for _ in 0..5_000 {
        let mut file = good.clone();
        for _ in 0..1 + next() % 4 {
            let at = (next() % file.len() as u64) as usize;
            file[at] = next() as u8;
        }
        if let Ok(tracks) = get(&file) {
            assert!(tracks.iter().all(|t| t.starts_us.is_sorted()));
            let range = 0..=MAX_TIME_US as i64;
            let mut all = tracks.iter().flat_map(|t| &t.starts_us);
            assert!(all.all(|us| range.contains(us)));
        }
    }
}

/// A time and a scale near the top of what the format can say: neither a wrapped time nor a
/// panic.
#[test]
fn times_past_any_film_s_length_are_left_out() {
    let list = [video(), sub(2, "S_TEXT/UTF8", "eng", Vec::new())];
    let points = [point(5, &[2]), point(u64::MAX, &[2])];
    // a second a tick, the longest taken
    let file = film(MAX_SCALE, &list, &points, 4);
    assert_eq!(get(&file).unwrap()[0].starts_us, [5_000_000]);
    for scale in [MAX_SCALE + 1, 1 << 63, u64::MAX] {
        let file = film(scale, &list, &points, 4);
        assert!(matches!(get(&file), Err(Unavailable::Damaged)), "{scale}");
    }
    // the product alone, whatever its scale: past i128, and just past it into the negative
    let index = cat(&points);
    let track = || vec![(2, TrackTimes::default())];
    for scale in [1 << 63, u64::MAX - 1, u64::MAX] {
        let got = times(&index, scale, track());
        let none = matches!(&got, Err(Unavailable::NoIndex));
        assert!(none, "{scale}: {got:?}");
    }
}

#[test]
fn the_track_to_compare_with() {
    let t = |language: &str, n: i64| TrackTimes {
        language: language.into(),
        starts_us: (0..n).collect(),
        ..TrackTimes::default()
    };
    let pick = |tracks: &[TrackTimes], lang: &str| {
        reference(tracks, lang).map(|r| {
            let at = tracks.iter().position(|x| std::ptr::eq(x, r));
            at.expect("one of them")
        })
    };
    let tracks = [
        // a forced one, one that is but doesn't say so, a commentary
        TrackTimes {
            forced: true,
            ..t("eng", 900)
        },
        t("eng", 60),
        TrackTimes {
            title: "Director's Commentary".into(),
            ..t("eng", 1900)
        },
        TrackTimes {
            pictures: true,
            ..t("eng", 3000)
        },
        TrackTimes {
            hearing_impaired: true,
            ..t("fra", 1700)
        },
        t("fra", 1500),
    ];
    assert_eq!(
        pick(&tracks, "en"),
        Some(3),
        "its language, though pictures"
    );
    assert_eq!(
        pick(&tracks, "fre"),
        Some(5),
        "not the one for the hearing impaired"
    );
    assert_eq!(pick(&tracks, "por-BR"), Some(5), "text, of the others");
    assert_eq!(pick(&tracks[..2], "eng"), Some(1));
    assert_eq!(
        pick(&[t("eng", 20)], "eng"),
        None,
        "too few to say anything"
    );
    assert_eq!(pick(&[], "eng"), None);
}

#[test]
fn a_file_is_opened_read_only_and_a_missing_one_is_said() {
    let dir = std::env::temp_dir().join(format!("tern-cuetimes-{}", std::process::id()));
    std::fs::create_dir_all(&dir).expect("a folder");
    let path = dir.join("film.mkv");
    let list = [sub(2, "S_TEXT/UTF8", "eng", Vec::new())];
    std::fs::write(&path, film(1_000_000, &list, &[point(7, &[2])], 8)).expect("written");
    let got = read(&path, Limits::default());
    let none = read(&dir.join("none.mkv"), Limits::default());
    std::fs::remove_dir_all(&dir).expect("removed");
    assert_eq!(got.expect("times")[0].starts_us, [7_000]);
    assert!(matches!(none, Err(Unavailable::Io(_))));
}
