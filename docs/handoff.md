# Handoff: where work stands (2026-12-29)

Read [CLAUDE.md](../CLAUDE.md) first, then this, then [README.md](README.md). The journal
([journal.md](journal.md)) has each piece of work; [topics.md](topics.md) finds an entry by topic;
requests as the user worded them are in [requests.md](requests.md). Older handoffs: this file's history.

## The checkpoint

The tag `v0.1` (local until the user pushes it) marks the state to come back to: `git switch -c
from-v0.1 v0.1`, then `TERN_UI=home make image` (at the tag the default was still the text UI;
on `main` a plain `make image` builds Home). The box runs a later one, `f02bf92-home` (2026-12-29).

## Tern today

- Boots into `tern-shell` with Home (`make image`'s default; `TERN_UI=text` for the text UI): library, playback, Explore, requests to Radarr and
  Sonarr, Settings, setup from a phone. An update goes through the gate (`tools/tern/pi.sh update`).
- WireGuard for the whole box ([how to](workflows/wireguard.md), [ADR-0020](decisions/0020-wireguard-for-the-whole-box.md)):
  on the box, on and checked for leaks (2026-12-29).
- Settings: what works is in Tern's own sections; the LibreELEC sections are inactive only, held by tests.

## Next: streaming titles that aren't in the library

Researched on 2026-12-29, **not approved and not started**. The proposal: test a debrid service's cached files against
reading straight from Usenet, side by side, then build one of them as one seekable stream into the player, on a branch
`feature/streaming`. The plan, the research and the user's answers are local: `docs/logs/handoff-next.md` first.

## Waiting on the user

- **Streaming:** whether to run the side-by-side test, or what to change in the plan.

- **To try on the TV** (the box runs `f02bf92-home`, 2026-12-29): a series' own screen, Explore's logos, a series that waits in Continue;
  a series marked watched and unwatched from Recently added; the scroll bars; the chapters' lines from the sofa; the
  bigger bubbles; Explore's hero (Request and its state), its slide from Popular and Top rated (smooth?), its logo clear
  of the switch; a collection's fade. Then read, over SSH: "HEVC decoder opens with … of CMA free" level over the skips,
  no `linux,cma` dma-buf left when idle.
- **WireGuard** is on and checked (2026-12-29), blocked traffic with the tunnel down too. It failed at the start after the
  update of `74ac8a5`: the SD card gave wrong data (journal, the same day). Look again after the next restart.
- **The wizard's TV turn:** one pane that stays, only its content changing?
- Older: read every film's length; the share wait's 3 minutes and 10 seconds; MXF left out; fonts for
  Arabic, Chinese, Japanese, Korean, Thai and Indic subtitles.

## Before a push

`tools/tern/private-check.py` runs before every push from this clone (`install` puts it there; a new clone
needs it again; `git push --no-verify` goes past it). It stops a push that holds anything private: the values
of `build-options`, the terms in the gitignored `docs/private-terms.txt`, keys, addresses. Add a term there
when something private comes up.

## Reviews

Last reviewed: 4a72ba4 (2026-12-28: 0 must, 2 should, both settled). The next batch review is due.

## How the work is done

[CLAUDE.md](../CLAUDE.md) has the rules, [README.md](README.md#project-subagents) the agents and
[how much checking a change gets](README.md#how-much-checking-a-change-gets).
