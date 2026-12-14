# Handoff: where work stands (2026-12-14)

Read this first in a fresh session, then [README.md](README.md). This file covers what is in
progress and what comes next. The history is in [journal.md](journal.md), what the user asked
for is in [requests.md](requests.md), and the decisions are in [decisions/](decisions/).
Update or replace this file at the end of every session.

## Tern today

- A media-centre OS for the Raspberry Pi 5: LibreELEC at a pinned commit
  ([ADR-0009](decisions/0009-libreelec-as-a-pinned-base.md)) with no Kodi, and Tern's own
  program `tern-shell`, in Rust ([ADR-0008](decisions/0008-tern-shell-no-kodi.md)). This
  repository holds only Tern's files, on `main`; `make image` builds the image
  ([workflows/build.md](workflows/build.md)). MIT, with seven files under the GPL,
  version 2 ([README](../README.md#licence)).
- Milestone 0, the playback test, plays on the Pi (2026-12-12): hardware HEVC at an exact
  23.976 Hz, HDR10, E-AC-3 and TrueHD Atmos passed through, the remote over CEC, shares
  mounted read-only. Since then: decoded audio, software video, subtitles, settings detected
  from the TV and the sound system, and a core and a UI apart
  ([ADR-0011](decisions/0011-core-and-ui-apart.md): steps 1 to 10 done, the layering test
  without exceptions).
- Committed up to `9b0d682a99`, "tern-shell: skip keys always skip and show a thin bar".

## On the Pi

- Installed: image `2ec81e2` (journal, "Image `2ec81e2` on the Pi"). Image labels name the
  commits of the working repository Tern grew in; the table in the journal's "A repository
  of its own" maps each to this repository's. Updates go on with `tools/tern/pi.sh update`;
  never flash, never write on the box otherwise.
- Confirmed by the user on hardware, in their test session on `a5e1344` (2026-12-13;
  journal, "The user's first test session on the restructured images"): decoded audio,
  software H.264, the seek fix, playback sessions and the typed status; 4K HDR at 24p with
  TrueHD Atmos, 1080p SDR at 1080p24 with E-AC-3 5.1, and multichannel PCM 5.1 played.
- Found there: a stutter after a resume (likely the sync correction, which has no
  hysteresis), sound late after a resume (no keep-alive), and skip keys taken by the
  overlay. The skip keys are fixed and committed (journal, "Skip keys skip"), not yet in an
  image; the other two are the work in progress below.
- Not tried there yet: subtitles, the settings screen, DTS, AV1 and VP9, interlaced video,
  50 and 60 Hz content, track switching, and the front end's own thread (`2ec81e2`) with
  anything playing.
- An image built with the developer's own `.libreelec/options` is personal (it may name
  shares and preferences): never share it.

## In progress, not in this repository yet

The user paused the work on 2026-12-13 (requests, "Pause after the running agents finish");
the move to this repository came next. Nothing is running. Two pieces of work exist only as
patches in the local `docs/logs/`, on top of `9b0d682a99`, in this order:

1. **The sync fixes and the audio keep-alive** (`media-dev`):
   `docs/logs/2026-12-13-sync-and-keepalive-{1..4}-*.patch` (hysteresis in the sync
   correction, the start's drop, the idle fill, the keep-alive); log
   `docs/logs/2026-12-13-sync-and-keepalive.md`. Reviewed once
   (`docs/logs/2026-12-13-review-sync-and-keepalive.md`), its seven should-fixes applied.
2. **The keep-alive setting and the standby release** (`shell-dev`):
   `docs/logs/2026-12-13-keepalive-setting-{1,2}-*.patch`; log
   `docs/logs/2026-12-13-keepalive-setting.md`. Not reviewed yet; they touch `tern-core` and
   `tern-media` too, which the brief allowed.

All six apply in order to this repository's working tree as left on 2026-12-14 (`git apply`,
checked), and passed 684 tests where they were written. After applying them:
- the two files they create, `core/tern-core/src/sync/replay.rs` and
  `core/tern-media/src/outbox.rs`, carry `SPDX-License-Identifier: GPL-2.0-or-later` from
  before the move: make it `MIT`;
- drop the "ADR-0007" mentions (a decision not in this repository) that were left so the
  patches apply: `docs/tern-shell/architecture.md` (the TV's policies),
  `core/tern-host/src/session.rs` (`TvPolicy`) and `sources/ui/README.md` (the TV bullet),
  plus the one the second patch adds there; the box follows the TV and never turns it on,
  which those places already say. The test message "ADR-0007: standby pauses" in
  `core/tern-host/src/session/tests.rs` can go with them;
- write the journal entry for the playback fixes and its topics row.

## Next, in order

1. The second review (`tern-reviewer`) of all six patches as applied here, and the fixes it
   asks for.
2. The commits (each patch its own, or as the review suggests), then the full suite
   (`tools/tern/cargo.sh fmt --check`, `clippy`, `test --locked`).
3. `make image`, then `image-inspector`.
4. Install the update on the Pi if it is idle (`tools/tern/pi.sh update`), then
   `pi-inspector` with the Pi checklists of the two logs above.
5. The user's listening test: a resume after a pause (no stutter, the sound on time), the
   skip keys, the keep-alive setting.
6. Then ADR-0011's step 11: `TERN_UI` in `tern-shell`'s `package.mk` (which front end the
   binary names), and the GPU prerequisites (GPU buffers with fences, flip times, the video
   tap, Mesa in the image) as a decision of their own.

## Open questions

- ADR-0011's six points open for the user (the meaning of "tied off", the text UI in a
  GPU-UI image, Kodi's and LibreELEC's settings rows, one process or two, where the split
  sits, the keyboard's letter keys): [ADR-0011](decisions/0011-core-and-ui-apart.md), "Open
  for the user", each with the default the work proceeds on.
- Everything else still open, with what to measure on the Pi before the GPU UI:
  [considerations.md](considerations.md).

## Working rules

In [CLAUDE.md](../CLAUDE.md): the Pi is read-only except installing an update with
`tools/tern/pi.sh update`; never push; Tern never writes to a network share; no secrets or
private details in the repository (they go in the gitignored `docs/private.md`); delegate to
subagents, with full logs in `docs/logs/`; keep the knowledge base current. The team and its
models: [README.md](README.md#project-subagents).
