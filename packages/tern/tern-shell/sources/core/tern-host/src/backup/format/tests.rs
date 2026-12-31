// SPDX-License-Identifier: MIT
// Copyright (C) 2026-present Tern (https://github.com/roycomp/tern)

//! The file's form: each part comes back as it was, and wrong data costs the part it is in.

use super::*;

/// A backup with something in every part, odd names and texts among it.
fn full() -> Contents {
    let state = |watched, position_ms, last_played| State {
        position_ms,
        duration_ms: (position_ms > 0).then_some(5_400_000),
        watched,
        last_played,
        play_count: i64::from(watched),
    };
    let mark = |path: &[u8], sort, which: &str, title: Option<(&str, Option<i64>)>, state| Mark {
        path: path.to_vec(),
        size: 4_000_000_000,
        sort,
        which: which.into(),
        edition: (which == "f").then(|| "director's cut".into()),
        tmdb: title.map(|_| 603),
        name: ("ten lanterns".into(), title.and_then(|t| t.1)),
        title: title.map(|(t, y)| (t.into(), y)),
        state,
        waiting: which.is_empty(),
    };
    let mut settings = Store::new();
    settings.set("audio.dts", "on");
    settings.set("ui.name", "a = b\\ # \u{e9}");
    Contents {
        watched: Some(vec![
            mark(
                b"/media/a/Ten\tLanterns\n(1999)\\.mkv",
                Sort::Film,
                "f",
                Some(("Ten Lanterns", Some(1999))),
                state(true, 0, Some(1_790_000_000)),
            ),
            mark(
                b"/media/a/\xff\xfe odd \x01.mkv",
                Sort::Episode,
                "s1e2",
                None,
                state(false, 1_234_567, None),
            ),
            mark(
                b"/media/a/== settings ==",
                Sort::File,
                "",
                None,
                state(false, 0, None),
            ),
        ]),
        settings: Some(settings),
        sources: Some(OwnSources {
            list: "# the user's\n\n[films]\nurl = smb://nas.example/films\n== /sources 1 ==".into(),
            secrets: "films.password = Planted 42\\n\n\n".into(),
        }),
        wireguard: Some(Vpn {
            on: true,
            config: Wiped(b"[Interface]\r\nPrivateKey = PLANTED=\n\x00\xff".to_vec()),
        }),
        library: Some(Library {
            choices: Choices {
                added: vec![(b"/media/a/x\t\xf0.mkv".to_vec(), 1_780_000_000)],
                folders: vec![(b"/media/a/TV".to_vec(), PlaceKind::Shows)],
                titles: vec![Picked {
                    film: false,
                    tmdb: 1399,
                    poster: Some("/abc.jpg".into()),
                    backdrop: None,
                }],
            },
            asked: vec![
                (Kind::Films, 11, 1_790_000_100),
                (Kind::Shows, 12, 1_790_000_200),
            ],
        }),
    }
}

/// What `read` has of `part`, as it would be written.
fn of(read: &Read<'_>, part: Part) -> Result<Vec<u8>, Damaged> {
    let mut c = Contents::default();
    match part {
        Part::Watched => c.watched = read.watched()?,
        Part::Settings => c.settings = read.settings()?,
        Part::Sources => c.sources = read.sources()?,
        Part::WireGuard => c.wireguard = read.wireguard()?,
        Part::Library => c.library = read.library()?,
    }
    Ok(std::mem::take(&mut write(0, 0, &c).0))
}

fn all(bytes: &[u8]) -> [Result<Vec<u8>, Damaged>; 5] {
    let read = read(bytes);
    Part::ALL.map(|p| of(&read, p))
}

/// The same numbers at each run (xorshift).
struct Dice(u64);

impl Dice {
    fn below(&mut self, n: usize) -> usize {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        usize::try_from(self.0 % n as u64).unwrap_or(0)
    }
}

/// How many parts `bytes` lost of the backup whose parts are `was`; the others must be as they
/// were.
fn lost(bytes: &[u8], was: &[Result<Vec<u8>, Damaged>; 5], why: &str) -> usize {
    let mut lost = 0;
    let read = read(bytes);
    for (part, was) in Part::ALL.into_iter().zip(was) {
        match of(&read, part) {
            Err(Damaged) => {
                assert_eq!(read.part(part), PartState::Damaged, "{why}");
                lost += 1;
            }
            now => assert!(now == *was, "{part:?} reads as something else: {why}"),
        }
    }
    lost
}

#[test]
fn each_part_comes_back_as_it_was() {
    let c = full();
    let bytes = write(7, 1_798_700_000, &c);
    let read = read(&bytes.0);
    assert_eq!(read.number, Some(7));
    assert!(!read.newer && !read.nothing());
    assert_eq!(
        Part::ALL.map(|p| read.part(p)),
        [2, 2, 1, 1, 4].map(|entries| PartState::Ready { entries })
    );
    assert!(read.watched() == Ok(c.watched));
    assert!(read.settings().ok().flatten().map(|s| s.to_text()) == c.settings.map(|s| s.to_text()));
    assert!(read.sources() == Ok(c.sources));
    let (vpn, was) = (read.wireguard().ok().flatten(), c.wireguard);
    let (vpn, was) = (vpn.expect("a config"), was.expect("a config"));
    assert!(vpn.on == was.on && vpn.config.0 == was.config.0);
    let (lib, was) = (read.library().ok().flatten(), c.library);
    let (lib, was) = (lib.expect("choices"), was.expect("choices"));
    assert!(lib.choices == was.choices && lib.asked == was.asked);
}

#[test]
fn nothing_there_is_no_damage() {
    let none = write(1, 5, &Contents::default());
    let read = read(&none.0);
    assert_eq!(Part::ALL.map(|p| read.part(p)), [PartState::Empty; 5]);
    // a text with nothing in it is one all the same; a library with dates only counts none
    let bare = write(
        1,
        5,
        &Contents {
            sources: Some(OwnSources::default()),
            library: Some(Library::default()),
            ..Contents::default()
        },
    );
    let read = super::read(&bare.0);
    assert!(read.sources() == Ok(Some(OwnSources::default())));
    assert_eq!(read.part(Part::Sources), PartState::Ready { entries: 0 });
    assert_eq!(read.part(Part::Library), PartState::Ready { entries: 0 });
}

#[test]
fn a_bit_flipped_anywhere_costs_one_part_at_most() {
    let bytes = write(7, 1_798_700_000, &full());
    let was = all(&bytes.0);
    assert!(was.iter().all(Result::is_ok));
    let mut spoiled = [0; 2];
    let mut now = bytes.0.clone();
    for at in 0..now.len() {
        for bit in 0..8 {
            now[at] ^= 1 << bit;
            let n = lost(&now, &was, &format!("bit {bit} of byte {at}"));
            assert!(n <= 1, "bit {bit} of byte {at} cost {n} parts");
            spoiled[n] += 1;
            assert_eq!(read(&now).number, Some(7), "bit {bit} of byte {at}");
            now[at] ^= 1 << bit;
        }
    }
    // only the first line, the last and the lines between the parts cost none
    assert!(spoiled[1] > spoiled[0] * 5, "{spoiled:?}");
}

#[test]
fn what_a_bad_card_gives_is_never_taken_for_the_backup() {
    let bytes = write(7, 1_798_700_000, &full());
    let was = all(&bytes.0);
    let mut dice = Dice(0x7e57_ed0c_afe5_eed1);
    for round in 0..4000 {
        let mut now = bytes.0.clone();
        match round % 4 {
            // several bits anywhere
            0 => {
                for _ in 0..=dice.below(6) {
                    let at = dice.below(now.len());
                    now[at] ^= 1 << dice.below(8);
                }
            }
            // a piece of zeros, or of noise
            kind @ (1 | 2) => {
                let at = dice.below(now.len());
                let end = (at + 1 + dice.below(600)).min(now.len());
                for b in &mut now[at..end] {
                    *b = if kind == 1 { 0 } else { dice.below(256) as u8 };
                }
            }
            // a piece of it in another place
            _ => {
                let from = dice.below(now.len());
                let end = (from + 1 + dice.below(900)).min(now.len());
                let piece = now[from..end].to_vec();
                let to = dice.below(now.len());
                now.splice(to..to, piece);
            }
        }
        lost(&now, &was, &format!("round {round}"));
    }
}

#[test]
fn a_file_cut_short_has_the_parts_before_the_cut() {
    let bytes = write(7, 1_798_700_000, &full());
    let was = all(&bytes.0);
    let mut last = 5;
    for end in (0..bytes.0.len()).rev() {
        let n = 5 - lost(&bytes.0[..end], &was, &format!("cut at {end}"));
        assert!(n <= last, "cut at {end}");
        last = n;
    }
    assert_eq!(last, 0);
    assert!(read(b"").nothing() && read(b"\n\n").nothing());
}

#[test]
fn a_newer_tern_s_is_known_for_one_and_not_read() {
    let mut text =
        String::from_utf8(write(7, 1_798_700_000, &Contents::default()).0.clone()).expect("a text");
    let old = head(VERSION, 7, 1_798_700_000);
    let new = head(VERSION + 1, 7, 1_798_700_000);
    text = text.replace(&old, &new);
    let read = read(text.as_bytes());
    assert!(read.newer);
    assert_eq!(read.number, Some(7));
    assert_eq!(Part::ALL.map(|p| read.part(p)), [PartState::Damaged; 5]);
}

/// A part whose checksum is right, with `lines` in it.
fn holding(part: Part, lines: &str) -> Vec<u8> {
    let sum = checksum(VERSION, part, "1", lines.as_bytes());
    let name = name(part);
    format!(
        "{0}\n== {name} ==\n{lines}== /{name} 1 {sum:08x} ==\n\n{0}",
        head(VERSION, 1, 5)
    )
    .into_bytes()
}

#[test]
fn a_part_with_a_line_that_isn_t_one_isn_t_taken() {
    let good = " /a\t5\t0\t\t\t\t\t\t\t\t1\t0\t\t\t1\t0\n";
    let bytes = holding(Part::Watched, good);
    assert_eq!(
        read(&bytes).part(Part::Watched),
        PartState::Ready { entries: 1 }
    );
    for bad in [
        good.replace(" /a", "/a"),
        good.replace("\t5\t", "\t-5\t"),
        good.replace("\t5\t0", "\t5\t9"),
        good.replace("\t1\t0\n", "\t1\n"),
        good.replace("\t1\t0\n", "\t1\t0\tmore\n"),
        good.replace("/a", "/a\\"),
        good.replace("/a", "/a\\q"),
        good.replace("/a", "/a\\x4"),
    ] {
        assert_ne!(bad, good);
        let bytes = holding(Part::Watched, &format!("{good}{bad}"));
        assert_eq!(
            read(&bytes).part(Part::Watched),
            PartState::Damaged,
            "{bad:?}"
        );
    }
    for (part, bad) in [
        (Part::Settings, " not a setting at all\n"),
        (Part::Sources, " list\ta\n"),
        (Part::Sources, " list\ta\n passwords\tb\n other\tc\n"),
        (Part::WireGuard, " maybe\n config\ta\n"),
        (Part::WireGuard, " on\n"),
        (Part::Library, " folder\t99\t/a\n"),
        (Part::Library, " asked-film\t-1\t5\n"),
        (Part::Library, " what\t1\n"),
    ] {
        let bytes = holding(part, bad);
        assert_eq!(read(&bytes).part(part), PartState::Damaged, "{bad:?}");
    }
}
