# Tern

Tern is a custom LibreELEC-based OS for the Raspberry Pi 5 only
(`DISTRO=Tern PROJECT=RPi DEVICE=RPi5 ARCH=aarch64`, passed by `tools/tern/libreelec.sh`, so
`make image` at the repository root builds it). Everything in LibreELEC's `AGENTS.md` and
`STANDARDS.md` applies: they are in the checkout, `libreelec/AGENTS.md` and
`libreelec/STANDARDS.md` (created by `make prepare` or any build).

**Tern has no Kodi** (the user, 2026-12-12; ADR-0008). LibreELEC is the only foundation;
everything above it is Tern's own program, `tern-shell`, written from scratch in Rust.

This repository, on its branch `main`, holds only Tern's files (ADR-0009):
`distributions/Tern/`, `packages/tern/` (the program is `packages/tern/tern-shell/`),
`tools/tern/`, the pin `libreelec.pin`, the patches to LibreELEC's files `patches/libreelec/`,
the `Makefile` and the docs. LibreELEC itself is checked out at the pinned commit into the
gitignored `libreelec/`, which Tern's directories are copied into at each build; never edit
it, change LibreELEC only through `patches/libreelec/`. See `docs/workflows/build.md`.

## Knowledge base: keep it current

- Read `docs/README.md` first.
- Record each new request in `docs/requests.md` before working on it.
- Record what you did, with commits, in `docs/journal.md`, and add it to `docs/topics.md`, the
  topic lookup table into the journal, the decisions and the logs.
- Open questions go in `docs/considerations.md`; settled decisions in `docs/decisions/NNNN-*.md`.
- Never write secrets (passwords, keys, tokens) into the KB or commits.
- Keep the repo generic. Details of the user's own setup (addresses, share paths, region, local
  paths, account history) go only in `docs/private.md`, which git ignores. Leave out of quoted
  requests what says where the user is or what they own. `tools/tern/private-check.py` checks
  every push (its terms: the gitignored `docs/private-terms.txt`; add to them, never commit them).

## Working through subagents

Keep the main session's context small:
- Delegate broad searches, implementation and verbose runs (builds, tests, image checks,
  reviews) to subagents. Give each a specific scope, the relevant paths and a completion
  criterion, and ask for the most concise answer it can give.
- Full logs and detailed findings go in `docs/logs/YYYY-MM-DD-<topic>-<what>.md` (or `.log`):
  local only (`docs/.gitignore`), so they may hold private details of the user's setup but
  never secrets; everything committed still keeps private details in `docs/private.md`. Agents
  return paths or `file:line` refs; open them here only to settle a specific question.
- Stop everything you start (containers, background shells, test binaries) once done.

## Spending tokens on the knowledge base (the user, 2026-12-17)

`docs/journal.md` is about 180 KB; `topics.md`, `requests.md` and `considerations.md` are each
20 to 30 KB, and `docs/logs/` is hundreds of MB. They are written to, not read.
- **Write with a shell append**, never with Edit or Write on these files, and never read a
  file first in order to append to it. Do all of a round's writes (request, journal entry,
  topics row, `agent-usage.tsv` line) in one or two Bash calls. Recipes:
  [docs/README.md](docs/README.md#writing-the-knowledge-base-cheaply).
- **Do not read** `journal.md`, `requests.md`, `topics.md`, `considerations.md`, `handoff.md`'s
  older material or anything in `docs/logs/` unless the user asks about them or earlier work
  has to be referred back to. Then find it first (`grep -n` in `topics.md`, then `sed -n
  'A,Bp'` on the journal entry) and read only that range; never the whole file. Agents are
  told the same.
- Builds and test runs are quiet (`-q`, `| tail`) or go to `package-builder`; look at a UI
  render only when the UI changed; continue an agent with `SendMessage` for a follow-up rather
  than spawning a cold one; brief agents with exact files and a pass/fail check.

## Working rules

- The user's live Pi (how to reach it: `docs/private.md`) is **read-only**: inspection only.
  Never write files, copy anything over, restart services or change state there. The one
  exception (the user, 2026-12-11): install a Tern update `.tar` on the Tern box and reboot it,
  with `tools/tern/pi.sh update`.
  Second exception (the user, 2026-12-18): a box that stays unreachable (at least 10 minutes
  after an update reboot) may be power-cycled once with `tools/tern/plug.py cycle`, which
  switches only its smart plug through Home Assistant (`docs/private.md`); tell the user.
  Nothing else in Home Assistant is written.
- **Tern never writes to a network share** (the user, 2026-12-12). Every share is mounted
  read-only (`ro`, with no way to configure it otherwise), and `tern-shell` opens media and
  directories for reading only. State that belongs to a file (resume points, watched marks,
  artwork, subtitles) is kept on the box, never next to the media.
- **No image builds on my own** (the user, 2026-12-17, replacing the 2026-12-10 leave): run
  `make image` only when the user asks for an image, or asks to update the Pi (an update
  needs a build). Never build one after a change by habit.
- **Reviews are batched** (the user, 2026-12-17): `tern-reviewer` runs once every 20
  commits, over all of them together, and once just before a push the user asks for; not
  after each feature. See `docs/README.md`, "How much checking a change gets".
- Keep all work and edits on this machine. Local commits are fine.
- **Never `git push`** any repository. The user pushes and flashes; Claude may only install
  updates on the Tern box (above).

## No Kodi

- Nothing of Kodi is built into the image or linked by Tern's program. LibreELEC's own Kodi
  package files stay in its checkout (`libreelec/`), untouched and unbuilt.
- Kodi's source (upstream's, fetched when needed into the gitignored `.work/reference/xbmc`, and
  LibreELEC's Kodi patches) may be read to learn how a problem was solved, through the
  `reference-reader` agent (a dev agent looks into it itself only for one narrow fact a brief left
  open). Take the knowledge, not the code or the concepts: no copying, no line-by-line translation,
  no Kodi structures (windows, skins, add-ons, info labels) unless Tern needs them for its own
  reasons.
- `unsafe` Rust only in small binding modules behind safe wrappers, each block commented.
