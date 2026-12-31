// SPDX-License-Identifier: MIT
// Copyright (C) 2026-present Tern (https://github.com/roycomp/tern)

//! The box's power: a UI asks the core to reboot the box or shut it down
//! ([`PowerRequest`]), and the core answers once ([`PowerEvent`]). The core does either only
//! on a UI's request, never by a policy of its own or as a side effect of anything else.
//!
//! # What the core does
//!
//! - **The file first:** a current file is stopped as a UI's `Stop` stops it (its session
//!   ends [`crate::playback::End::Stopped`] once the player has taken the stop), and no file
//!   opens from then on (`Open` refused [`crate::playback::Refusal::NoPlayer`]). If the stop
//!   isn't taken within a few seconds, the core asks all the same.
//! - **Then the system:** the core asks systemd for the reboot or the power-off. The answer
//!   is [`PowerEvent::Accepted`] once systemd has taken it: the box goes down, and the
//!   program gets its stop signal as at any shutdown (the settings waiting to be saved are
//!   written then, the current session long ended). Or [`PowerEvent::Refused`] with why
//!   ([`PowerRefusal`]); nothing more happens then, and the UI may ask again.
//! - **One at a time:** once one is asked, every later one is refused
//!   [`PowerRefusal::Busy`] until it is refused (after an `Accepted`, for good).
//!
//! # Sleep
//!
//! The box also sleeps (suspend to memory) with the TV, by the core's own policy and the
//! setting `power.suspend_with_cec` ([`crate::settings`]): some seconds after
//! [`crate::tv::TvEvent::Standby`], unless something holds it back (a file, an update being
//! copied, the phone's setup page). A UI asks for nothing and is told nothing beforehand: the
//! program stands still and goes on where it was. After the wake the core sends
//! [`crate::plane::PlaneEvent::Redraw`]: the wall clock has gone on, and with it perhaps the
//! day; [`crate::tv::TvEvent::On`] comes once the TV says it is on. The core's clock
//! ([`crate::ui::Core::now`]) stood still.

/// What a UI asks of the box's power.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum PowerRequest {
    /// Starts the box again.
    Reboot,
    /// Turns the box off (the Pi's power button, or its power cut and back, starts it again).
    ShutDown,
}

/// The core's answer to a [`PowerRequest`]: exactly one for each.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum PowerEvent {
    /// systemd has taken it: the box is going down.
    Accepted { request: PowerRequest },
    /// It won't happen, and why; the box stays as it is.
    Refused {
        request: PowerRequest,
        refusal: PowerRefusal,
    },
}

impl PowerEvent {
    /// The request it answers.
    pub fn request(&self) -> PowerRequest {
        match self {
            PowerEvent::Accepted { request } | PowerEvent::Refused { request, .. } => *request,
        }
    }
}

/// Why a [`PowerRequest`] is refused.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum PowerRefusal {
    /// The core never saw the request: [`crate::ui::REQUESTS`] of the UI's requests were
    /// waiting already, and the link refused it. Ask again. The same in every area
    /// ([`crate::playback::Refusal::Backlog`]).
    Backlog,
    /// A reboot or a shutdown is asked already (its answer still to come), or was accepted.
    Busy,
    /// The core can't ask the system: no way to is set up (a test's core), or systemd's tool
    /// couldn't be started (`errno`, the system's error number, when there is one).
    Unavailable { errno: Option<i32> },
    /// systemd was asked and didn't take it: its tool's exit status, or none when it gave no
    /// answer in time (it was stopped then).
    Failed { status: Option<i32> },
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_answer_names_its_request() {
        for request in [PowerRequest::Reboot, PowerRequest::ShutDown] {
            assert_eq!(PowerEvent::Accepted { request }.request(), request);
            let refused = PowerEvent::Refused {
                request,
                refusal: PowerRefusal::Busy,
            };
            assert_eq!(refused.request(), request);
        }
    }
}
