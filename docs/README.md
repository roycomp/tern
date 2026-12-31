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
| [workflows/wireguard.md](workflows/wireguard.md) | WireGuard for the whole box: giving a config, what goes through it, when it doesn't connect |
| [tern-shell/architecture.md](tern-shell/architecture.md) | Tern's own program: crates, owners and the contracts between them |

## Repositories

| Repo | Local clone | Role |
|---|---|---|
| `roycomp/tern` | `tern/` | This repository, branch `main`: Tern's files only, with LibreELEC at the commit in `libreelec.pin`, checked out into the gitignored `libreelec/` by `make prepare` or any build (ADR-0009, [build.md](workflows/build.md)) |
| Kodi's source | upstream's, fetched when needed into the gitignored `.work/reference/xbmc` | Read for knowledge only, through the `reference-reader` agent, whose brief names its path (ADR-0008); nothing of it is built or copied |

## Project subagents

Defined in `.claude/agents/` (each file has its scope, rules, model and effort in its
frontmatter; the harness lists their descriptions, so this table is not repeated there). Formed
2026-12-12 for `tern-shell` and a LibreELEC base with no Kodi
([ADR-0008](decisions/0008-tern-shell-no-kodi.md)); `ui-dev` joined 2026-12-13
([ADR-0011](decisions/0011-core-and-ui-apart.md)); models set 2026-12-17 to spend fewer tokens,
pinned by full model ID 2026-12-21 (Opus 5.6, Sonnet 5.6, Fable 5.2).

| Model, effort | Agents |
|---|---|
| Opus 5.6, xhigh | `media-dev`, `shell-dev` (timing, bindings, the API, the database), `ui-dev`, `libreelec-sync` (the base) |
| Sonnet 5.6, xhigh | `os-dev`, `reference-reader`, `coder` |
| Sonnet 5.6, medium | `package-builder`, `image-inspector`, `pi-inspector` |
| Fable 5.2, xhigh | `tern-reviewer` (the last guard for secrets, private details and Kodi code) |

Every agent carries the rules: full findings go to `docs/logs/`, the reply is terse with
`file:line` refs, nothing is pushed, the Pi is only read, the big KB files are not read. `coder`
takes what fits a short brief with exact files and a pass/fail check; anything needing judgement
goes to the specialist. Agents can't start agents: when one needs to know how Kodi, the kernel
or FFmpeg solved something, the main session asks `reference-reader` and passes its brief on.
Each run's tokens go in the local `docs/logs/agent-usage.tsv` (date, agent, model, effort,
tokens, tool uses, minutes, task), from the figures the harness reports when a run ends.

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

No Kodi since 2026-12-12 ([ADR-0008](decisions/0008-tern-shell-no-kodi.md)): Tern's own program
`tern-shell` (Rust) runs on a pinned LibreELEC
([ADR-0009](decisions/0009-libreelec-as-a-pinned-base.md)), core and UI apart
([ADR-0011](decisions/0011-core-and-ui-apart.md)), the GPU UI behind `TERN_UI`
([ADR-0012](decisions/0012-gpu-prerequisites.md)), settings kept on the box
([ADR-0010](decisions/0010-settings-store-and-auto.md)), the library
([ADR-0013](decisions/0013-the-library.md)), media sources set in Settings
([ADR-0014](decisions/0014-media-sources-in-settings.md)), requests sent to Radarr and Sonarr
([ADR-0015](decisions/0015-requests-to-radarr-and-sonarr.md)), Radarr and Sonarr telling Tern
about imports and deletions ([ADR-0016](decisions/0016-radarr-and-sonarr-tell-tern.md)), and
setup from a phone with a first-boot wizard and SSH's choice
([ADR-0017](decisions/0017-phone-setup-first-boot-and-ssh.md)), both built, not yet tried on
the Pi; a film's versions and its collection in its films' place
([ADR-0018](decisions/0018-versions-and-collections.md)), the core's part built;
every update passes a gate before it is installed ([ADR-0019](decisions/0019-update-gate.md)); and
WireGuard for the whole box ([ADR-0020](decisions/0020-wireguard-for-the-whole-box.md)); subtitles found
online ([ADR-0021](decisions/0021-subtitles-found-online.md)); Up next and a skip for intros
([ADR-0022](decisions/0022-up-next-and-skip-intro.md)); a weekly backup restored in parts
([ADR-0023](decisions/0023-weekly-backup.md)); sleep and wake with the TV
([ADR-0024](decisions/0024-suspend-with-the-tv.md)); file sharing behind SSH's login
([ADR-0025](decisions/0025-file-sharing-with-the-ssh-login.md)). Tern's repository is MIT with ten
files under the GPL version 2 ([README](../README.md#licence)). What has run on the Pi, what has not and what is
next: [handoff.md](handoff.md); the history: [journal.md](journal.md) via [topics.md](topics.md).

## How much checking a change gets

The user, 2026-12-14: a round should take 10 to 15 minutes, with only the necessary checks.

- **Every commit** (seconds, in the main session): `fmt`, `clippy`, and a search of the diff
  for private details and secrets, which matters because the repository is public.
- **Tests:** the changed crate's tests while working; the whole suite once per round, before
  the commit. No looped runs and no artificial load unless a timing fault is being chased.
- **`tern-reviewer`** (the user, 2026-12-17): not per change. One batched pass over the
  unreviewed commits once every 20 commits (count with `git log --oneline <last reviewed>..`;
  note the last reviewed commit in the journal), and one just before a push the user asks
  for. Its brief lists the risky areas to read hardest: `unsafe` or binding code, the audio
  and video timing paths, anything that could write outside the box, secrets or typed text
  reaching logs, `tern-api`, a patch to LibreELEC, licence or history. Fixes it asks for
  aren't reviewed again. Docs, tool crates and the text UI's screens are skimmed only.
- **`image-inspector`:** only when a recipe, a unit, a dependency or the distribution's
  options changed. Otherwise the image gets its checksum and build id read, and that's all.
- **After an update on the Pi:** one command (build id, `tern-shell` active, restarts).
- **One commit a round** (the user, 2026-12-30: far too many commits): everything a round of requests changed, code, tests
  and docs together, committed once its checks have passed. No commit for the docs alone; what comes after (an image
  installed, a follow-up) waits for the next one. A second commit only for work that has nothing to do with the first.
- **Docs:** one short journal entry per round, in the round's own commit (which can't name its own id: leave it out).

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

