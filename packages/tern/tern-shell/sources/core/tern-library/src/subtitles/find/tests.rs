// SPDX-License-Identifier: MIT
// Copyright (C) 2026-present Tern (https://github.com/roycomp/tern)

//! Whole searches against a provider made up here: its answers are canned, nothing reaches the
//! network, and the film is a scratch file.

use std::cell::Cell;
use std::collections::VecDeque;
use std::fs;
use std::sync::{Arc, Mutex};

use tern_core::kept;

use super::super::keep::LIMIT;
use super::*;
use crate::tmdb::http::{NetError, SUBTITLES_FILE_HOST, SUBTITLES_HOST, SUBTITLES_VIP_HOST};

/// 2026-12-22 16:30:00 UTC.
const NOW: i64 = 1_797_957_000;
/// The film's length: 100 minutes.
const FILM: i64 = 6_000_000;

type Answer = Result<Response, NetError>;

/// The provider: canned answers in their order, the requests it got.
#[derive(Clone, Default)]
struct Provider(Arc<Mutex<(VecDeque<Answer>, Vec<Request>)>>);

impl Transport for Provider {
    fn get(&mut self, req: &Request) -> Answer {
        let mut p = self.0.lock().expect("one thread");
        p.1.push(req.clone());
        p.0.pop_front().expect("an answer for each request")
    }
}

impl Provider {
    fn answer(&self, a: Answer) -> &Self {
        self.0.lock().expect("one thread").0.push_back(a);
        self
    }

    fn json(&self, status: u16, body: &str) -> &Self {
        self.answer(Ok(Response {
            status,
            body: body.as_bytes().to_vec(),
            ..Response::default()
        }))
    }

    fn page(&self, pages: u32, entries: &[String]) -> &Self {
        self.json(
            200,
            &format!(
                r#"{{"total_pages":{pages},"data":[{}]}}"#,
                entries.join(",")
            ),
        )
    }

    /// A link and the file behind it.
    fn file(&self, left: u32, body: &str) -> &Self {
        self.json(
            200,
            &format!(
                r#"{{"link":"https://www.opensubtitles.com/download/L/x.srt","remaining":{left}}}"#
            ),
        )
        .json(200, body)
    }

    /// The requests since the last look; every answer was asked for.
    fn asked(&self) -> Vec<Request> {
        let mut p = self.0.lock().expect("one thread");
        assert!(p.0.is_empty(), "answers nobody asked for");
        std::mem::take(&mut p.1)
    }

    fn paths(&self) -> Vec<String> {
        self.asked()
            .iter()
            .map(|r| {
                let path = r.target.split('?').next().unwrap_or_default();
                format!("{}{path}", r.host)
            })
            .collect()
    }
}

const SEARCH: &str = "api.opensubtitles.com/api/v1/subtitles";
const LOGIN: &str = "api.opensubtitles.com/api/v1/login";
const DOWNLOAD: &str = "api.opensubtitles.com/api/v1/download";
const LINK: &str = "www.opensubtitles.com/download/L/x.srt";

fn entry(file: u64, release: &str, more: &str) -> String {
    format!(
        r#"{{"attributes":{{"language":"en","release":"{release}","nb_cd":1,"files":[{{"file_id":{file}}}]{more}}}}}"#
    )
}

/// A full subtitle, a line each 6 s and a bit, `by` later than the film's own.
fn srt_of(by: i64) -> String {
    let cues: Vec<srt::Cue> = speech()
        .iter()
        .map(|t| srt::Cue {
            start: t + by,
            end: t + by + 1_000,
            text: "Line".into(),
        })
        .collect();
    srt::write(&cues)
}

fn speech() -> Vec<i64> {
    (5..900i64)
        .map(|i| i * 6_000 + (i * i * 37) % 4_000)
        .collect()
}

/// A scratch folder with a film in it, deleted on drop.
struct Scratch(PathBuf);

impl Scratch {
    fn new(tag: &str) -> Scratch {
        let p = std::env::temp_dir().join(format!("tern-find-{tag}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&p);
        fs::create_dir_all(p.join("films")).expect("a folder");
        let s = Scratch(p);
        fs::write(s.film().file, vec![0u8; 131_072]).expect("a film");
        s
    }

    fn film(&self) -> Film {
        Film {
            file: self
                .0
                .join("films/Paper.Boat.2020.1080p.BluRay.x264-GRP.mkv"),
            title: Title::Film { tmdb: 77 },
            duration: Some(FILM),
            fps: Some(23.976),
        }
    }

    fn client(&self, net: &Provider) -> Client {
        let mut c = Client::new(
            Box::new(net.clone()),
            Keeper::new(self.0.join("kept"), LIMIT),
        );
        c.set("inventedKEY", None);
        c
    }

    fn kept(&self) -> Vec<String> {
        let folder = kept::film_folder(
            &self.0.join("kept"),
            &readonly::metadata(&self.film().file).expect("stat"),
        );
        kept::list(&folder)
            .expect("listed")
            .iter()
            .map(|(_, s)| s.file_name())
            .collect()
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

#[derive(Default)]
struct Stage {
    steps: Vec<Step>,
    reference: Vec<i64>,
    asked_reference: u32,
    /// Over once asked this many times.
    over_after: Option<u32>,
    asked_over: Cell<u32>,
    waited: Vec<Duration>,
    notes: Vec<String>,
    /// Seconds after [`NOW`].
    later: i64,
}

impl World for Stage {
    fn step(&mut self, step: Step) {
        self.steps.push(step);
    }
    fn over(&self) -> bool {
        self.asked_over.set(self.asked_over.get() + 1);
        self.over_after.is_some_and(|n| self.asked_over.get() > n)
    }
    fn reference(&mut self) -> Vec<i64> {
        self.asked_reference += 1;
        self.reference.clone()
    }
    fn now(&self) -> i64 {
        NOW + self.later
    }
    fn wait(&mut self, time: Duration) {
        self.waited.push(time);
    }
    fn note(&mut self, line: &str) {
        self.notes.push(line.to_string());
    }
}

fn english() -> Wanted {
    Wanted {
        code: "eng".into(),
        region: None,
        forced: false,
    }
}

#[test]
fn a_guest_gets_the_best_one() {
    let s = Scratch::new("guest");
    let net = Provider::default();
    net.page(
        1,
        &[
            entry(1, "Paper.Boat.2020.WEB-DL-GRP", ""),
            entry(2, "Paper.Boat.2020.720p.BluRay.x264-GRP", ""),
        ],
    )
    .file(4, &srt_of(0));
    let mut stage = Stage::default();
    let got = s
        .client(&net)
        .find(&s.film(), &english(), &mut stage)
        .expect("got");
    assert_eq!(got.matched, Matched::SameRelease);
    assert_eq!((got.timing, got.left), (Timing::NotCompared, Some(4)));
    assert_eq!(
        got.kept.file_name(),
        "1.eng.full.Paper.Boat.2020.720p.BluRay.x264-GRP.srt"
    );
    assert_eq!(fs::read_to_string(&got.path).expect("kept"), srt_of(0));
    assert_eq!(
        stage.steps,
        [Step::Searching, Step::Downloading, Step::Checking]
    );
    let asked = net.asked();
    assert_eq!(asked.len(), 3);
    // the fingerprint, the id, the language; the key to the API only; no login
    assert_eq!(
        asked[0].target,
        "/api/v1/subtitles?foreign_parts_only=exclude&languages=en\
         &moviehash=0000000000020000&tmdb_id=77"
    );
    assert!(asked.iter().all(|r| r.bearer.is_none()));
    assert_eq!(
        asked[1].body.as_deref(),
        Some(&br#"{"file_id":2,"sub_format":"srt"}"#[..])
    );
    assert_eq!(
        (asked[2].host, &asked[2].api_key),
        (SUBTITLES_FILE_HOST, &None)
    );
    // nothing of the file's name leaves the box, nor is it in the journal
    for r in &asked {
        let sent = String::from_utf8_lossy(&crate::tmdb::http::request_bytes(r)).to_lowercase();
        assert!(!sent.contains("paper") && !sent.contains("grp"), "{sent}");
    }
    let notes = stage.notes.join("\n").to_lowercase();
    assert!(
        !notes.contains("paper") && !notes.contains("key"),
        "{notes}"
    );
}

#[test]
fn an_account_logs_in_once_and_its_token_is_used() {
    let s = Scratch::new("account");
    let net = Provider::default();
    let mut c = s.client(&net);
    c.set("inventedKEY", Some(("someone".into(), "secret".into())));
    let page = || [entry(1, "", ""), entry(2, "", ""), entry(3, "", "")];
    net.page(1, &page())
        .json(
            200,
            r#"{"token":"tok.1","base_url":"vip-api.opensubtitles.com"}"#,
        )
        .file(19, &srt_of(0));
    let mut stage = Stage::default();
    c.find(&s.film(), &english(), &mut stage).expect("got");
    let asked = net.asked();
    assert_eq!(asked[1].target, "/api/v1/login");
    assert_eq!(asked[1].bearer, None);
    assert_eq!(asked[2].host, SUBTITLES_VIP_HOST);
    assert_eq!(asked[2].bearer.as_deref(), Some("tok.1"));
    assert_eq!(
        (asked[3].host, &asked[3].bearer),
        (SUBTITLES_FILE_HOST, &None)
    );
    // the token lasts: the next search doesn't log in
    net.page(1, &page()).file(18, &srt_of(0));
    c.find(&s.film(), &english(), &mut stage)
        .expect("the next best");
    assert_eq!(
        net.paths(),
        [SEARCH, "vip-api.opensubtitles.com/api/v1/download", LINK]
    );
    // over: a new one
    stage.later = TOKEN_LASTS;
    net.page(1, &page())
        .json(200, r#"{"token":"tok.2"}"#)
        .file(17, &srt_of(0));
    c.find(&s.film(), &english(), &mut stage)
        .expect("the third");
    assert_eq!(net.paths(), [SEARCH, LOGIN, DOWNLOAD, LINK]);
    assert!(!stage.notes.join("\n").contains("tok."));
}

#[test]
fn a_token_over_before_its_time_is_renewed_once() {
    let s = Scratch::new("token");
    let net = Provider::default();
    let mut c = s.client(&net);
    c.set("inventedKEY", Some(("someone".into(), "secret".into())));
    let login = |t: &str| format!(r#"{{"token":"{t}"}}"#);
    net.page(1, &[entry(1, "", "")])
        .json(200, &login("a"))
        .json(401, "{}")
        .json(200, &login("b"))
        .file(9, &srt_of(0));
    c.find(&s.film(), &english(), &mut Stage::default())
        .expect("got");
    assert_eq!(
        net.paths(),
        [SEARCH, LOGIN, DOWNLOAD, LOGIN, DOWNLOAD, LINK]
    );
    // a new one refused too is the service's fault, not asked for without end
    c.set("otherKEY", Some(("someone".into(), "secret".into())));
    net.page(1, &[entry(2, "", "")])
        .json(200, &login("a"))
        .json(401, "{}")
        .json(200, &login("b"))
        .json(401, "{}");
    assert_eq!(
        c.find(&s.film(), &english(), &mut Stage::default()),
        Err(Fail::Service)
    );
    net.asked();
}

#[test]
fn a_refused_account_goes_on_as_a_guest_and_isn_t_tried_again() {
    let s = Scratch::new("refused");
    let net = Provider::default();
    let mut c = s.client(&net);
    let account = |p: &str| Some(("someone".to_string(), p.to_string()));
    c.set("inventedKEY", account("wrong"));
    let page = || [entry(1, "", ""), entry(2, "", ""), entry(3, "", "")];
    net.page(1, &page()).json(401, "{}").file(4, &srt_of(0));
    c.find(&s.film(), &english(), &mut Stage::default())
        .expect("got");
    assert!(c.account_refused());
    assert_eq!(net.paths(), [SEARCH, LOGIN, DOWNLOAD, LINK]);
    c.set("inventedKEY", account("wrong"));
    net.page(1, &page()).json(401, "{}");
    assert_eq!(
        c.find(&s.film(), &english(), &mut Stage::default()),
        Err(Fail::AccountNeeded),
        "a guest may not download with this key"
    );
    assert_eq!(net.paths(), [SEARCH, DOWNLOAD], "no login");
    // another password is
    c.set("inventedKEY", account("right"));
    assert!(!c.account_refused());
    net.page(1, &page())
        .json(200, r#"{"token":"t"}"#)
        .file(4, &srt_of(0));
    c.find(&s.film(), &english(), &mut Stage::default())
        .expect("got");
    net.asked();
}

#[test]
fn a_login_that_fails_for_now_is_no_failure() {
    let s = Scratch::new("login");
    let net = Provider::default();
    let mut c = s.client(&net);
    c.set("inventedKEY", Some(("someone".into(), "secret".into())));
    net.page(1, &[entry(1, "", "")])
        .json(500, "")
        .json(500, "")
        .file(4, &srt_of(0));
    c.find(&s.film(), &english(), &mut Stage::default())
        .expect("got as a guest");
    assert!(!c.account_refused());
    net.asked();
}

/// Each thing that can go wrong, by where it does.
#[test]
fn every_failure() {
    let s = Scratch::new("fail");
    let one = || [entry(1, "", "")];
    let run = |set: &dyn Fn(&Provider)| {
        let net = Provider::default();
        set(&net);
        let mut c = s.client(&net);
        let r = c.find(&s.film(), &english(), &mut Stage::default());
        net.asked();
        (r.map(drop), c.key_refused())
    };
    let err = |set: &dyn Fn(&Provider)| run(set).0.expect_err("a failure");
    // the search
    assert_eq!(
        run(&|p| {
            p.json(403, r#"{"message":"You cannot consume this service"}"#);
        }),
        (Err(Fail::KeyRefused), true)
    );
    assert_eq!(
        err(&|p| {
            p.json(401, "");
        }),
        Fail::KeyRefused
    );
    for e in [
        NetError::Connect("no route".into()),
        NetError::Timeout,
        NetError::Io("reset".into()),
    ] {
        assert_eq!(
            err(&|p| {
                p.answer(Err(e.clone()));
            }),
            Fail::NoNetwork
        );
    }
    assert_eq!(
        err(&|p| {
            p.answer(Err(NetError::Redirect));
        }),
        Fail::Service
    );
    assert_eq!(
        err(&|p| {
            p.answer(Err(NetError::TooLarge));
        }),
        Fail::Service
    );
    assert_eq!(
        err(&|p| {
            p.json(200, "<html>");
        }),
        Fail::Service
    );
    assert_eq!(
        err(&|p| {
            p.json(400, "{}");
        }),
        Fail::Service
    );
    assert_eq!(
        err(&|p| {
            p.json(502, "").json(503, "");
        }),
        Fail::Service
    );
    assert_eq!(
        err(&|p| {
            p.json(429, "").json(429, "");
        }),
        Fail::Service
    );
    assert_eq!(
        err(&|p| {
            p.page(0, &[]);
        }),
        Fail::NothingFound
    );
    assert_eq!(
        err(&|p| {
            p.page(1, &[entry(1, "", r#","machine_translated":true"#)]);
        }),
        Fail::NothingFound
    );
    // the download
    assert_eq!(
        err(&|p| {
            p.page(1, &one()).json(401, "");
        }),
        Fail::AccountNeeded
    );
    assert_eq!(
        err(&|p| {
            p.page(1, &one()).json(403, "");
        }),
        Fail::KeyRefused
    );
    assert_eq!(
        err(&|p| {
            p.page(1, &one()).json(
                406,
                r#"{"remaining":-1,"reset_time_utc":"2026-12-23T00:00:00.000Z"}"#,
            );
        }),
        Fail::DailyLimit {
            resets_in: Some(Duration::from_secs(27_000))
        }
    );
    assert_eq!(
        err(&|p| {
            p.page(1, &one()).json(406, "");
        }),
        Fail::DailyLimit { resets_in: None }
    );
    assert_eq!(
        err(&|p| {
            p.page(1, &one())
                .json(200, r#"{"link":"https://example.org/x.srt","remaining":4}"#);
        }),
        Fail::Service,
        "a link elsewhere isn't followed"
    );
    // the file behind the link
    let link = r#"{"link":"https://www.opensubtitles.com/download/L/x.srt"}"#;
    assert_eq!(
        err(&|p| {
            p.page(1, &one()).json(200, link).json(410, "");
        }),
        Fail::Service
    );
    assert_eq!(
        err(&|p| {
            p.page(1, &one())
                .json(200, link)
                .answer(Err(NetError::Timeout));
        }),
        Fail::NoNetwork
    );
    assert!(s.kept().is_empty(), "nothing is kept of a failure");
    // the file itself, last: it is marked tried
    assert_eq!(
        err(&|p| {
            p.page(1, &one())
                .json(200, link)
                .answer(Err(NetError::TooLarge));
        }),
        Fail::NoneFits
    );
    assert_eq!(
        err(&|p| {
            p.page(1, &one());
        }),
        Fail::AllTried
    );
    assert_eq!(
        err(&|p| {
            p.page(1, &[entry(2, "", "")])
                .file(3, "<html>not today</html>");
        }),
        Fail::NoneFits
    );
}

#[test]
fn before_anything_is_sent() {
    let s = Scratch::new("before");
    let net = Provider::default();
    let mut c = s.client(&net);
    let find = |c: &mut Client, film: &Film, wanted: &Wanted| {
        c.find(film, wanted, &mut Stage::default()).map(drop)
    };
    let no_file = Film {
        file: s.0.join("films/gone.mkv"),
        ..s.film()
    };
    assert_eq!(find(&mut c, &no_file, &english()), Err(Fail::Unreadable));
    let klingon = Wanted {
        code: "tlh".into(),
        ..english()
    };
    assert_eq!(find(&mut c, &s.film(), &klingon), Err(Fail::NothingFound));
    // a file nothing is known of, too short for a fingerprint
    let short = Film {
        file: s.0.join("films/short.mkv"),
        title: Title::Unknown,
        ..s.film()
    };
    fs::write(&short.file, "short").expect("a file");
    assert_eq!(find(&mut c, &short, &english()), Err(Fail::NothingFound));
    c.set("", None);
    assert_eq!(find(&mut c, &s.film(), &english()), Err(Fail::NoKey));
    assert!(net.asked().is_empty());
}

#[test]
fn a_busy_provider_is_asked_once_more() {
    let s = Scratch::new("busy");
    let net = Provider::default();
    let busy = |wait: u64| {
        Ok(Response {
            status: 429,
            retry_after: Some(Duration::from_secs(wait)),
            ..Response::default()
        })
    };
    net.answer(busy(3))
        .page(1, &[entry(1, "", "")])
        .json(502, "")
        .file(4, &srt_of(0));
    let mut stage = Stage::default();
    let mut c = s.client(&net);
    c.find(&s.film(), &english(), &mut stage).expect("got");
    assert_eq!(stage.waited, [Duration::from_secs(3), WAIT]);
    // not for as long as it likes
    net.asked();
    net.answer(busy(600));
    assert_eq!(
        c.find(&s.film(), &english(), &mut stage),
        Err(Fail::Service)
    );
    assert_eq!(stage.waited.len(), 2);
    net.asked();
}

/// The same language again: the next best each time, across a restart, until all were tried;
/// a further page once the first has nothing new.
#[test]
fn again_is_the_next_best_never_the_same() {
    let s = Scratch::new("again");
    let net = Provider::default();
    let first = || {
        [
            entry(1, "Paper.Boat.2020.BluRay-GRP", ""),
            entry(2, "Paper.Boat.2020.BluRay", ""),
        ]
    };
    let mut release = Vec::new();
    for _ in 0..2 {
        net.page(2, &first()).file(4, &srt_of(0));
        let mut c = s.client(&net);
        let got = c
            .find(&s.film(), &english(), &mut Stage::default())
            .expect("got");
        release.push((got.kept.number, got.matched));
    }
    assert_eq!(release, [(1, Matched::SameRelease), (2, Matched::Likely)]);
    net.asked();
    net.page(2, &first())
        .page(2, &[entry(3, "", "")])
        .file(4, &srt_of(0));
    let mut c = s.client(&net);
    c.find(&s.film(), &english(), &mut Stage::default())
        .expect("the third");
    assert!(net.asked()[1].target.contains("&page=2&"));
    net.page(2, &first()).page(2, &[entry(3, "", "")]);
    assert_eq!(
        c.find(&s.film(), &english(), &mut Stage::default()),
        Err(Fail::AllTried)
    );
    assert_eq!(s.kept().len(), 3);
    // a provider with pages without end is read to the third
    net.asked();
    for _ in 0..MAX_PAGES {
        net.page(9_999, &first());
    }
    assert_eq!(
        c.find(&s.film(), &english(), &mut Stage::default()),
        Err(Fail::AllTried)
    );
    net.asked();
}

#[test]
fn one_that_doesn_t_fit_gives_way_to_the_next_twice_at_most() {
    let s = Scratch::new("fit");
    let net = Provider::default();
    let half: String = {
        let cues = srt::parse(&srt_of(0)).expect("cues");
        srt::write(&cues[..cues.len() / 3])
    };
    let page = || [entry(1, "", ""), entry(2, "", ""), entry(3, "", "")];
    net.page(1, &page()).file(4, &half).file(3, &srt_of(0));
    let mut c = s.client(&net);
    let mut stage = Stage::default();
    let got = c.find(&s.film(), &english(), &mut stage).expect("got");
    assert_eq!(got.left, Some(3));
    assert_eq!(
        stage.steps,
        [
            Step::Searching,
            Step::Downloading,
            Step::Checking,
            Step::Downloading,
            Step::Checking
        ]
    );
    net.asked();
    // both don't fit, though a third is there: asked again, that one's turn comes
    let s = Scratch::new("fit2");
    let mut c = s.client(&net);
    net.page(1, &page()).file(4, &half).file(3, &half);
    assert_eq!(
        c.find(&s.film(), &english(), &mut Stage::default()),
        Err(Fail::NoneFits)
    );
    net.asked();
    net.page(1, &page()).file(2, &srt_of(0));
    c.find(&s.film(), &english(), &mut Stage::default())
        .expect("the third");
    assert_eq!(s.kept().len(), 1);
    net.asked();
}

#[test]
fn compared_with_the_film_s_own_track() {
    let s = Scratch::new("compared");
    let net = Provider::default();
    let mut c = s.client(&net);
    let mut stage = Stage {
        reference: speech(),
        ..Stage::default()
    };
    let page = || (1..=6).map(|n| entry(n, "", "")).collect::<Vec<_>>();
    let mut find = |net: &Provider, stage: &mut Stage| {
        let got = c.find(&s.film(), &english(), stage).expect("got");
        net.asked();
        let text = fs::read_to_string(&got.path).expect("kept");
        (got.timing, text)
    };
    net.page(1, &page()).file(9, &srt_of(0));
    assert_eq!(find(&net, &mut stage), (Timing::InTime, srt_of(0)));
    // late by 4 s: kept corrected
    net.page(1, &page()).file(8, &srt_of(4_000));
    assert_eq!(
        find(&net, &mut stage),
        (
            Timing::Corrected {
                shift_millis: -4_000,
                rate: false
            },
            srt_of(0)
        )
    );
    // one that agrees nowhere gives way to one in time
    let loose = {
        let cues: Vec<srt::Cue> = (0..700i64)
            .map(|i| {
                let start = i * 8_000 + (i * i * 91) % 5_500;
                srt::Cue {
                    start,
                    end: start + 1_000,
                    text: "Other".into(),
                }
            })
            .collect();
        srt::write(&cues)
    };
    net.page(1, &page()).file(7, &loose).file(6, &srt_of(0));
    assert_eq!(find(&net, &mut stage).0, Timing::InTime);
    // and is shown as it came when there is no better: the best by its names (file 3 again:
    // it wasn't shown the last time)
    net.page(1, &page()).file(5, &loose).file(4, &loose);
    assert_eq!(find(&net, &mut stage), (Timing::NotCompared, loose.clone()));
    assert_eq!(stage.asked_reference, 4, "once a search");
    // the day's limit while a second is looked for: the first is shown
    net.page(1, &page()).file(0, &loose).json(406, "");
    assert_eq!(find(&net, &mut stage).0, Timing::NotCompared);
    // the provider knows it as this file's: no second is looked for
    net.page(
        1,
        &[
            entry(9, "", r#","moviehash_match":true"#),
            entry(10, "", ""),
        ],
    )
    .file(4, &loose);
    assert_eq!(find(&net, &mut stage).0, Timing::NotCompared);
}

#[test]
fn forced_ones_and_a_language_s_variant() {
    let s = Scratch::new("forced");
    let net = Provider::default();
    let few = srt::write(&srt::parse(&srt_of(0)).expect("cues")[..7]);
    let brazil =
        |more: &str| entry(5, "", more).replace("\"language\":\"en\"", "\"language\":\"pt-BR\"");
    net.page(
        1,
        &[entry(1, "", ""), brazil(r#","foreign_parts_only":true"#)],
    )
    .file(4, &few);
    let wanted = Wanted {
        code: "por".into(),
        region: Some("BR".into()),
        forced: true,
    };
    let mut c = s.client(&net);
    let got = c
        .find(&s.film(), &wanted, &mut Stage::default())
        .expect("got");
    assert_eq!(got.kept.file_name(), "1.por-BR.forced.srt");
    let asked = net.asked();
    assert!(
        asked[0]
            .target
            .contains("foreign_parts_only=only&languages=pt-br&")
    );
    // for the hearing impaired, when there is no other
    net.page(1, &[entry(6, "", r#","hearing_impaired":true"#)])
        .file(4, &srt_of(0));
    let got = c
        .find(&s.film(), &english(), &mut Stage::default())
        .expect("got");
    assert_eq!(got.kept.file_name(), "2.eng.sdh.srt");
    net.asked();
}

/// Ended between any two steps: nothing is kept, and nothing more is asked.
#[test]
fn a_search_ends_when_it_is_no_longer_wanted() {
    let s = Scratch::new("over");
    for (after, requests) in [(0, 0), (1, 1), (2, 2), (3, 3), (4, 3)] {
        let net = Provider::default();
        net.page(1, &[entry(1, "", "")]).file(4, &srt_of(0));
        let mut stage = Stage {
            over_after: Some(after),
            ..Stage::default()
        };
        assert_eq!(
            s.client(&net).find(&s.film(), &english(), &mut stage),
            Err(Fail::Over)
        );
        assert_eq!(
            net.0.lock().expect("one thread").1.len(),
            requests,
            "{after}"
        );
        assert!(s.kept().is_empty());
    }
}

/// The box's folder can't be written: told apart, and nothing half-written.
#[test]
fn a_subtitle_that_can_t_be_kept() {
    let s = Scratch::new("disk");
    let net = Provider::default();
    net.page(1, &[entry(1, "", "")]).file(4, &srt_of(0));
    fs::write(s.0.join("kept"), "a file where the folder would be").expect("a file");
    assert_eq!(
        s.client(&net)
            .find(&s.film(), &english(), &mut Stage::default()),
        Err(Fail::NotKept)
    );
}

#[test]
fn a_text_in_an_old_encoding_is_kept_as_utf_8() {
    let s = Scratch::new("text");
    let net = Provider::default();
    let mut bytes = Vec::new();
    for b in srt_of(0).replace("Line", "Caf\u{0}").bytes() {
        bytes.push(if b == 0 { 0xe9 } else { b });
    }
    net.page(1, &[entry(1, "", "")])
        .json(
            200,
            r#"{"link":"https://www.opensubtitles.com/download/L/x.srt"}"#,
        )
        .answer(Ok(Response {
            status: 200,
            body: bytes,
            ..Response::default()
        }));
    let got = s
        .client(&net)
        .find(&s.film(), &english(), &mut Stage::default())
        .expect("got");
    assert_eq!(
        fs::read_to_string(&got.path).expect("UTF-8"),
        srt_of(0).replace("Line", "Café")
    );
}

#[test]
fn what_the_folder_s_name_says() {
    let of = |p: &str| release_of(Path::new(p));
    let full = Release::read("Paper.Boat.2020.1080p.BluRay.x264-GRP");
    assert_eq!(of("/m/Paper.Boat.2020.1080p.BluRay.x264-GRP/pb.mkv"), full);
    // a folder of files got from the web says nothing of one of them
    assert_eq!(of("/m/web/Paper Boat.mkv"), Release::default());
    assert_eq!(of("x.mkv"), Release::default());
    assert_eq!(SUBTITLES_HOST, "api.opensubtitles.com");
}
