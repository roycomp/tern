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

Researched on 2026-12-29; the user chose the debrid service, **tested first**: `tools/tern/stream-probe.py` on the branch
`feature/streaming` is ready and has not run against it yet. Reading straight from Usenet is the fallback, tested only if
the debrid service fails the plan's limits. Nothing goes into Tern before the results are talked over. Local:
`docs/logs/2026-12-29-streaming-plan.md`, `docs/logs/2026-12-29-streaming-research.md`.

## Waiting on the user

- **Streaming:** the service's key in the gitignored `.work/streaming.conf`, their downloader paused, and their word to run.

- **The box was set up anew** on 2027-01-01 from a generic image of `d7f3a40` (a new card, a new host key,
  `pi.sh forget` done): its watched marks start empty; copies of the old card's state are in `.work/pi-backup-*`.
  It runs `4a00b4d` (generic) since 16:54, with the two path units; to try: a source added shows up by itself.
- **To try on the TV, new on 2027-01-01**: an episode's options (Left: smooth in 4K, the mark clear beside the row?);
  the clock bar's circles at Update library and as new titles come.
- **On `main`, not on the box:** nothing played after a long wake (journal, 2027-01-01): the local network kept out
  of the tunnel, a title waits for its share. Once installed: a play right after a whole night's sleep.
- **To try on the TV** (the box runs `51d58d3`, 2027-01-01; from the images before it: the weekly backup (its first made; a restore not tried on the box), the TV tag under the poster, the whole summary on a title opened, a collection as Movies' home, a film once on Movies, the library database's check in Settings (its repair not run on the box); not yet confirmed from before: the TV view's OK, posters without
  captions, the hero's shade, the popups' second): the shade above all: bands in a dark
  slope in SDR and HDR, the Details turn's and the row move's smoothness (GPU time not measured). Also a series marked
  watched and unwatched from Recently added; the scroll bars; the chapters' lines from the sofa; the bigger bubbles;
  Explore's hero (Request and its state), its slide from Popular and Top rated (smooth?), its logo clear of the switch; a
  collection's fade. The user has seen and likes: a series in one row, the wizard's one pane.
- **To try on the TV, new in `dfa7e20`** (on the box): the bubbles over a light picture (dark enough? the
  clock's most of all; smooth as a backdrop changes?).
- **To try on the TV, new in `7aee63c`:** Skip steps and Skip delay (Settings, Player): does 0.75 s
  feel right, does the bar agree with where a 4K film lands, and a held Left or Right; one film each with E-AC-3 and TrueHD
  sound, and a real `.m2ts` and `.vob`, since the audio-only formats left the list FFmpeg may open.
- **Suspend with CEC** (ADR-0024): worked on the box the first time it was tried (2026-12-31, 16 minutes, slept and woken by
  the TV's remote alone). The picture and a film's resume are good (the user). Still to see: a whole night; they will say (asked 2026-12-31).
- **File sharing** (ADR-0025): on the box, open to the SSH login only, the password set by the user (2026-12-31). Not seen yet:
  a login from a Windows or macOS computer.
- **WireGuard** is on and checked (2026-12-29), blocked traffic with the tunnel down too. It failed at one start, when
  the SD card gave wrong data (journal, the same day), and connected by itself at the next.
- Older: read every film's length; the share wait's 3 minutes and 10 seconds; MXF left out; fonts for
  Arabic, Chinese, Japanese, Korean, Thai and Indic subtitles.

## Before a push

`tools/tern/private-check.py` runs before every push from this clone (`install` puts it there; a new clone
needs it again; `git push --no-verify` goes past it). It stops a push that holds anything private: the values
of `build-options`, the terms in the gitignored `docs/private-terms.txt`, keys, addresses. Add a term there
when something private comes up.

## Reviews

Last reviewed: `ea897eb` (2026-12-31, with the commit after it: its fixes; the lesser points in considerations). The next is due
at 20 commits after it, or before a push.

## How the work is done

[CLAUDE.md](../CLAUDE.md) has the rules, [README.md](README.md#project-subagents) the agents and
[how much checking a change gets](README.md#how-much-checking-a-change-gets).
