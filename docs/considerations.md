# Considerations: open questions and options being weighed

Nothing here is decided. When something is settled, write an ADR in `decisions/` and trim it
here.

## Following LibreELEC

- Tern follows LibreELEC by moving the pin in `libreelec.pin` (ADR-0009, the `libreelec-sync`
  agent). When to move it, and to which commit, is the user's call each time.

## Images people other than the user flash

- **Build paths in the image:** like any LibreELEC build, the image carries the build checkout's
  absolute path, compiled into about 120 files (Python's sysconfig, `.pyc` files, binaries). It
  names the build user's home directory. That doesn't matter for the user's own images. Before
  publishing images, build from a neutral path (for example a dedicated build user or
  `/build/tern`) or look into LibreELEC's reproducible-build options.
  `tern-shell` has them too (2026-12-12): 21 paths from Rust's standard library as LibreELEC's
  `rust:host` builds it, which the recipe can't remap; a neutral build path covers these as well.

## Replacing Kodi entirely

**Decided 2026-12-12: Kodi is replaced (ADR-0008).** What follows is the
2026-12-11 study's weighing, kept as the list of what the decision takes on; its "cheap
test" became milestone 0.

- **For:** Tern's own frame loop, threads and image handling; nothing of Kodi's to follow or
  work around; a smaller image.
- **Against:**
  - playback on the Pi 5, HD-audio passthrough and the library have to be redone or taken
    from libmpv, which Raspberry Pi doesn't support and which lacks the Pi decoder hookup;
  - the OS loses its settings UI and first-boot wizard, which run inside Kodi;
  - add-ons go (scrapers, subtitle services, anything from Kodi's repository); the remote
    apps go too, with Kodi's JSON-RPC;
  - the Pi-specific player code that Raspberry Pi's and LibreELEC's developers keep working
    in Kodi becomes Tern's to write and keep (the kernel and FFmpeg Pi patches still come
    with LibreELEC);
  - the code Tern had written for Kodi (a skin, changes to Kodi itself) doesn't carry over;
  - the GPU cost of the glass stays the same.
- **What stays whichever way:** LibreELEC as the OS (boot, updates, Pi enablement, FFmpeg,
  services), the libraries under Kodi, Tern's CEC wake tool, the logic of the ratings and of
  the sleep rules.
- **A cheap test, if wanted:** an image built with `MEDIACENTER=no` and a libmpv program
  that plays one 4K HDR HEVC file with TrueHD passthrough and a mode switch. If any of the
  three fails, replacement is off the table for now.
- **Licences to check before a library of Tern's own:** TMDB is for non-commercial use with
  a cache limit and its logo shown; TheTVDB needs a licence or a per-user subscription;
  OpenSubtitles limits downloads per day.

## `tern-shell` after the first boot (2026-12-12)

- **NFS version (settled, the user):** negotiated, never below v3; the kernel has no NFSv2
  client (docs/workflows/build.md, "Test media"). Not pinning `vers=3` keeps the NFSv4 case
  where a server's connection stays up while its NFS service hangs, with no timeout; the
  program's 10 s listing deadline answers it.
- **Resolution follows the content:** built on Claude's reading of the user's "the display
  stayed at 4k". It hands the upscaling of 720p and 1080p files to the TV.
  `TERN_MATCH_RESOLUTION=0` gives the earlier behaviour if the user meant otherwise.
- **Default audio language:** the program has none (the best format decides); a build can
  set a starting value (`TERN_AUDIO_LANG` in its options), and the settings page changes
  it. Whether it should follow a language setting of the UI waits for the real UI.
- **Sleep with the TV (asked for 2026-12-31, on by default, ADR-0024):** `tern-shell`
  suspends the Pi to memory when the TV goes to standby; the bootloader's CEC wake, kept by
  `tern-sleep`, wakes it. A box asleep is not reachable (turn the setting off to keep it
  awake). Open, and only the box can show: that a wake by the power button isn't also read
  as a power-key press (logind powers off on it, `HandlePowerKey=poweroff`); Wi-Fi, USB
  drives and the SD card after a resume (a card that doesn't come back takes the root with
  it); and how long the shares take.
- **The display's mode after a sleep:** Tern doesn't set it anew; the kernel does, and only
  logs it when that fails. The screen would then stay dark until the next mode change (a hot
  plug with the same TV makes none). To be looked at on the box first.
- **CEC device type (Playback, the user 2026-12-12; open points):** address 4, 8 or 11;
  `TERN_CEC_DEVICE_TYPE=recording` gives the earlier claim. Open after it: a TV that sends Play
  when it selects the box would start the focused file on the file list; if another player holds
  address 4 the box gets 8 or 11, and each change of address is one more write of the
  bootloader's settings by `tern-cec-wake`. With 4, 8 and 11 all held the box is Unregistered
  under the default CEC 1.4: no remote and no wake address; the ways out are `recording` or
  `TERN_CEC_VERSION=2.0`. A TV's Deck Control Stop stops playback. A TV may keep an old OSD name
  until the device is re-detected on the TV; the box answers "Tern".
- **Decoded audio, choices to reverse if the user wants (2026-12-12):** dynamic range
  compression off for decoded AC-3 and E-AC-3 (`TERN_AUDIO_DRC=1` restores it); the LFE
  dropped in a downmix; the downmix scaled so it can't clip (5.1 to stereo is 7.7 dB
  quieter). Not heard on the Pi yet: the channel order at 5.1 and 7.1. By the ranking, on
  a sink with multichannel LPCM a TrueHD Atmos track that must be decoded (its bed only)
  outranks an E-AC-3 Atmos track that could pass through with its objects.
- **Software video, open after step B (2026-12-12):** nothing measured on the Pi yet (decode
  time per codec and size, temperature, memory); zero-copy decoding into the scanout buffers
  waits for that measurement; soft-telecined NTSC DVDs and hard-telecine removal are not
  handled; a file the CPU can't keep up with plays as a slideshow, and for AV1 and VP9 (no way
  to shed work in this FFmpeg) the picture then trails the sound by a growing lag: the fix for
  every decoder is to discard packets up to the next key frame when far behind and the levers
  change nothing. The untagged-colour defaults changed for the hardware path too: 10-bit UHD
  without tags is now BT.2020 (was BT.709); tagged streams are unchanged.
- **Subtitles, open after step C (2026-12-13):** libass (with FreeType, fontconfig,
  HarfBuzz, cairo and pixman) for text subtitles is Claude's choice, the user's to
  reverse for a small renderer of Tern's own; fonts cover Latin, Greek, Cyrillic and
  Hebrew only (no Arabic, CJK, Thai, Indic); the size and position rows are inactive; harfbuzz's
  unused extras (about 2 MB compressed) could be left out with a patch to LibreELEC's
  recipe; a subtitle brightness setting for HDR is a possible later row. Nothing of
  subtitles has run on the Pi yet.
- **Seen in the second playback (2026-12-12), not changed:** about 13 "not packed" lines
  per start, seek or resume (harmless, noisy); one frame dropped about 0.65 s into every
  start; the output format during playback (`output_bpc`, RGB or YCbCr) and a periodic A/V
  offset are not logged, so the UI-mode question below still lacks its measurement.
- **`CAP_SYS_ADMIN`:** dropping it from `tern-shell.service` would mean the program could
  not remount anything, a further layer under the read-only rule. It needs a test on the Pi
  first, because of the rules for becoming DRM master.
- **UI mode:** with Auto the UI idles in the TV's preferred mode (seen: 3840x2160@60, 594
  of the TV's 600 MHz, no room for 10- or 12-bit RGB at 50 or 60 Hz); the settings page can
  pick another. Whether Auto should prefer 1080p waits for a look at `output_bpc` and the
  output format during HDR playback at 24 and at 60 Hz.
- **FFmpeg's container formats:** `format_whitelist` is not set. Setting it narrows what a
  crafted file can reach but drops the containers left out.
- **Stray share folders:** a share taken out of `TERN_MEDIA_MOUNT` leaves its empty folder
  in `/storage/network`, which the list shows. A safe cleanup would `rmdir` only folders
  there that are not mount points.

## A core and a UI apart (2026-12-13)

- **The six points open for the user** are in
  [ADR-0011](decisions/0011-core-and-ui-apart.md), "Open for the user", each with the
  default the work proceeds on: the meaning of "tied off"; the text UI in a GPU-UI image;
  Kodi's settings rows; one process or two; the split inside the package or at the
  repository's root; the keyboard's letter keys.
- **To measure on the Pi before the GPU UI is designed:** whether V3D rendering into the
  linear buffers the planes need is fast enough; what an unfinished UI frame does to a
  video frame in the same commit; the cost of sampling a 4K video frame for glass; the
  compressed size Mesa adds.
- **Named gaps a real UI will need, none provided yet:** a library with artwork and
  resume points, search, network set-up, updates, Bluetooth, sleep.
- **Tool crates under `ui/` (2026-12-14):** the layering test treats `tern-gpu-spike`
  as a front end, which it satisfies. A rule of its own (a `ui/` crate with a binary is
  a tool, and nothing may depend on it) is `ui-dev`'s suggestion, to add with the GPU UI.
- **The player thread wakes every 50 ms at idle (2026-12-13):** seen on the Pi with image
  `2c13119` (the 50 ms wait of the player thread's loop in `tern-media/src/player.rs`);
  the main loop no longer wakes at all. It costs no measurable CPU, but a thread that
  waits on its command queue and its events would wake only for work. For `media-dev`,
  with the next change to the player.
- **A player's position for a moving seek bar (2026-12-13, ADR-0011's step 9):** the
  presenter publishes the position every 200 ms, so `Progress` right after a pause or a
  seek can be that much stale (the text UI asks again an interval later); and a
  video-only file that stalls for lack of data still reads as advancing. Both are fine
  for an overlay in whole seconds and wrong for a bar drawn at 60 Hz. For `media-dev`
  before the GPU UI relies on it: publish when the clock changes, and tell a stall.
- **A track's `playable` is fixed at the open (2026-12-13):** a sink whose capabilities
  change mid-file leaves a UI's menu stale; the selection is then refused, typed. Sending
  the track list again at each new sink would close it.
- **No lag figure for decoders without levers (2026-12-13):** AV1 and VP9 in software can
  trail the sound; the status has the A/V offset but no separate figure. With the
  discard-to-key-frame work.
- **`--play` still reads status strings (2026-12-13):** `tern-host/src/play.rs`
  (media-dev's) prints the player's own text; it is the core's log, not a UI, but it is
  the last reader of those strings.
- **A front end that keeps failing stops being restarted (2026-12-13):** the program now
  ends with exit code 3 or 4 when its front end returns early or hangs and relies on
  systemd to start it again (`Restart=on-failure`, `RestartSec=2`), but the unit also
  has `StartLimitBurst=5` in 300 s: a front end that fails five times in five minutes
  leaves the box with nothing on screen until a reboot (SSH still works). Options for
  `os-dev`: fall back to the text UI after repeated failures once there are two front
  ends (step 11's decision), or reboot at the limit (`StartLimitAction`).
- **Film on a display without 24p (2026-12-13):** when a display offers neither the
  exact rate nor a multiple, 23.976 fps content could fall back to 59.94 Hz with 3:2
  cadence rather than the nearest rate. Not needed for the user's TV; for `media-dev`
  when another display calls for it.
- **The TV's standby and another input stop playback (2026-12-14),** open after the first
  version, and only the user's TV can settle them:
  - **Another device's Active Source** is taken as the TV switching to it. A TV whose
    automatic input switching is off would then stop a film it still shows. Keep, or
    require the TV's own routing message?
  - **A route to the TV itself** (Routing Change or Set Stream Path to 0.0.0.0) stops
    nothing until it is known what the user's TV sends for its own apps and tuner; only
    the TV's Active Source at 0.0.0.0 counts.
  - **The settle time of 3 s** before an input change stops a film (a film switched away
    from plays on unseen that long): right, or shorter?
  - **Not detectable:** a TV that changes input without any CEC message.
- **Build paths in the binaries (2026-12-14):** `tern-shell` and the spike carry the
  build machine's source paths (panic messages). Remap them (`--remap-path-prefix`) in
  the recipe before an image goes to anyone else.
- **A resume keeps 10 ms of idle fill (2026-12-14):** under twelve busy loops on the
  build machine, 4 of 100 runs ran dry there (`REWIND_KEEP_US`). The Pi's journal shows
  no underrun at a resume. Keeping more would add that much to every resume; raise it
  only if the Pi's journal ever shows one.
- **TrueHD's late sound after a resume (2026-12-14), open with the user:**
  - Zeros and pause bursts were both heard late on their sound system; empty TrueHD
    frames are untried. The box is on time each time (40 to 70 ms to the wire).
  - The user's answer (2026-12-14): with the player they used before, the sound system
    showed TrueHD and Atmos, so TrueHD was passed through there and resumed promptly.
    That player feeds plain zeros through a pause and drops about 100 ms of frames at
    the resume, so why zeros were late from Tern is not explained yet.
  - **Empty TrueHD frames don't fix it** (the user, image `89d4d8c-spike`): the sound is
    still late after a 5 s pause, and a second short gap of silence follows about a
    second after it returns, which the other signals didn't have. The Pi's journal of
    that test: the stream's first frame on the wire 54 ms after the play command, no
    underrun. So the box is on time and the delay is in how the sound system takes the
    stream back. **Parked by the user until a later date.**
  - Where to start then: whether a resume must begin on a major sync (after a pause
    Tern doesn't, after a seek it does); dropping about 100 ms at the resume as the
    user's earlier player did instead of rewinding; the second gap (new with empty
    frames; perhaps the decoder restarting at the next major sync).
  - If no idle signal holds the lock: **decode TrueHD on the box** (prompt, loses
    Atmos; the per-format passthrough rows do it today) or **a lead-in at resume** (on
    play, the sound starts a set time early and the picture holds that long, so both
    start together and no dialogue is lost; resume feels that much slower). The lead-in
    would be a setting, off by default.
  - Real TrueHD frames of silence would hold a decoder for certain, but FFmpeg's
    encoder is experimental, 5.1 at most and without Atmos, and LibreELEC doesn't build
    it: the stream's layout would change at every pause. Not pursued.
- **After the first test of `fc63503` (2026-12-14):**
  - **Pause bursts for TrueHD** are the default idle signal, timed as long practice has
    them (the standard's text was not to hand); whether a sound system holds its lock
    on them is unproven. If neither fill keeps the lock, the sound system's own lock
    time is the floor. E-AC-3's gap value changed with it: one E-AC-3 resume belongs in
    the next test. DTS-HD's pause period (4) is a guess.
  - **The FFmpeg fixes** (`patches/libreelec/0004-…` and `0005-…`) are worth reporting to the
    Raspberry Pi's FFmpeg maintainers; a description is in each patch's log. The user files them.
  - **alsa-lib's IEC 958 plugin** counts a rewind wrongly on the high-bit-rate device;
    the player works round it (rewinds in multiples of 64 frames). A patch to alsa-lib
    would be the fix at the source.
  - **Every seek reopens the decoder,** and an old frame pool lives while one of its
    frames is shown: two pools of a 4K film at once. It did leak, the frames still being
    decoded (journal, 2026-12-28); fixed by `patches/libreelec/0005-…`, to be confirmed by
    the CMA line on the Pi after the next image.
- **Audio keep-alive (2026-12-14),** open after the first version:
  - **The fill for TrueHD:** pause bursts are the default since the first test (zeros
    cost the sound system most of a second to lock again); "Idle signal for TrueHD" on
    System › Audio switches to silence. Which one the user's system holds its lock on can
    only be heard there ("After the first test of `fc63503`", above).
  - **The default is Always** (the user, 2026-12-14). What releases the audio without a
    key press is then a stop by the TV: its standby, or another input chosen ("The TV's
    standby and another input", above). With CEC off, or a TV that announces neither, a
    paused file keeps the HDMI audio fed until play or stop.
  - **An audio track switch** still reopens the device, so the sound system locks on
    again. Keeping it open across a switch to the same format needs a hand-over between
    two sinks: worth it?
  - **Not verified:** the pause bursts' repetition periods and gap against IEC 61937's own
    tables (taken from secondary summaries); whether ALSA's `iec958` plugin passes the
    device's batch flag up, which chooses the safety margin (the log says which is used).
  - **Not measurable here:** whether the picture steps when a resume could not stay on the
    kept device and the audio starts cold. The test double keeps the bytes a reset
    discards, so its reading is off by them and says nothing either way. To be read on
    the Pi.


## Time zone lookups (2026-12-16)

`tern-timezone` (`packages/tern/tern-timezone`, in every image) asks a third party where
the box is. No ADR records that this is on by default.

- **What is sent:** an HTTPS GET (certificates verified, no redirect followed) carrying
  only a generic User-Agent, `tern-timezone/1`: no key, cookie or identifier. The service
  sees the box's public address, as any site it visits does, and answers with a zone's
  name; the answer is cut at 4 KB and read within about 15 s, and counts only when it
  names a zone in `/usr/share/zoneinfo`.
- **To whom:** `ipwho.is`, then `ipinfo.io` only when the first fails or names no zone
  (`SERVICES` in the script).
- **How often:** at each start of `tern-timezone.service` (after a boot or a restart of
  the service), then once a day. While neither answers with a zone (no network yet), it
  asks both again after 20 s, doubling up to once an hour.
- **Opting out:** a zone written by hand in `/storage/.config/tern-timezone` (one line, for
  example `UTC`) is used instead, and nothing is asked, at start or later. It is the only
  way: there is no switch in Settings yet (Auto, or a zone picked by hand).
- **Terms** (read 2026-12-16): both answer without an account or key; ipwho.is's free
  tier is for non-commercial use, about 1,000 requests a day an address
  (<https://ipwhois.io/docs>); ipinfo.io's keyless API is limited to about 1,000 a day
  (<https://ipinfo.io/faq/article/134-what-is-the-difference-between-using-the-authenticated-free-plan-and-just-the-public-api-with-no-account>).
  A box asks once or twice a day. Read them again before Tern is used commercially.
- **The default backdrop size** (1080p) is a TMDB size its documentation doesn't list; a
  refusal falls back to the original, but a change in what it returns would not be seen.
- **Open:** whether lookups stay on by default (an ADR either way), and the Settings
  switch.

## 2026-12-18 — Boot and reboot, open

- Shares are offline for about 60 s after boot: the first mount precedes the link. Options:
  retry sooner just after boot, or wait for an address before the first scan.
- Left alone unless it happens again (the user, 2026-12-22): the update reboot hung in the old
  system's shutdown or the warm restart. To learn more then:
  a small persistent journal; research Pi 5 warm-reboot hangs.

## 2026-12-18 — Radarr/Sonarr telling Tern about imports and deletions (planned, not built)

Plan put to the user: a webhook listener on the box (Radarr/Sonarr Connect → Webhook, basic
auth with a secret Tern makes; Tern registers the connection itself through their API),
events only ever trigger a look at the share (files on the share stay the truth; nothing is
written there); a catch-up from their history API at boot and every so often for events
missed while the box was off. Upgrades and renames carry `user_state` (keyed by file id) over
to the new file. Open: a title removed in Radarr with its files kept (keep or hide); automatic
registration vs typed by the user; a listening port on the box.
- 2026-12-18, the listener's port (ADR-0016) and LibreELEC's firewall: off by default (the
  iptables service runs only once a mode is chosen); "Home" accepts new connections from the
  private subnets on eth/en/wl, so the LAN reaches the port; "Public" would refuse them and an
  install would stop at the test call (TestFailed / TestNotReceived). Open: should the failure
  words mention the firewall when its mode is Public?
- 2026-12-18, "Requested" on Explore is only Home's memory of this run's requests (ADR-0015:
  "stays inactive for that title until Tern starts again"); it never asks Radarr/Sonarr and
  no event clears it, so a film removed in Radarr (downloading or not) still shows it. A
  MovieDelete with no file changes nothing in the library either. Proposed: ask the instance
  per title (`/movie?tmdbId=`, `/series?tvdbId=`) when its screen shows, show its state
  (requested / downloading n% from `/queue` / not there), and clear on a delete event.
- 2026-12-18, tern-ssh's default-password check compares root's hash with the image's
  `/usr/cache/shadow`, but each build hashes ROOT_PASSWORD with a new salt, so after any
  update a box still on root / tern reads "changed" (seen on 6c0b3e3: "changed" while the
  default still logged in). Needs another way (the public default kept 0600 only when it is
  the distribution's; else "unknown").
- 2026-12-18, settled: "Requested" now shows the instance's own state (ADR-0015 items 6-7,
  ADR-0016 item 8); tern-ssh's default-password check uses root's own salt (ADR-0017
  point 4). Still open: `explore_lists_come_with_the_library_s_film` is flaky under load
  (failed 1 of 2 full runs during an image build; passes alone): wait for the list before
  its last assert.
- 2026-12-18, review of 5da7898..45a7d08: commit 74b2051 put no-op `Row::TopRated` arms in
  `ui/home/src/home.rs` together with the core change (a new variant left ui/home no way to
  compile), against ADR-0011's one-side-per-commit rule. Recorded as an exception rather
  than rewriting history; ui-dev replaced the arms in a2936fa.
- 2026-12-19, open with the user: **collections have no clear logo.** Tern's logos all come
  from TMDB (`/movie|tv/{id}/images`, logos in the chosen language); TMDB's
  `/collection/{id}/images` gives only posters and backdrops. Options: fanart.tv (a third
  key; its collection art unverified, its site refuses automated fetches), the collection's
  name set as type (today's fallback), or the first film's logo (wrong for most series).
  - 2026-12-19, the user: "keep as is for now": collections keep their name as text; no
    fanart.tv for now.
  - 2027-01-01, asked again where to find them: TMDB still has none. A film's own logo where the
    film is named as its collection would cover well over half of them, with no new service;
    fanart.tv has logos for collections under TMDB's collection ids (coverage unknown without a
    key); Wikidata (P11805 with P154) about a fifth (the logos not looked at).
  - 2027-01-01, settled, the user: "Forget it". Collections keep their name as text; not to be
    offered again.
- 2026-12-19, settled: the player thread no longer wakes at idle (28b778b); shares at boot:
  mounts wait for an address and a warm-up retries (f5e7c77), the core checks a share that
  isn't up every 10 s for 3 minutes after start without showing it offline (shell-dev).
  Open with the user: read every film's length (not only films with 2+ versions); the
  3-minute/10-second numbers; MXF left out of FFmpeg's formats.

## The UI's turns over a flip (2026-12-20, settled 2026-12-30)

- A show's turns: ship `merged` (a backdrop laid twice in a row laid once)? Under 14 ms on the Pi
  instead of 17 to 18; 86 of 2970 frames differ by at most 4 of 255.
- Settings' turns (22 ms) and the wizard's page turn (worst 22 ms) do not fit a flip with the look kept
  pixel for pixel: every other flip for that third of a second, or the glass behind a fading pane
  captured once for the turn instead of every frame.
- Decided by the user, 2026-12-20: `merged` ships; Settings' turn gets a background blurred once that
  the glass reveals, shown to the user in pictures before it is switched on. The wizard's page turn is
  still open.
- Settled 2026-12-20: `explore_lists_come_with_the_library_s_film` is no longer flaky. Fixed on
  2026-12-19 (a fetch round under the old country, journal "explore_wanted"); 0 of 40 runs alone and
  0 of 6 runs with the library's tests failed, during a build, and every full suite run of the day passed.
- All settled: the wizard keeps one pane, only its content changes (the user, 2026-12-30).

## WireGuard on the box (2026-12-22, open)

- On the real box since 2026-12-29: connects, everything takes the tunnel, up again after a restart,
  blocked while it is down. Not seen there: a file picked on a real phone.
- Left from the review, minor: `take_down` doesn't retry by itself; `remove` fails when the config's path
  is a directory; an unanswered endpoint lookup holds the service's loop up to about 8 s.

## Subtitles found online (2026-12-22, open)

- Only the live service can settle: whether an app key alone may download (the docs and the staff disagree; if
  not, the UI says an account is needed), the download links' host, five rare language codes, how often files
  match by hash.
- Only the Pi: a subtitle added in mid-film with passthrough audio (no dropout, no black frame), VobSub's
  colours, place and forced pictures, `Subs` folders of real releases, how long reading a film's cue times takes
  over the share.
- Fonts still cover Latin, Greek, Cyrillic and Hebrew only: a subtitle in Arabic, Chinese, Japanese, Korean,
  Thai or an Indic script can be found and will not show right.
- `cuetimes` reads Matroska only; an MP4 is checked by its length alone.

## Left from the review of 73e0e1f (2026-12-22, minor)

- tern-wireguard: rules that go are deleted in no set order (a few ms); when `ip` itself fails, a small public
  LAN leaves the table until the next look (a private one is never touched).
- private-check looks at no commit date's UTC offset: all are +0000 so far; one made in summer time or
  elsewhere would show a time zone.

## Details of titles no longer on the box (2026-12-29, open)

`titles` rows are never deleted, so those of deleted films and shows stay (unseen, a few kB each), also past the 6 months
TMDB allows. Drop those without a group that has a file, after a while?

## Left from the review before the push of 2026-12-30 (minor)

- IntroDB's kept file damaged at its right length: every look-up fails until the next weekly fetch. Left so (the user,
  2026-12-30).
- A show TMDB doesn't know, whose season stops early on the box, is offered the next season's first episode.
- `Library::set_matched` joins two shows matched to one title and can't part them again if one match was wrong.
- A modeset refused right after the output was turned off for new HDR metadata leaves the screen dark until the next one.
- **The library database's check and repair** (2026-12-30), known limits: a bad page of the schema itself (a handful of
  pages) starts a new library though the marks may read in `.damaged`; a value changed inside a page that still reads
  can't be told; a file just written is checked from memory, not from the card. A kept backup would cover the first
  (offered to the user, not answered).
- Opening the setup wizard from Settings and leaving it unfinished brings it back at the next start, which looked to the
  user like lost settings (2026-12-30). Only a first setup need do that.

- **Backups are on the box's own card** (2026-12-31, ADR-0023): should Tern offer to copy one off
  the box (the setup page's download, a USB stick)? Today by hand over SSH.
- Settled (the user, 2026-12-31): Details keeps its 4 lines of a summary; at the page's width that is enough.- **Left from the review of 2026-12-31** (small): the wizard doesn't say that the shares wait for the password when it is run
  again from Settings; a collection whose last film goes while it is open shows its films until Back; `look_for_a_sleep`
  reads the kernel's suspend counts at each pass of the loop while a sleep is awaited; the shares' `server string` still
  names LibreELEC; the agents' files still ask for an API change as a commit of its own (`docs/README.md`: one a round).
- **Bad reads at a start** (settled, the user, 2027-01-01): no check of `SYSTEM` at a start, since it would slow it; the user gets a
  new card. If the mix-ups go on with a card of another make, it is the slot or the kernel: then a slower bus mode, or the check
  (kept locally), is the thing to talk over.

## What a source holds (2027-01-01, open)

- The user asked whether a source should be marked as films or series. The recogniser has the
  choice (`PlaceKind`, `places.kind`), no setting offers it. Worth adding, as "Work it out / Films /
  Series" for each source with the first as default, only if files named without a season turn up.

## Two local networks after a wake (2027-01-01, open)

- With cable and Wi-Fi on different subnets, `tern-wireguard` drops the `unreachable` rule of the one still without an
  address as soon as the other has one, so a connection to it begun in those seconds goes into the tunnel and hangs for two
  minutes, as before `87e7548`. Nothing leaks. Worth doing only if someone uses both: keep each rule until its own subnet
  is back.
