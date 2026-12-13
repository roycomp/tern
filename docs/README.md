# Tern knowledge base

**Picking up work? Read [handoff.md](handoff.md) first.**

Tern is a custom LibreELEC-based OS for the **Raspberry Pi 5 only**
(`PROJECT=RPi DEVICE=RPi5 ARCH=aarch64`). It strips back LibreELEC/Kodi customisability in
favour of a simple UI covering the necessities, and builds features in instead of relying on
third-party add-on repositories.

This directory is the project's memory: what was asked, what is being weighed, what was
decided and what was done. Read it before starting work, and keep it current.

## Map

| File | What it holds |
|---|---|
| [requests.md](requests.md) | Dated log of what the user asked for, close to their words |
| [journal.md](journal.md) | Dated log of work done (with commits) |
| [topics.md](topics.md) | Topic lookup table: where each subject is in the journal, the decisions and the logs |
| `logs/` | Full logs and agents' detailed findings, local only (`docs/.gitignore`), never secrets |
| [considerations.md](considerations.md) | Open questions and options being weighed, not yet decided |
| [decisions/](decisions/) | Architecture decision records (ADRs), one file per decision |
| [baseline/](baseline/) | Snapshots of the user's current install, the reference point |
| `private.md` | **Not in git** (`docs/.gitignore`): details of the user's own setup that help development, such as how to reach their Pi. Exists only on the user's machine |
| [libreelec/overview.md](libreelec/overview.md) | How the LibreELEC build system works and where Tern ties in |
| [workflows/](workflows/) | How-tos: [building, flashing and updating](workflows/build.md), [working on Kodi and syncing with upstream](workflows/kodi.md), [working on the UI](workflows/ui.md) |
| [tern-shell/architecture.md](tern-shell/architecture.md) | Tern's own program: crates, owners and the contracts between them (this branch) |
| [ui/design.md](ui/design.md) | The design of Tern's own UI (skin.tern): look, pages, windows, assets |

## Repositories

| Repo | Local clone | Role |
|---|---|---|
| `roycomp/tern` | `tern/` | This tree. On `master`, a LibreELEC fork (`upstream` = LibreELEC/LibreELEC.tv); on `study/replacing-kodi`, Tern's files only, with LibreELEC at the commit in `libreelec.pin`, checked out into the gitignored `tern/libreelec/` by `make prepare` or any build (ADR-0009, [build.md](workflows/build.md)) |
| `roycomp/tern-xbmc` | `tern-xbmc/`, next to `tern/` | Kodi fork, branch `tern/piers` (`upstream` = xbmc/xbmc) |

## Project subagents

Claude Code subagents for recurring Tern work live in `.claude/agents/` (added 2026-12-08). On
this branch the team was re-formed on 2026-12-12 for `tern-shell` and a LibreELEC base with no
Kodi ([ADR-0008](decisions/0008-tern-shell-no-kodi.md)); the Kodi-era agents stay on `master`.
On 2026-12-13 `ui-dev` joined and the two developers' scopes moved to the core
([ADR-0011](decisions/0011-core-and-ui-apart.md)).
Each one carries the rules below, so delegating doesn't loosen them: full findings go to
`docs/logs/`, the reply is terse with `file:line` refs, nothing is pushed, the Pi is only read.
Models and efforts are set in each agent's frontmatter:
- Opus at `xhigh` for `media-dev`, `shell-dev` and `ui-dev`, who write `tern-shell`, and
  for `libreelec-sync`, which rewrites history;
- Opus at `high` for `os-dev`, `reference-reader` and `pi-inspector`;
- Sonnet at `high` for `package-builder` and `image-inspector`, the two most mechanical;
- Fable 5.2 at `high` for `tern-reviewer` (`model: fable`, an alias that follows the current
  Fable): it is the last guard for secrets, private details and Kodi code, and the check that
  finds the bugs the others leave.

Agents can't start agents: when `media-dev` or `shell-dev` needs to know how Kodi, the kernel
or FFmpeg solved something, the main session asks `reference-reader` and passes its brief on.

| Agent | Use it for | Writes? | Model |
|---|---|---|---|
| `media-dev` | the core's playback: FFmpeg demux, hardware and software decoding, the video and subtitle planes, HDR, mode and refresh-rate switching, A/V sync, HDMI audio; the playback, display and plane parts of the API | Rust code and tests in `sources/core/` (with `--play`, `core/tern-host/src/play.rs`) | Opus `xhigh` |
| `shell-dev` | the rest of the core: its runtime, input (evdev keyboards, CEC on HDMI0), power, the API between core and UI, the text UI as the core's own front end, the layering test | Rust code and tests in `sources/core/` and the thin binary, `sources/tern-shell/` | Opus `xhigh` |
| `ui-dev` | the real UIs under `sources/ui/`, on the API only, never editing the core ([ADR-0011](decisions/0011-core-and-ui-apart.md)); design and spikes until the API and the GPU groundwork exist | Rust code and tests in `sources/ui/` | Opus `xhigh` |
| `os-dev` | the LibreELEC side: Kodi kept out, Tern's recipes and the Rust build, units and the default target, services, updates, `distributions/Tern/`, `tern-sleep` | recipes, options, units, `docs/workflows/build.md` | Opus `high` |
| `reference-reader` | how Kodi, LibreELEC's patches, the kernel, FFmpeg or the web solved a problem; approaches with refs, never code | only its log in `docs/logs/` | Opus `high` |
| `package-builder` | building, unpacking, cleaning one package; building and testing `tern-shell`; reading failed build logs | small build fixes | Sonnet `high` |
| `image-inspector` | checking a finished image in `target/` before the user flashes it: no Kodi, `tern-shell` and its libraries, defaults, nothing personal | only its log in `docs/logs/` | Sonnet `high` |
| `pi-inspector` | read-only questions about the user's live Pi: `tern-shell`'s journal, KMS, ALSA, CEC and decoder state | only its log in `docs/logs/` | Opus `high` |
| `libreelec-sync` | moving this branch's LibreELEC pin (`libreelec.pin`) and keeping `patches/libreelec/` applying | yes, local only; stops before the push | Opus `xhigh` |
| `tern-reviewer` | pre-commit review: secrets and private details, no Kodi code, Rust safety, standards, LibreELEC footprint, KB | only its log in `docs/logs/` | Fable 5.2 `high` |

## Rules for this KB

- Use absolute dates (`YYYY-MM-DD`), never "yesterday" or "next week".
- **Never record secrets**: passwords, API keys, tokens, account credentials. Say that one exists
  and where, not what it is.
- **Keep it generic**: no network addresses, share paths, region, local paths or account history
  of the user's own setup. Those go in `private.md`.
- Link the commits that implement something from `journal.md`.
- A decision that is settled moves from `considerations.md` into a new `decisions/NNNN-*.md`.
- New requests go into `requests.md` before work on them starts.

## Working rules (from the user, 2026-12-07)

- The user's live Pi (see `private.md`) is **read-only**: inspection only. The one exception:
  Claude may install a Tern update `.tar` on the Tern box and reboot it (`tools/tern/pi.sh`).
- All work stays local. Commits are fine; **pushing and flashing are done by the user**.

## Status

- **This branch (`study/replacing-kodi`), since 2026-12-12: no Kodi.** Tern's own program
  `tern-shell` (Rust) replaces it on LibreELEC
  ([ADR-0008](decisions/0008-tern-shell-no-kodi.md)), and LibreELEC becomes a pinned base
  outside this repository ([ADR-0009](decisions/0009-libreelec-as-a-pinned-base.md), done
  2026-12-12). Milestone 0, the playback test (4K HDR HEVC in hardware, HDR and refresh-rate
  switching, Dolby passthrough up to TrueHD Atmos, CEC on HDMI0, a barebones UI), is
  code-complete and in a checked image. On the Pi (2026-12-12) the program boots, draws its UI
  and takes the TV's remote, and plays: hardware HEVC at an exact 23.976 Hz, HDR10, E-AC-3 and
  TrueHD Atmos passed through (journal, "First playback on the Pi" and "Second playback").
  Settings are kept on the box, detected from the TV and sound system by default, and changed on
  a settings screen ([ADR-0010](decisions/0010-settings-store-and-auto.md)). Audio the sink
  can't take is decoded and sent as PCM (journal, "Playback gaps, step A"), and the video codecs
  without a hardware decoder are decoded on the CPU ("step B"). Subtitles, picture and text,
  show on a plane of their own ("steps C1 and C2"). A core and a UI apart
  ([ADR-0011](decisions/0011-core-and-ui-apart.md), a draft) has begun: the sources are split
  into `sources/core` and `sources/ui`, a test guards the line between them, and the runtime is
  a library, `core/tern-host`, with a thin binary, browsing is the core's, `core/tern-api` holds
  the boundary's types, the settings are the core's, with their wording in the text UI, playback
  runs in sessions reported as events, the player's status and tracks are typed data the text UI
  words, and the front end runs on its own thread, named by the binary. The ten steps are done
  and the layering test has no exceptions; the GPU prerequisites come next, as their own
  decision. The entries below are the Kodi-based work, which continues only on `master`.
- **Phase 0** (2026-12-07 to 2026-12-08): baseline taken, LibreELEC surveyed, Kodi fork arranged
  and wired into the build ([ADR-0001](decisions/0001-kodi-source.md)).
- **Identity and settings** (2026-12-08): Tern distro, splash, hostname `tern`, update
  separation ([ADR-0002](decisions/0002-tern-identity.md)); Kodi settings trimmed and the
  LibreELEC settings add-on patched ([ADR-0003](decisions/0003-tern-settings.md)). Since
  2026-12-10 every stock setting shows again, with the settings level button.
- **UI phase** (from 2026-12-08): Tern's own skin and Kodi fork additions
  ([ADR-0004](decisions/0004-tern-ui.md), TMDb in [ADR-0005](decisions/0005-tmdb.md)).
  Milestone 1 (the local UI and the glass control) builds for the Pi and has run in desktop
  Kodi and, from image 562f6af, on the Pi (2026-12-09). Fixes for what the user found there
  (keyboard, network shares, the first-boot wizard) are in image a38b792 (2026-12-10), which
  the user flashed: NFS works, but the UI ran at 10-20 fps. The performance work that
  followed (2026-12-10: glass copies only on change, fewer full-screen layers, a frame-rate
  overlay that measures the Pi; also every stock setting, 1080p60) and the player fixes after
  it (2026-12-10: OSD navigation, OK pauses and shows the OSD, a pause screen, Back stops, a
  glass seek bar, a Gaussian blur) and the menu audit (2026-12-10: four new windows, the power
  menu, select dialogs' current choice, a guard for windows the skin lacks) and sleep with the
  TV (2026-12-10, [ADR-0007](decisions/0007-sleep-with-the-tv.md); it sets up the wake by
  itself) are in image `ba35e46` (2026-12-10), whose wake setup never found the CEC ports.
  The fix is in image `0ab9e32` (2026-12-11), installed on the Pi as an update with
  `tools/tern/pi.sh`; its wake setup wrote the bootloader's values. Home's rows keeping their
  column, the reworked info page (glass buttons, a second page with every detail and stream,
  the file size) and the ratings style (2026-12-11) are in image `e8f186a`, not yet on the Pi.
  G2 corners, dithering against banding, Right to edit a source and the removal of Live TV and
  games (2026-12-11) are in image `519ac8b`, not yet on the Pi. No gamepad support, Kodi
  following the TV for sleep and wake (it never turns the TV on; a 5 s settle before
  suspending) and the search keyboard panel on "See all" (2026-12-11) are in image `e824638`,
  not yet on the Pi. The OSD's audio and subtitle popups, the rotating hero and the single
  "See All" button on Home (2026-12-11) are in image `1bac56d`, not yet on the Pi. Glass that
  blurs and bends the video under the OSD, and a library clean after every update
  (2026-12-11), are in image `4cedab1`, not yet on the Pi.
  Then milestone 2 (TMDb: Explore and Search), milestone 3 (polish).
- **Ratings** (2026-12-09): ten ratings (IMDb, Rotten Tomatoes, Metacritic and more): nine
  from MDBList, built into the Kodi fork with each user's own key, and TMDb's from the
  scrapers. The user picks which show, for movies and for TV, in *Settings > Media > Ratings*
  ([ADR-0006](decisions/0006-ratings.md)), and how: coloured icons, white icons or text
  (2026-12-11, neutral glyphs, not logos). Runs in desktop Kodi; in images since 562f6af.
- **Later:** built-in add-ons and Easynews.
