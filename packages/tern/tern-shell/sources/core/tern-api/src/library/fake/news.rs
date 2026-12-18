// SPDX-License-Identifier: MIT
// Copyright (C) 2026-present Tern (https://github.com/roycomp/tern)

//! The fake library's credits, file information and arrivals (the module's comment of
//! `super`).

use std::path::Path;
use std::time::Duration;

use super::super::{
    Arrival, AudioInfo, CastMember, DolbyVisionInfo, FileInfo, Item, ItemId, Kind, LibraryError,
    LibraryEvent, MatchState, PictureId, Row, SubtitleInfo, Title, UserState, VideoInfo,
};
use super::{Entry, FakeLibrary, SHOW, about, art, episode, episode_details, show_details};
use crate::CoreEvent;
use crate::playback::status::{Dynamic, Rational};
use crate::playback::tracks::{Bitstream, Layout, TrackFlags, TrackId};

/// "Ten Lanterns"' cast: [`MAX_CAST`](super::super::MAX_CAST) of them, all but three with a
/// portrait (pictures 71 to 87).
pub(super) fn long_cast() -> Vec<CastMember> {
    const PEOPLE: [(&str, &str); 20] = [
        ("Ada Brightwater", "Iris"),
        ("Tom Fenwick", "The Lamplighter"),
        ("Mira Solberg", "Agnes"),
        ("Jonah Peel", "The Mayor"),
        ("Rosa Kettering", "Widow Hale"),
        ("Ilan Moor", "Young Tom"),
        ("Bea Arkwright", "The Schoolteacher"),
        ("Cass Ondine", "Ferry Captain"),
        ("Pell Hart", "Constable Rook"),
        ("Wen Ashby", "The Glassblower"),
        ("Noa Fitch", "Innkeeper"),
        ("Dov Larkin", "The Stranger"),
        ("Esme Quill", "Choir Girl"),
        ("Hal Brandt", "Night Watchman"),
        ("Lio Marsh", "Coal Merchant"),
        ("Tova Wren", "The Doctor"),
        ("Gus Penhale", "Ticket Seller"),
        ("Rhea Coyle", "Lantern Maker's Wife"),
        ("Saul Dennet", "Old Fisherman"),
        ("Ivy Prentice", "The Girl at the Window"),
    ];
    let mut portraits = 71..=87u64;
    PEOPLE
        .iter()
        .enumerate()
        .map(|(i, (name, part))| CastMember {
            name: name.to_string(),
            character: (i != 13).then(|| part.to_string()),
            // three without a picture, as TMDB has some
            profile: if matches!(i, 5 | 11 | 17) {
                None
            } else {
                portraits.next().map(PictureId)
            },
        })
        .collect()
}

fn rate(num: u64, den: u64) -> Option<Rational> {
    Rational::new(num, den)
}

fn flags(default: bool, forced: bool) -> TrackFlags {
    TrackFlags {
        default,
        forced,
        ..TrackFlags::default()
    }
}

#[allow(clippy::too_many_arguments)]
fn audio(
    id: u32,
    codec: &str,
    format: Option<Bitstream>,
    (atmos, dts_x): (bool, bool),
    (channels, main, lfe): (u8, u8, u8),
    language: &str,
    title: &str,
    default: bool,
) -> AudioInfo {
    AudioInfo {
        id: TrackId(id),
        codec: codec.into(),
        format,
        atmos,
        dts_x,
        channels,
        layout: Some(Layout { main, lfe }),
        rate: Some(48_000),
        language: language.into(),
        language_code: (!language.is_empty()).then(|| language.to_string()),
        title: title.into(),
        flags: flags(default, false),
    }
}

fn subtitle(id: u32, codec: &str, language: &str, forced: bool) -> SubtitleInfo {
    SubtitleInfo {
        id: TrackId(id),
        codec: codec.into(),
        pictures: codec.contains("pgs") || codec.contains("dvd"),
        language: language.into(),
        language_code: Some(language.to_string()),
        title: if forced {
            "Forced".into()
        } else {
            String::new()
        },
        flags: flags(false, forced),
    }
}

fn video(codec: &str, profile: &str, (width, height): (u32, u32), depth: u8) -> VideoInfo {
    VideoInfo {
        codec: codec.into(),
        profile: Some(profile.into()),
        width,
        height,
        frame_rate: rate(24_000, 1001),
        bit_depth: depth,
        dynamic: Dynamic::Sdr,
        dolby_vision: None,
        hdr10_plus: false,
        max_luminance: None,
        max_cll: None,
        max_fall: None,
    }
}

/// The made-up file of the fake's item `i` (0-based), as the core would read it.
fn made_up(i: usize, path: &Path) -> FileInfo {
    let name = path
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default();
    let min = |m: u64| Some(Duration::from_secs(m * 60));
    let hdr10 = |v: VideoInfo| VideoInfo {
        dynamic: Dynamic::Hdr10,
        max_luminance: Some(1000),
        max_cll: Some(1100),
        max_fall: Some(380),
        ..v
    };
    let mkv = "matroska,webm".to_string();
    match i {
        // Dolby Vision 8.1 over HDR10, with HDR10+ too; TrueHD Atmos, E-AC-3 Atmos, AC-3
        0 => FileInfo {
            name,
            container: mkv,
            size: 58_412_903_118,
            duration: min(112),
            video: Some(VideoInfo {
                dolby_vision: Some(DolbyVisionInfo {
                    profile: 8,
                    level: Some(6),
                    compatibility: 1,
                    base: DolbyVisionInfo::base_of(1),
                }),
                hdr10_plus: true,
                ..hdr10(video("hevc", "Main 10", (3840, 2160), 10))
            }),
            audio: vec![
                audio(
                    1,
                    "truehd",
                    Some(Bitstream::TrueHd),
                    (true, false),
                    (8, 7, 1),
                    "eng",
                    "TrueHD Atmos 7.1",
                    true,
                ),
                audio(
                    2,
                    "eac3",
                    Some(Bitstream::Eac3),
                    (true, false),
                    (6, 5, 1),
                    "eng",
                    "",
                    false,
                ),
                audio(
                    3,
                    "ac3",
                    Some(Bitstream::Ac3),
                    (false, false),
                    (6, 5, 1),
                    "fra",
                    "",
                    false,
                ),
            ],
            subtitles: vec![
                subtitle(4, "hdmv_pgs_subtitle", "eng", false),
                subtitle(5, "hdmv_pgs_subtitle", "eng", true),
                subtitle(6, "subrip", "fra", false),
            ],
        },
        // SDR H.264 with DTS-HD MA 5.1
        1 => FileInfo {
            name,
            container: mkv,
            size: 14_903_221_870,
            duration: min(98),
            video: Some(video("h264", "High", (1920, 1080), 8)),
            audio: vec![audio(
                1,
                "dts",
                Some(Bitstream::DtsHdMa),
                (false, false),
                (6, 5, 1),
                "eng",
                "DTS-HD MA 5.1",
                true,
            )],
            subtitles: vec![subtitle(2, "subrip", "eng", false)],
        },
        // HDR10 with DTS:X
        2 => FileInfo {
            name,
            container: mkv,
            size: 41_220_118_004,
            duration: min(87),
            video: Some(hdr10(video("hevc", "Main 10", (3840, 2160), 10))),
            audio: vec![audio(
                1,
                "dts",
                Some(Bitstream::DtsHdMa),
                (false, true),
                (8, 7, 1),
                "eng",
                "DTS:X",
                true,
            )],
            subtitles: Vec::new(),
        },
        // HLG in MP4, AAC
        3 => FileInfo {
            name,
            container: "mov,mp4,m4a,3gp,3g2,mj2".into(),
            size: 6_118_004_220,
            duration: min(131),
            video: Some(VideoInfo {
                dynamic: Dynamic::Hlg,
                frame_rate: rate(50, 1),
                ..video("hevc", "Main 10", (3840, 2160), 10)
            }),
            audio: vec![audio(
                1,
                "aac",
                None,
                (false, false),
                (2, 2, 0),
                "",
                "",
                true,
            )],
            subtitles: Vec::new(),
        },
        // the episodes: SDR 1080p, E-AC-3 Atmos
        4..=6 => FileInfo {
            name,
            container: mkv,
            size: 2_402_118_330,
            duration: min(45),
            video: Some(video("hevc", "Main", (1920, 1080), 8)),
            audio: vec![audio(
                1,
                "eac3",
                Some(Bitstream::Eac3),
                (true, false),
                (6, 5, 1),
                "eng",
                "",
                true,
            )],
            subtitles: vec![subtitle(2, "subrip", "eng", false)],
        },
        // anything else (the file not recognised, a film arrived): plain H.264 and AAC
        _ => FileInfo {
            name,
            container: mkv,
            size: 1_801_224_009,
            duration: min(94),
            video: Some(video("h264", "High", (1920, 1080), 8)),
            audio: vec![audio(
                1,
                "aac",
                None,
                (false, false),
                (2, 2, 0),
                "und",
                "",
                true,
            )],
            subtitles: Vec::new(),
        },
    }
}

impl FakeLibrary {
    /// What `FileInfo` answers for `item`: one set ([`FakeLibrary::set_file_info`]), else
    /// the made-up file; the show's item is no file.
    pub fn file_info(&self, item: ItemId) -> Result<Box<FileInfo>, LibraryError> {
        if let Some((_, r)) = self.file_infos.iter().find(|(i, _)| *i == item) {
            return r.clone();
        }
        let i = self
            .entries
            .iter()
            .position(|e| e.item.id == item)
            .ok_or(LibraryError::NoSuchItem)?;
        Ok(Box::new(made_up(i, &self.entries[i].path)))
    }

    /// The answer `FileInfo` gives for `item` from now on (an error: a probe failed).
    pub fn set_file_info(&mut self, item: ItemId, info: Result<Box<FileInfo>, LibraryError>) {
        self.file_infos.retain(|(i, _)| *i != item);
        self.file_infos.push((item, info));
    }

    /// Whether `RequestTitle` asked for the title this run (answered `Added` or
    /// `AlreadyThere`).
    pub fn requested(&self, kind: Kind, tmdb_id: u64) -> bool {
        self.requested.contains(&(kind, tmdb_id))
    }

    fn next_id(&self) -> u64 {
        self.entries.iter().map(|e| e.item.id.0).max().unwrap_or(0) + 1
    }

    fn next_added(&self) -> u64 {
        self.entries.iter().map(|e| e.added).max().unwrap_or(0) + 1
    }

    /// An Explore film (by its TMDB id) imported by Radarr: added to the library, matched,
    /// and said as the core says it ([`LibraryEvent::Arrived`], then the films' rows and
    /// list changed). None for an id the catalogue doesn't have or the library has already.
    pub fn arrive_film(&mut self, tmdb_id: u64) -> Vec<CoreEvent> {
        let Some((title, year)) = super::explore::catalogue_title(Kind::Films, tmdb_id) else {
            return Vec::new();
        };
        let had = self.entries.iter().any(|e| {
            e.item
                .details
                .as_ref()
                .is_some_and(|d| d.tmdb_id == Some(tmdb_id))
        });
        if had {
            return Vec::new();
        }
        let id = ItemId(self.next_id());
        let item = Item {
            id,
            title: Title::Film {
                title: title.to_string(),
                edition: None,
                part: None,
            },
            year: Some(year),
            state: UserState::default(),
            artwork: art(61, 62, None, None),
            show: None,
            matched: MatchState::Matched,
            details: Some(Box::new(super::super::Details {
                tmdb_id: Some(tmdb_id),
                ..about(title, year, "Fetched by the fake Radarr.", 101, &["Drama"])
            })),
            show_details: None,
        };
        let added = self.next_added();
        self.entries.push(Entry {
            item,
            kind: Kind::Films,
            path: Path::new(super::FILMS_PLACE).join(format!("{title} ({year}).mkv")),
            added,
            played: 0,
        });
        let arrival = Arrival {
            kind: Kind::Films,
            tmdb_id,
            title: title.to_string(),
            year: Some(year),
            episode: None,
            count: 1,
            item: id,
            requested: self.requested(Kind::Films, tmdb_id),
        };
        arrived(arrival, Kind::Films)
    }

    /// The show's next `count` episodes of season 1 imported by Sonarr together: added and
    /// said as one arrival (its first episode, the count).
    pub fn arrive_episodes(&mut self, count: u16) -> Vec<CoreEvent> {
        if count == 0 {
            return Vec::new();
        }
        let last = self
            .entries
            .iter()
            .filter_map(|e| match &e.item.title {
                Title::Episode { episodes, .. } => episodes.iter().max().copied(),
                Title::Film { .. } | Title::Show { .. } | Title::Unknown { .. } => None,
            })
            .max()
            .unwrap_or(0);
        let mut first = None;
        for n in last + 1..=last + count {
            let id = ItemId(self.next_id());
            first.get_or_insert(id);
            let (title, year) = episode(n);
            let item = Item {
                id,
                title,
                year,
                state: UserState::default(),
                artwork: art(51, 52, Some(53), Some(55)),
                show: Some(SHOW),
                matched: MatchState::Matched,
                details: Some(Box::new(episode_details(n))),
                show_details: Some(Box::new(show_details())),
            };
            let added = self.next_added();
            self.entries.push(Entry {
                item,
                kind: Kind::Shows,
                path: Path::new(super::SHOWS_PLACE).join(format!(
                    "Harbour Lights/Season 1/Harbour Lights S01E{n:02}.mkv"
                )),
                added,
                played: 0,
            });
        }
        let Some(item) = first else {
            return Vec::new();
        };
        let tmdb_id = 900_001;
        let arrival = Arrival {
            kind: Kind::Shows,
            tmdb_id,
            title: "Harbour Lights".into(),
            year: Some(2015),
            episode: Some((1, last + 1)),
            count: u32::from(count),
            item,
            requested: self.requested(Kind::Shows, tmdb_id),
        };
        arrived(arrival, Kind::Shows)
    }
}

/// An arrival as the core says it: the news, then the kind's rows and full list changed.
fn arrived(arrival: Arrival, kind: Kind) -> Vec<CoreEvent> {
    let mut out: Vec<CoreEvent> = vec![LibraryEvent::Arrived { arrival }.into()];
    for row in [Row::RecentlyAdded, Row::Resume] {
        out.push(LibraryEvent::RowChanged { row, kind }.into());
    }
    out.push(LibraryEvent::ListChanged { kind }.into());
    out
}

#[cfg(test)]
mod tests {
    use super::super::super::{LibraryRequest, MAX_CAST, ProbeError, QueryId};
    use super::*;
    use crate::playback::fake::FakeSessions;

    fn library(out: Vec<CoreEvent>) -> Vec<LibraryEvent> {
        out.into_iter()
            .filter_map(|e| match e {
                CoreEvent::Library(l) => Some(l),
                _ => None,
            })
            .collect()
    }

    /// A film's details carry its directors, writers and a long cast with portraits; the
    /// show's its creators; each portrait is a picture the fake answers.
    #[test]
    fn credits_come_with_the_details() {
        let lib = FakeLibrary::new();
        let Some(film) = lib.item(ItemId(1)) else {
            panic!("no film")
        };
        let Some(d) = film.details.as_deref() else {
            panic!("no details")
        };
        assert_eq!(d.cast.len(), MAX_CAST);
        assert_eq!(d.directors, ["Lena Osk"]);
        assert_eq!(d.writers.len(), 2);
        assert!(d.creators.is_empty());
        let portraits: Vec<PictureId> = d.cast.iter().filter_map(|c| c.profile).collect();
        assert_eq!(portraits.len(), 17);
        for p in portraits {
            assert!(lib.picture(p, 100, 0).is_ok(), "{p:?}");
        }
        let Some(ep) = lib.item(ItemId(5)) else {
            panic!("no episode")
        };
        let Some(show) = ep.show_details.as_deref() else {
            panic!("no show")
        };
        assert_eq!(show.creators, ["Lena Osk"]);
        assert!(show.directors.is_empty());
    }

    /// `FileInfo` answers each film's made-up file, the show's item is no file, and an
    /// answer set is given instead.
    #[test]
    fn file_info_is_answered() {
        let mut lib = FakeLibrary::new();
        let mut s = FakeSessions::default();
        let ask = |lib: &mut FakeLibrary, s: &mut FakeSessions, item| {
            let out = library(lib.request(
                &LibraryRequest::FileInfo {
                    id: QueryId(1),
                    item,
                },
                s,
            ));
            match out.as_slice() {
                [LibraryEvent::FileInfo { info, .. }] => info.clone(),
                other => panic!("{other:?}"),
            }
        };
        let Ok(f) = ask(&mut lib, &mut s, ItemId(1)) else {
            panic!("no info")
        };
        assert_eq!(f.name, "Ten Lanterns (1999).mkv");
        let Some(v) = f.video else { panic!("no video") };
        assert_eq!(
            v.dolby_vision.map(|d| (d.profile, d.base)),
            Some((8, Some(Dynamic::Hdr10)))
        );
        assert!(v.hdr10_plus);
        assert!(f.audio[0].atmos);
        assert_eq!(
            ask(&mut lib, &mut s, super::super::show_item()),
            Err(LibraryError::NoSuchItem)
        );
        lib.set_file_info(ItemId(2), Err(LibraryError::Probe(ProbeError::Unreadable)));
        assert_eq!(
            ask(&mut lib, &mut s, ItemId(2)),
            Err(LibraryError::Probe(ProbeError::Unreadable))
        );
    }

    /// A film requested through Tern arrives requested; another not; episodes arrive as one
    /// with their count; each is in the library after.
    #[test]
    fn arrivals_say_whether_they_were_requested() {
        let mut lib = FakeLibrary::new();
        let mut s = FakeSessions::default();
        lib.request(
            &LibraryRequest::RequestTitle {
                id: QueryId(1),
                kind: Kind::Films,
                tmdb_id: 910_001,
            },
            &mut s,
        );
        let out = library(lib.arrive_film(910_001));
        let [LibraryEvent::Arrived { arrival }, ..] = out.as_slice() else {
            panic!("{out:?}")
        };
        assert!(arrival.requested);
        assert_eq!(arrival.title, "Glass Harbour");
        assert!(lib.item(arrival.item).is_some());
        assert!(lib.arrive_film(910_001).is_empty(), "once");
        let out = library(lib.arrive_episodes(3));
        let [LibraryEvent::Arrived { arrival }, ..] = out.as_slice() else {
            panic!("{out:?}")
        };
        assert!(!arrival.requested);
        assert_eq!((arrival.episode, arrival.count), (Some((1, 4)), 3));
        assert!(lib.item(arrival.item).is_some());
    }
}
