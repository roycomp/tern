// SPDX-License-Identifier: MIT
// Copyright (C) 2026-present Tern (https://github.com/roycomp/tern)

//! Sleeping with the TV (docs/decisions/0024-suspend-with-the-tv.md): when the core suspends
//! the box to memory, and what it makes of a wake, as a state machine with no clock, process
//! or device of its own. The loop tells it the time, what the TV and the user do, and how long
//! the box has slept so far; it answers with what to do ([`Do`]).
//!
//! - **To sleep:** the TV went to standby and the setting `power.suspend_with_cec` is on: after
//!   [`AFTER`], unless the TV or a key comes first. What holds it back ([`Hold`]) is looked at
//!   every [`LOOK_AGAIN`] and said once; a weekly backup that is due is made first, waited for
//!   [`BACKUP_WITHIN`].
//! - **It doesn't sleep** (`systemctl` fails, or there is no sign of a sleep [`SLEEPS_WITHIN`]
//!   after it was asked): once more after [`TRY_AGAIN`], unless the TV or a key came since, then
//!   not until the TV's next standby.
//! - **A wake** is seen by either of two signs ([`Sleep::signs`]), whoever put the box to sleep:
//!   the clocks, and the kernel's count of suspends (clocks that showed none would leave the
//!   box deaf to the remote and put it to sleep again in use). The kernel gives no reason for
//!   it, and the message that woke the box isn't delivered. So the TV is asked whether it is
//!   on. On, or a key: the box stays awake. Off (it says so, or says
//!   nothing and no EDID is there) [`TV_ANSWERS_WITHIN`] after the wake: it sleeps again, but
//!   not after the [`WAKES`]th such wake within [`WAKES_WITHIN`], when it stays awake until the
//!   TV's next standby.
//!
//! Times are the loop's (CLOCK_MONOTONIC), which stand still in a sleep.

use std::path::{Path, PathBuf};
use std::time::Duration;

use tern_api::power::PowerRefusal;
use tern_core::event::Event;

macro_rules! log {
    ($($arg:tt)*) => { eprintln!("tern-shell: {}", format!($($arg)*)) };
}

/// How long after the TV's standby the box sleeps: the file's stop is taken and its audio
/// closed well before, and a TV switched off by mistake is back on by then.
pub(crate) const AFTER: Duration = Duration::from_secs(10);
/// How often what holds the sleep back is looked at.
pub(crate) const LOOK_AGAIN: Duration = Duration::from_secs(5);
/// How long after an SSH connection was last seen it still holds the sleep back: an update
/// from a computer makes several, one after the other.
pub(crate) const SSH_GONE: Duration = Duration::from_secs(60);
/// How long a weekly backup that is due is waited for.
pub(crate) const BACKUP_WITHIN: Duration = Duration::from_secs(15);
/// A sleep asked for has begun by then: logind lets those who hold it back finish first (5 s at
/// the most), then the kernel stops the devices.
pub(crate) const SLEEPS_WITHIN: Duration = Duration::from_secs(30);
/// The second try after one that failed.
pub(crate) const TRY_AGAIN: Duration = Duration::from_secs(60);
/// How often the loop looks at the clocks: always, and while a sleep it asked for may begin.
pub(crate) const LOOK_AT_THE_CLOCKS: Duration = Duration::from_secs(10);
const ASLEEP_SOON: Duration = Duration::from_millis(500);
/// The clocks are read one after the other: less than this between them is no sleep.
const NO_SLEEP: Duration = Duration::from_millis(500);
/// The kernel lets the program run again before it counts the suspend (`pm_suspend`): a count
/// that rises this soon after a wake the clocks showed is of the same sleep.
const COUNTED_WITHIN: Duration = Duration::from_secs(30);
/// When the TV is first asked after a wake (the box claims its address anew first), how often
/// after that, and how soon again when it couldn't be asked.
pub(crate) const ASK_AFTER: Duration = Duration::from_secs(2);
pub(crate) const ASK_EVERY: Duration = Duration::from_secs(10);
/// How long after a wake it is settled whether the TV is on: one coming on says "standby" at
/// first, or answers late.
pub(crate) const TV_ANSWERS_WITHIN: Duration = Duration::from_secs(60);
/// The wake with the TV off, of those within [`WAKES_WITHIN`], after which the box stays awake.
pub(crate) const WAKES: usize = 3;
pub(crate) const WAKES_WITHIN: Duration = Duration::from_secs(30 * 60);

/// Suspends the box (`power::suspend`: through logind, which `tern-cec-wake` holds back while
/// it writes the bootloader).
pub(crate) type SuspendFn = Box<dyn FnMut() -> Result<(), PowerRefusal> + Send>;

/// How the box sleeps, and what the loop looks at for it.
pub(crate) struct SleepConfig {
    pub(crate) suspend: SuspendFn,
    /// How long the box has slept since its start ([`tern_input::slept`]).
    pub(crate) slept: Box<dyn Fn() -> Duration + Send>,
    /// The kernel's count of suspends that worked; none: it can't be read.
    pub(crate) count: Box<dyn Fn() -> Option<u64> + Send>,
    /// The kernel's account of those that failed ([`Failures::read`]).
    pub(crate) failures: Box<dyn Fn() -> Failures + Send>,
    /// Whether somebody is connected over SSH ([`ssh_connected`]).
    pub(crate) ssh: Box<dyn Fn() -> bool + Send>,
    /// The media sources' folders: the library waits for them after a wake.
    pub(crate) shares: Box<dyn Fn() -> Vec<PathBuf> + Send>,
    /// Whether the box has its address on the local network: it loses it for some seconds
    /// after a wake, and no share is looked at before.
    pub(crate) network: Box<dyn Fn() -> bool + Send>,
}

impl SleepConfig {
    pub(crate) fn on_the_box(shares: Box<dyn Fn() -> Vec<PathBuf> + Send>) -> SleepConfig {
        SleepConfig {
            suspend: crate::power::suspend(),
            slept: Box::new(tern_input::slept),
            count: Box::new(|| number(Path::new(STATS), "success")),
            failures: Box::new(|| Failures::read(Path::new(STATS))),
            ssh: Box::new(|| ssh_connected(&["/proc/net/tcp", "/proc/net/tcp6"])),
            shares,
            network: Box::new(|| crate::setup::box_address().is_some()),
        }
    }
}

/// Whether the kernel can suspend the box to memory (`power` is `/sys/power`): "mem" among its
/// states, and "deep" what "mem" can mean (the other, "s2idle", only idles). What
/// `tern-cec-wake` goes by too.
pub(crate) fn can_suspend(power: &Path) -> bool {
    let has = |file: &str, word: &str| {
        std::fs::read_to_string(power.join(file)).is_ok_and(|t| {
            t.split_whitespace()
                .any(|w| w.trim_matches(['[', ']']) == word)
        })
    };
    has("state", "mem") && has("mem_sleep", "deep")
}

/// The kernel's counts of suspends (`suspend_stats` in `kernel/power/main.c`).
const STATS: &str = "/sys/power/suspend_stats";

fn stat(dir: &Path, name: &str) -> Option<String> {
    let text = std::fs::read_to_string(dir.join(name)).ok()?;
    Some(text.trim().to_string())
}

fn number(dir: &Path, name: &str) -> Option<u64> {
    stat(dir, name)?.parse().ok()
}

/// The suspends the kernel gave up: how many so far, and what it says of the last.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct Failures {
    /// None: the kernel's count can't be read.
    pub(crate) count: Option<u64>,
    pub(crate) device: String,
    pub(crate) errno: String,
    pub(crate) step: String,
}

impl Failures {
    fn read(dir: &Path) -> Failures {
        let text = |name| stat(dir, name).unwrap_or_default();
        Failures {
            count: number(dir, "fail"),
            device: text("last_failed_dev"),
            errno: text("last_failed_errno"),
            step: text("last_failed_step"),
        }
    }

    /// Why a sleep asked for when the count was `before` didn't come, for the journal.
    fn since(&self, before: Option<u64>) -> String {
        let (Some(now), Some(before)) = (self.count, before) else {
            return "the kernel's count of failed ones can't be read".into();
        };
        if now <= before {
            return "the kernel counts no failed one".into();
        }
        let or_none = |s: &str| if s.is_empty() { "none named" } else { s }.to_string();
        format!(
            "the kernel gave it up: device {}, error {}, step {}",
            or_none(&self.device),
            or_none(&self.errno),
            or_none(&self.step)
        )
    }
}

/// How long the box slept.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Length {
    Known(Duration),
    /// The kernel counted a suspend, and the clocks show none.
    NotKnown,
}

/// Whether one of the kernel's tables of TCP sockets has a connection to the box's SSH.
fn ssh_connected(tables: &[&str]) -> bool {
    tables
        .iter()
        .any(|t| std::fs::read_to_string(t).is_ok_and(|t| has_ssh_connection(&t)))
}

/// `/proc/net/tcp` or `tcp6`: a line's second field is the local address and port in hex, the
/// fourth the state, 01 for established (`TCP_ESTABLISHED`, `net/tcp_states.h`).
fn has_ssh_connection(table: &str) -> bool {
    table.lines().any(|line| {
        let mut fields = line.split_whitespace().skip(1);
        let port = fields.next().and_then(|a| a.rsplit(':').next());
        port == Some("0016") && fields.nth(1) == Some("01")
    })
}

/// What holds a sleep back.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Hold {
    /// A file is open, or being opened.
    File,
    /// The library's store is checked or repaired.
    Store,
    /// A backup is being restored.
    Restore,
    /// A backup a UI asked for is being made.
    Backup,
    /// The phone's setup page is open.
    Setup,
    /// Settings aren't on the card yet.
    Settings,
    /// The box goes down or starts again, or the program ends.
    Ending,
    /// Somebody is connected over SSH: an update may be on its way.
    Ssh,
}

impl Hold {
    fn text(self) -> &'static str {
        match self {
            Hold::File => "a file is open",
            Hold::Store => "the library's store is checked or repaired",
            Hold::Restore => "a backup is being restored",
            Hold::Backup => "a backup that was asked for is being made",
            Hold::Setup => "the phone's setup page is open",
            Hold::Settings => "the settings aren't saved yet",
            Hold::Ending => "the box or the program is ending",
            Hold::Ssh => "somebody is connected over SSH",
        }
    }
}

/// What the loop does now.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Do {
    /// A weekly backup is made if one is due; then [`Sleep::backed_up`].
    BackUp,
    /// The box is suspended; then [`Sleep::answered`].
    Suspend,
    /// It didn't sleep, though the system took it: what the kernel says of it is read, for
    /// [`Sleep::not_slept`].
    NotSlept,
    /// The TV is asked whether it is on; then [`Sleep::asked`].
    AskTv,
    /// The box stays awake after a wake: the network, the shares and the library are looked at
    /// again, as at a start.
    StartAgain,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum State {
    Awake,
    /// The TV went off: the box sleeps at `at`, once nothing holds it back.
    TvOff {
        at: Duration,
    },
    /// The weekly backup is waited for.
    BackingUp {
        until: Duration,
    },
    /// Asked to sleep at `at`; `again`: the second try.
    Asked {
        at: Duration,
        again: bool,
    },
    /// The second try comes.
    Again {
        at: Duration,
    },
    /// Awake since `since`, the TV not known to be on.
    Woken {
        since: Duration,
        /// When to ask the TV next.
        ask: Duration,
        /// It said standby.
        standby: bool,
        /// Its EDID is there.
        there: bool,
    },
}

pub(crate) struct Sleep {
    state: State,
    /// How long the box had slept at the last look, and the suspends the kernel had counted.
    slept: Option<Duration>,
    count: Option<u64>,
    /// Until when a rise of the count belongs to the wake the clocks showed already.
    counted_late: Option<Duration>,
    /// The suspends that had failed when the last one was asked for.
    failed: Option<u64>,
    /// What held this sleep back so far, each said once.
    said: Vec<Hold>,
    ssh_until: Option<Duration>,
    /// The wakes with the TV off, on a clock that runs on through a sleep.
    wakes: Vec<Duration>,
    /// A wake after which nothing was looked at again yet ([`Do::StartAgain`]).
    owed: bool,
}

impl Sleep {
    pub(crate) fn new() -> Sleep {
        Sleep {
            state: State::Awake,
            slept: None,
            count: None,
            counted_late: None,
            failed: None,
            said: Vec::new(),
            ssh_until: None,
            wakes: Vec::new(),
            owed: false,
        }
    }

    /// How long the box has slept so far, and how many suspends the kernel counts (none: it
    /// can't be read, which is no sign), at the start of every pass: `Some` with the length of a
    /// sleep that has just ended, once for both signs.
    pub(crate) fn signs(
        &mut self,
        now: Duration,
        slept: Duration,
        count: Option<u64>,
    ) -> Option<Length> {
        let before = self.slept.replace(slept);
        let length = before
            .and_then(|b| slept.checked_sub(b))
            .filter(|s| *s > NO_SLEEP);
        let counted = matches!((self.count, count), (Some(b), Some(c)) if c > b);
        self.count = count.or(self.count);
        let length = match length {
            Some(length) => {
                self.counted_late = (!counted).then_some(now + COUNTED_WITHIN);
                Length::Known(length)
            }
            None if !counted => return None,
            None if self.counted_late.take().is_some_and(|t| now < t) => return None,
            None => Length::NotKnown,
        };
        self.owed = true;
        self.said.clear();
        self.state = State::Woken {
            since: now,
            ask: now + ASK_AFTER,
            standby: false,
            there: false,
        };
        Some(length)
    }

    /// What the TV or the user did; `on` is the setting.
    pub(crate) fn event(&mut self, event: &Event, now: Duration, on: bool) {
        // (the TV's power key goes with its standby; once the box was to sleep it is the user's)
        let any_key = matches!(
            self.state,
            State::Woken { .. } | State::Asked { .. } | State::Again { .. }
        );
        match event {
            Event::TvStandby => match &mut self.state {
                State::Woken { standby, .. } => *standby = true,
                State::Awake if on => {
                    log!(
                        "sleep: the TV is off: the box sleeps in {} s",
                        AFTER.as_secs()
                    );
                    self.said.clear();
                    self.state = State::TvOff { at: now + AFTER };
                }
                _ => {}
            },
            Event::TvOn | Event::SourceSelected => self.stay("the TV is on"),
            Event::Key { state, .. } if state.is_down() => {
                if any_key || event.is_user_activity() {
                    self.stay("a key");
                }
            }
            Event::Key { .. } | Event::SourceLost => {}
        }
    }

    /// The display found the TV's EDID, or none.
    pub(crate) fn sink(&mut self, found: bool) {
        if let State::Woken { there, .. } = &mut self.state {
            *there = found;
        }
    }

    fn stay(&mut self, why: &str) {
        self.wakes.clear();
        if self.state != State::Awake {
            log!("sleep: {why}: the box stays awake");
            self.state = State::Awake;
        }
    }

    /// The backup [`Do::BackUp`] asked for is made, or none was due.
    pub(crate) fn backed_up(&mut self, now: Duration) {
        if let State::BackingUp { until } = &mut self.state {
            *until = now;
        }
    }

    /// What the system said to [`Do::Suspend`], and the suspends that had `failed` before.
    pub(crate) fn answered(
        &mut self,
        answer: Result<(), PowerRefusal>,
        failed: Option<u64>,
        now: Duration,
    ) {
        self.failed = failed;
        if let (State::Asked { again, .. }, Err(refusal)) = (self.state, answer) {
            self.no_sleep(&format!("the system refused: {refusal:?}"), again, now);
        }
    }

    /// What the kernel says of the sleep that didn't come ([`Do::NotSlept`]).
    pub(crate) fn not_slept(&mut self, failures: &Failures, now: Duration) {
        if let State::Asked { again, .. } = self.state {
            let why = format!(
                "the box didn't sleep within {} s ({})",
                SLEEPS_WITHIN.as_secs(),
                failures.since(self.failed)
            );
            self.no_sleep(&why, again, now);
        }
    }

    fn no_sleep(&mut self, why: &str, again: bool, now: Duration) {
        if again {
            log!("sleep: {why}, twice: left until the TV's next standby");
            self.state = State::Awake;
        } else {
            log!("sleep: {why}: once more in {} s", TRY_AGAIN.as_secs());
            self.state = State::Again {
                at: now + TRY_AGAIN,
            };
        }
    }

    /// Whether the TV could be asked ([`Do::AskTv`]).
    pub(crate) fn asked(&mut self, sent: bool, now: Duration) {
        if let State::Woken { ask, .. } = &mut self.state {
            *ask = now + if sent { ASK_EVERY } else { ASK_AFTER };
        }
    }

    /// Whether something holds the sleep back at `now`, said the first time.
    fn held(&mut self, now: Duration, holds: &mut dyn FnMut() -> Option<Hold>) -> bool {
        let mut hold = holds();
        match hold {
            Some(Hold::Ssh) => self.ssh_until = Some(now + SSH_GONE),
            None if self.ssh_until.is_some_and(|t| now < t) => hold = Some(Hold::Ssh),
            _ => {}
        }
        if let Some(hold) = hold
            && !self.said.contains(&hold)
        {
            log!("sleep: held back: {}", hold.text());
            self.said.push(hold);
        }
        hold.is_some()
    }

    /// What to do at `now`, asked until there is nothing; `on` is the setting, `holds` says
    /// what holds a sleep back now.
    pub(crate) fn tick(
        &mut self,
        now: Duration,
        on: bool,
        holds: &mut dyn FnMut() -> Option<Hold>,
    ) -> Option<Do> {
        if !on && self.state != State::Awake {
            self.stay("it doesn't sleep with the TV (the setting)");
        }
        match self.state {
            State::Awake => std::mem::take(&mut self.owed).then_some(Do::StartAgain),
            State::TvOff { at } if now >= at => {
                if self.held(now, holds) {
                    self.state = State::TvOff {
                        at: now + LOOK_AGAIN,
                    };
                    return None;
                }
                self.state = State::BackingUp {
                    until: now + BACKUP_WITHIN,
                };
                Some(Do::BackUp)
            }
            State::BackingUp { until } if now >= until => self.suspend(
                now,
                false,
                holds,
                State::TvOff {
                    at: now + LOOK_AGAIN,
                },
            ),
            State::Again { at } if now >= at => self.suspend(
                now,
                true,
                holds,
                State::Again {
                    at: now + LOOK_AGAIN,
                },
            ),
            State::Asked { at, .. } if now >= at + SLEEPS_WITHIN => Some(Do::NotSlept),
            State::Woken {
                since,
                standby,
                there,
                ..
            } if now >= since + TV_ANSWERS_WITHIN => {
                self.settle(now, standby, there);
                self.tick(now, on, holds)
            }
            State::Woken { ask, .. } if now >= ask => {
                self.asked(true, now);
                Some(Do::AskTv)
            }
            _ => None,
        }
    }

    /// Suspends the box unless something holds it back meanwhile: then `held` follows.
    fn suspend(
        &mut self,
        now: Duration,
        again: bool,
        holds: &mut dyn FnMut() -> Option<Hold>,
        held: State,
    ) -> Option<Do> {
        if self.held(now, holds) {
            self.state = held;
            return None;
        }
        self.state = State::Asked { at: now, again };
        Some(Do::Suspend)
    }

    /// The TV had its time to answer after a wake: off, the box sleeps again.
    fn settle(&mut self, now: Duration, standby: bool, there: bool) {
        if !standby && there {
            return self.stay("the TV doesn't say whether it is on, but it is there");
        }
        // (the loop's clock stood still between these wakes; where the clocks don't show a
        // sleep they seem closer than they were, and the box stays awake sooner)
        let at = now + self.slept.unwrap_or_default();
        self.wakes.retain(|w| at < *w + WAKES_WITHIN);
        self.wakes.push(at);
        if self.wakes.len() >= WAKES {
            log!(
                "sleep: woken {WAKES} times within {} min with the TV off: the box stays awake \
                 until the TV's next standby",
                WAKES_WITHIN.as_secs() / 60
            );
            self.wakes.clear();
            self.state = State::Awake;
        } else {
            log!("sleep: woken with the TV off: the box sleeps again");
            self.state = State::TvOff { at: now };
        }
    }

    /// When the loop looks again at the latest.
    pub(crate) fn next(&self, now: Duration) -> Duration {
        let clocks = now + LOOK_AT_THE_CLOCKS;
        match self.state {
            State::Awake if self.owed => now,
            State::Awake => clocks,
            State::TvOff { at } | State::Again { at } => at.min(clocks),
            State::BackingUp { until } => until.min(clocks),
            State::Asked { .. } => now + ASLEEP_SOON,
            State::Woken { since, ask, .. } => ask.min(since + TV_ANSWERS_WITHIN).min(clocks),
        }
    }
}

#[cfg(test)]
mod tests;
