// SPDX-License-Identifier: MIT
// Copyright (C) 2026-present Tern (https://github.com/roycomp/tern)

//! The sleep with the TV through the loop (docs/decisions/0024-suspend-with-the-tv.md): the
//! system's answer and the clock that shows a sleep are the test's; the rules' timing is
//! `sleep::tests`'.

use super::*;
use crate::library::tests::{Fs, Scratch, config_for_shell, no_sqlite};
use crate::sleep::{AFTER, Failures, SLEEPS_WITHIN, SleepConfig, TRY_AGAIN};
use std::sync::atomic::AtomicU64;
use tern_api::library::{LibraryEvent, LibraryRequest, StoreHealth};
use tern_api::settings::{Lock, Refusal as SettingsRefused, SettingsEvent as ApiSettingsEvent};

const SETTING: &str = "power.suspend_with_cec";

/// The system: what it says, how often it was asked, and how long the box has slept.
#[derive(Clone, Default)]
struct System {
    asked: Arc<AtomicU32>,
    refuses: Arc<AtomicBool>,
    /// Seconds.
    slept: Arc<AtomicU64>,
    /// The kernel's count of suspends.
    count: Arc<AtomicU64>,
    /// How often its account of the failed ones was read.
    failures: Arc<AtomicU32>,
    ssh: Arc<AtomicBool>,
    /// The box has no address on the local network, for now.
    no_network: Arc<AtomicBool>,
}

impl System {
    fn config(&self, shares: &[&str]) -> SleepConfig {
        let (s, clock, ssh) = (self.clone(), self.slept.clone(), self.ssh.clone());
        let (count, failures) = (self.count.clone(), self.failures.clone());
        let no_network = self.no_network.clone();
        let shares: Vec<PathBuf> = shares.iter().map(PathBuf::from).collect();
        SleepConfig {
            suspend: Box::new(move || {
                s.asked.fetch_add(1, Ordering::SeqCst);
                match s.refuses.load(Ordering::SeqCst) {
                    true => Err(PowerRefusal::Failed { status: Some(1) }),
                    false => Ok(()),
                }
            }),
            slept: Box::new(move || Duration::from_secs(clock.load(Ordering::SeqCst))),
            count: Box::new(move || Some(count.load(Ordering::SeqCst))),
            failures: Box::new(move || {
                failures.fetch_add(1, Ordering::SeqCst);
                Failures::default()
            }),
            ssh: Box::new(move || ssh.load(Ordering::SeqCst)),
            shares: Box::new(move || shares.clone()),
            network: Box::new(move || !no_network.load(Ordering::SeqCst)),
        }
    }

    fn asked(&self) -> u32 {
        self.asked.load(Ordering::SeqCst)
    }

    /// The box slept this long.
    fn sleep(&self, seconds: u64) {
        self.slept.fetch_add(seconds, Ordering::SeqCst);
    }
}

impl Rig {
    /// The setting, switched as a UI does.
    fn switch(&mut self, on: bool) {
        self.set(|id| ApiSettingsRequest::Set {
            id,
            key: SETTING.into(),
            value: Value::Switch(on),
        });
    }
}

fn redraws(r: &Rig) -> usize {
    let news = r.plane_news();
    news.iter().filter(|e| **e == PlaneEvent::Redraw).count()
}

fn sent(kernel: &Arc<Mutex<FakeKernel>>) -> Vec<Vec<u8>> {
    kernel.lock().expect("the adapter").sent.clone()
}

/// The TV off as a file plays: the file stops, the box sleeps. Woken: CEC, the display and the
/// UI are set up again at once, the TV is asked; once it says it is on, the shares are looked
/// at and then the library. The box announces itself to nobody.
#[test]
fn the_box_sleeps_and_wakes_with_the_tv() {
    if no_sqlite() {
        return;
    }
    let scratch = Scratch::new(line!());
    let fs = Fs::with(&[("/media/videos/Films/Ten Lanterns (1999).mkv", 4_000_000_000)]);
    let system = System::default();
    let mut r = Rig::new(Options {
        cec: Some(0x1000),
        hotplug: Some(Hotplugs::default()),
        library: Some(config_for_shell(&scratch, &fs)),
        sleep: Some(system.config(&["/media/videos/Films", "/media/videos"])),
        ..Options::default()
    });
    r.ready();
    let scans = |r: &Rig| {
        let events = r.core_events().into_iter();
        events
            .filter(|e| matches!(e, CoreEvent::Library(LibraryEvent::Scanned { .. })))
            .count()
    };
    r.until("the first scan", |r| scans(r) > 0);
    let kernel = r.cec.clone().expect("an adapter");
    let bus = |bytes: &[u8]| kernel.lock().expect("the adapter").bus(bytes);
    r.open(film("a.mkv"));
    r.until("the film", |r| r.shell.sessions.playing());

    bus(&[0x0f, 0x36]);
    r.until("its end", |r| r.shell.sessions.current_open().is_none());
    r.wait(AFTER - Duration::from_millis(1));
    assert_eq!(system.asked(), 0);
    r.wait(Duration::from_millis(1));
    assert_eq!(system.asked(), 1);

    // asleep for the night
    kernel.lock().expect("the adapter").sleep();
    system.sleep(8 * 3600);
    let before = (redraws(&r), r.shown().hotplugs, scans(&r));
    r.wait(Duration::from_millis(500));
    assert_eq!(r.script.wakes.load(Ordering::SeqCst), 1);
    assert!(redraws(&r) > before.0, "the clock has moved on");
    assert!(r.shown().hotplugs > before.1, "the TV is looked at");
    assert_eq!(
        kernel.lock().expect("the adapter").claims,
        2,
        "claimed anew"
    );
    assert!(sent(&kernel).is_empty(), "the box says nothing by itself");
    r.wait(Duration::from_secs(2));
    assert_eq!(sent(&kernel), [vec![0x40, 0x8f]], "is the TV on?");
    assert_eq!(scans(&r), before.2, "not until the box stays awake");
    bus(&[0x04, 0x90, 0x00]);
    r.until("the library's look", |r| scans(r) > before.2);
    assert_eq!(system.asked(), 1);
    r.wait(Duration::from_secs(600));
    assert_eq!(system.asked(), 1, "the TV is on: the box stays awake");
    assert!(
        !kernel
            .lock()
            .expect("the adapter")
            .sent_opcode(msg::ACTIVE_SOURCE)
    );
    assert_eq!(sent(&kernel).len(), 1);
}

/// Clocks that show no sleep, and the kernel's count alone: CEC is set up again all the same, so
/// the TV can say it is on, and the box in use isn't put to sleep again.
#[test]
fn a_sleep_the_clocks_don_t_show_is_a_sleep_all_the_same() {
    let system = System::default();
    let mut r = Rig::new(Options {
        cec: Some(0x1000),
        sleep: Some(system.config(&[])),
        ..Options::default()
    });
    r.ready();
    let kernel = r.cec.clone().expect("an adapter");
    let bus = |bytes: &[u8]| kernel.lock().expect("the adapter").bus(bytes);
    bus(&[0x0f, 0x36]);
    r.turn();
    r.wait(AFTER);
    assert_eq!(system.asked(), 1);
    kernel.lock().expect("the adapter").sleep();
    system.count.store(1, Ordering::SeqCst);
    r.wait(Duration::from_millis(500));
    assert_eq!(kernel.lock().expect("the adapter").claims, 2);
    r.turn();
    // the remote's key arrives, and the box stays awake
    bus(&[0x04, 0x44, 0x01]);
    r.turn();
    r.wait(SLEEPS_WITHIN);
    r.wait(TRY_AGAIN * 2);
    assert_eq!(
        (system.asked(), r.script.wakes.load(Ordering::SeqCst)),
        (1, 1)
    );
}

/// Neither sign: the kernel's account is read for the journal, and the sleep tried once more.
#[test]
fn a_sleep_that_doesn_t_come_is_accounted_for() {
    let system = System::default();
    let mut r = Rig::new(Options {
        sleep: Some(system.config(&[])),
        ..Options::default()
    });
    r.ready();
    r.event(Event::TvStandby);
    r.wait(AFTER);
    let before = system.failures.load(Ordering::SeqCst);
    r.wait(SLEEPS_WITHIN);
    assert_eq!(system.failures.load(Ordering::SeqCst), before + 1);
    assert_eq!(system.asked(), 1);
    r.wait(TRY_AGAIN);
    assert_eq!(system.asked(), 2);
    assert_eq!(r.script.wakes.load(Ordering::SeqCst), 0);
}

/// Shares that aren't back yet are looked at again, the library waiting for them, but not for
/// ever.
#[test]
fn the_library_waits_for_the_shares_after_a_wake() {
    let system = System::default();
    let mut r = Rig::new(Options {
        sleep: Some(system.config(&["/media/none", "/media/videos"])),
        ..Options::default()
    });
    r.ready();
    system.sleep(60);
    r.turn();
    r.event(Event::TvOn);
    let left = |r: &Rig| r.shell.shares_back.as_ref().map(|s| s.left.len());
    assert_eq!(left(&r), Some(2));
    // the one that is there is seen after the other failed
    r.until("the first look", |r| {
        r.shell.shares_back.as_ref().is_some_and(|s| {
            s.next.is_some() && s.left.front() == Some(&PathBuf::from("/media/videos"))
        })
    });
    r.wait(SHARE_AGAIN);
    r.until("the second look", |r| left(r) == Some(1));
    r.wait(SHARES_WITHIN);
    assert_eq!(left(&r), None);
    // a UI is told of none of these looks
    assert!(
        !r.core_events()
            .iter()
            .any(|e| matches!(e, CoreEvent::Browse(_)))
    );
}

/// No share is looked at before the box has its address again, but not for ever.
#[test]
fn the_shares_wait_for_the_network_after_a_wake() {
    for comes in [true, false] {
        let system = System::default();
        system.no_network.store(true, Ordering::SeqCst);
        let mut r = Rig::new(Options {
            sleep: Some(system.config(&["/media/videos"])),
            ..Options::default()
        });
        r.ready();
        system.sleep(60);
        r.turn();
        r.event(Event::TvOn);
        let waits = |r: &Rig| {
            let s = r.shell.shares_back.as_ref();
            s.map(|s| (s.left.len(), s.next.is_some(), s.network_by.is_some()))
        };
        assert_eq!(waits(&r), Some((1, true, true)));
        if comes {
            for _ in 0..16 {
                r.wait(NETWORK_AGAIN);
            }
            assert_eq!(waits(&r), Some((1, true, true)), "8 s without an address");
            system.no_network.store(false, Ordering::SeqCst);
            r.wait(NETWORK_AGAIN);
        } else {
            for _ in 0..40 {
                r.wait(NETWORK_AGAIN);
            }
        }
        r.until("the share's look", |r| waits(r).is_none());
    }
}

/// An item played before its share is back is opened once it is: with what was asked of it
/// meanwhile, and not if it was stopped, another was played, or the TV went off. A share that
/// stays away is given to the player in the end.
#[test]
fn an_item_waits_for_its_share_after_a_wake() {
    if no_sqlite() {
        return;
    }
    let (s1, s2) = (SessionId(1), SessionId(2));
    for case in ["back", "stopped", "another", "tv off", "stays away"] {
        let scratch = Scratch::new(line!());
        let fs = Fs::with(&[("/media/videos/Films/a.mkv", 4_000_000_000)]);
        let system = System::default();
        let mut r = Rig::new(Options {
            library: Some(config_for_shell(&scratch, &fs)),
            sleep: Some(system.config(&["/media/none", "/media/videos"])),
            ..Options::default()
        });
        r.ready();
        r.until("the first scan", |r| {
            let told = r.library_told();
            told.iter()
                .any(|e| matches!(e, LibraryEvent::Scanned { .. }))
        });
        let item = r
            .row(1, tern_api::library::Row::RecentlyAdded)
            .expect("a row")[0]
            .id;
        system.no_network.store(true, Ordering::SeqCst);
        system.sleep(60);
        r.turn();
        r.event(Event::TvOn);
        r.play_item(s1, item);
        r.wait(Duration::from_secs(5));
        assert_eq!(r.shell.sessions.current_open(), None, "{case}: it waits");
        let waits = |r: &Rig| {
            let p = r.shell.looking_up.as_ref();
            p.map(|p| (p.found.is_some(), p.waiting.len()))
        };
        assert_eq!(waits(&r), Some((true, 1)), "{case}");
        // how far it is, asked again and again by the screen: answered, never kept or refused
        for _ in 0..40 {
            r.ask(PlaybackRequest::Progress { session: s1 });
        }
        r.turn();
        assert_eq!(waits(&r), Some((true, 1)), "{case}");
        let told = r.shell.told();
        let opening = told.iter().filter(|e| {
            matches!(e, PlaybackEvent::Progress { session, progress }
                if *session == s1 && progress.state == PlayState::Opening)
        });
        assert_eq!(opening.count(), 40, "{case}");
        let busy = |e: &PlaybackEvent| matches!(e, PlaybackEvent::Refused { .. });
        assert!(!told.iter().any(busy), "{case}");
        let refused = |r: &Rig, session| {
            r.library_told().contains(&LibraryEvent::Refused {
                request: LibraryRequest::Play { session, item },
                refusal: tern_api::library::LibraryError::Playback(Refusal::NotCurrent),
            })
        };
        match case {
            "back" => {
                system.no_network.store(false, Ordering::SeqCst);
                r.wait(NETWORK_AGAIN);
                r.until("playing", |r| r.shell.sessions.playing());
                assert_eq!(r.shell.sessions.current(), Some(s1));
                assert!(!refused(&r, s1));
            }
            "stopped" => {
                r.ask(PlaybackRequest::Stop { session: s1 });
                r.until("the refusal", |r| refused(r, s1));
            }
            "another" => {
                r.play_item(s2, item);
                r.until("the first's refusal", |r| refused(r, s1));
                system.no_network.store(false, Ordering::SeqCst);
                r.wait(NETWORK_AGAIN);
                r.until("playing", |r| r.shell.sessions.playing());
                assert_eq!(r.shell.sessions.current(), Some(s2));
            }
            "tv off" => {
                r.event(Event::TvStandby);
                r.until("the refusal", |r| refused(r, s1));
            }
            _ => {
                // (the player's own fake has the file: what counts is that it is asked)
                r.wait(PLAY_WAITS);
                r.until("opened all the same", |r| {
                    r.shell.sessions.current_open().is_some()
                });
            }
        }
        assert_eq!(waits(&r), None, "{case}");
        if matches!(case, "stopped" | "tv off") {
            system.no_network.store(false, Ordering::SeqCst);
            r.wait(PLAY_WAITS);
            assert_eq!(
                r.shell.sessions.current_open(),
                None,
                "{case}: never opened"
            );
        }
    }
}

/// An item still being looked up when it is stopped, or the TV goes off, never opens: both it
/// and what waited for it are refused.
#[test]
fn an_item_looked_up_is_given_up_by_a_stop_and_the_tv_s_standby() {
    if no_sqlite() {
        return;
    }
    for stop in [true, false] {
        let scratch = Scratch::new(line!());
        let fs = Fs::with(&[("/media/videos/Films/a.mkv", 4_000_000_000)]);
        let mut r = Rig::new(Options {
            library: Some(config_for_shell(&scratch, &fs)),
            ..Options::default()
        });
        r.ready();
        r.until("the first scan", |r| {
            let told = r.library_told();
            told.iter()
                .any(|e| matches!(e, LibraryEvent::Scanned { .. }))
        });
        let (session, item) = (SessionId(7), tern_api::library::ItemId(1));
        r.shell.items.clear();
        let now = r.shell.clock;
        let play = LibraryRequest::Play { session, item };
        r.shell.library_request(play.clone(), now);
        r.shell.playback(PlaybackRequest::Play { session }, now);
        assert!(r.shell.looking_up.is_some());
        if stop {
            r.shell.playback(PlaybackRequest::Stop { session }, now);
        } else {
            r.event(Event::TvStandby);
        }
        assert!(r.shell.looking_up.is_none(), "stop {stop}");
        r.until("both refused", |r| {
            r.library_told().contains(&LibraryEvent::Refused {
                request: play.clone(),
                refusal: tern_api::library::LibraryError::Playback(Refusal::NotCurrent),
            }) && r.heard(&PlaybackEvent::Refused {
                request: PlaybackRequest::Play { session },
                refusal: Refusal::NotCurrent,
            })
        });
        assert_eq!(r.shell.sessions.current_open(), None);
    }
}

/// The setting, off or switched off in time, and a file that goes on hold the box awake; so
/// does a connection over SSH.
#[test]
fn the_box_stays_awake_while_something_holds_it() {
    let system = System::default();
    let mut r = Rig::new(Options {
        sleep: Some(system.config(&[])),
        ..pausing()
    });
    r.ready();
    r.open(film("a.mkv"));
    r.until("the film", |r| r.shell.sessions.playing());
    r.event(Event::TvStandby);
    r.wait(Duration::from_secs(600));
    assert_eq!(system.asked(), 0, "a file paused is a file open");
    r.command(|session| PlaybackRequest::Stop { session });
    r.until("its end", |r| r.shell.sessions.current_open().is_none());
    system.ssh.store(true, Ordering::SeqCst);
    r.wait(Duration::from_secs(600));
    assert_eq!(system.asked(), 0, "an update may be on its way");
    r.switch(false);
    system.ssh.store(false, Ordering::SeqCst);
    for _ in 0..100 {
        r.wait(Duration::from_secs(5));
    }
    r.event(Event::TvStandby);
    r.wait(Duration::from_secs(600));
    assert_eq!(system.asked(), 0, "the setting is off");
    r.switch(true);
    r.event(Event::TvOn);
    r.event(Event::TvStandby);
    r.until("the setting saved", |r| {
        !r.shell.saver.as_ref().is_some_and(|s| s.busy())
    });
    r.wait(AFTER);
    assert_eq!(system.asked(), 1);
}

/// A check of the library's database holds the box awake until it is answered.
#[test]
fn a_check_of_the_store_holds_the_box_awake() {
    if no_sqlite() {
        return;
    }
    let scratch = Scratch::new(line!());
    let fs = Fs::with(&[]);
    let system = System::default();
    let mut r = Rig::new(Options {
        library: Some(config_for_shell(&scratch, &fs)),
        sleep: Some(system.config(&[])),
        ..Options::default()
    });
    r.ready();
    r.event(Event::TvStandby);
    // asked in the pass in which the box would sleep
    r.now += AFTER;
    let core = r.ui.core();
    core.ask(LibraryRequest::CheckStore.into());
    r.turn();
    assert!(system.asked() == 0 || !r.shell.checking);
    r.until("the answer", |r| {
        r.core_events().iter().any(|e| {
            matches!(
                e,
                CoreEvent::Library(LibraryEvent::StoreChecked {
                    health: StoreHealth::Sound
                })
            )
        })
    });
    assert!(!r.shell.checking);
    r.wait(Duration::from_secs(5));
    assert_eq!(system.asked(), 1);
}

/// A sleep the system refuses is tried once more, and no UI hears of it.
#[test]
fn a_refused_sleep_is_tried_once_more() {
    let system = System::default();
    system.refuses.store(true, Ordering::SeqCst);
    let mut r = Rig::new(Options {
        sleep: Some(system.config(&[])),
        ..Options::default()
    });
    r.ready();
    r.event(Event::TvStandby);
    r.wait(AFTER);
    assert_eq!(system.asked(), 1);
    r.wait(TRY_AGAIN);
    assert_eq!(system.asked(), 2);
    r.wait(TRY_AGAIN * 60);
    assert_eq!(system.asked(), 2);
    assert!(r.power_told().is_empty());
}

/// A UI that reads nothing isn't taken for hung because of the seconds before a sleep.
#[test]
fn the_ui_s_time_to_read_begins_anew_at_a_wake() {
    let system = System::default();
    let mut r = Rig::new(Options {
        sleep: Some(system.config(&[])),
        front: FrontConfig {
            hang_after: Duration::from_millis(1500),
            stop_within: tern_api::ui::STOP_WITHIN,
        },
        ..Options::default()
    });
    r.ready();
    r.ui.behave(Behave::Freeze);
    std::thread::sleep(Duration::from_millis(50));
    r.event(Event::TvOn);
    std::thread::sleep(Duration::from_millis(1600));
    system.sleep(60);
    r.turn();
    assert!(r.shell.ending.is_none(), "it slept");
    std::thread::sleep(Duration::from_millis(1600));
    r.turn();
    assert!(r.shell.ending.is_some(), "it hangs all the same");
    r.ui.behave(Behave::Read);
}

/// A box that can't sleep: the setting is there, off, and refuses a change.
#[test]
fn a_box_that_can_t_sleep_never_does() {
    let system = System::default();
    let mut r = Rig::new(Options {
        sleep: Some(system.config(&[])),
        no_suspend: true,
        ..Options::default()
    });
    r.ready();
    let told = r.ui.start().settings.get(SETTING).cloned().expect("it");
    assert_eq!(
        (told.value, told.lock),
        (Value::Switch(false), Lock::ReadOnly)
    );
    r.switch(true);
    assert!(r.core_events().iter().any(|e| matches!(
        e,
        CoreEvent::Settings(ApiSettingsEvent::Refused {
            refusal: SettingsRefused::ReadOnly,
            ..
        })
    )));
    r.event(Event::TvStandby);
    r.wait(Duration::from_secs(600));
    assert_eq!(system.asked(), 0);
}
