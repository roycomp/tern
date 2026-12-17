# Tern knowledge base

**Picking up work? Read [handoff.md](handoff.md) first.**

Tern is a media-centre OS for the **Raspberry Pi 5 only**
(`PROJECT=RPi DEVICE=RPi5 ARCH=aarch64`), built on LibreELEC with its own program,
`tern-shell`, in place of Kodi. It aims at a simple UI covering the necessities, with features
built in rather than taken from add-on repositories.

This directory is the project's memory: what was asked, what is being weighed, what was
decided and what was done. Read it before starting work, and keep it current.

## Map

| File | What it holds |
|---|---|
| [handoff.md](handoff.md) | Where work stands: what is in progress, what comes next |
| [requests.md](requests.md) | Dated log of what the user asked for, close to their words |
| [journal.md](journal.md) | Dated log of work done (with commits) |
| [topics.md](topics.md) | Topic lookup table: where each subject is in the journal, the decisions and the logs |
| `logs/` | Full logs and agents' detailed findings, local only (`docs/.gitignore`), never secrets |
| [considerations.md](considerations.md) | Open questions and options being weighed, not yet decided |
| [decisions/](decisions/) | Architecture decision records (ADRs), one file per decision, from ADR-0008 |
| `private.md` | **Not in git** (`docs/.gitignore`): details of the user's own setup that help development, such as how to reach their Pi. Exists only on the user's machine |
| [libreelec/overview.md](libreelec/overview.md) | How the LibreELEC build system works and where Tern ties in |
| [workflows/build.md](workflows/build.md) | Building, flashing and updating Tern |
| [tern-shell/architecture.md](tern-shell/architecture.md) | Tern's own program: crates, owners and the contracts between them |

## Repositories

| Repo | Local clone | Role |
|---|---|---|
| `roycomp/tern` | `tern/` | This repository, branch `main`: Tern's files only, with LibreELEC at the commit in `libreelec.pin`, checked out into the gitignored `libreelec/` by `make prepare` or any build (ADR-0009, [build.md](workflows/build.md)) |
| Kodi's source | upstream's, fetched when needed into the gitignored `.work/reference/xbmc` | Read for knowledge only, through the `reference-reader` agent, whose brief names its path (ADR-0008); nothing of it is built or copied |

## Project subagents

Claude Code subagents for recurring Tern work live in `.claude/agents/`. The team was formed on
2026-12-12 for `tern-shell` and a LibreELEC base with no Kodi
([ADR-0008](decisions/0008-tern-shell-no-kodi.md)); on 2026-12-13 `ui-dev` joined and the two
developers' scopes moved to the core ([ADR-0011](decisions/0011-core-and-ui-apart.md)).
Each one carries the rules below, so delegating doesn't loosen them: full findings go to
`docs/logs/`, the reply is terse with `file:line` refs, nothing is pushed, the Pi is only read.
Models and efforts are set in each agent's frontmatter:
- Opus at `high` for `media-dev`, `shell-dev` and `libreelec-sync`, where a mistake is
  hardest to see (timing, bindings, the API, the database, the base);
- Opus at `medium` for `ui-dev`: the most work by volume, checked by tests and screenshots;
- Sonnet at `high` for `os-dev` and `reference-reader`; Sonnet at `medium` for
  `pi-inspector`, `package-builder`, `image-inspector` and `coder`, the mechanical ones;
- Fable 5.2 at `high` for `tern-reviewer` (`model: fable`, an alias that follows the current
  Fable): it is the last guard for secrets, private details and Kodi code, and the check that
  finds the bugs the others leave.

The user set these on 2026-12-17 to spend fewer tokens.
`coder` takes what fits a short brief with exact files and a pass/fail check; anything
needing judgement about design, timing or the API goes to the specialist. Each agent run's
tokens are noted in the local `docs/logs/agent-usage.tsv` (date, agent, model, effort,
tokens, tool uses, minutes, task), from the figures the harness reports when a run ends.

Agents can't start agents: when `media-dev`, `shell-dev` or `ui-dev` needs to know how Kodi,
the kernel or FFmpeg solved something, the main session asks `reference-reader` and passes its
brief on.

| Agent | Use it for | Writes? | Model |
|---|---|---|---|
| `media-dev` | the core's playback: FFmpeg demux, hardware and software decoding, the video and subtitle planes, HDR, mode and refresh-rate switching, A/V sync, HDMI audio; the playback, display and plane parts of the API | Rust code and tests in `sources/core/` (with `--play`, `core/tern-host/src/play.rs`) | Opus `high` |
| `shell-dev` | the rest of the core: its runtime, input (evdev keyboards, CEC on HDMI0), power, the API between core and UI, the text UI as the core's own front end, the layering test | Rust code and tests in `sources/core/` and the thin binary, `sources/tern-shell/` | Opus `high` |
| `ui-dev` | the real UIs under `sources/ui/`, on the API only, never editing the core ([ADR-0011](decisions/0011-core-and-ui-apart.md)); design and spikes until the GPU groundwork exists (ADR-0011's step 11) | Rust code and tests in `sources/ui/` | Opus `medium` |
| `os-dev` | the LibreELEC side: Kodi kept out, Tern's recipes and the Rust build, units and the default target, services, updates, `distributions/Tern/`, `tern-sleep` | recipes, options, units, `docs/workflows/build.md` | Sonnet `high` |
| `reference-reader` | how Kodi, LibreELEC's patches, the kernel, FFmpeg or the web solved a problem; approaches with refs, never code | only its log in `docs/logs/`, and the reference copy of Kodi's source in `.work/reference/xbmc` | Sonnet `high` |
| `package-builder` | building, unpacking, cleaning one package; building and testing `tern-shell`; reading failed build logs | small build fixes | Sonnet `medium` |
| `image-inspector` | checking a finished image in `target/` before the user flashes it: no Kodi, `tern-shell` and its libraries, defaults, nothing personal | only its log in `docs/logs/` | Sonnet `medium` |
| `pi-inspector` | read-only questions about the user's live Pi: `tern-shell`'s journal, KMS, ALSA, CEC and decoder state | only its log in `docs/logs/` | Sonnet `medium` |
| `libreelec-sync` | moving the LibreELEC pin (`libreelec.pin`) and keeping `patches/libreelec/` applying | yes, local only; stops before the push | Opus `high` |
| `tern-reviewer` | pre-commit review: secrets and private details, no Kodi code, Rust safety, standards, LibreELEC footprint, KB | only its log in `docs/logs/` | Fable 5.2 `high` |
| `coder` | mechanical, fully specified changes handed over by the main session (a reviewer's small fixes, tests to an existing pattern, renames, doc tables) | the files its brief names | Sonnet `medium` |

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

- **No Kodi, since 2026-12-12.** Tern's own program `tern-shell` (Rust) replaces it on
  LibreELEC ([ADR-0008](decisions/0008-tern-shell-no-kodi.md)), and LibreELEC is a pinned base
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
  show on a plane of their own ("steps C1 and C2").
- **Where work stands today:** [handoff.md](handoff.md) (2026-12-17): the GPU UI, Home,
  is the image's front end (`TERN_UI=home`), with the library, ratings and Explore built;
  what has run on the Pi and what has not is listed there.
- **The library** ([ADR-0013](decisions/0013-the-library.md)): films and shows from the
  shares' files, matched and illustrated by TMDB, rated by MDBList, with the user's own
  keys; a database and a picture cache on the box; Explore's lists of what is popular
  and top rated.
- **What a GPU UI needs** ([ADR-0012](decisions/0012-gpu-prerequisites.md), its three open
  points settled by the user; its first step, the GPU spike and `TERN_UI`, is built and
  awaits its run on the Pi): Mesa only in a GPU-UI image, buffers lent by the core, only
  finished UI frames shown, the video tap for glass, the fallback to the text UI, and a
  spike measured on the Pi first.
- **A core and a UI apart** ([ADR-0011](decisions/0011-core-and-ui-apart.md), a draft with six
  points open for the user): the sources are split into `sources/core` and `sources/ui`, a
  test guards the line between them, and the runtime is a library, `core/tern-host`, with a
  thin binary, browsing is the core's, `core/tern-api` holds the boundary's types, the
  settings are the core's, with their wording in the text UI, playback runs in sessions
  reported as events, the player's status and tracks are typed data the text UI words, and the
  front end runs on its own thread, named by the binary. The ten steps are done and the
  layering test has no exceptions; `TERN_UI` in the recipe and the GPU prerequisites come
  next, as their own decision (step 11).
- **On the Pi:** the user's first test session on the restructured images (2026-12-13) found
  skip keys taken by the overlay (fixed: journal, "Skip keys skip"), a stutter after a resume
  and sound late after a resume (fixed with hysteresis in the sync and an audio keep-alive,
  2026-12-14: journal, "Playback fixes from the first test session"; not heard on the Pi
  yet).
- **A repository of its own** (2026-12-14): Tern's files moved from the working repository
  they grew in into this one, MIT with seven files under the GPL, version 2
  ([README](../README.md#licence); journal, "A repository of its own").

## How much checking a change gets

The user, 2026-12-14: a round should take 10 to 15 minutes, with only the necessary checks.

- **Every commit** (seconds, in the main session): `fmt`, `clippy`, and a search of the diff
  for private details and secrets, which matters because the repository is public.
- **Tests:** the changed crate's tests while working; the whole suite once per round, before
  the commit. No looped runs and no artificial load unless a timing fault is being chased.
- **`tern-reviewer`:** only for a change where a mistake is costly and easy to miss:
  `unsafe` or binding code, the audio and video timing paths, anything that could write
  outside the box, a change to `tern-api`, a patch to LibreELEC, or a change of licence or
  history. One pass, and its fixes aren't reviewed again. Docs, tool crates (the GPU
  spike), the text UI's screens and small fixes get no reviewer.
- **`image-inspector`:** only when a recipe, a unit, a dependency or the distribution's
  options changed. Otherwise the image gets its checksum and build id read, and that's all.
- **After an update on the Pi:** one command (build id, `tern-shell` active, restarts).
- **Docs:** one short journal entry per round, in the round's own commit.

## Writing the knowledge base cheaply

The user, 2026-12-17: logging and journaling are shell appends, never a read first, and the big
files are read only when the user asks or earlier work must be referred back to (then `grep -n`
for the heading and `sed -n 'A,Bp'` for that range). One or two Bash calls per round do all of
it. Agents get the same rule in their briefs.

```sh
cd docs
# request (before the work starts) and journal entry: plain appends
cat >> requests.md <<'EOF'

## YYYY-MM-DD — Title

- "the user's words"
EOF
cat >> journal.md <<'EOF'

## YYYY-MM-DD — Title

What was done, with commits.
EOF
# topics row: goes above the footer sentence, so insert it with sed, not append
L=$(grep -n '^## YYYY-MM-DD — Title' journal.md | tail -1 | cut -d: -f1)
printf '%s\n' "| Topic | \`journal.md:$L\` YYYY-MM-DD — Title | [ADR or doc](x.md) | \`docs/logs/x.md\` |" \
  > "$CLAUDE_JOB_DIR/tmp/row"
n=$(grep -n '^Logs are named' topics.md | cut -d: -f1)
sed -i "$((n-2))r $CLAUDE_JOB_DIR/tmp/row" topics.md
# agent usage: tab-separated, one line per run
printf '%s\t%s\t%s\t%s\t%s\t%s\t%s\t%s\n' DATE AGENT MODEL EFFORT TOKENS TOOLS MIN TASK \
  >> logs/agent-usage.tsv
```

Also: run tests and builds quietly (`-q`, `| tail`) or through `package-builder`; look at a UI
render only when the UI changed; continue an agent with `SendMessage` for a follow-up instead of
spawning a cold one; give a brief exact files and a pass/fail check.

