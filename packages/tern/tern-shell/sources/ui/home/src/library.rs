// SPDX-License-Identifier: MIT
// Copyright (C) 2026-present Tern (https://github.com/roycomp/tern)

//! The stand-in for the library v1 has not got: the entries of the places' folders, through
//! the browse API (ADR-0011, point 2: the core lists, read-only; the UI never opens a folder
//! itself). The places are listed first; their folders, in order (each network share, then
//! the SD card's videos, then each USB drive), are the candidates: the Movies tab shows the
//! first one's entries, the TV tab the second's. A folder tile's OK lists it here too, to play
//! the first video in it.

use std::collections::HashMap;
use std::path::PathBuf;

use tern_api::Request;
use tern_api::browse::{
    BrowseRequest, Entry, EntryKind, ListError, ListErrorKind, ListId, Listing, Root, RootKind,
};

/// What a tab's shelf holds.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Shelf {
    /// The places or the folder are being listed.
    Looking,
    /// Nothing to show: no folder for this tab, or an empty one.
    Empty,
    /// The folder couldn't be listed.
    Failed(ListErrorKind),
    Ready(Vec<Entry>),
}

/// What a listing was asked for.
#[derive(Clone, Debug, PartialEq, Eq)]
enum Purpose {
    Root(usize),
    Shelf(usize),
    /// A folder tile's OK: its first video plays.
    Play {
        title: String,
    },
}

/// What a listing changed, for the front.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Listed {
    Nothing,
    /// The shelves changed: show them again.
    Shelves,
    /// A folder to play from was listed: its first video, if any.
    Play {
        title: String,
        video: Option<Entry>,
    },
}

/// The shelves: Movies (0) and TV (1).
pub const SHELVES: usize = 2;

pub struct Library {
    next_id: u64,
    roots: Vec<Root>,
    /// Each root's listing once answered (none: failed or timed out).
    root_lists: Vec<Option<Option<Vec<Entry>>>>,
    chosen: bool,
    pub shelves: [Shelf; SHELVES],
    asked: HashMap<ListId, Purpose>,
    requests: Vec<Request>,
}

impl Library {
    /// Lists every place.
    pub fn new(roots: &[Root]) -> Library {
        let mut l = Library {
            next_id: 1,
            roots: roots.to_vec(),
            root_lists: vec![None; roots.len()],
            chosen: false,
            shelves: [Shelf::Looking, Shelf::Looking],
            asked: HashMap::new(),
            requests: Vec::new(),
        };
        for (i, r) in roots.iter().enumerate() {
            l.list(r.path.clone(), Purpose::Root(i));
        }
        if roots.is_empty() {
            l.choose();
        }
        l
    }

    fn list(&mut self, dir: PathBuf, purpose: Purpose) {
        let id = ListId(self.next_id);
        self.next_id += 1;
        self.asked.insert(id, purpose);
        self.requests.push(BrowseRequest::List { id, dir }.into());
    }

    /// The requests to send.
    pub fn take_requests(&mut self) -> Vec<Request> {
        std::mem::take(&mut self.requests)
    }

    /// A folder tile's OK: list it to play its first video.
    pub fn play_folder(&mut self, dir: PathBuf, title: String) {
        self.list(dir, Purpose::Play { title });
    }

    /// An answer of the core's.
    pub fn on_listed(&mut self, id: ListId, listing: Result<Listing, ListError>) -> Listed {
        let Some(purpose) = self.asked.get(&id).cloned() else {
            return Listed::Nothing;
        };
        // a time-out may be followed by the late result: keep the id for it
        let timed_out = matches!(
            &listing,
            Err(ListError {
                kind: ListErrorKind::TimedOut { .. },
                ..
            })
        );
        if !timed_out {
            self.asked.remove(&id);
        }
        match purpose {
            Purpose::Root(i) => {
                if self.chosen {
                    return Listed::Nothing;
                }
                if let Some(slot) = self.root_lists.get_mut(i) {
                    *slot = Some(listing.ok().map(|l| l.into_parts().0));
                }
                if self.root_lists.iter().all(Option::is_some) {
                    self.choose();
                    return Listed::Shelves;
                }
                Listed::Nothing
            }
            Purpose::Shelf(k) => {
                let shelf = match listing {
                    Ok(l) if l.is_empty() => Shelf::Empty,
                    Ok(l) => Shelf::Ready(l.into_parts().0),
                    Err(e) => Shelf::Failed(e.kind),
                };
                match self.shelves.get_mut(k) {
                    Some(s) => *s = shelf,
                    None => return Listed::Nothing,
                }
                Listed::Shelves
            }
            Purpose::Play { title } => {
                if timed_out {
                    // the late result plays nothing: the user has moved on
                    self.asked.remove(&id);
                }
                let video = listing.ok().and_then(|l| {
                    l.into_parts()
                        .0
                        .into_iter()
                        .find(|e| e.kind == EntryKind::Video)
                });
                Listed::Play { title, video }
            }
        }
    }

    /// The places answered: the candidates in order, the first two shelves filled from them.
    fn choose(&mut self) {
        self.chosen = true;
        enum Candidate {
            Folder(PathBuf),
            Listed(Vec<Entry>),
        }
        let mut candidates = Vec::new();
        for kind in [RootKind::Shares, RootKind::Videos, RootKind::Usb] {
            for (root, listed) in self.roots.iter().zip(&self.root_lists) {
                if root.kind != kind {
                    continue;
                }
                let Some(Some(entries)) = listed else {
                    continue;
                };
                match kind {
                    // each share, each drive: a folder of its own
                    RootKind::Shares | RootKind::Usb => candidates.extend(
                        entries
                            .iter()
                            .filter(|e| e.kind == EntryKind::Folder)
                            .map(|e| Candidate::Folder(e.path.clone())),
                    ),
                    RootKind::Videos if !entries.is_empty() => {
                        candidates.push(Candidate::Listed(entries.clone()))
                    }
                    RootKind::Videos => {}
                }
            }
        }
        let mut candidates = candidates.into_iter();
        for k in 0..SHELVES {
            let shelf = match candidates.next() {
                Some(Candidate::Folder(dir)) => {
                    self.list(dir, Purpose::Shelf(k));
                    Shelf::Looking
                }
                Some(Candidate::Listed(entries)) => Shelf::Ready(entries),
                None => Shelf::Empty,
            };
            self.shelves[k] = shelf;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    use std::path::Path;
    use std::time::Duration;

    use tern_api::CoreEvent;
    use tern_api::browse::{BrowseEvent, Place};
    use tern_api::fake::FakeCore;

    /// Carries the library's requests to the fake core.
    fn send(l: &mut Library, fake: &mut FakeCore) {
        for r in l.take_requests() {
            fake.send(r);
        }
    }

    fn feed(l: &mut Library, events: Vec<CoreEvent>) -> Vec<Listed> {
        events
            .into_iter()
            .filter_map(|e| match e {
                CoreEvent::Browse(BrowseEvent::Listed { id, listing, .. }) => {
                    Some(l.on_listed(id, listing))
                }
                CoreEvent::Input(_)
                | CoreEvent::Tv(_)
                | CoreEvent::Settings(_)
                | CoreEvent::Playback(_) => None,
            })
            .collect()
    }

    fn names(s: &Shelf) -> Vec<String> {
        match s {
            Shelf::Ready(e) => e.iter().map(|e| e.name.clone()).collect(),
            Shelf::Looking | Shelf::Empty | Shelf::Failed(_) => Vec::new(),
        }
    }

    #[test]
    fn movies_come_from_the_first_share_and_tv_from_the_second() {
        let mut fake = FakeCore::new();
        let mut l = Library::new(&FakeCore::roots());
        send(&mut l, &mut fake);
        assert_eq!(fake.waiting().len(), 3, "every place listed");
        // the fake answers the folder asked for last first: the drives, the SD card, shares
        let ev = fake.answer::<&str>(&[]);
        assert_eq!(feed(&mut l, ev), vec![Listed::Nothing]);
        let ev = fake.answer(&[("clip.mkv", EntryKind::Video)]);
        feed(&mut l, ev);
        assert_eq!(l.shelves[0], Shelf::Looking);
        let ev = fake.answer(&[("films", EntryKind::Folder), ("series", EntryKind::Folder)]);
        assert_eq!(feed(&mut l, ev), vec![Listed::Shelves]);
        send(&mut l, &mut fake);
        assert_eq!(
            fake.waiting(),
            vec![
                Path::new("/storage/network/films").to_path_buf(),
                Path::new("/storage/network/series").to_path_buf()
            ]
        );
        let ev = fake.fail(ListError {
            place: Place::Share,
            kind: ListErrorKind::NotMounted,
        });
        feed(&mut l, ev);
        assert_eq!(l.shelves[1], Shelf::Failed(ListErrorKind::NotMounted));
        let ev = fake.answer(&[("A.mkv", EntryKind::Video), ("B", EntryKind::Folder)]);
        assert_eq!(feed(&mut l, ev), vec![Listed::Shelves]);
        assert_eq!(names(&l.shelves[0]), vec!["A.mkv", "B"]);
    }

    #[test]
    fn with_no_share_the_sd_card_s_videos_fill_movies_and_tv_is_empty() {
        let mut fake = FakeCore::new();
        let mut l = Library::new(&FakeCore::roots());
        send(&mut l, &mut fake);
        let ev = fake.answer::<&str>(&[]);
        feed(&mut l, ev);
        let ev = fake.answer(&[("home.mp4", EntryKind::Video)]);
        feed(&mut l, ev);
        // the shares' folder doesn't answer in time: it counts as holding nothing
        let ev = fake.time_out(Duration::from_secs(10));
        assert_eq!(feed(&mut l, ev), vec![Listed::Shelves], "a time-out counts");
        assert_eq!(names(&l.shelves[0]), vec!["home.mp4"]);
        assert_eq!(l.shelves[1], Shelf::Empty);
        send(&mut l, &mut fake);
        // its late answer changes nothing now
        let ev = fake.fail(ListError {
            place: Place::Shares,
            kind: ListErrorKind::NoShares,
        });
        assert_eq!(feed(&mut l, ev), vec![Listed::Nothing]);
        assert!(Library::new(&[]).shelves.iter().all(|s| *s == Shelf::Empty));
    }

    #[test]
    fn a_folder_tile_plays_its_first_video() {
        let mut fake = FakeCore::new();
        let mut l = Library::new(&[]);
        l.play_folder(PathBuf::from("/var/media/drive/Film"), "Film".into());
        send(&mut l, &mut fake);
        let ev = fake.answer(&[
            ("extras", EntryKind::Folder),
            ("film.mkv", EntryKind::Video),
            ("other.mkv", EntryKind::Video),
        ]);
        let got = feed(&mut l, ev);
        let [Listed::Play { title, video }] = &got[..] else {
            panic!("{got:?}");
        };
        assert_eq!(title, "Film");
        assert_eq!(video.as_ref().map(|v| v.name.as_str()), Some("film.mkv"));
        l.play_folder(PathBuf::from("/x"), "X".into());
        send(&mut l, &mut fake);
        let ev = fake.answer(&[("only", EntryKind::Folder)]);
        assert_eq!(
            feed(&mut l, ev),
            vec![Listed::Play {
                title: "X".into(),
                video: None
            }]
        );
        // an answer to nothing asked is ignored
        assert_eq!(
            l.on_listed(ListId(999), Ok(Listing::default())),
            Listed::Nothing
        );
    }
}
