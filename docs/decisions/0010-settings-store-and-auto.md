# ADR-0010: Settings kept on the box, detected from the TV, changed on a page

- **Status:** draft, 2026-12-12, for the user to accept. The user asked for real settings
  with automatic detection from the TV and the sound system, and for a settings page that
  lists everything Kodi and LibreELEC showed, Tern's settings first. The auto groups are the
  user's design; the rest is Claude's, for the user to change.
- **Builds on:** ADR-0008 (Tern's own program; this ADR is its one stated exception to the
  rule on Kodi's concepts: the labels and places of the settings list).

## Context

Until now `tern-shell` read its settings once at start from `TERN_*` environment variables,
set by hand in `/storage/.config/tern-shell.conf` over SSH; the build could bake in one of
them (the audio language) as a systemd drop-in. That suits tests, not a person with a
remote. The program already reads what a setting needs to know: the TV's modes and EDID
(HDR EOTFs) through the display, and the sink's audio formats, which the kernel copies from
the EDID's Short Audio Descriptors into the ELD.

## Decision

### Layers

From lowest to highest: Tern's defaults and the values detected from the TV; an optional,
read-only image defaults file (`/usr/share/tern-shell/defaults.conf`, which a build's
options fill); the user's store on the box's card (`/storage/.config/tern-shell/settings.conf`);
a `TERN_*` variable that is set and valid. The environment stays as the tests' override: a
variable wins and the page shows the setting as fixed by configuration. Test-only knobs
(planes, queues, traces, devices) stay in the environment only.

### The store

Plain `key=value` text, one setting a line, comments kept, so a newer or older program reads
it and a person can read it (unknown keys: "Kept through updates", below). Bad lines are skipped with one warning; a
damaged file falls back to the defaults, never stops the program. It is written whole and
atomically (a temporary file, `fsync`, `rename`, the directory's `fsync`), by one function at
one fixed path on the box's own card, which refuses anything under `/storage/network`: the
rule that Tern never writes to a network share stands, and the write guard allows exactly
this one module. The write happens on a thread of its own, latest text wins, so the main loop
never waits on the card.

### Kept through updates

Added 2026-12-31, asked for by the user: what the box is set to is on the box, apart from the
system and the files an update replaces. At each start, in this order, and written once if it
changed:

1. **Renamed** settings get their new name (a table in `tern-core`'s `prefs/tidy.rs`).
2. **Pruned:** lines this version doesn't use, and values a setting can never take, are removed;
   the default counts, as it did while they were there. A value isn't judged by the TV or
   anything else that is there at the time.
3. **Kept from the image:** the image's defaults, keys and media sources are starting values. What
   the box has no value of its own for is written into its store (the sources into its own
   list), and from then on the box's counts, whatever a later image has or lacks. "Reset to
   default" takes the line out, so the image's value is kept again at the next start.

A new box is still one without settings and sources of its own: that is decided first, and the
image's sources are kept only once the answer is on the card.

**An older Tern** on a box after a newer one leaves what it doesn't know. The store says which set
of settings it was last put in order by (`settings.version`, a number that grows with each change
to the settings; a test asks for it), and a store of a higher number isn't pruned. Not the
build's date: an older commit built today would be the newer one by it.

The store holds the keys now, so it is root's alone (`0600`).

### Auto groups

Video and Audio each have an Auto switch, on by default. While it is on, the group's
settings are shown greyed with the detected values and follow every TV connection; with no
TV, the last detection (cached in the store) is shown, marked as such. Turning Auto off
copies the values shown into the store, where they become editable one by one; turning it on
again drops them, and the next off copies afresh. Video: the UI's resolution and refresh
rate (the best the TV offers up to 1920x1080 at 60 Hz, never larger or faster even when the
TV prefers it: the largest size within that, then the fastest rate, so 1080p60, else 1080p
at its fastest rate below 60 Hz, else a smaller size; with nothing within it, the TV's
preferred mode; the user, 2026-12-15: more only by hand, with Auto off; a file's own mode is
never capped), the allowed modes (one switch per progressive
resolution@rate the TV lists, all on), HDR10 and HLG output (on exactly when the EDID lists
the EOTF), refresh-rate and resolution matching (on). Audio: passthrough (on when the sink
takes any bitstream), Dolby Digital, Dolby Digital Plus, Dolby TrueHD, DTS, DTS-HD (on
exactly for the formats the sink lists), and its channel count as information.

### When settings apply

The player's settings at the next file: the effective values are handed to the player
before an open when they changed (`PlayerControl::configure`). A mode switched off is never
chosen; if that leaves nothing suitable, the mode stays as it is. The CEC device type at the
next start. A chosen UI mode applies at once, at each connection and after a file; one
the TV doesn't offer or refuses falls back to the TV's own, and the page says so.

### The page

A Settings row on the home list opens sections, then categories, then one view per
category, in the places Kodi and LibreELEC had them (a catalogue of 430 rows, embedded in
the program and parsed by it). Each view lists Tern's settings under "Active" and the rest
under "Inactive", dimmed with their old default. Remote keys only; no text entry yet.

Since 2026-12-31, at the user's request, the inactive rows hold nothing about optical discs
(DVD, Blu-ray, audio CDs), music (its player and library, music videos, AirPlay) or pictures:
Tern won't have them. The text UI's catalogue has 364 rows; the sound of a video, Bluetooth and
the interface's sounds keep theirs.

## Consequences

- A person sets Tern up with the remote; settings survive reboots and updates (the store is
  on `/storage`), and a new TV or sound system is followed without a visit to the page.
- A build's personal defaults belong in the image's defaults file, not in the service's
  environment: a variable there would fix the setting and hide it from the page. The audio
  language's build option moves there (`os-dev`).
- The environment keeps working for tests, and a test's override shows on the page.
- A format with passthrough off, or one the sink doesn't take, is decoded and sent as PCM
  (since 2026-12-12; journal, "Playback gaps, step A").
- Rows for features Tern doesn't have are visible but inert; each one Tern gains moves from
  "Inactive" to "Active" with a line in the catalogue's mapping.
- The store is a second file Tern writes; any further writer needs its own entry in the
  write guard and the same refusal of network paths.
