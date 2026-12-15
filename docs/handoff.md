# Handoff: where work stands (2026-12-14)

Read this first in a fresh session, then [README.md](README.md). This file covers what is in
progress and what comes next. The history is in [journal.md](journal.md), what the user asked
for is in [requests.md](requests.md), and the decisions are in [decisions/](decisions/).
Update or replace this file at the end of every session.

## In progress when the agents stopped (2026-12-15, evening)

Two agents hit the account's weekly limit for Opus mid-task;
their work is **uncommitted in the tree, compiles (`cargo check`), and is unfinished and
untested**. Resume each by message rather than starting again, or finish it by hand:

- `shell-dev` (core): the settings `ui.glass_blur` (switch, On) and `ui.debug_overlay`
  (switch, Off); the library fetcher's pace and progress lines (on the Pi it matched only
  a handful of titles in five minutes and logged nothing); the recogniser's leading
  numbers ("1. Title"). It had reached "the host tests".
- `ui-dev` (Home): posters and stills as plain square images without glass; the blur
  switch really skipping the blur; the debug overlay (`ui/home/src/overlay.rs`,
  `stats.rs`, `system.rs`; `ground.rs` is the background's blur kept between frames); the
  frame cost (12 to 20 ms of GPU a frame at rest on the Pi with a backdrop behind Home).
  It had reached "the overlay module".
- Briefs: `docs/requests.md`, "Posters without glass; a blur toggle; a debug overlay".
- On the Pi: `128cf05-home` (artwork; slow frames; slow matching). The Pi's journal of
  its start: `docs/logs/2026-12-15-pi-128cf05-home-journal-start.log`.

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

- Installed: image `bf63e09-probe` (the GPU probe, ADR-0012), after `89d4d8c-spike`, on
  top of `0f2b09c-spike` (journal, "The spike on the Pi"): the seek fixes, the new idle
  signals and the GPU spike. Labels up to `2ec81e2` name commits of
  the working repository Tern grew in; the table in the journal's "A repository of its own"
  maps each to this repository's. Later labels are this repository's own commits. Updates go
  on with `tools/tern/pi.sh update`; never flash, never write on the box otherwise.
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

## Just done: the faults of the first test of `fc63503`

The user tested image `fc63503` on 2026-12-14 (journal, "The first test of `fc63503`"): a
held seek key hung the player, TrueHD dropped at every skip, and the sound was still late
after a resume. Causes and fixes: seeks fold, teardown is bounded, a decoder left behind
restarts the program, FFmpeg's decode queue is patched (`patches/libreelec/0004-…`), out
of frame memory is handled, and the idle signal for TrueHD is a setting with pause bursts
by default. Before it, the same day: the playback fixes from the first session, the
keep-alive at Always, the TV's standby and a change of input stopping playback.

Not yet confirmed by the user on the Pi: the TV's stops (standby, another input, the TV's
own apps), the stutter and the start's dropped frame, whether a dropout ever happens in
plain play. What their TV sends is in the saved journal of that test
(`docs/logs/2026-12-14-pi-fc63503-test-journal.log`, local), not yet read for it.

## Next, in order

0. Home v1 (`ui/home`, journal 2026-12-15) builds into an image with `TERN_UI=home`; it has
   not run on the Pi (the user unplugged the HDMI; install when they say it is back). Font
   and icon set proposed to the user (Inter, Phosphor): their choice is awaited. The
   library's decision record is next, with TMDB beside MDBList to be verified.

1. From the probe's run (ADR-0012, "Measured on the Pi: the probe, phase 2b"): find why
   nearly every UI frame is counted late (`Target::Next`'s accounting or the probe's
   pacing), and where the 20 ms of a UI frame that takes a new 4K picture goes; run the
   probe once with the TV on (a 4K HDR mode). Beside it: the UI's design
   (`docs/ui/design.md`; detail page, player overlay and Settings not described yet), the
   library's decision record, and a front end that ends and hands over to the text UI.
   TrueHD's late sound after a resume is parked by the user (considerations.md).
2. The probe image `bf63e09-probe` is on the Pi (it plays about 20 s of a file at each
   boot, sound included, before `tern-shell`); the spike image before it: it plays as a text image does and boots
   47 s slower; the next text image replaces it.
   Still to try by the user: a TrueHD resume with each idle signal (it applies from the
   next file); the TV's standby and a change of input with a file playing; one resume
   in an E-AC-3 file.
3. Beside it (no GPU needed, all in the core): the library: scanning the shares
   read-only, a database on the box, names matched to metadata (the keys in the private
   build options), artwork cached on the box, resume points and watched marks, search; and
   the API a UI reads it through.
4. The UI's design document (`docs/ui/design.md`) with the user: the look, the screens, the
   navigation, the motion.
5. The real UI, a screen at a time, each measured on the Pi: Home, the library's grids, a
   title's page, the player's overlay, settings, search.
6. What the box needs without LibreELEC's settings add-on, each with its rows in settings:
   network set-up, Bluetooth, time zone, updates, a first-boot set-up, sleep (off until
   the user asks).
7. Before anyone else flashes an image: no personal options or build paths in it, the
   metadata services' terms, a LibreELEC sync.

Small playback work waiting, for `media-dev` when the player is next touched: the
position published when the clock changes and a stall told (a seek bar at 60 Hz), packets
discarded to a key frame when a software decoder falls far behind, the output format
logged during playback, the player thread woken only for work (considerations.md).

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
