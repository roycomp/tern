// SPDX-License-Identifier: MIT
// Copyright (C) 2026-present Tern (https://github.com/roycomp/tern)

//! The searches' thread and the loop's side of it, against a provider made up here: nothing
//! reaches the network. The same with the whole loop, a player and a UI: `shell/tests/online.rs`.

use std::fs;
use std::sync::mpsc::{self, Receiver};

use tern_library::tmdb::http::{NetError, Request, Response, Transport};

use super::*;

/// The provider: subtitles 1 to `has` for whatever is asked, `body` for each.
pub(crate) struct State {
    pub(crate) has: u32,
    pub(crate) body: String,
    /// What a search, a login, a download answer instead, when set.
    pub(crate) search: Option<u16>,
    pub(crate) login: Option<u16>,
    pub(crate) download: Option<(u16, &'static str)>,
    /// Held up at each request until the test lets one go (a slow provider).
    pub(crate) gate: Option<Receiver<()>>,
    /// The paths asked, with their queries.
    pub(crate) asked: Vec<String>,
}

#[derive(Clone)]
pub(crate) struct Provider(pub(crate) Arc<Mutex<State>>);

impl Provider {
    pub(crate) fn new(has: u32, body: String) -> Provider {
        Provider(Arc::new(Mutex::new(State {
            has,
            body,
            search: None,
            login: None,
            download: None,
            gate: None,
            asked: Vec::new(),
        })))
    }

    pub(crate) fn set(&self, f: impl FnOnce(&mut State)) {
        f(&mut self.0.lock().expect("the provider"));
    }

    pub(crate) fn asked(&self) -> Vec<String> {
        std::mem::take(&mut self.0.lock().expect("the provider").asked)
    }

    /// The search's setup, its files under `dir`.
    pub(crate) fn config(&self, dir: &Path) -> OnlineConfig {
        let net = self.clone();
        OnlineConfig {
            dir: dir.join("kept"),
            transport: Arc::new(move || Some(Box::new(net.clone()) as Box<dyn Transport>)),
            store: None,
            reference: Arc::new(|_, _| Vec::new()),
            wall: Arc::new(|| 1_797_957_000),
        }
    }
}

impl Transport for Provider {
    fn get(&mut self, req: &Request) -> Result<Response, NetError> {
        let gate = {
            let mut s = self.0.lock().expect("the provider");
            s.asked.push(req.target.clone());
            s.gate.take()
        };
        if let Some(g) = gate {
            let _ = g.recv_timeout(Duration::from_secs(20));
            self.set(|s| s.gate = Some(g));
        }
        let s = self.0.lock().expect("the provider");
        let path = req.target.split('?').next().unwrap_or_default();
        let answer = |status: u16, body: String| {
            Ok(Response {
                status,
                body: body.into_bytes(),
                ..Response::default()
            })
        };
        match path {
            "/api/v1/subtitles" => {
                if let Some(status) = s.search {
                    return answer(status, String::new());
                }
                let language = req
                    .target
                    .split(['?', '&'])
                    .find_map(|p| p.strip_prefix("languages="))
                    .unwrap_or_default();
                let forced = req.target.contains("foreign_parts_only=only");
                let all: Vec<String> = (1..=s.has)
                    .map(|n| {
                        format!(
                            r#"{{"attributes":{{"language":"{language}","foreign_parts_only":{forced},"release":"R{n}","files":[{{"file_id":{n}}}]}}}}"#
                        )
                    })
                    .collect();
                answer(
                    200,
                    format!(r#"{{"total_pages":1,"data":[{}]}}"#, all.join(",")),
                )
            }
            "/api/v1/login" => match s.login {
                Some(status) => answer(status, String::new()),
                None => answer(200, r#"{"token":"tok.en"}"#.into()),
            },
            "/api/v1/download" => match s.download {
                Some((status, body)) => answer(status, body.into()),
                None => answer(
                    200,
                    r#"{"link":"https://www.opensubtitles.com/download/x","remaining":4}"#.into(),
                ),
            },
            _ => answer(200, s.body.clone()),
        }
    }
}

/// Forced lines, `n` of them.
pub(crate) fn lines(n: u32) -> String {
    (0..n)
        .map(|i| {
            format!(
                "{}\n00:{i:02}:01,000 --> 00:{i:02}:03,000\nLine {i}\n\n",
                i + 1
            )
        })
        .collect()
}

/// A scratch folder with a film in it, deleted on drop.
pub(crate) struct Scratch(pub(crate) PathBuf);

impl Scratch {
    pub(crate) fn new(tag: &str) -> Scratch {
        let p = std::env::temp_dir().join(format!("tern-online-{tag}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&p);
        fs::create_dir_all(&p).expect("a folder");
        let s = Scratch(p);
        fs::write(s.film(), vec![0u8; 131_072]).expect("a film");
        s
    }

    pub(crate) fn film(&self) -> PathBuf {
        self.0.join("Paper Boat (2020).mkv")
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn prefs(key: &str) -> OnlineSubtitles {
    OnlineSubtitles {
        key: (!key.is_empty()).then(|| key.to_string()),
        account: None,
        languages: vec!["por".into()],
    }
}

fn start(s: &Scratch, p: &Provider) -> (Online, Receiver<OnlineNote>) {
    let (tx, rx) = mpsc::channel();
    let tx = Mutex::new(tx);
    let online = Online::start(
        p.config(&s.0),
        Arc::new(move |n| {
            let _ = tx.lock().expect("the channel").send(n);
        }),
    );
    (online.expect("the thread"), rx)
}

fn ask(s: &Scratch, id: u64) -> Ask {
    Ask {
        id: FindId(id),
        session: SessionId(1),
        open: 7,
        film: s.film(),
        duration: Duration::from_secs(3600),
        frame_rate: Some((24_000, 1_001)),
        language: Language::new("eng", None),
        content: Content::ForcedOnly,
    }
}

/// The thread's news into the loop's side until the search has ended or its subtitle is to be
/// added: the events.
fn follow(o: &mut Online, rx: &Receiver<OnlineNote>) -> Vec<SubtitlesEvent> {
    let mut out = Vec::new();
    while o.running.is_some() && o.to_add().is_none() {
        let n = rx.recv_timeout(Duration::from_secs(10)).expect("news");
        out.extend(o.note(n));
    }
    out
}

fn found(id: u64, result: Result<Shown, FindError>) -> SubtitlesEvent {
    SubtitlesEvent::Found {
        id: FindId(id),
        session: SessionId(1),
        result,
    }
}

fn step(id: u64, step: Step) -> SubtitlesEvent {
    SubtitlesEvent::Step {
        id: FindId(id),
        step,
    }
}

#[test]
fn a_search_its_steps_and_the_player_s_answer() {
    let s = Scratch::new("steps");
    let p = Provider::new(1, lines(3));
    let (mut o, rx) = start(&s, &p);
    assert_eq!(o.find(ask(&s, 1), prefs("K")), []);
    assert_eq!(
        follow(&mut o, &rx),
        [
            step(1, Step::Searching),
            step(1, Step::Downloading),
            step(1, Step::Checking)
        ]
    );
    let path = o.to_add().expect("got");
    assert!(path.ends_with("1.eng.forced.R1.srt"), "{}", path.display());
    o.taken();
    assert_eq!(o.to_add(), None);
    let shown = Shown {
        track: tern_api::playback::tracks::TrackId(5),
        matched: Match::Likely,
        timing: Timing::NotCompared,
        left_today: Some(4),
    };
    assert_eq!(o.answered(Ok(5)), Some(found(1, Ok(shown))));
    // again: all tried; the player answers nobody's any more
    o.find(ask(&s, 2), prefs("K"));
    assert_eq!(
        follow(&mut o, &rx).last(),
        Some(&found(2, Err(FindError::AllTried)))
    );
    assert_eq!(o.answered(Ok(6)), None);
}

#[test]
fn one_the_player_can_t_show() {
    let s = Scratch::new("refused");
    let (mut o, rx) = start(&s, &Provider::new(1, lines(3)));
    o.find(ask(&s, 1), prefs("K"));
    follow(&mut o, &rx);
    o.taken();
    assert_eq!(
        o.answered(Err(TrackRefusal::NotPlayable)),
        Some(found(1, Err(FindError::Failed)))
    );
}

/// Each end is told at once, once, whatever the thread waits for; what it says later goes
/// nowhere, and the next search is the newest one asked.
#[test]
fn ended_at_once_while_the_provider_is_slow() {
    let s = Scratch::new("slow");
    let p = Provider::new(1, lines(3));
    let (go, gate) = mpsc::channel();
    p.set(|p| p.gate = Some(gate));
    let (mut o, rx) = start(&s, &p);
    o.find(ask(&s, 1), prefs("K"));
    assert!(matches!(
        rx.recv_timeout(Duration::from_secs(10)),
        Ok(OnlineNote::Step { serial: 1, .. })
    ));
    // the provider has the first one's request before the others come
    let end = Instant::now() + Duration::from_secs(10);
    while p.0.lock().expect("the provider").asked.is_empty() && Instant::now() < end {
        std::thread::sleep(Duration::from_millis(5));
    }
    // another one, twice: each ends the one before
    assert_eq!(
        o.find(ask(&s, 2), prefs("K")),
        [found(1, Err(FindError::Cancelled))]
    );
    assert_eq!(
        o.find(ask(&s, 3), prefs("K")),
        [found(2, Err(FindError::Cancelled))]
    );
    // a cancel of one that is over does nothing; of the one running, ends it
    assert_eq!(o.cancel(FindId(1)), None);
    assert_eq!(
        o.cancel(FindId(3)),
        Some(found(3, Err(FindError::Cancelled)))
    );
    assert_eq!(o.cancel(FindId(3)), None);
    // its session's end
    o.find(ask(&s, 4), prefs("K"));
    assert_eq!(o.session(Some(7)), None, "still its session");
    assert_eq!(
        o.session(Some(8)),
        Some(found(4, Err(FindError::SessionOver)))
    );
    assert_eq!(o.session(None), None);
    o.find(ask(&s, 5), prefs("K"));
    for _ in 0..8 {
        let _ = go.send(());
    }
    let events = follow(&mut o, &rx);
    assert!(
        events
            .iter()
            .all(|e| matches!(e, SubtitlesEvent::Step { id, .. } if *id == FindId(5))),
        "{events:?}"
    );
    assert!(o.to_add().is_some());
    let searches = p
        .asked()
        .iter()
        .filter(|a| a.contains("/subtitles?"))
        .count();
    assert_eq!(searches, 2, "the first, and the last");
}

#[test]
fn a_subtitle_given_to_the_player_for_a_search_that_ended_meanwhile() {
    let s = Scratch::new("late");
    let (mut o, rx) = start(&s, &Provider::new(3, lines(3)));
    o.find(ask(&s, 1), prefs("K"));
    follow(&mut o, &rx);
    o.taken();
    assert_eq!(
        o.cancel(FindId(1)),
        Some(found(1, Err(FindError::Cancelled)))
    );
    o.find(ask(&s, 2), prefs("K"));
    follow(&mut o, &rx);
    o.taken();
    // the first answer is the first one's: no one's now
    assert_eq!(o.answered(Ok(2)), None);
    assert!(matches!(
        o.answered(Ok(3)),
        Some(SubtitlesEvent::Found { id: FindId(2), result: Ok(s), .. }) if s.track.0 == 3
    ));
    // a player that went takes its answers with it
    o.find(ask(&s, 3), prefs("K"));
    follow(&mut o, &rx);
    o.taken();
    o.player_gone();
    assert_eq!(o.answered(Ok(4)), None);
    assert_eq!(o.session(None), Some(found(3, Err(FindError::SessionOver))));
}

#[test]
fn what_was_refused_shows_in_the_offer_until_it_changes() {
    let s = Scratch::new("offer");
    let p = Provider::new(2, lines(3));
    let (mut o, rx) = start(&s, &p);
    let (none, key) = (prefs(""), prefs("K"));
    assert_eq!(o.offer(&none).key, KeyState::Missing);
    assert_eq!(
        o.find(ask(&s, 1), none),
        [found(1, Err(FindError::NoKey))],
        "nothing is asked without a key"
    );
    let first = o.offer(&key);
    assert_eq!(
        (first.key, first.account),
        (KeyState::Set, AccountState::None)
    );
    assert_eq!(first.preferred, 2);
    assert_eq!(first.languages[0].tag(), "por-BR");
    p.set(|p| p.search = Some(403));
    o.find(ask(&s, 2), key.clone());
    assert_eq!(
        follow(&mut o, &rx).last(),
        Some(&found(2, Err(FindError::KeyRefused)))
    );
    assert_eq!(o.offer(&key).key, KeyState::Refused);
    assert_eq!(o.offer(&prefs("other")).key, KeyState::Set);
    // the key works after all; the account doesn't
    p.set(|p| {
        p.search = None;
        p.login = Some(401);
    });
    let account = OnlineSubtitles {
        account: Some(("someone".into(), "wrong".into())),
        ..key.clone()
    };
    assert_eq!(o.offer(&account).account, AccountState::Set);
    o.find(ask(&s, 3), account.clone());
    follow(&mut o, &rx);
    assert!(o.to_add().is_some(), "as a guest");
    let offer = o.offer(&account);
    assert_eq!(
        (offer.key, offer.account),
        (KeyState::Set, AccountState::Refused)
    );
    let changed = OnlineSubtitles {
        account: Some(("someone".into(), "right".into())),
        ..key
    };
    assert_eq!(o.offer(&changed).account, AccountState::Set);
    // and nothing secret in what a log could show
    let shown = format!("{account:?}");
    assert!(
        !shown.contains("someone") && !shown.contains("wrong"),
        "{shown}"
    );
}

#[test]
fn each_failure_is_told_as_the_api_has_it() {
    let day = Some(Duration::from_secs(60));
    for (fail, told) in [
        (Fail::NoKey, FindError::NoKey),
        (Fail::KeyRefused, FindError::KeyRefused),
        (Fail::AccountNeeded, FindError::AccountNeeded),
        (Fail::NoNetwork, FindError::NoNetwork),
        (Fail::NothingFound, FindError::NothingFound),
        (Fail::AllTried, FindError::AllTried),
        (
            Fail::DailyLimit { resets_in: day },
            FindError::DailyLimit { resets_in: day },
        ),
        (Fail::Service, FindError::Service),
        (Fail::NoneFits, FindError::NoneFits),
        (Fail::Unreadable, FindError::Unreadable),
        (Fail::NotKept, FindError::Failed),
        (Fail::Over, FindError::Cancelled),
    ] {
        assert_eq!(failure(&fail), told);
    }
}

/// The languages a UI is offered are those the client knows the provider's codes of.
#[test]
fn the_languages_are_the_client_s() {
    let client: Vec<_> = tern_library::subtitles::lang::ALL
        .iter()
        .map(|(c, r, _)| (*c, *r))
        .collect();
    assert_eq!(client, tern_api::subtitles::LANGUAGES);
}

/// Without a build's HTTPS, or with the film gone, a search ends all the same.
#[test]
fn a_search_that_can_t_begin() {
    let s = Scratch::new("nothing");
    let p = Provider::new(1, lines(3));
    let (tx, rx) = mpsc::channel();
    let tx = Mutex::new(tx);
    let cfg = OnlineConfig {
        transport: Arc::new(|| None),
        ..p.config(&s.0)
    };
    let tell = Arc::new(move |n| {
        let _ = tx.lock().expect("the channel").send(n);
    });
    let mut o = Online::start(cfg, tell).expect("the thread");
    o.find(ask(&s, 1), prefs("K"));
    assert_eq!(follow(&mut o, &rx), [found(1, Err(FindError::NoNetwork))]);
    drop(o);
    let (mut o, rx) = start(&s, &p);
    let gone = Ask {
        film: s.0.join("gone.mkv"),
        ..ask(&s, 2)
    };
    o.find(gone, prefs("K"));
    assert_eq!(
        follow(&mut o, &rx).last(),
        Some(&found(2, Err(FindError::Unreadable)))
    );
    assert!(p.asked().is_empty());
}

/// The program's end doesn't wait for a provider that doesn't answer.
#[test]
fn the_end_is_not_held_up() {
    let s = Scratch::new("end");
    let p = Provider::new(1, lines(3));
    let (go, gate) = mpsc::channel::<()>();
    p.set(|p| p.gate = Some(gate));
    let (mut o, rx) = start(&s, &p);
    o.find(ask(&s, 1), prefs("K"));
    rx.recv_timeout(Duration::from_secs(10)).expect("begun");
    let t0 = Instant::now();
    drop(o);
    assert!(t0.elapsed() < PATIENCE + Duration::from_secs(1));
    drop(go);
}

/// What a file is when the library doesn't know it: from its name and its two folders'.
#[test]
fn a_film_s_title_from_its_name() {
    assert_eq!(
        title_of(
            None,
            Path::new("/media/films/Paper Boat (2020)/pb.1080p.mkv")
        ),
        Title::FilmNamed {
            title: "Paper Boat".into(),
            year: Some(2020)
        }
    );
    assert_eq!(
        title_of(
            Some(Path::new("/nonexistent/library.sqlite")),
            Path::new("/media/tv/A Show/Season 1/S01E02.mkv")
        ),
        Title::EpisodeNamed {
            show: "A Show".into(),
            season: 1,
            episode: 2
        }
    );
}
