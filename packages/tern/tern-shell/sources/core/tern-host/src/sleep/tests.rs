// SPDX-License-Identifier: MIT
// Copyright (C) 2026-present Tern (https://github.com/roycomp/tern)

//! The rules of docs/decisions/0024-suspend-with-the-tv.md on a clock of the test's own.

use super::*;
use tern_core::key::{Key, KeyState};

const REFUSED: Result<(), PowerRefusal> = Err(PowerRefusal::Failed { status: Some(1) });

fn secs(s: u64) -> Duration {
    Duration::from_secs(s)
}

/// The box as the loop drives it: what it was told to do, with the second it was.
struct TheBox {
    sleep: Sleep,
    now: Duration,
    slept: Duration,
    on: bool,
    hold: Option<Hold>,
    /// How long a backup takes.
    backup: Duration,
    backed_up: Option<Duration>,
    /// What the system says to a sleep, and whether the box then sleeps, and how long.
    answer: Result<(), PowerRefusal>,
    sleeps: Option<Duration>,
    /// Whether the clocks show it, and whether the kernel counts it.
    shown: bool,
    counted: bool,
    /// The kernel's count; none: unreadable.
    count: Option<u64>,
    did: Vec<(u64, Do)>,
    /// The sleeps seen, by their length.
    woke: Vec<Length>,
}

impl TheBox {
    fn new() -> TheBox {
        TheBox {
            sleep: Sleep::new(),
            now: secs(1000),
            slept: secs(7),
            on: true,
            hold: None,
            backup: Duration::ZERO,
            backed_up: None,
            answer: Ok(()),
            sleeps: None,
            shown: true,
            counted: true,
            count: Some(3),
            did: Vec::new(),
            woke: Vec::new(),
        }
        .started()
    }

    fn started(mut self) -> TheBox {
        // the first look is no wake, however long and often the box slept before
        let first = self.sleep.signs(self.now, self.slept, self.count);
        assert_eq!(first, None);
        self
    }

    /// One pass of the loop.
    fn pass(&mut self) {
        let woke = self.sleep.signs(self.now, self.slept, self.count);
        self.woke.extend(woke);
        if self.backed_up.is_some_and(|t| self.now >= t) {
            self.backed_up = None;
            self.sleep.backed_up(self.now);
        }
        let hold = self.hold;
        while let Some(what) = self.sleep.tick(self.now, self.on, &mut || hold) {
            self.did.push((self.now.as_secs() - 1000, what));
            match what {
                Do::BackUp => self.backed_up = Some(self.now + self.backup),
                Do::Suspend => {
                    self.sleep.answered(self.answer, Some(0), self.now);
                    if let Some(length) = self.sleeps {
                        if self.shown {
                            self.slept += length;
                        }
                        if self.counted {
                            self.count = self.count.map(|n| n + 1);
                        }
                    }
                }
                Do::NotSlept => self.sleep.not_slept(&Failures::default(), self.now),
                Do::AskTv => self.sleep.asked(true, self.now),
                Do::StartAgain => {}
            }
        }
    }

    /// The loop runs for `s` seconds of its clock: it wakes when it asked to, and for a backup.
    fn run(&mut self, s: u64) {
        let end = self.now + secs(s);
        loop {
            self.pass();
            let mut next = self
                .sleep
                .next(self.now)
                .max(self.now + Duration::from_millis(1));
            if let Some(t) = self.backed_up {
                next = next.min(t);
            }
            if next > end {
                break;
            }
            self.now = next;
        }
        self.now = end;
        self.pass();
    }

    fn event(&mut self, e: Event) {
        self.sleep.event(&e, self.now, self.on);
    }

    /// What it did since the last call, without its questions to the TV.
    fn did(&mut self) -> Vec<(u64, Do)> {
        let mut did = std::mem::take(&mut self.did);
        did.retain(|(_, d)| *d != Do::AskTv);
        did
    }

    fn suspends(&mut self) -> Vec<u64> {
        let did = self.did();
        let only = did.iter().filter(|(_, d)| *d == Do::Suspend);
        only.map(|(t, _)| *t).collect()
    }
}

fn press(key: Key) -> Event {
    Event::key(key, KeyState::Pressed)
}

#[test]
fn the_box_sleeps_ten_seconds_after_the_tv_s_standby() {
    let mut b = TheBox::new();
    b.sleeps = Some(secs(3600));
    b.run(60);
    assert_eq!(b.did(), [], "nothing without the TV's standby");
    b.event(Event::TvStandby);
    b.run(9);
    assert_eq!(b.did(), []);
    // a second standby changes nothing
    b.event(Event::TvStandby);
    b.run(1);
    assert_eq!(b.did(), [(70, Do::BackUp), (70, Do::Suspend)]);
    b.run(1);
    assert_eq!(b.woke, [Length::Known(secs(3600))], "once");

    // the loop looks at the clocks often while a sleep may begin, and now and then always
    let mut b = TheBox::new();
    assert_eq!(b.sleep.next(b.now), b.now + LOOK_AT_THE_CLOCKS);
    b.event(Event::TvStandby);
    b.run(12);
    assert_eq!(b.suspends(), [10]);
    assert_eq!(b.sleep.next(b.now), b.now + ASLEEP_SOON);
}

#[test]
fn the_tv_or_a_key_calls_it_off() {
    for e in [
        Event::TvOn,
        Event::SourceSelected,
        press(Key::Up),
        Event::key(Key::Select, KeyState::Repeated),
    ] {
        let mut b = TheBox::new();
        b.event(Event::TvStandby);
        b.run(8);
        b.event(e);
        b.run(300);
        assert_eq!(b.did(), [], "{e:?}");
        // the next standby counts again
        b.event(Event::TvStandby);
        b.run(10);
        assert_eq!(b.suspends(), [318]);
    }
    // what comes with the TV's switching off doesn't
    let mut b = TheBox::new();
    b.event(Event::TvStandby);
    b.event(press(Key::Power));
    b.event(Event::key(Key::Select, KeyState::Released));
    b.event(Event::SourceLost);
    b.run(10);
    assert_eq!(b.suspends(), [10]);
}

#[test]
fn the_setting_off_or_switched_off_meanwhile() {
    let mut b = TheBox::new();
    b.on = false;
    b.event(Event::TvStandby);
    b.run(100);
    assert_eq!(b.did(), []);
    // switched on with the TV off already: from its next standby on
    b.on = true;
    b.run(100);
    assert_eq!(b.did(), []);
    b.event(Event::TvStandby);
    b.run(5);
    b.on = false;
    b.run(1);
    b.on = true;
    b.run(100);
    assert_eq!(b.did(), []);
}

#[test]
fn what_holds_it_back_is_looked_at_again_every_few_seconds() {
    for hold in [
        Hold::File,
        Hold::Store,
        Hold::Restore,
        Hold::Backup,
        Hold::Setup,
        Hold::Settings,
        Hold::Ending,
    ] {
        let mut b = TheBox::new();
        b.hold = Some(hold);
        b.event(Event::TvStandby);
        b.run(600);
        assert_eq!(b.did(), [], "{hold:?}");
        assert_eq!(b.sleep.said, [hold], "said once");
        b.hold = None;
        b.run(5);
        assert_eq!(b.suspends(), [605], "{hold:?}");
    }
}

/// An update is copied, checked and moved over several connections.
#[test]
fn an_ssh_connection_holds_it_back_a_minute_longer() {
    let mut b = TheBox::new();
    b.hold = Some(Hold::Ssh);
    b.event(Event::TvStandby);
    b.run(100);
    b.hold = None;
    b.run(30);
    b.hold = Some(Hold::Ssh);
    b.run(5);
    b.hold = None;
    b.run(59);
    assert_eq!(b.did(), []);
    assert_eq!(b.sleep.said, [Hold::Ssh]);
    b.run(6);
    assert_eq!(b.suspends(), [195]);
}

#[test]
fn a_backup_that_is_due_is_waited_for_a_while() {
    let mut b = TheBox::new();
    b.backup = secs(4);
    b.event(Event::TvStandby);
    b.run(20);
    assert_eq!(b.did(), [(10, Do::BackUp), (14, Do::Suspend)]);

    let mut b = TheBox::new();
    b.backup = secs(120);
    b.event(Event::TvStandby);
    b.run(30);
    assert_eq!(b.did(), [(10, Do::BackUp), (25, Do::Suspend)]);

    // what came up while it was made holds the sleep back, and the TV calls it off
    let mut b = TheBox::new();
    b.backup = secs(4);
    b.event(Event::TvStandby);
    b.run(12);
    b.hold = Some(Hold::Setup);
    b.run(60);
    assert_eq!(b.did(), [(10, Do::BackUp)]);
    b.event(Event::TvOn);
    b.hold = None;
    b.run(60);
    assert_eq!(b.did(), []);
}

#[test]
fn a_sleep_that_fails_is_tried_once_more() {
    let mut b = TheBox::new();
    b.answer = REFUSED;
    b.event(Event::TvStandby);
    b.run(1000);
    assert_eq!(b.suspends(), [10, 70]);
    b.event(Event::TvStandby);
    b.run(10);
    assert_eq!(b.suspends(), [1010], "the TV's next standby");
    // the second try waits for what holds it back, and the TV or a key calls it off
    b.run(30);
    b.hold = Some(Hold::Ssh);
    b.run(100);
    assert_eq!(b.suspends(), []);
    b.event(press(Key::Up));
    b.hold = None;
    b.run(1000);
    assert_eq!(b.suspends(), []);
}

#[test]
fn a_sleep_that_never_comes_is_tried_once_more() {
    let mut b = TheBox::new();
    b.event(Event::TvStandby);
    b.run(1000);
    // taken by the system both times, no sleep in 30 s
    assert_eq!(b.suspends(), [10, 100]);
    // no second try once the TV is on
    b.event(Event::TvStandby);
    b.run(20);
    b.event(Event::TvOn);
    b.run(1000);
    assert_eq!(b.suspends(), [1010]);
}

/// The TV or any key since the first try calls the second off, the power key too: the TV's own
/// went with its standby.
#[test]
fn no_second_try_once_the_tv_or_a_key_came() {
    for e in [
        Event::TvOn,
        Event::SourceSelected,
        press(Key::Up),
        press(Key::Power),
    ] {
        // while the first may still come, and while the second is waited for
        for after in [15, 60] {
            for answer in [Ok(()), REFUSED] {
                let mut b = TheBox::new();
                b.answer = answer;
                b.event(Event::TvStandby);
                b.run(after);
                assert_eq!(b.suspends(), [10]);
                b.event(e);
                b.run(1000);
                assert_eq!(b.suspends(), [], "{e:?} {after} s after, {answer:?}");
            }
        }
    }
}

/// Either sign alone is a wake, both together are one, and only with neither is the box taken
/// not to have slept.
#[test]
fn the_clocks_or_the_kernel_s_count_show_a_sleep() {
    let known = Length::Known(secs(3600));
    for (shown, counted, readable, woke) in [
        (true, true, true, Some(known)),
        (true, false, true, Some(known)),
        (true, true, false, Some(known)),
        (false, true, true, Some(Length::NotKnown)),
        (false, false, true, None),
        (false, true, false, None),
    ] {
        let case = (shown, counted, readable);
        let mut b = TheBox::new();
        b.sleeps = Some(secs(3600));
        (b.shown, b.counted) = (shown, counted);
        b.count = b.count.filter(|_| readable);
        b.event(Event::TvStandby);
        b.run(15);
        assert_eq!(b.woke, Vec::from_iter(woke), "{case:?}");
        assert_eq!(b.suspends(), [10]);
        // no word from the TV, its EDID there
        b.sleep.sink(true);
        b.sleeps = None;
        b.run(1000);
        let tried_again: &[u64] = if woke.is_some() { &[] } else { &[100] };
        assert_eq!(b.suspends(), tried_again, "{case:?}");
        assert_eq!(b.woke.len(), usize::from(woke.is_some()), "{case:?}");
    }
}

#[test]
fn a_count_that_rises_after_the_clocks_showed_the_sleep_is_the_same_sleep() {
    let mut b = TheBox::new();
    b.slept += secs(60);
    b.pass();
    b.event(Event::TvOn);
    b.run(3);
    b.count = Some(4);
    b.run(3);
    assert_eq!(b.woke, [Length::Known(secs(60))]);
    // the next rise is another, however soon
    b.count = Some(5);
    b.run(1);
    assert_eq!(b.woke.len(), 2);
    // and one long after a wake the kernel never counted
    let mut b = TheBox::new();
    b.slept += secs(60);
    b.pass();
    b.event(Event::TvOn);
    b.run(31);
    b.count = Some(4);
    b.run(1);
    assert_eq!(b.woke, [Length::Known(secs(60)), Length::NotKnown]);
}

#[test]
fn a_count_that_can_t_be_read_is_no_sign() {
    let mut b = TheBox::new();
    for count in [None, Some(3), None, None, Some(3)] {
        b.count = count;
        b.run(1);
        assert_eq!(b.woke, [], "{count:?}");
    }
    // it rose while it couldn't be read
    b.count = None;
    b.run(1);
    b.count = Some(4);
    b.run(1);
    assert_eq!(b.woke, [Length::NotKnown]);
    // never read before: what it was then isn't known
    let mut b = TheBox::new();
    b.sleep = Sleep::new();
    b.count = None;
    b.run(1);
    b.count = Some(9);
    b.run(1);
    assert_eq!(b.woke, []);
}

#[test]
fn what_the_kernel_says_of_a_sleep_that_failed() {
    let dir = std::env::temp_dir().join(format!("tern-host-stats-{}", std::process::id()));
    std::fs::create_dir_all(&dir).expect("a folder");
    let put = |name: &str, text: &str| std::fs::write(dir.join(name), text).expect("written");
    assert_eq!(Failures::read(&dir), Failures::default());
    assert_eq!(number(&dir, "success"), None);
    put("success", "2\n");
    put("fail", "1\n");
    put("last_failed_dev", "mmc0:0001\n");
    put("last_failed_errno", "-110\n");
    put("last_failed_step", "suspend\n");
    assert_eq!(number(&dir, "success"), Some(2));
    let read = Failures::read(&dir);
    assert_eq!(
        read.since(Some(0)),
        "the kernel gave it up: device mmc0:0001, error -110, step suspend"
    );
    assert_eq!(read.since(Some(1)), "the kernel counts no failed one");
    assert_eq!(
        read.since(None),
        "the kernel's count of failed ones can't be read"
    );
    // given up before any device was asked (a task that didn't stop)
    put("last_failed_dev", "\n");
    put("last_failed_errno", "-16\n");
    put("last_failed_step", "freeze\n");
    assert_eq!(
        Failures::read(&dir).since(Some(0)),
        "the kernel gave it up: device none named, error -16, step freeze"
    );
    put("success", "many\n");
    assert_eq!(number(&dir, "success"), None);
    std::fs::remove_dir_all(&dir).expect("removed");
}

/// The box asleep for `asleep`, just woken.
fn woken(asleep: u64) -> TheBox {
    let mut b = TheBox::new();
    b.sleeps = Some(secs(asleep));
    b.event(Event::TvStandby);
    b.run(10);
    assert_eq!(b.suspends(), [10]);
    assert_eq!(b.woke, [Length::Known(secs(asleep))]);
    b
}

#[test]
fn a_wake_with_the_tv_on_stays() {
    for e in [
        Event::TvOn,
        Event::SourceSelected,
        press(Key::Up),
        press(Key::Power),
    ] {
        let mut b = woken(3600);
        b.run(4);
        assert_eq!(b.did, [(12, Do::AskTv)], "asked once the address is back");
        b.did.clear();
        // (a TV coming on may say standby first)
        b.event(Event::TvStandby);
        b.run(1);
        b.event(e);
        b.run(600);
        assert_eq!(b.did, [(15, Do::StartAgain)], "{e:?}: once, then nothing");
        b.did.clear();
        b.event(Event::TvStandby);
        b.run(10);
        assert_eq!(b.suspends(), [625]);
    }
}

#[test]
fn a_wake_with_the_tv_off_sleeps_again_after_a_minute() {
    // it says standby (its EDID there all the same), or nothing answers and no EDID is there
    for says in [true, false] {
        let mut b = woken(3600);
        b.sleep.sink(says);
        if says {
            b.event(Event::TvStandby);
        }
        b.run(59);
        assert_eq!(b.did(), []);
        let asked = [12, 22, 32, 42, 52, 62];
        b.run(1);
        assert_eq!(b.did(), [(70, Do::BackUp), (70, Do::Suspend)], "{says}");
        let mut b = woken(3600);
        b.run(59);
        let when: Vec<u64> = b.did.iter().map(|(t, _)| *t).collect();
        assert_eq!(when, asked);
    }
    // it says nothing, but its EDID is there: the box stays
    let mut b = woken(3600);
    b.sleep.sink(true);
    b.run(600);
    assert_eq!(b.did(), [(70, Do::StartAgain)]);
    // what holds a sleep back holds this one back too
    let mut b = woken(3600);
    b.hold = Some(Hold::Ssh);
    b.run(600);
    assert_eq!(b.did(), []);
}

#[test]
fn a_tv_that_couldn_t_be_asked_is_asked_again_soon() {
    let mut b = woken(3600);
    b.now += ASK_AFTER;
    let mut none = || None;
    assert_eq!(b.sleep.tick(b.now, true, &mut none), Some(Do::AskTv));
    b.sleep.asked(false, b.now);
    assert_eq!(b.sleep.next(b.now), b.now + ASK_AFTER);
    b.sleep.asked(true, b.now);
    assert_eq!(b.sleep.next(b.now), b.now + ASK_EVERY);
}

#[test]
fn the_third_wake_with_the_tv_off_within_half_an_hour_stays() {
    // each sleep 5 minutes: woken at once again by whatever pulses
    let mut b = woken(300);
    b.run(200);
    let did = b.did();
    let what: Vec<Do> = did.iter().map(|(_, d)| *d).collect();
    let twice = [Do::BackUp, Do::Suspend, Do::BackUp, Do::Suspend];
    assert_eq!(what, [&twice[..], &[Do::StartAgain]].concat());
    assert_eq!((did[1].0, did[3].0), (70, 130), "a minute after each wake");
    assert_eq!(b.woke.len(), 3);
    b.run(10_000);
    assert_eq!(b.did(), []);
    // until the TV's next standby, and the count begins anew
    b.event(Event::TvStandby);
    b.run(80);
    assert_eq!(b.suspends(), [10_220, 10_280]);

    // far apart they are no trouble, though the loop's clock stood still between them
    let mut b = woken(16 * 60);
    b.run(600);
    let did = b.did();
    assert!(did.len() >= 2 * 9, "{did:?}");
    assert!(did.iter().all(|(_, d)| *d != Do::StartAgain));

    // the TV on in between: counted anew
    let mut b = woken(300);
    b.run(70);
    assert_eq!(b.suspends(), [70]);
    b.event(Event::TvOn);
    b.event(Event::TvStandby);
    b.run(1000);
    assert_eq!(b.suspends().len(), 3, "its own, and after two wakes");
}

/// Put to sleep by hand: what a wake needs is done all the same.
#[test]
fn a_sleep_of_somebody_else_s_is_a_sleep_too() {
    for on in [true, false] {
        let mut b = TheBox::new();
        b.on = on;
        b.run(50);
        b.slept += secs(30);
        b.pass();
        assert_eq!(b.woke, [Length::Known(secs(30))]);
        b.event(Event::TvOn);
        b.run(100);
        assert_eq!(b.did(), [(50, Do::StartAgain)]);
    }
    // with the setting off it isn't put to sleep again
    let mut b = TheBox::new();
    b.on = false;
    b.slept += secs(30);
    b.run(600);
    assert_eq!(b.did, [(0, Do::StartAgain)]);
    // the clocks read a moment apart are no sleep
    let mut b = TheBox::new();
    b.slept += Duration::from_millis(3);
    b.pass();
    assert_eq!(b.woke, []);
}

const TCP: &str = "\
  sl  local_address rem_address   st tx_queue rx_queue tr tm->when retrnsmt   uid  timeout inode
   0: 00000000:0016 00000000:0000 0A 00000000:00000000 00:00000000 00000000     0        0 1001 1
   1: 0A0200C0:9C40 0B0200C0:0016 01 00000000:00000000 00:00000000 00000000     0        0 1002 1
   2: 0A0200C0:0016 0B0200C0:D431 06 00000000:00000000 00:00000000 00000000     0        0 0 3
";

#[test]
fn a_connection_to_the_box_s_ssh_is_seen_in_the_kernel_s_tables() {
    // listening, one from the box to another's port 22, one closing: none
    assert!(!has_ssh_connection(TCP));
    assert!(!has_ssh_connection(""));
    assert!(!has_ssh_connection("a line of something else\n1:\n"));
    let open =
        "   3: 0A0200C0:0016 0B0200C0:D431 01 00000000:00000000 02:000A7214 00000000 0 0 1 4\n";
    assert!(has_ssh_connection(&format!("{TCP}{open}")));
    let six = "   0: 0000000000000000FFFF00000A0200C0:0016 0000000000000000FFFF00000B0200C0:D431 \
               01 00000000:00000000 02:000A7214 00000000     0        0 1005 4 0 20 4 1 10 -1\n";
    assert!(has_ssh_connection(six));
    assert!(!ssh_connected(&["/nonexistent/tcp"]));
}

#[test]
fn whether_the_kernel_can_suspend_to_memory() {
    let dir = std::env::temp_dir().join(format!("tern-host-sleep-{}", std::process::id()));
    std::fs::create_dir_all(&dir).expect("a folder");
    let can = |state: &str, mem_sleep: Option<&str>| {
        std::fs::write(dir.join("state"), state).expect("written");
        let file = dir.join("mem_sleep");
        match mem_sleep {
            Some(t) => std::fs::write(file, t).expect("written"),
            None => drop(std::fs::remove_file(file)),
        }
        can_suspend(&dir)
    };
    assert!(can("mem\n", Some("[deep]\n")));
    assert!(can("freeze mem disk\n", Some("s2idle [deep]\n")));
    assert!(!can("freeze mem\n", Some("[s2idle]\n")));
    assert!(!can("mem\n", None));
    assert!(!can("freeze\n", Some("[deep]\n")));
    std::fs::remove_dir_all(&dir).expect("removed");
    assert!(!can_suspend(&dir));
}
