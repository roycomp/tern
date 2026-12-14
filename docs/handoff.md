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

## On the Pi

- Installed: image `6e29104` (journal, "Image `6e29104` on the Pi"), with the playback
  fixes. Labels up to `2ec81e2` name commits of the working repository Tern grew in; the
  table in the journal's "A repository of its own" maps each to this repository's. Later
  labels are this repository's own commits. Updates go on with
  `tools/tern/pi.sh update`; never flash, never write on the box otherwise.
- Confirmed by the user on hardware, in their test session on `a5e1344` (2026-12-13;
  journal, "The user's first test session on the restructured images"): decoded audio,
  software H.264, the seek fix, playback sessions and the typed status; 4K HDR at 24p with
  TrueHD Atmos, 1080p SDR at 1080p24 with E-AC-3 5.1, and multichannel PCM 5.1 played.
- Found there: a stutter after a resume (likely the sync correction, which has no
  hysteresis), sound late after a resume (no keep-alive), and skip keys taken by the
  overlay. All three are fixed (journal, "Skip keys skip" and "Playback fixes from the first test
  session") and in the image on the Pi, not yet tried by the user.
- Not tried there yet: subtitles, the settings screen, DTS, AV1 and VP9, interlaced video,
  50 and 60 Hz content, track switching, and the front end's own thread (`2ec81e2`) with
  anything playing.
- An image built with the developer's own `.libreelec/options` is personal (it may name
  shares and preferences): never share it.

## Just done: the playback fixes from the first test session

Committed on 2026-12-14 (journal, "Playback fixes from the first test session"): hysteresis
in the frame decision and clocks placed on the vblank grid (the stutter after a resume), the
audio's start on the grid (the drop at each start), the HDMI audio kept alive through pauses
and seeks, the setting "Keep audio device alive" (Always by default, the user's choice) and
the release at the TV's standby. Reviewed three times; fmt, clippy and 692 tests pass. It is
in the image on the Pi (`6e29104`), where nothing has played yet.

Then, the same day, at the user's word: the keep-alive's default is Always, and the TV's
standby and a change of input stop playback (journal, "Keep-alive defaults to Always" and
"The TV's standby and another input stop playback"). What the user's TV sends for another
input and for its own apps is unknown until read on the Pi (considerations.md).

## Next, in order

1. An image with the two changes of the day (`make image`, `image-inspector`), installed
   on the Pi if it is idle, then `pi-inspector`.
2. The user's test on it: a resume after a pause (no stutter, the sound on time), the skip
   keys, the keep-alive setting (Always); the TV's standby and a change of input, each
   with a file playing (to another HDMI input, to the TV's own apps, and back within 3 s).
   Before any reboot or update (the box's journal is lost at one), `pi-inspector` reads
   the journal lines listed in `docs/logs/2026-12-14-pi-6e29104.md` and the Pi checklist of
   `docs/logs/2026-12-14-tv-standby-and-input-stop.md` (local); watching the bus while the
   user switches inputs (`cec-ctl -M`, read-only) settles what their TV sends.
3. Then ADR-0011's step 11: `TERN_UI` in `tern-shell`'s `package.mk` (which front end the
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
