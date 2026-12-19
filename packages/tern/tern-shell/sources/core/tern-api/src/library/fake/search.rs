// SPDX-License-Identifier: MIT
// Copyright (C) 2026-present Tern (https://github.com/roycomp/tern)

//! The fake library's search (`crate::library`'s comment, "Search"): the library's films and
//! its show matched word by word (the start of a title's word, else within one; without
//! regard to case), the best first; TMDB's half from the made-up Explore catalogues (none of
//! them real), the library's own titles among them given as the library's entries, never
//! twice ("Ten Lanterns" is both). Answered at once, `Pending` then the whole list, unless
//! [`FakeLibrary::hold_search`] keeps TMDB's half pending until
//! [`FakeLibrary::release_search`]; [`FakeLibrary::set_search_tmdb`] makes TMDB unavailable.

use super::FakeLibrary;
use crate::CoreEvent;
use crate::library::{
    Item, Kind, LibraryEvent, QueryId, SEARCH_LOCAL, SEARCH_REMOTE, SEARCH_TMDB_FROM, SearchEntry,
    SearchQuery, SearchResults, Title, TmdbSearch, TmdbUnavailable,
};

/// The words of `text`, in lower case.
fn words(text: &str) -> Vec<String> {
    text.to_lowercase()
        .split(|c: char| !c.is_alphanumeric())
        .filter(|w| !w.is_empty())
        .map(str::to_string)
        .collect()
}

/// How well `title` answers `query` (the best 0): the whole title, its start, every word the
/// start of one of its words, every word within one of them; none.
fn rank(query: &[String], title: &str) -> Option<u8> {
    if query.is_empty() {
        return None;
    }
    let t = words(title);
    let (q, whole) = (query.join(" "), t.join(" "));
    if q == whole {
        Some(0)
    } else if whole.starts_with(&q) {
        Some(1)
    } else if query
        .iter()
        .all(|w| t.iter().any(|x| x.starts_with(w.as_str())))
    {
        Some(2)
    } else if query
        .iter()
        .all(|w| t.iter().any(|x| x.contains(w.as_str())))
    {
        Some(3)
    } else {
        None
    }
}

/// An item's title, as a search reads it.
fn name(item: &Item) -> Option<&str> {
    match &item.title {
        Title::Film { title, .. } => Some(title),
        Title::Show { name, .. } => Some(name),
        Title::Episode { .. } | Title::Unknown { .. } => None,
    }
}

impl FakeLibrary {
    /// TMDB's half of searches stays pending until [`FakeLibrary::release_search`].
    pub fn hold_search(&mut self) {
        self.search_held = true;
    }

    /// TMDB answers again: the search held (the latest), whole.
    pub fn release_search(&mut self) -> Vec<CoreEvent> {
        self.search_held = false;
        match self.searching.take() {
            Some((id, query)) => vec![self.search_answer(id, &query, TmdbSearch::Done).into()],
            None => Vec::new(),
        }
    }

    /// TMDB can't be asked (`why`), or can again (none).
    pub fn set_search_tmdb(&mut self, why: Option<TmdbUnavailable>) {
        self.search_tmdb = why;
    }

    pub(super) fn search(&mut self, id: QueryId, query: &SearchQuery) -> Vec<CoreEvent> {
        // a newer search supersedes the one held
        self.searching = None;
        let typed = query.as_str().trim();
        if words(typed).is_empty() {
            return vec![
                LibraryEvent::Search {
                    id,
                    results: Ok(SearchResults {
                        entries: Vec::new(),
                        tmdb: TmdbSearch::TooShort,
                    }),
                }
                .into(),
            ];
        }
        if typed.chars().count() < SEARCH_TMDB_FROM {
            return vec![self.search_answer(id, query, TmdbSearch::TooShort).into()];
        }
        if let Some(why) = self.search_tmdb {
            return vec![
                self.search_answer(id, query, TmdbSearch::Unavailable(why))
                    .into(),
            ];
        }
        let pending = self.search_answer(id, query, TmdbSearch::Pending).into();
        if self.search_held {
            self.searching = Some((id, query.clone()));
            return vec![pending];
        }
        vec![
            pending,
            self.search_answer(id, query, TmdbSearch::Done).into(),
        ]
    }

    /// The answer to `query` with TMDB's half as `tmdb` says (its titles once `Done`).
    fn search_answer(&self, id: QueryId, query: &SearchQuery, tmdb: TmdbSearch) -> LibraryEvent {
        let q = words(query.as_str());
        let mut local: Vec<(u8, Item)> = self
            .of_kind(Kind::Films)
            .map(|e| e.item.clone())
            .chain(std::iter::once(self.show()))
            .filter_map(|i| Some((rank(&q, name(&i)?)?, i)))
            .collect();
        local.sort_by_key(|(r, i)| {
            (
                *r,
                std::cmp::Reverse(i.year),
                name(i).unwrap_or_default().to_lowercase(),
            )
        });
        // each film once, a shown collection in its films' place (`films`)
        let found = self.found(local.into_iter().map(|(_, i)| i).collect());
        let mut entries: Vec<SearchEntry> = found
            .into_iter()
            .take(SEARCH_LOCAL)
            .map(SearchEntry::Local)
            .collect();
        if tmdb == TmdbSearch::Done {
            let mut remote = Vec::new();
            for (title, own) in self.catalogue_hits(|t| rank(&q, t).is_some()) {
                match own.and_then(|i| self.item(i)) {
                    // the library's: its entry, once
                    Some(item) => {
                        let listed = entries
                            .iter()
                            .any(|e| matches!(e, SearchEntry::Local(i) if i.id == item.id));
                        if !listed {
                            entries.push(SearchEntry::Local(item));
                        }
                    }
                    None => remote.push(SearchEntry::Remote(title)),
                }
            }
            entries.extend(remote.into_iter().take(SEARCH_REMOTE));
        }
        LibraryEvent::Search {
            id,
            results: Ok(SearchResults { entries, tmdb }),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::library::LibraryRequest;
    use crate::playback::fake::FakeSessions;

    fn answers(lib: &mut FakeLibrary, text: &str) -> Vec<SearchResults> {
        let r = LibraryRequest::Search {
            id: QueryId(7),
            query: SearchQuery::from(text),
        };
        lib.request(&r, &mut FakeSessions::new())
            .into_iter()
            .map(|e| match e {
                CoreEvent::Library(LibraryEvent::Search {
                    id: QueryId(7),
                    results: Ok(r),
                }) => r,
                other => panic!("not a search's answer: {other:?}"),
            })
            .collect()
    }

    fn names(r: &SearchResults) -> Vec<String> {
        r.entries
            .iter()
            .map(|e| match e {
                SearchEntry::Local(i) => format!("local {}", name(i).unwrap_or("?")),
                SearchEntry::Remote(t) => format!("tmdb {}", t.title),
            })
            .collect()
    }

    #[test]
    fn the_library_first_tmdb_after_and_a_title_never_twice() {
        let mut lib = FakeLibrary::new();
        let a = answers(&mut lib, "lantern");
        assert_eq!(a.len(), 2);
        assert_eq!(a[0].tmdb, TmdbSearch::Pending);
        assert_eq!(names(&a[0]), ["local Ten Lanterns"]);
        assert_eq!(a[1].tmdb, TmdbSearch::Done);
        // TMDB's "Ten Lanterns" is the library's: once, as its entry
        assert_eq!(names(&a[1]), ["local Ten Lanterns", "tmdb Lantern Moth"]);
        // the library's show, and TMDB's film of the same word
        let a = answers(&mut lib, "harbour");
        assert_eq!(names(&a[1]), ["local Harbour Lights", "tmdb Glass Harbour"]);
        let SearchEntry::Local(show) = &a[1].entries[0] else {
            panic!("the show");
        };
        assert_eq!(show.id, super::super::show_item());
        // the whole title first, then its start, then a word's start
        let a = answers(&mut lib, "paper boat");
        assert_eq!(names(&a[0]), ["local Paper Boat"]);
        assert_eq!(
            answers(&mut lib, "")[0],
            SearchResults {
                entries: Vec::new(),
                tmdb: TmdbSearch::TooShort
            }
        );
        let one = answers(&mut lib, "p");
        assert_eq!(one.len(), 1);
        assert_eq!(one[0].tmdb, TmdbSearch::TooShort);
        assert_eq!(names(&one[0]), ["local Paper Boat"]);
    }

    #[test]
    fn held_released_and_unavailable() {
        let mut lib = FakeLibrary::new();
        lib.hold_search();
        assert_eq!(answers(&mut lib, "st")[0].tmdb, TmdbSearch::Pending);
        let a = answers(&mut lib, "station");
        assert_eq!(a.len(), 1);
        assert_eq!(names(&a[0]), ["local Orbit Station 2049"]);
        let done = lib.release_search();
        let [CoreEvent::Library(LibraryEvent::Search { results: Ok(r), .. })] = &done[..] else {
            panic!("the held search's answer: {done:?}");
        };
        assert_eq!(
            names(r),
            ["local Orbit Station 2049", "tmdb Tidewater Station"]
        );
        assert!(lib.release_search().is_empty());
        lib.set_search_tmdb(Some(TmdbUnavailable::NoKey));
        let a = answers(&mut lib, "station");
        assert_eq!(a.len(), 1);
        assert_eq!(a[0].tmdb, TmdbSearch::Unavailable(TmdbUnavailable::NoKey));
        assert_eq!(names(&a[0]), ["local Orbit Station 2049"]);
    }
}
