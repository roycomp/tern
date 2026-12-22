# Handoff: where work stands (2026-12-22, v0.1)

Read [CLAUDE.md](../CLAUDE.md) first, then this, then [README.md](README.md). The journal
([journal.md](journal.md)) has each piece of work; [topics.md](topics.md) finds an entry by topic;
requests as the user worded them are in [requests.md](requests.md). Older handoffs: this file's history.

## The checkpoint

The tag `v0.1` (local until the user pushes it) marks the state to come back to: `git switch -c
from-v0.1 v0.1`, then `TERN_UI=home make image` (at the tag the default was still the text UI;
on `main` a plain `make image` builds Home). The box's image of 2026-12-22 is built from it.

## Tern today

- Boots into `tern-shell` with Home (`make image`'s default; `TERN_UI=text` for the text UI): library, playback, Explore, requests to Radarr and
  Sonarr, Settings, setup from a phone. An update goes through the gate (`tools/tern/pi.sh update`).
- WireGuard for the whole box ([how to](workflows/wireguard.md), [ADR-0020](decisions/0020-wireguard-for-the-whole-box.md)):
  on the box, off, no config given yet.
- Settings: what works is in Tern's own sections; the LibreELEC sections are inactive only, held by tests.

## Waiting on the user

- **A WireGuard config** on the box, when they can act on it. Then look, read-only: connected, internet
  through the tunnel, the clock, up again after a reboot.
- **Settings' page turn** `once` (off): are its pictures right, and may an audit image measure it?
- **The wizard's TV turn:** one pane that stays, only its content changing?
- Older: read every film's length; the share wait's 3 minutes and 10 seconds; MXF left out.

## Before a push

`tools/tern/private-check.py` runs before every push from this clone (`install` puts it there; a new clone
needs it again) and stops one that holds anything private: the values of `build-options`, the terms in the
gitignored `docs/private-terms.txt`, keys, addresses. Add a term there when something private comes up.

## Reviews

Last reviewed: c25aa66 (2026-12-22: 0 must, 4 should, 9 nits). Open from it, both small, in
[considerations.md](considerations.md): the nftables table emptied in place isn't noticed; a failed `wg
show` can keep "connected" for up to 3 minutes.

## How the work is done

[CLAUDE.md](../CLAUDE.md) has the rules, [README.md](README.md#project-subagents) the agents and
[how much checking a change gets](README.md#how-much-checking-a-change-gets).
