// SPDX-License-Identifier: MIT
// Copyright (C) 2026-present Tern (https://github.com/roycomp/tern)

//! Asking the system for a reboot or a power-off, on a UI's request only
//! (`tern_api::power`; the main loop's side is `Shell::power_request`), and for the sleep with
//! the TV ([`suspend`]; `sleep` says when). On the box it is systemd's own tool, `systemctl
//! --no-block reboot`, `poweroff` or `suspend`, run by its absolute path with no shell: the core
//! has no D-Bus client (no logind connection yet, no crate for one), and `systemctl` asks logind
//! itself when it runs, else systemd. `--no-block` returns once the job is queued, so the loop
//! waits for the queueing only, [`ANSWER_WITHIN`] at the most. Tests give the loop a fake.

use std::path::Path;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use tern_api::power::{PowerRefusal, PowerRequest};

use crate::sleep::SuspendFn;

/// systemd's tool on LibreELEC (its `systemd` package installs it there, and links
/// `/usr/sbin/reboot` and `poweroff` to it).
pub(crate) const SYSTEMCTL: &str = "/usr/bin/systemctl";

/// How long the loop waits for `systemctl` to say whether systemd took the request: it is
/// queued in well under a second; past this the tool is stopped and the request refused.
pub(crate) const ANSWER_WITHIN: Duration = Duration::from_secs(5);

/// `systemctl`'s verb for a sleep.
const SUSPEND: &str = "suspend";

/// How often the wait looks at the tool.
const POLL: Duration = Duration::from_millis(10);

/// Asks the system for a reboot or a power-off: `Ok` once it has taken it.
pub(crate) type PowerFn = Box<dyn FnMut(PowerRequest) -> Result<(), PowerRefusal> + Send>;

/// `systemctl`'s verb for `r`.
pub(crate) fn verb(r: PowerRequest) -> &'static str {
    match r {
        PowerRequest::Reboot => "reboot",
        PowerRequest::ShutDown => "poweroff",
    }
}

/// The box's way: [`SYSTEMCTL`].
pub(crate) fn systemctl() -> PowerFn {
    Box::new(|r| run(Path::new(SYSTEMCTL), verb(r), ANSWER_WITHIN))
}

/// The box suspended to memory: [`SYSTEMCTL`] again, never `/sys/power/state`. systemd runs
/// what goes with a sleep, and refuses one while `tern-cec-wake` writes the bootloader.
pub(crate) fn suspend() -> SuspendFn {
    Box::new(|| run(Path::new(SYSTEMCTL), SUSPEND, ANSWER_WITHIN))
}

/// Runs `program --no-block <verb>` and waits up to `within` for its exit: `Ok` when it
/// succeeds, `Failed` with its status when it doesn't (none: killed, or stopped here after
/// `within`), `Unavailable` when it can't start. Its own words go to the journal (its
/// standard error is the program's).
fn run(program: &Path, verb: &str, within: Duration) -> Result<(), PowerRefusal> {
    let mut child = Command::new(program)
        .arg("--no-block")
        .arg(verb)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .spawn()
        .map_err(|e| PowerRefusal::Unavailable {
            errno: e.raw_os_error(),
        })?;
    let end = Instant::now() + within;
    loop {
        match child.try_wait() {
            Ok(Some(status)) if status.success() => return Ok(()),
            Ok(Some(status)) => {
                return Err(PowerRefusal::Failed {
                    status: status.code(),
                });
            }
            Ok(None) if Instant::now() < end => std::thread::sleep(POLL),
            Ok(None) | Err(_) => {
                // no answer in time: stopped and reaped, so no zombie is left
                let _ = child.kill();
                let _ = child.wait();
                return Err(PowerRefusal::Failed { status: None });
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The waiting and the answers, with harmless stand-ins for `systemctl` (never systemctl
    /// itself on the build machine): `true` and `false` ignore the arguments.
    #[test]
    fn the_tool_s_exit_is_the_answer() {
        let within = Duration::from_secs(5);
        for (program, answer) in [
            ("/usr/bin/true", Ok(())),
            (
                "/usr/bin/false",
                Err(PowerRefusal::Failed { status: Some(1) }),
            ),
            (
                "/nonexistent/systemctl",
                Err(PowerRefusal::Unavailable {
                    errno: Some(libc::ENOENT),
                }),
            ),
        ] {
            if program.starts_with("/usr") && !Path::new(program).exists() {
                continue;
            }
            assert_eq!(
                run(Path::new(program), verb(PowerRequest::Reboot), within),
                answer,
                "{program}"
            );
        }
    }

    #[test]
    fn the_verbs_are_systemctl_s() {
        assert_eq!(verb(PowerRequest::Reboot), "reboot");
        assert_eq!(verb(PowerRequest::ShutDown), "poweroff");
        assert_eq!(SUSPEND, "suspend");
        assert_eq!(SYSTEMCTL, "/usr/bin/systemctl");
    }
}
