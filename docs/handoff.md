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

- **An OpenSubtitles.com key** (`TERN_OPENSUBTITLES_KEY` in `build-options`, Settings or the phone page):
  the first real search. What it has to settle: [considerations.md](considerations.md), "Subtitles found
  online".
- **An image on the new LibreELEC.** The update gate refuses it, as the kernel differs (6.18.66 to 6.18.68):
  only the user can pass it, by `pi.sh update --force` at a terminal. Best with someone beside the box.
- **A WireGuard config** on the box, when they can act on it. Then look, read-only: connected, internet
  through the tunnel, the clock, up again after a reboot. Its fixes of 2026-12-22 (1b3725d) aren't in v0.1.
- **Settings' page turn** `once` (off): the user approved its pictures and measuring it (2026-12-22),
  once the image of `bdc2235` is installed and works: then an audit image, one reboot; switch it on
  if every frame, both ways, takes 13 ms or less.
- **The wizard's TV turn:** one pane that stays, only its content changing?
- Older: read every film's length; the share wait's 3 minutes and 10 seconds; MXF left out; fonts for
  Arabic, Chinese, Japanese, Korean, Thai and Indic subtitles.

## Before a push

`tools/tern/private-check.py` runs before every push from this clone (`install` puts it there; a new clone
needs it again; `git push --no-verify` goes past it). It stops a push that holds anything private: the values
of `build-options`, the terms in the gitignored `docs/private-terms.txt`, keys, addresses. Add a term there
when something private comes up.

## Reviews

Last reviewed: 73e0e1f (2026-12-22: 0 must, 10 should, 13 nits; all ten settled).

## How the work is done

[CLAUDE.md](../CLAUDE.md) has the rules, [README.md](README.md#project-subagents) the agents and
[how much checking a change gets](README.md#how-much-checking-a-change-gets).
