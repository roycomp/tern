// SPDX-License-Identifier: MIT
// Copyright (C) 2026-present Tern (https://github.com/roycomp/tern)

//! The library's half of a search (`tern_api::library`'s comment, "Search"): the library's
//! films and shows by their names, from an index in memory ([`Index`], made from the store's
//! [`crate::store::SearchKey`]s), so a query typed a letter at a time is answered without a
//! query of the store each time.
//!
//! - **Folded** ([`fold`]): lower case, the accents of Latin letters taken off (`é` is `e`,
//!   `ß` is `ss`, `Ø` is `o`; combining marks dropped), an apostrophe joining what it
//!   separates (`Ocean's` is `oceans`), and anything else that is neither letter nor digit a
//!   space between words. Letters of other scripts stay as they are, in lower case.
//! - **Ranked** ([`Rank`]), a title's best name counting (the name in its file, TMDB's title,
//!   its original title): the query is the whole title, its start, the start of a word of
//!   it for each query word, or each query word within a word of it (at least one only
//!   within). Among equals, the latest year first (none last), then by the folded name.
//!
//! The query's text is the user's: nothing here keeps or logs it.

/// How well a title answers a query, the best first.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Rank {
    /// The query is the whole title (folded).
    Exact,
    /// The title starts with the query.
    Start,
    /// Each word of the query starts a word of the title.
    Words,
    /// Each word of the query starts or is within a word of the title.
    Within,
}

/// A Latin letter's base letters without its accent, in lower case; none for any other.
fn base(c: char) -> Option<&'static str> {
    Some(match c {
        'à'..='å' | 'ā' | 'ă' | 'ą' => "a",
        'æ' => "ae",
        'ç' | 'ć' | 'ĉ' | 'ċ' | 'č' => "c",
        'ď' | 'đ' | 'ð' => "d",
        'è'..='ë' | 'ē' | 'ĕ' | 'ė' | 'ę' | 'ě' => "e",
        'ĝ' | 'ğ' | 'ġ' | 'ģ' => "g",
        'ĥ' | 'ħ' => "h",
        'ì'..='ï' | 'ĩ' | 'ī' | 'ĭ' | 'į' | 'ı' => "i",
        'ĳ' => "ij",
        'ĵ' => "j",
        'ķ' => "k",
        'ĺ' | 'ļ' | 'ľ' | 'ŀ' | 'ł' => "l",
        'ñ' | 'ń' | 'ņ' | 'ň' => "n",
        'ò'..='ö' | 'ø' | 'ō' | 'ŏ' | 'ő' => "o",
        'œ' => "oe",
        'ŕ' | 'ŗ' | 'ř' => "r",
        'ś' | 'ŝ' | 'ş' | 'š' | 'ș' => "s",
        'ß' => "ss",
        'ţ' | 'ť' | 'ŧ' | 'ț' => "t",
        'þ' => "th",
        'ù'..='ü' | 'ũ' | 'ū' | 'ŭ' | 'ů' | 'ű' | 'ų' => "u",
        'ŵ' => "w",
        'ý' | 'ÿ' | 'ŷ' => "y",
        'ź' | 'ż' | 'ž' => "z",
        _ => return None,
    })
}

/// `text` folded (the module's comment): its words in lower case without accents, one space
/// between each.
pub fn fold(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    // a space waits until the next word: none leads or trails
    let mut gap = false;
    for c in text.chars().flat_map(char::to_lowercase) {
        // combining accents (a decomposed `é`) and apostrophes join, adding nothing
        if ('\u{300}'..='\u{36f}').contains(&c) || matches!(c, '\'' | '’' | 'ʼ' | '`') {
            continue;
        }
        let piece = match base(c) {
            Some(b) => b,
            None if c.is_alphanumeric() => {
                if gap && !out.is_empty() {
                    out.push(' ');
                }
                gap = false;
                out.push(c);
                continue;
            }
            None => {
                gap = true;
                continue;
            }
        };
        if gap && !out.is_empty() {
            out.push(' ');
        }
        gap = false;
        out.push_str(piece);
    }
    out
}

/// A name folded, whole and in words.
#[derive(Clone, Debug, PartialEq, Eq)]
struct Folded {
    whole: String,
    words: Vec<String>,
}

impl Folded {
    fn new(text: &str) -> Folded {
        let whole = fold(text);
        let words = whole
            .split(' ')
            .filter(|w| !w.is_empty())
            .map(str::to_string)
            .collect();
        Folded { whole, words }
    }
}

/// A query, folded. Its `Debug` says how many words it has, never its text.
#[derive(Clone, PartialEq, Eq)]
pub struct Query(Folded);

impl std::fmt::Debug for Query {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "Query({} words)", self.0.words.len())
    }
}

impl Query {
    /// The query `text` is; none when it has no word (empty, spaces, punctuation only).
    pub fn new(text: &str) -> Option<Query> {
        let f = Folded::new(text);
        (!f.words.is_empty()).then_some(Query(f))
    }

    /// The folded text: what a query is known by (a cache's key). The user's text: never
    /// logged.
    pub fn key(&self) -> &str {
        &self.0.whole
    }

    /// How well `name` answers it, if at all.
    fn rank(&self, name: &Folded) -> Option<Rank> {
        let q = &self.0;
        if name.whole == q.whole {
            return Some(Rank::Exact);
        }
        if name.whole.starts_with(&q.whole) {
            return Some(Rank::Start);
        }
        let mut within = false;
        for w in &q.words {
            if name.words.iter().any(|n| n.starts_with(w.as_str())) {
                continue;
            }
            if name.words.iter().any(|n| n.contains(w.as_str())) {
                within = true;
                continue;
            }
            return None;
        }
        Some(if within { Rank::Within } else { Rank::Words })
    }
}

/// How well `name` answers the query `text` (none: not at all, or no query).
pub fn rank(text: &str, name: &str) -> Option<Rank> {
    Query::new(text)?.rank(&Folded::new(name))
}

/// A title in the index: what it stands for, its names folded, its year.
#[derive(Clone, Debug)]
struct Entry<T> {
    target: T,
    names: Vec<Folded>,
    year: Option<u16>,
}

/// The library's titles by their names, in memory (the module's comment). `T` names a title
/// (a film's first file, a show's group).
#[derive(Clone, Debug)]
pub struct Index<T> {
    entries: Vec<Entry<T>>,
}

impl<T> Default for Index<T> {
    fn default() -> Index<T> {
        Index {
            entries: Vec::new(),
        }
    }
}

impl<T: Clone> Index<T> {
    /// The index of `titles`: each what it stands for, its names (the first its own; the
    /// same name twice is kept once, a name with no word left out) and its year.
    pub fn new(titles: impl IntoIterator<Item = (T, Vec<String>, Option<u16>)>) -> Index<T> {
        let entries = titles
            .into_iter()
            .filter_map(|(target, names, year)| {
                let mut folded: Vec<Folded> = Vec::with_capacity(names.len());
                for n in names {
                    let f = Folded::new(&n);
                    if !f.words.is_empty() && !folded.contains(&f) {
                        folded.push(f);
                    }
                }
                (!folded.is_empty()).then_some(Entry {
                    target,
                    names: folded,
                    year,
                })
            })
            .collect();
        Index { entries }
    }

    /// Titles in it.
    pub fn len(&self) -> usize {
        self.entries.len()
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    /// The titles `query` finds, the best first (the module's comment), at most `max`.
    pub fn find(&self, query: &Query, max: usize) -> Vec<T> {
        let mut hits: Vec<(Rank, &Entry<T>)> = self
            .entries
            .iter()
            .filter_map(|e| {
                let best = e.names.iter().filter_map(|n| query.rank(n)).min()?;
                Some((best, e))
            })
            .collect();
        // stable: equals stay in the index's order
        hits.sort_by(|(ra, a), (rb, b)| {
            ra.cmp(rb)
                .then(a.year.is_none().cmp(&b.year.is_none()))
                .then(b.year.cmp(&a.year))
                .then(a.names[0].whole.cmp(&b.names[0].whole))
        });
        hits.into_iter()
            .take(max)
            .map(|(_, e)| e.target.clone())
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Instant;

    #[test]
    fn folded_without_case_accents_or_punctuation() {
        assert_eq!(fold("  Amélie: L'ÉTÉ — à Paris!! "), "amelie lete a paris");
        assert_eq!(fold("Straße Øresund Œuvre"), "strasse oresund oeuvre");
        // a decomposed accent, an apostrophe of either kind
        assert_eq!(fold("Cafe\u{301} Ocean’s 11"), "cafe oceans 11");
        assert_eq!(fold("S.W.A.T."), "s w a t");
        // other scripts stay, in lower case
        assert_eq!(fold("ΒΗΤΑ Город"), "βητα город");
        assert_eq!(fold("..."), "");
        assert!(Query::new(" - ").is_none());
        assert!(Query::new("").is_none());
    }

    #[test]
    fn ranks_whole_start_words_then_within() {
        assert_eq!(rank("paper boat", "Paper Boat"), Some(Rank::Exact));
        assert_eq!(rank("PAPER  bóat", "Paper Boat"), Some(Rank::Exact));
        assert_eq!(rank("paper bo", "Paper Boat Two"), Some(Rank::Start));
        assert_eq!(rank("boat pa", "Paper Boat"), Some(Rank::Words));
        assert_eq!(rank("ape", "Paper Boat"), Some(Rank::Within));
        assert_eq!(rank("boat ape", "Paper Boat"), Some(Rank::Within));
        assert_eq!(rank("boat ship", "Paper Boat"), None);
        assert_eq!(rank("", "Paper Boat"), None);
        // the whole query within, across words, isn't a match
        assert_eq!(rank("perbo", "Paper Boat"), None);
    }

    fn index() -> Index<u32> {
        let t =
            |id, names: &[&str], year| (id, names.iter().map(|s| s.to_string()).collect(), year);
        Index::new([
            t(1, &["Lantern"], Some(1990)),
            t(2, &["Ten Lanterns"], Some(1999)),
            t(3, &["Lantern Moth"], Some(2026)),
            t(4, &["The Lantern Keepers"], None),
            t(5, &["Lantern Moth"], Some(2011)),
            t(6, &["Lanterne rouge", "Red Lantern"], Some(2001)),
            t(7, &["Glass Harbour", "Le Port de Verre"], Some(2020)),
            t(8, &["Islantern"], Some(2024)),
            t(9, &["", "..."], Some(2000)),
        ])
    }

    #[test]
    fn found_best_first_then_the_latest_then_by_title() {
        let ix = index();
        assert_eq!(ix.len(), 8, "a title with no name left out");
        let q = Query::new("lantern").expect("a query");
        // the whole title; its start (latest first, and by name among the same year); a
        // word's start (the year unknown last); within a word
        assert_eq!(ix.find(&q, 30), [1, 3, 5, 6, 2, 4, 8]);
        assert_eq!(ix.find(&q, 2), [1, 3]);
        // an original title counts
        let q = Query::new("port verre").expect("a query");
        assert_eq!(ix.find(&q, 30), [7]);
        let q = Query::new("rouge").expect("a query");
        assert_eq!(ix.find(&q, 30), [6]);
        assert!(
            ix.find(&Query::new("zebra").expect("a query"), 30)
                .is_empty()
        );
        assert_eq!(
            format!("{:?}", Query::new("secret words").expect("q")),
            "Query(2 words)"
        );
    }

    /// Thousands of titles answer in a few milliseconds (a debug build's, on this machine;
    /// the Pi's release build is faster than that).
    #[test]
    fn thousands_of_titles_at_once() {
        let words = [
            "north", "glass", "salt", "harbour", "winter", "paper", "orchard", "moth",
        ];
        let titles = (0..6000u32).map(|i| {
            let a = words[i as usize % words.len()];
            let b = words[(i as usize / 8) % words.len()];
            (
                i,
                vec![format!("The {a} {b} {i}"), format!("{b} {a}")],
                Some(1950 + (i % 70) as u16),
            )
        });
        let ix = Index::new(titles);
        let q = Query::new("sal ha").expect("a query");
        let t = Instant::now();
        let found = ix.find(&q, 30);
        let took = t.elapsed();
        assert_eq!(found.len(), 30);
        assert!(took.as_millis() < 100, "{took:?}");
    }
}
