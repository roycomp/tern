// SPDX-License-Identifier: MIT
// Copyright (C) 2026-present Tern (https://github.com/roycomp/tern)

//! Titles matched by their names, put right by the instance that keeps their folders
//! (ADR-0016): a file name alone can be another film's (its festival's year beside an obscure
//! namesake of that year), while Radarr has the folder's film by its TMDB id, chosen by the
//! user. When an instance's title list is read, [`rematch`] compares the title each file is
//! matched to with the one the instance has its folder under.
//!
//! - **Whose title differs** (or that is matched to none) is recognised again with the
//!   instance's id, kept for it as an import's is ([`crate::scan::Hint`]): it is in the id's
//!   group from then on, matched by it at the next round. A library matched long ago is put
//!   right at the next reading; one put right is left alone after that.
//! - **Never a guess:** only a file the instance names as the title's own, or one whose name
//!   is its folder's ([`matcher::same_work`], the years at most one apart), and, with it, the
//!   files Tern matches as one with it (another copy, elsewhere); not one in the folder of
//!   another of the instance's titles. A name with an id of its own keeps it, whichever.
//! - **A show its name already finds is left:** its name or folder gives a year, and the title
//!   found by it began in that very year. Sonarr goes by TheTVDB, which keeps a show and its
//!   revival years later as one, while TMDB has two: the TMDB id Sonarr gives may be the other
//!   one's. Files that took such an id go back to the title their name finds, the id kept for
//!   them forgotten (one an import brings with it too, at the next reading).
//! - **The user's:** marks, resume points and plays are a file's, and stay. A poster or a
//!   backdrop picked is the old title's, and stays with it.

use std::collections::{BTreeSet, HashMap};

use crate::recognise::{self, PlaceKind, Recognised};
use crate::scan::{self, Hint};
use crate::store::meta::{GroupId, TitleKind, group_key};
use crate::store::told::FileAt;
use crate::store::{FileId, Library, Result};
use crate::tmdb::matcher;

/// A file of the library in the folder of one of an instance's titles.
pub struct Named {
    pub row: FileAt,
    /// The name of the title's folder (its last component).
    pub folder: String,
    pub tmdb: u32,
    pub tvdb: Option<u32>,
    /// The instance names this very file as the title's.
    pub own: bool,
}

impl std::fmt::Debug for Named {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "Named({:?}, own: {})", self.row, self.own)
    }
}

/// The name, year and own ids of a film (or, `kind`, a show's episode); none for anything
/// else.
fn name_of(what: &Recognised, kind: TitleKind) -> Option<(&str, Option<u16>, bool)> {
    match (what, kind) {
        (Recognised::Film(f), TitleKind::Film) => Some((&f.title, f.year, f.ids.is_empty())),
        (Recognised::Episode(e), TitleKind::Show) => Some((&e.show, e.year, e.ids.is_empty())),
        _ => None,
    }
}

/// Whether a file named `name` (`year`) is what its folder is named for.
fn named_as_folder(name: &str, year: Option<u16>, folder: &str) -> bool {
    recognise::folder_titles(&format!("{folder}/_"))
        .first()
        .is_some_and(|(title, its_year)| {
            matcher::same_work(name, title)
                && !matches!((year, its_year), (Some(a), Some(b)) if a.abs_diff(*b) > 1)
        })
}

/// The TMDB id of the show `what`'s name finds, when it is sure of it: matched without an
/// instance's id, to a show that began in the year the name gives (the module's comment).
fn sure_by_name(
    lib: &mut Library,
    known: &mut HashMap<String, Option<i64>>,
    what: &Recognised,
) -> Result<Option<i64>> {
    let (Recognised::Episode(e), Some(k)) = (what, group_key(what)) else {
        return Ok(None);
    };
    let (Some(year), true) = (e.year, e.ids.is_empty()) else {
        return Ok(None);
    };
    if let Some(found) = known.get(&k.key) {
        return Ok(*found);
    }
    let found =
        (lib.title_of_key(&k.key)?).and_then(|(id, began)| (began == Some(year)).then_some(id));
    known.insert(k.key, found);
    Ok(found)
}

/// The files of `named` (all those there in the folders of the instance's titles with a TMDB
/// id) of `kind` whose title isn't the instance's recognised again with its id, and those
/// matched as one with them; a show's that its name is sure of, by its name (the module's
/// comment); how many. In one transaction, none if nothing differs.
pub fn rematch(lib: &mut Library, kind: TitleKind, named: &[Named]) -> Result<usize> {
    let mut places: HashMap<i64, PlaceKind> = HashMap::new();
    // each group found under another title than the instance's: the ids it is there by
    let mut ids: HashMap<GroupId, BTreeSet<(u32, Option<u32>)>> = HashMap::new();
    let mut sure: HashMap<String, Option<i64>> = HashMap::new();
    let mut back: Vec<(&FileAt, PlaceKind)> = Vec::new();
    for n in named {
        let Some((group, now)) = lib.match_of(n.row.id, kind)? else {
            continue;
        };
        let its = Some(i64::from(n.tmdb));
        if now == its && kind == TitleKind::Film {
            continue;
        }
        let place = place_kind(lib, &mut places, &n.row)?;
        let what = recognise::recognise(&String::from_utf8_lossy(&n.row.rel), place);
        let by_name = sure_by_name(lib, &mut sure, &what)?;
        if by_name.is_some() && by_name != its {
            if now != by_name && lib.hint_of(n.row.id)?.is_some() {
                back.push((&n.row, place));
            }
            continue;
        }
        if now == its {
            continue;
        }
        if let Some((name, year, true)) = name_of(&what, kind)
            && (n.own || named_as_folder(name, year, &n.folder))
        {
            ids.entry(group).or_default().insert((n.tmdb, n.tvdb));
        }
    }
    if ids.is_empty() && back.is_empty() {
        return Ok(0);
    }
    let of: HashMap<FileId, &Named> = named.iter().map(|n| (n.row.id, n)).collect();
    lib.transaction(|lib| {
        let mut done = 0;
        for (row, place) in &back {
            lib.forget_hint(row.id)?;
            scan::put_hinted(lib, row.id, &row.rel, *place, None)?;
            done += 1;
        }
        for (group, ids) in &ids {
            for row in lib.rows_of_group(*group)? {
                let id = match (of.get(&row.id), ids.len()) {
                    // in an instance's folder: by its id, if that is one this name was found by
                    (Some(n), _) if ids.contains(&(n.tmdb, n.tvdb)) => (n.tmdb, n.tvdb),
                    (Some(_), _) => continue,
                    (None, 1) => match ids.first() {
                        Some(id) => *id,
                        None => continue,
                    },
                    (None, _) => continue,
                };
                let place = place_kind(lib, &mut places, &row)?;
                let what = recognise::recognise(&String::from_utf8_lossy(&row.rel), place);
                if !matches!(name_of(&what, kind), Some((_, _, true))) {
                    continue;
                }
                let hint = Hint {
                    film: kind == TitleKind::Film,
                    tmdb: Some(id.0),
                    tvdb: id.1,
                };
                scan::put_hinted(lib, row.id, &row.rel, place, Some(&hint))?;
                done += 1;
            }
        }
        Ok(done)
    })
}

fn place_kind(
    lib: &mut Library,
    known: &mut HashMap<i64, PlaceKind>,
    row: &FileAt,
) -> Result<PlaceKind> {
    if let Some(k) = known.get(&row.place.0) {
        return Ok(*k);
    }
    let k = lib.place_kind(row.place)?;
    known.insert(row.place.0, k);
    Ok(k)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::recognise::recognise;
    use crate::store::meta::{Need, PictureRef, TitleRecord};
    use crate::testutil::{Scratch, no_sqlite};
    use std::path::Path;

    const NOW: i64 = 1_900_000_000;

    struct World {
        _db: Scratch,
        lib: Library,
        place: crate::store::PlaceId,
    }

    fn world(line: u32, files: &[&str]) -> World {
        let db = Scratch::new(&format!("rematch-{line}"));
        let mut lib = Library::open(&db.0).expect("open");
        let place = lib.place(Path::new("/m")).expect("place");
        for f in files {
            let id = lib.add_file(place, f.as_bytes(), 1, 1, 1).expect("add");
            lib.put_recognised(id, &recognise(f, PlaceKind::Auto))
                .expect("recognised");
        }
        let mut w = World {
            _db: db,
            lib,
            place,
        };
        w.match_all(&[]);
        w
    }

    impl World {
        /// Every group waiting matched: by its id, else as `ids` has its name, else to 900 and
        /// its group's number.
        fn match_all(&mut self, ids: &[(&str, i64)]) {
            for t in self.lib.groups_to_match(NOW, "en", 100).expect("tasks") {
                assert_eq!(t.need, Need::Match);
                let by_name = ids.iter().find(|(n, _)| *n == t.name).map(|(_, id)| *id);
                let tmdb = t.tmdb.map(i64::from).or(by_name).unwrap_or(900 + t.id.0);
                let record = TitleRecord {
                    tmdb,
                    title: t.name.clone(),
                    poster: Some(PictureRef {
                        path: format!("/p{tmdb}.jpg"),
                        size: "w342",
                    }),
                    ..TitleRecord::default()
                };
                let title = self
                    .lib
                    .put_title(t.kind, &record, "en", NOW)
                    .expect("title");
                self.lib.set_matched(t.id, title, NOW).expect("matched");
            }
        }

        fn row(&mut self, rel: &str) -> FileAt {
            self.lib
                .files_below(self.place, b"")
                .expect("rows")
                .into_iter()
                .find(|r| r.rel == rel.as_bytes())
                .expect("the row")
        }

        /// The files below `folder` as the instance has them, under `tmdb`; `own`: the one
        /// it names.
        fn named(&mut self, folder: &str, tmdb: u32, own: Option<&str>) -> Vec<Named> {
            self.lib
                .files_below(self.place, folder.as_bytes())
                .expect("rows")
                .into_iter()
                .map(|row| Named {
                    own: own.is_some_and(|o| row.rel == o.as_bytes()),
                    row,
                    folder: folder.rsplit('/').next().unwrap_or(folder).into(),
                    tmdb,
                    tvdb: None,
                })
                .collect()
        }

        /// The TMDB id the file is matched to (or waits to be).
        fn id(&mut self, rel: &str, kind: TitleKind) -> Option<i64> {
            let row = self.row(rel);
            self.lib.match_of(row.id, kind).expect("read")?.1
        }
    }

    const FILM: TitleKind = TitleKind::Film;

    /// The wrong year's namesake put right by Radarr's id, once; the user's marks and resume
    /// point stay, a picked poster stays the old title's; the other copy goes with it.
    #[test]
    fn a_film_matched_by_name_takes_the_instance_s_id() {
        if no_sqlite() {
            return;
        }
        let film = "films/Low Tide (2020)/Low Tide (2019).mkv";
        let copy = "other/Low Tide 2019 2160p.mkv";
        let mut w = world(line!(), &[film, copy, "films/Loft One (2001)/Loft One.mkv"]);
        let at = w.row(film);
        w.lib
            .save_progress(at.id, 60_000, Some(7_200_000), NOW)
            .expect("saved");
        let before = w.lib.state(at.id).expect("state");
        let group = w.lib.match_of(at.id, FILM).expect("read").expect("it").0;
        let old = w.lib.title_of_group(group).expect("read").expect("matched");
        let picked = w
            .lib
            .picture_rows(&[PictureRef {
                path: "/picked.jpg".into(),
                size: "w342",
            }])
            .expect("row")[0];
        assert_eq!(
            w.lib
                .set_artwork(old, Some(picked), None, ("w342", "w1920")),
            Ok(true)
        );
        let list = w.named("films/Low Tide (2020)", 42, None);
        assert_eq!(rematch(&mut w.lib, FILM, &list), Ok(2));
        // waits to be matched by the id, both files as one
        let tasks = w.lib.groups_to_match(NOW, "en", 10).expect("tasks");
        assert_eq!(
            tasks.iter().map(|t| (t.tmdb, t.need)).collect::<Vec<_>>(),
            [(Some(42), Need::Match)]
        );
        w.match_all(&[]);
        assert_eq!(w.id(film, FILM), Some(42));
        assert_eq!(w.id(copy, FILM), Some(42));
        assert_eq!(w.lib.state(at.id).expect("state"), before);
        let item = w.lib.item(at.id).expect("read").expect("there").0;
        assert_ne!(item.title.expect("matched").poster, Some(picked));
        // read again: nothing to do, nothing written
        let list = w.named("films/Low Tide (2020)", 42, None);
        assert_eq!(rematch(&mut w.lib, FILM, &list), Ok(0));
        assert_eq!(w.lib.groups_to_match(NOW, "en", 10), Ok(vec![]));
        // a later scan recognises it again: the id is kept for it
        let place = w.lib.place_kind(w.place).expect("kind");
        scan::put_hinted(&mut w.lib, at.id, &at.rel, place, None).expect("again");
        assert_eq!(w.id(film, FILM), Some(42));
        // the instance's own title put right there too, since
        let list = w.named("films/Low Tide (2020)", 43, None);
        assert_eq!(rematch(&mut w.lib, FILM, &list), Ok(2));
        assert_eq!(w.id(film, FILM), Some(43));
    }

    /// Left alone: a name with an id of its own, a film that only lies in another's folder
    /// (unless the instance names that very file), a copy in another title's folder.
    #[test]
    fn what_the_instance_doesn_t_say_is_left() {
        if no_sqlite() {
            return;
        }
        let own_id = "films/Quiet Meadow (2004)/Quiet Meadow (2004) {tmdb-77}.mkv";
        let guest = "films/Low Tide (2020)/Paper Boat (2011).mkv";
        let film = "films/Low Tide (2020)/Low Tide (2019).mkv";
        let twin = "films/Low Tide (2018)/Low Tide (2019) 720p.mkv";
        let far = "films/Loft One (2001)/Loft One (1960).mkv";
        // a copy of the film that strayed into another title's folder
        let stray = "films/Loft One (2001)/Low Tide (2019) 480p.mkv";
        let mut w = world(line!(), &[own_id, guest, film, twin, far, stray]);
        let ids: Vec<_> = [own_id, guest, far, stray].map(|f| w.id(f, FILM)).into();
        let mut list = w.named("films/Quiet Meadow (2004)", 5, Some(own_id));
        list.extend(w.named("films/Low Tide (2020)", 42, None));
        list.extend(w.named("films/Low Tide (2018)", 41, None));
        list.extend(w.named("films/Loft One (2001)", 6, None));
        assert_eq!(rematch(&mut w.lib, FILM, &list), Ok(2));
        assert_eq!(
            [own_id, guest, far, stray].map(|f| w.id(f, FILM)).to_vec(),
            ids,
            "as they were"
        );
        // two files of one name, each its own folder's title
        assert_eq!((w.id(film, FILM), w.id(twin, FILM)), (Some(42), Some(41)));
        // the file the instance names, whatever its name
        let list = w.named("films/Low Tide (2020)", 42, Some(guest));
        assert_eq!(rematch(&mut w.lib, FILM, &list), Ok(1));
        assert_eq!(w.id(guest, FILM), Some(42));
        // shows' files aren't a film's
        assert_eq!(rematch(&mut w.lib, TitleKind::Show, &list), Ok(0));
        assert!(!format!("{list:?}").contains("Tide"), "no path said");
    }

    /// TheTVDB's one show is TMDB's two: the one of the folder's year stays, and files that
    /// took the other's id (an older Tern's, an import's) go back to it, once. A name whose
    /// title began in another year takes the instance's as before.
    #[test]
    fn a_show_of_its_name_s_very_year_is_left_and_gone_back_to() {
        if no_sqlite() {
            return;
        }
        let a = "tv/Harbour Lights (1998)/Season 5/Harbour Lights S05E01.mkv";
        let b = "tv/Harbour Lights (1998)/Season 5/Harbour Lights S05E02.mkv";
        let show = TitleKind::Show;
        for (began, stays) in [(1998, true), (1999, false)] {
            let mut w = world(line!() + began, &[]);
            let add = |w: &mut World, f: &str| {
                let id = w.lib.add_file(w.place, f.as_bytes(), 1, 1, 1).expect("add");
                w.lib
                    .put_recognised(id, &recognise(f, PlaceKind::Auto))
                    .expect("recognised");
            };
            // a title of 700, or of the instance's own id, 701, with the year it began
            let put = |w: &mut World| {
                for t in w.lib.groups_to_match(NOW, "en", 100).expect("tasks") {
                    let (tmdb, year) = match t.tmdb {
                        Some(id) => (i64::from(id), 2013),
                        None => (700, began as u16),
                    };
                    let record = TitleRecord {
                        tmdb,
                        title: t.name.clone(),
                        year: Some(year),
                        ..TitleRecord::default()
                    };
                    let title = w.lib.put_title(t.kind, &record, "en", NOW).expect("title");
                    w.lib.set_matched(t.id, title, NOW).expect("matched");
                }
            };
            add(&mut w, a);
            put(&mut w);
            let list = w.named("tv/Harbour Lights (1998)", 701, None);
            assert_eq!(rematch(&mut w.lib, show, &list), Ok(usize::from(!stays)));
            put(&mut w);
            assert_eq!(w.id(a, show), Some(if stays { 700 } else { 701 }));
            if !stays {
                continue;
            }
            // an import brings the instance's id: back at the next reading, then nothing
            add(&mut w, b);
            let row = w.row(b);
            let place = w.lib.place_kind(w.place).expect("kind");
            let hint = Hint {
                film: false,
                tmdb: Some(701),
                tvdb: Some(9),
            };
            scan::put_hinted(&mut w.lib, row.id, &row.rel, place, Some(&hint)).expect("hinted");
            put(&mut w);
            assert_eq!(w.id(b, show), Some(701));
            let list = w.named("tv/Harbour Lights (1998)", 701, None);
            assert_eq!(rematch(&mut w.lib, show, &list), Ok(1));
            assert_eq!((w.id(a, show), w.id(b, show)), (Some(700), Some(700)));
            assert_eq!(w.lib.hint_of(row.id), Ok(None));
            let list = w.named("tv/Harbour Lights (1998)", 701, None);
            assert_eq!(rematch(&mut w.lib, show, &list), Ok(0));
        }
    }

    /// A show's episodes all go, those of a second spelling matched as one with them too.
    #[test]
    fn a_show_s_episodes_go_together() {
        if no_sqlite() {
            return;
        }
        let a = "tv/Harbour Lights (2019)/Season 1/Harbour Lights S01E01.mkv";
        let b = "tv/Harbour Lights (2019)/Season 1/HbrLts S01E02.mkv";
        let other = "tv/Tidewater/Season 1/Tidewater S01E01.mkv";
        let mut w = world(line!(), &[other]);
        for f in [a, b] {
            let id = w.lib.add_file(w.place, f.as_bytes(), 1, 1, 1).expect("add");
            w.lib
                .put_recognised(id, &recognise(f, PlaceKind::Auto))
                .expect("recognised");
        }
        w.match_all(&[("Harbour Lights", 700), ("HbrLts", 700)]);
        let show = TitleKind::Show;
        let before = w.id(other, show);
        assert_eq!((w.id(a, show), w.id(b, show)), (Some(700), Some(700)));
        let list = w.named("tv/Harbour Lights (2019)", 701, None);
        assert_eq!(rematch(&mut w.lib, show, &list), Ok(2));
        w.match_all(&[]);
        assert_eq!((w.id(a, show), w.id(b, show)), (Some(701), Some(701)));
        assert_eq!(w.id(other, show), before);
        let shows = w
            .lib
            .show_list(crate::store::Order::Title, 10)
            .expect("shows");
        assert_eq!(shows.len(), 2);
    }
}
