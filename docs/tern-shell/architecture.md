# tern-shell: architecture

Tern's own program (ADR-0008). This page is the contract between the agents that write it;
`media-dev` keeps it current, the main session settles changes to the shared parts.

## Workspace

A Cargo workspace in `packages/tern/tern-shell/` (exact path and build route:
[build.md](../workflows/build.md)). Crates, with their owners:

| Crate | Owner | Holds | C libraries |
|---|---|---|---|
| `tern-core` | shared, by module | plain data and pure logic, tested on the build machine | none |
| `tern-display` | `media-dev` | the DRM device, planes, modes, HDR properties, the one atomic-commit path | libdrm |
| `tern-media` | `media-dev` | demuxing, HEVC decoding, audio passthrough, the player and its clock | FFmpeg, alsa-lib |
| `tern-input` | `shell-dev` | USB keyboards (evdev) and the TV remote (kernel CEC on HDMI0) | none (ioctls) |
| `tern-ui` | `shell-dev` | the UI: screens, focus, drawing into a pixel buffer | none |
| `tern-shell` | binary; see below | start-up, wiring, the main loop | |

`tern-core` modules: `mode` (choosing a display mode for a frame rate), `hdr` (metadata
blobs), `sync` (frame scheduling against a clock trait), `iec61937` (framing checks, ELD
parsing), `status` (below) are `media-dev`'s; `key` and `event` (below) are `shell-dev`'s.
A crate may depend on `tern-core` and on nothing of the other owner's, except that the
binary depends on all.

The binary: `media-dev` writes `tern-shell --play <file>` (plays one file with no UI or
input, logs the status once a second, stops on SIGTERM), the way to test playback alone.
`shell-dev` writes the normal mode (the UI loop) on top of the same player.

## Contracts between the two halves

- **Player** (`tern-media`): `Player::new(display)`, then commands `open(path)`, `play`,
  `pause`, `seek(seconds, relative)`, `stop`; it never blocks the caller. It reports through
  a `PlayerStatus` value the caller can read at any time and through a channel of events
  (`Started`, `Ended`, `Failed(reason)`, `ModeChanged`).
- **`tern_core::status::PlayerStatus`**: state (idle, opening, playing, paused, ended,
  failed), position and duration; the video (codec, size, frame rate, bit depth, SDR, HDR10
  or HLG); the display as set (mode with exact refresh rate, HDR on or off, `max bpc`,
  colourspace, output format where the driver tells); the audio (codec, passthrough or not,
  rate and channels on the wire, Atmos flagged where the stream says so); counters (frames
  shown, dropped, repeated, late; audio underruns).
- **UI surface** (`tern-display`): `Display::ui_surface()` gives the UI a buffer to draw
  (ARGB8888, premultiplied alpha, with its size and stride) and `Display::submit_ui()` shows
  it on the UI plane with the next commit; `Display::ui_transfer()` says whether the output
  is SDR, PQ or HLG at that moment, so the UI draws its greys through the right curve (an
  sRGB UI on a PQ output glares; reference white 203 cd/m²).
- **Input** (`tern-input`): one stream of `tern_core::event::Event`: `Key { key, state }`
  with `tern_core::key::Key` (up, down, left, right, select, back, play, pause, play/pause,
  stop, fast forward, rewind, and what the remote sends beyond that) and state (pressed,
  repeated, released); from CEC also `TvStandby`, `TvOn`, `SourceSelected`, `SourceLost`.
  A pollable fd, so the main loop waits on input and player events together.

## Rules

- `unsafe` only in each crate's binding modules (the ones that wrap a C library or system
  calls, named as such in the crate's top comment), behind safe wrappers, each block with
  a `// SAFETY:` comment.
- Bounded queues between threads; nothing blocks the display or audio thread.
- Milestone 0 choices, open to change after the first tests on the Pi: video on the primary
  plane, the UI on an overlay plane above it; audio is the master clock, video corrects by
  dropping or repeating a frame; FFmpeg's `spdif` muxer packs the audio; the CEC device type
  is "recording", as the box claimed before, so the TV's key forwarding and the wake settings
  stay as tested (a "playback" type is a later experiment).
- Private values (share addresses) never appear in the source; test media comes from the
  three directories [build.md](../workflows/build.md) names.
