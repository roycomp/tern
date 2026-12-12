# Tern

Tern is a custom LibreELEC-based OS for the Raspberry Pi 5 only
(`DISTRO=Tern PROJECT=RPi DEVICE=RPi5 ARCH=aarch64`, passed by `tools/tern/libreelec.sh`, so
`make image` at the repository root builds it). Everything in LibreELEC's `AGENTS.md` and
`STANDARDS.md` applies: they are in the checkout, `libreelec/AGENTS.md` and
`libreelec/STANDARDS.md` (created by `make prepare` or any build).

**This branch (`study/replacing-kodi`) has no Kodi** (the user, 2026-12-12; ADR-0008).
LibreELEC is the only foundation; everything above it is Tern's own program, `tern-shell`,
written from scratch in Rust. `master` is the earlier, Kodi-based Tern; don't merge between
the two unless the user asks.

This repository holds only Tern's files (ADR-0009): `distributions/Tern/`, `packages/tern/`
(the program is `packages/tern/tern-shell/`), `tools/tern/`, the pin `libreelec.pin`, the
patches to LibreELEC's files `patches/libreelec/`, the `Makefile` and the docs. LibreELEC
itself is checked out at the pinned commit into the gitignored `libreelec/`, which Tern's
directories are copied into at each build; never edit it, change LibreELEC only through
`patches/libreelec/`. See `docs/workflows/build.md`.

## Knowledge base: keep it current

- Read `docs/README.md` first.
- Record each new request in `docs/requests.md` before working on it.
- Record what you did, with commits, in `docs/journal.md`, and add it to `docs/topics.md`, the
  topic lookup table into the journal, the decisions and the logs.
- Open questions go in `docs/considerations.md`; settled decisions in `docs/decisions/NNNN-*.md`.
- Never write secrets (passwords, keys, tokens) into the KB or commits.
- Keep the repo generic. Details of the user's own setup (addresses, share paths, region, local
  paths, account history) go only in `docs/private.md`, which git ignores.

## Working through subagents

Keep the main session's context small:
- Delegate broad searches, implementation and verbose runs (builds, tests, image checks,
  reviews) to subagents. Give each a specific scope, the relevant paths and a completion
  criterion, and ask for the most concise answer it can give.
- Full logs and detailed findings go in `docs/logs/YYYY-MM-DD-<topic>-<what>.md` (or `.log`):
  local only (`docs/.gitignore`), so they may hold private details of the user's setup but
  never secrets; everything committed still keeps private details in `docs/private.md`. Agents
  return paths or `file:line` refs; open them here only to settle a specific question.
- Stop everything you start (desktop Kodi, containers, background shells) once done.

## Working rules

- The user's live Pi (how to reach it: `docs/private.md`) is **read-only**: inspection only.
  Never write files, copy anything over, restart services or change state there. The one
  exception (the user, 2026-12-11): install a Tern update `.tar` on the Tern box and reboot it,
  with `tools/tern/pi.sh update`.
- **Tern never writes to a network share** (the user, 2026-12-12). Every share is mounted
  read-only (`ro`, with no way to configure it otherwise), and `tern-shell` opens media and
  directories for reading only. State that belongs to a file (resume points, watched marks,
  artwork, subtitles) is kept on the box, never next to the media.
- Keep all work and edits on this machine. Local commits are fine.
- **Never `git push`** any repository. The user pushes and flashes; Claude may only install
  updates on the Tern box (above).

## No Kodi

- Nothing of Kodi is built into the image or linked by Tern's program. LibreELEC's own Kodi
  package files stay in its checkout (`libreelec/`), untouched and unbuilt.
- Kodi's source (`../tern-xbmc`, and LibreELEC's Kodi patches) may be read to learn how a
  problem was solved, through the `reference-reader` agent (a dev agent looks into it itself
  only for one narrow fact a brief left open). Take the knowledge, not the code
  or the concepts: no copying, no line-by-line translation, no Kodi structures (windows,
  skins, add-ons, info labels) unless Tern needs them for its own reasons.
- `unsafe` Rust only in small binding modules behind safe wrappers, each block commented.
