// SPDX-License-Identifier: MIT
// Copyright (C) 2026-present Tern (https://github.com/roycomp/tern)

//! When TMDB is searched, given the time: the wait after the last query, a newer query
//! superseding an older one, one request in flight, the answers kept, and why TMDB's half
//! can't be had. Made-up instants, made-up queries; TMDB's titles are numbers here.

use super::*;

const WAIT: Duration = Duration::from_millis(300);
const RETRY: Duration = Duration::from_secs(10);

fn ms(n: u64) -> Duration {
    Duration::from_millis(n)
}

struct T {
    m: Machine<u32>,
    t0: Instant,
}

impl T {
    fn new() -> T {
        T {
            m: Machine::new(WAIT, RETRY),
            t0: Instant::now(),
        }
    }

    fn at(&self, n: u64) -> Instant {
        self.t0 + ms(n)
    }

    /// A query `text` under id `id` at `n` ms, TMDB askable: the first answer's state.
    fn query(&mut self, id: u64, text: &str, n: u64) -> Told<u32> {
        self.query_as(id, text, n, Ok(()))
    }

    fn query_as(
        &mut self,
        id: u64,
        text: &str,
        n: u64,
        tmdb: Result<(), TmdbUnavailable>,
    ) -> Told<u32> {
        let q = Query::new(text);
        let at = self.at(n);
        self.m.query(QueryId(id), q.as_ref(), text, tmdb, at)
    }

    fn poll(&mut self, n: u64) -> Option<(String, String)> {
        let at = self.at(n);
        self.m.poll(at)
    }

    fn answer(&mut self, key: &str, got: Result<Vec<u32>, NetFail>, n: u64) -> Option<Told<u32>> {
        let at = self.at(n);
        self.m.answered(key, got, at)
    }
}

fn state(t: &Told<u32>) -> (QueryId, TmdbSearch, Option<Vec<u32>>) {
    (t.id, t.tmdb, t.remote.as_deref().cloned())
}

#[test]
fn asked_once_typing_stops_and_only_the_latest_is_told() {
    let mut t = T::new();
    // typed a letter every 100 ms: each answered at once, TMDB pending
    for (i, text) in ["sa", "sal", "salt"].iter().enumerate() {
        let n = 100 * i as u64;
        assert_eq!(t.query(i as u64 + 1, text, n).tmdb, TmdbSearch::Pending);
        assert_eq!(t.poll(n + 99), None, "typing on: not asked");
    }
    // the wait runs from the last query
    assert_eq!(t.m.deadline(), Some(t.at(200) + WAIT));
    assert_eq!(t.poll(499), None);
    assert_eq!(t.poll(500), Some(("salt".into(), "salt".into())));
    // one in flight: nothing else asked, no time to wait for
    assert_eq!(t.poll(900), None);
    assert_eq!(t.m.deadline(), None);
    let told = t.answer("salt", Ok(vec![7, 8]), 700).expect("told");
    assert_eq!(
        state(&told),
        (QueryId(3), TmdbSearch::Done, Some(vec![7, 8]))
    );
    // told once
    assert_eq!(t.poll(2000), None);
}

#[test]
fn a_newer_query_supersedes_the_one_in_flight() {
    let mut t = T::new();
    t.query(1, "harb", 0);
    assert!(t.poll(300).is_some());
    // typed on while TMDB is asked: the older answer is kept, not told
    assert_eq!(t.query(2, "harbour", 350).tmdb, TmdbSearch::Pending);
    assert_eq!(t.poll(700), None, "one request at a time");
    assert_eq!(
        t.m.deadline(),
        None,
        "nothing to wait for while one is in flight"
    );
    assert_eq!(t.answer("harb", Ok(vec![1]), 720), None);
    // then the newer is asked at once (its wait has passed)
    assert_eq!(t.m.deadline(), Some(t.at(650)));
    assert_eq!(t.poll(720), Some(("harbour".into(), "harbour".into())));
    let told = t.answer("harbour", Ok(vec![2]), 800).expect("told");
    assert_eq!(told.id, QueryId(2));
    // back to the older text: answered whole at once from what was kept
    let again = t.query(3, "Harb", 900);
    assert_eq!(state(&again), (QueryId(3), TmdbSearch::Done, Some(vec![1])));
    assert_eq!(t.poll(5000), None);
}

#[test]
fn the_same_text_in_flight_is_told_to_the_newer_query() {
    let mut t = T::new();
    t.query(1, "moth", 0);
    assert!(t.poll(300).is_some());
    // "moth" again (typed, erased, typed): its answer is the newer one's
    assert_eq!(t.query(2, "Moth", 310).tmdb, TmdbSearch::Pending);
    assert_eq!(t.poll(700), None);
    let told = t.answer("moth", Ok(vec![5]), 720).expect("told");
    assert_eq!(told.id, QueryId(2));
}

#[test]
fn short_empty_and_unavailable_queries_ask_nothing() {
    let mut t = T::new();
    assert_eq!(t.query(1, "", 0).tmdb, TmdbSearch::TooShort);
    assert_eq!(t.query(2, " ? ", 0).tmdb, TmdbSearch::TooShort);
    assert_eq!(t.query(3, "s", 0).tmdb, TmdbSearch::TooShort);
    assert_eq!(t.query(4, " s ", 0).tmdb, TmdbSearch::TooShort);
    for why in [
        TmdbUnavailable::NoKey,
        TmdbUnavailable::KeyRefused,
        TmdbUnavailable::Unreachable,
    ] {
        assert_eq!(
            t.query_as(5, "salt", 0, Err(why)).tmdb,
            TmdbSearch::Unavailable(why)
        );
    }
    assert_eq!(t.poll(10_000), None);
    assert_eq!(t.m.deadline(), None);
    // a newer short query supersedes one waiting
    t.query(6, "salt", 0);
    t.query(7, "s", 10);
    assert_eq!(t.poll(10_000), None);
}

#[test]
fn a_refused_key_waits_for_the_settings_and_unreachable_for_a_while() {
    let mut t = T::new();
    t.query(1, "glass", 0);
    t.poll(300);
    let told = t
        .answer("glass", Err(NetFail::KeyRefused), 400)
        .expect("told");
    assert_eq!(
        told.tmdb,
        TmdbSearch::Unavailable(TmdbUnavailable::KeyRefused)
    );
    assert_eq!(
        t.query(2, "glass h", 500).tmdb,
        TmdbSearch::Unavailable(TmdbUnavailable::KeyRefused)
    );
    // the settings changed: asked again
    t.m.reset();
    assert_eq!(t.query(3, "glass ha", 600).tmdb, TmdbSearch::Pending);
    assert!(t.poll(900).is_some());
    let told = t
        .answer("glass ha", Err(NetFail::Unreachable), 1000)
        .expect("told");
    assert_eq!(
        told.tmdb,
        TmdbSearch::Unavailable(TmdbUnavailable::Unreachable)
    );
    // unreachable for the retry's time: said at once, nothing asked
    assert_eq!(
        t.query(4, "glass har", 1000 + 9_999).tmdb,
        TmdbSearch::Unavailable(TmdbUnavailable::Unreachable)
    );
    assert_eq!(t.poll(11_500), None);
    assert_eq!(t.query(5, "glass harb", 11_000).tmdb, TmdbSearch::Pending);
    assert!(t.poll(11_300).is_some());
}

#[test]
fn a_rate_limit_delays_the_next_request() {
    let mut t = T::new();
    t.query(1, "winter", 0);
    t.poll(300);
    assert_eq!(
        t.answer("winter", Err(NetFail::RateLimited(ms(2000))), 400),
        None
    );
    // still pending: asked again once the wait is over
    assert_eq!(t.m.deadline(), Some(t.at(2400)));
    assert_eq!(t.poll(2399), None);
    assert_eq!(t.poll(2400), Some(("winter".into(), "winter".into())));
    let told = t.answer("winter", Ok(vec![3]), 2500).expect("told");
    assert_eq!(told.tmdb, TmdbSearch::Done);
    // a wait past the most is held to it
    t.query(2, "orchard", 3000);
    t.poll(3300);
    t.answer(
        "orchard",
        Err(NetFail::RateLimited(Duration::from_secs(3600))),
        3300,
    );
    assert_eq!(t.m.deadline(), Some(t.at(3300) + MAX_WAIT_429));
}

/// `Retry-After: 0` waits [`MIN_WAIT_429`] all the same, and a query answered `429`
/// [`TRIES_429`] times is told unreachable and asked no more.
#[test]
fn a_rate_limit_waits_at_least_a_second_and_gives_up_after_three() {
    let mut t = T::new();
    t.query(1, "winter", 0);
    let mut n = 300;
    for _ in 1..TRIES_429 {
        assert!(t.poll(n).is_some(), "asked at {n}");
        assert_eq!(
            t.answer("winter", Err(NetFail::RateLimited(ms(0))), n),
            None
        );
        // not asked again before the floor
        assert_eq!(t.m.deadline(), Some(t.at(n) + MIN_WAIT_429));
        assert_eq!(t.poll(n + 999), None);
        n += 1000;
    }
    assert!(t.poll(n).is_some(), "asked at {n}");
    let told = t
        .answer("winter", Err(NetFail::RateLimited(ms(0))), n)
        .expect("given up");
    assert_eq!(
        state(&told),
        (
            QueryId(1),
            TmdbSearch::Unavailable(TmdbUnavailable::Unreachable),
            None
        )
    );
    // nothing waits: asked no more
    assert_eq!(t.m.deadline(), None);
    assert_eq!(t.poll(n + 60_000), None);
    // the next query is asked, after the wait, from a count of its own
    assert_eq!(t.query(2, "winter", n + 100).tmdb, TmdbSearch::Pending);
    assert_eq!(t.poll(n + 999), None);
    assert!(t.poll(n + 1000).is_some());
    assert_eq!(
        t.answer("winter", Err(NetFail::RateLimited(ms(0))), n + 1000),
        None
    );
}

/// A `429` to a query superseded while in flight counts against neither it nor the newer.
#[test]
fn a_rate_limit_of_a_superseded_query_is_not_the_newer_one_s() {
    let mut t = T::new();
    let mut n = 0;
    for i in 0..u64::from(TRIES_429) {
        t.query(10 + i, "winter", n);
        assert!(t.poll(n + 300).is_some(), "asked at {}", n + 300);
        t.query(20 + i, "summer", n + 301);
        assert_eq!(
            t.answer("winter", Err(NetFail::RateLimited(ms(0))), n + 302),
            None
        );
        n += 2000;
    }
    // the latest has had none of its own: asked, and given up only after its own three
    for _ in 1..TRIES_429 {
        assert_eq!(t.poll(n), Some(("summer".into(), "summer".into())));
        assert_eq!(
            t.answer("summer", Err(NetFail::RateLimited(ms(0))), n),
            None
        );
        n += 1000;
    }
    assert!(t.poll(n).is_some());
    assert!(
        t.answer("summer", Err(NetFail::RateLimited(ms(0))), n)
            .is_some()
    );
}

/// A query TMDB refuses (a `4xx` but `401`, `429`) is answered with none of TMDB's titles,
/// and the next query is asked at once: TMDB isn't taken as unreachable.
#[test]
fn a_refused_query_is_answered_empty_and_blocks_nothing() {
    let mut t = T::new();
    t.query(1, "winter", 0);
    t.poll(300);
    let told = t
        .answer("winter", Err(NetFail::Rejected), 400)
        .expect("told");
    assert_eq!(
        state(&told),
        (QueryId(1), TmdbSearch::Done, Some(Vec::new()))
    );
    assert_eq!(t.query(2, "orchard", 500).tmdb, TmdbSearch::Pending);
    assert_eq!(t.poll(800), Some(("orchard".into(), "orchard".into())));
    // superseded while in flight: nothing told, the newer one still asked
    t.query(3, "spring", 850);
    assert_eq!(t.answer("orchard", Err(NetFail::Rejected), 900), None);
    assert_eq!(t.poll(1150), Some(("spring".into(), "spring".into())));
}

#[test]
fn the_last_queries_are_kept_and_the_settings_forget_them() {
    let mut t = T::new();
    for i in 0..=SEARCH_KEPT as u64 {
        let text = format!("title {i}");
        let n = 1000 * i;
        t.query(i, &text, n);
        let (key, _) = t.poll(n + 300).expect("asked");
        t.answer(&key, Ok(vec![i as u32]), n + 400).expect("told");
    }
    // the first went (20 kept), the second is kept
    let n = 1000 * (SEARCH_KEPT as u64 + 1);
    assert_eq!(t.query(100, "title 0", n).tmdb, TmdbSearch::Pending);
    let (key, _) = t.poll(n + 300).expect("asked");
    t.answer(&key, Ok(vec![0]), n + 400);
    assert_eq!(t.query(101, "TITLE 2", n + 500).tmdb, TmdbSearch::Done);
    t.m.reset();
    assert_eq!(t.query(102, "title 2", n + 600).tmdb, TmdbSearch::Pending);
}
