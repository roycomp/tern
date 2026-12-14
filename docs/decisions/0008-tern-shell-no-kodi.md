# ADR-0008: Tern's own program instead of Kodi

- **Status:** accepted, 2026-12-12.
- **The user's decisions:** no Kodi in Tern; LibreELEC as the only foundation and
  everything above it written from scratch; Kodi's source as guidance only, with no
  non-essential Kodi concept inherited; milestone 0's scope.
- **Claude's choices within them, for the user to reverse:** Rust (the user asked to consider
  the language); one process; the source in this repository; the kernel's CEC API instead of
  libcec; LibreELEC's own Kodi package files left in the tree, unbuilt (put to the user as a
  question, since "completely removed" could also mean deleting them).
- **Replaces** the decisions that built Tern on Kodi (its Kodi source, settings, skin, TMDb
  and ratings), which are not part of this repository. Two parts of them still apply, kept
  where Tern needs them: Tern's identity (name, hostname `tern`, splash, the update guard;
  `docs/workflows/build.md`) and the bootloader's CEC wake settings (`tern-sleep`).

## Context

The user decided to remove Kodi from Tern completely and to write what replaces it from
scratch on LibreELEC. The studies of 2026-12-11 (journal) list what Kodi does and how hard
each part is on the Pi 5; this ADR sets how Tern takes that on.

## Decision

### One program: `tern-shell`

- One process owns the display (DRM master), input, CEC and audio, as Kodi did. It is the
  image's default target (`tern-shell.service`).
- Source in this repo, in `packages/tern/tern-shell/` (a Cargo workspace), built by
  LibreELEC's build system. No separate repository.
- The image has no Kodi: `MEDIACENTER="no"`, and none of Tern's Kodi pieces (skin, settings
  overlay, LibreELEC-settings patches, desktop Kodi tools) is kept. LibreELEC's own Kodi
  package files stayed in its tree at first, untouched and unbuilt; ADR-0009 replaces that:
  LibreELEC's tree is not in Tern's repository at all.

### Language: Rust

- **Why Rust over C or C++:** the program is threads passing buffers (demux, decode, audio,
  display, input), where C and C++ leave data races and lifetime mistakes to testing on the
  device; Rust's compiler rejects them. That matters more here than usual, because the code
  is written by agents and checked by one person: the compiler is a reviewer that never
  tires. Speed is the same. LibreELEC already carries a Rust toolchain (`packages/rust/`).
- **The cost:** every library Tern needs has a C API (FFmpeg, libdrm, ALSA, the kernel's CEC
  and input interfaces), so there is a layer of `unsafe` bindings. Rule: `unsafe` only in
  small binding modules with safe wrappers, each block with a comment on why it is sound.
- **Not Rust:** shaders (GLSL), build glue (`package.mk`, shell), and nothing else.
- Dependencies are kept few: a crate is added only when writing the thing would be worse.

### What Tern uses underneath

- FFmpeg as LibreELEC builds it for the Pi (the V4L2 request HEVC decoder, DRM PRIME
  frames): demuxing, decoding, and at first its IEC 61937 packer for passthrough.
- KMS through libdrm's atomic API: one plane for video (the decoder's buffers, no copy), one
  for the UI; `HDR_OUTPUT_METADATA`, `Colorspace` and `max bpc` for HDR; mode setting for the
  refresh rate.
- ALSA for HDMI audio. The kernel's CEC API directly (no libcec). evdev for keyboards.
- Mesa (GLES) comes back only when the real UI is built.

### Kodi as a reference only

Kodi's source (and LibreELEC's Kodi patches) may be read to learn how a problem was solved:
which properties, which order, which quirks. What is taken is the knowledge, written anew in
Tern's own structure; no code is copied or translated line by line, and no Kodi concept
(windows, skins, add-ons, info labels, its settings model) is carried over unless Tern needs
it for its own reasons. Licence: Tern's own source is MIT (since 2026-12-14; the few files
adapted from LibreELEC keep its GPL-2.0-or-later, README.md "Licence"). LibreELEC builds
FFmpeg as GPL-3.0-or-later, so the `tern-shell` binary that links it is distributed under
GPL-3.0-or-later, and every crate must be compatible with that.

### Milestone 0: the playback test

Done when, on the Pi 5 with the TV on HDMI0:
1. a 4K HDR10 HEVC file plays with hardware decoding, its frames shown from the decoder's
   buffers on a video plane;
2. the TV switches into HDR for HDR content and back out afterwards;
3. the display mode follows the content's frame rate (23.976, 24, 25, 50, 59.94, 60) and
   each frame is shown on its own refresh, with late or dropped frames counted;
4. Dolby audio passes through to the sound system bit-exact: AC3, E-AC3 and TrueHD, with
   Atmos where the stream carries it;
5. the TV's remote works over CEC on HDMI0 (a USB keyboard too, added by Claude as the way
   to test before CEC works);
6. a barebones UI lists files, starts, pauses, seeks and stops, and shows what was set (mode,
   HDR state, audio format, frame counters).

Not in milestone 0: a library, network-share and settings screens, the glass UI, subtitles,
software-decoded codecs, DTS and DTS-HD passthrough, decoding audio to PCM when the sound
system can't take a format.

## Consequences

- Everything Kodi and the settings add-on did for the OS has to be provided again in time:
  network, Wi-Fi and Bluetooth setup, the first-boot wizard, updates, time zone. Until then
  the image is for development: wired network, SSH on.
- The Kodi-based work (the skin, the changes to Kodi) does not carry over, except as designs
  and as knowledge: the glass shaders, the CEC wake tool, the sleep rules, the ratings logic.
- Following LibreELEC gets simpler (no changed Kodi to keep in step with it); the
  Pi-specific playback code is now Tern's to write and keep.
