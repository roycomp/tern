// SPDX-License-Identifier: MIT
// Copyright (C) 2026-present Tern (https://github.com/roycomp/tern)

//! An episode's marks (`tern_api::library`'s comment, "Up next";
//! docs/decisions/0022-up-next-and-skip-intro.md), put together from two sides:
//!
//! - **The worker** ([`look_up`], asked as the episode opens): which episodes the file holds,
//!   the times given for its show in IntroDB's data kept on the box
//!   (`tern_library::introdb`: one read of the file, some tens of milliseconds, so never on
//!   the loop), and the episode that follows with its file, so its `Play` opens at once.
//! - **The loop** ([`Gathering`], one for the session): the file's length and chapters, from
//!   the session's `Media`. Once both are there, `tern_core::marks::find` decides, what the
//!   settings switch off is left out, and the marks are said, once.
//!
//! What the worker can't find (no store, no data, an error: logged) is only missing: the
//! chapters and the length still give the credits.

use std::path::PathBuf;
use std::time::Duration;

use tern_api::library::{Item, ItemId, Marks};
use tern_api::playback::SessionId;
use tern_api::playback::status::Media;
use tern_core::chapters::Chapter;
use tern_core::marks::{self, Segment, Which};
use tern_library::introdb::Kept;
use tern_library::recognise::Recognised;
use tern_library::store::Library;

use crate::api::library as conv;

/// What the library knows of an episode for its marks.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct Facts {
    pub(crate) which: Which,
    /// The times given for its show's episodes.
    pub(crate) show: Vec<Segment>,
    /// The episode that follows, and its file.
    pub(crate) next: Option<(PathBuf, Item)>,
}

/// What `lib` and IntroDB's data say of the episode `item`; never a title or an id in the
/// journal.
pub(super) fn look_up(lib: &mut Library, introdb: &Kept, item: ItemId) -> Facts {
    let mut facts = Facts::default();
    let stored = match conv::file_id(item).map(|f| lib.item(f)) {
        Some(Ok(Some((stored, _)))) => stored,
        Some(Ok(None)) | None => return facts,
        Some(Err(e)) => {
            log!("library: item {} can't be read for its marks: {e}", item.0);
            return facts;
        }
    };
    let Recognised::Episode(episode) = &stored.what else {
        return facts;
    };
    facts.which = Which {
        season: episode.season,
        episodes: episode.episodes.clone(),
    };
    match lib.following(&stored) {
        Ok(next) => facts.next = next.map(|n| (n.path.clone(), conv::item(&n))),
        Err(e) => log!("library: the episode after item {}: {e}", item.0),
    }
    // the show's id as TMDB has it, else as its files' names do
    let imdb = stored.title.as_ref().and_then(|t| t.imdb.as_deref());
    if let Some(imdb) = imdb.or(episode.ids.imdb.as_deref()) {
        let standing = lib.introdb().unwrap_or_default();
        match introdb.look_up(imdb, &standing) {
            Ok(show) => facts.show = show,
            Err(e) => log!("library: IntroDB's data can't be read: {e}"),
        }
    }
    facts
}

/// The marks of the episode a session plays, until both sides are there.
#[derive(Clone, Debug)]
pub(crate) struct Gathering {
    pub(crate) session: SessionId,
    /// The session's open, by the core's own count: an id may be used again.
    pub(crate) open: u64,
    /// `player.up_next` and `player.skip_intro` as the file opened.
    up_next: bool,
    skip_intro: bool,
    /// Its chapters and its length, once the player has read the file.
    media: Option<(Vec<Chapter>, Option<Duration>)>,
    facts: Option<Facts>,
}

impl Gathering {
    pub(crate) fn new(session: SessionId, open: u64, up_next: bool, skip_intro: bool) -> Gathering {
        Gathering {
            session,
            open,
            up_next,
            skip_intro,
            media: None,
            facts: None,
        }
    }

    /// The player has read the file.
    pub(crate) fn media(&mut self, media: &Media) {
        let chapters = media.chapters.iter().map(|c| Chapter {
            start: c.start,
            title: c.title.clone(),
        });
        self.media = Some((chapters.collect(), media.duration));
    }

    /// The worker has answered.
    pub(crate) fn facts(&mut self, facts: Facts) {
        self.facts = Some(facts);
    }

    /// The marks, once both sides are there, and the following episode's file.
    pub(crate) fn marks(&self) -> Option<(Marks, Option<PathBuf>)> {
        let (chapters, length) = self.media.as_ref()?;
        let facts = self.facts.as_ref()?;
        let found = marks::find(chapters, *length, &facts.which, &facts.show);
        let (path, next) = facts
            .next
            .clone()
            .filter(|_| self.up_next)
            .map_or((None, None), |(path, item)| (Some(path), Some(item)));
        let marks = Marks {
            intro: found.intro.filter(|_| self.skip_intro),
            credits: found.credits,
            next,
        };
        Some((marks, path))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tern_api::library::fake::FakeLibrary;
    use tern_api::playback::fake::sample_media;
    use tern_api::playback::status::Chapter as ApiChapter;
    use tern_core::marks::Part;

    fn s(n: u64) -> Duration {
        Duration::from_secs(n)
    }

    /// 45 minutes, an intro by its chapters.
    fn media() -> Media {
        let chapter = |start, title: &str| ApiChapter {
            start: s(start),
            title: title.into(),
        };
        Media {
            duration: Some(s(2700)),
            chapters: vec![
                chapter(0, "Cold open"),
                chapter(95, "Intro"),
                chapter(150, "Part 1"),
            ],
            ..sample_media("Harbour Lights S01E01.mkv")
        }
    }

    fn facts() -> Facts {
        let next = FakeLibrary::new().item(ItemId(6)).expect("an episode");
        Facts {
            which: Which {
                season: Some(1),
                episodes: vec![1],
            },
            show: vec![Segment {
                season: 1,
                episode: 1,
                part: Part::Credits,
                start: s(2640),
                end: s(2690),
            }],
            next: Some((PathBuf::from("/m/2.mkv"), next)),
        }
    }

    #[test]
    fn the_marks_come_once_both_sides_are_there() {
        let whole = Marks {
            intro: Some((s(95), s(150))),
            credits: Some(s(2640)),
            next: facts().next.map(|(_, i)| i),
        };
        let new = || Gathering::new(SessionId(1), 1, true, true);
        let (mut a, mut b) = (new(), new());
        assert_eq!(a.marks(), None);
        a.media(&media());
        assert_eq!(a.marks(), None, "the worker hasn't answered");
        a.facts(facts());
        b.facts(facts());
        assert_eq!(b.marks(), None, "the file isn't read");
        b.media(&media());
        for g in [a, b] {
            let path = Some(PathBuf::from("/m/2.mkv"));
            assert_eq!(g.marks(), Some((whole.clone(), path)));
        }
        // nothing found: the chapters and the length alone
        let mut g = new();
        g.media(&media());
        g.facts(Facts::default());
        let (marks, path) = g.marks().expect("both sides");
        assert_eq!((marks.intro, marks.next, path), (whole.intro, None, None));
        assert_eq!(marks.credits, Some(s(2700 - 45)));
    }

    #[test]
    fn a_setting_off_leaves_its_part_out() {
        for (up_next, skip_intro) in [(true, false), (false, true), (false, false)] {
            let mut g = Gathering::new(SessionId(1), 1, up_next, skip_intro);
            g.media(&media());
            g.facts(facts());
            let (marks, path) = g.marks().expect("both sides");
            assert_eq!(marks.next.is_some(), up_next);
            assert_eq!(path.is_some(), up_next);
            assert_eq!(marks.intro.is_some(), skip_intro);
            assert_eq!(marks.credits, Some(s(2640)), "always said");
        }
    }
}
