# Topic lookup

Find a topic here, then open its journal entry by heading or line (`journal.md:LINE`, from the
heading). Kept up to date with each journal entry: add or extend a row, then check the line
numbers. Full logs and agents' detailed findings go in `docs/logs/` (local only).

| Topic | Journal | Decisions & docs | Logs (local) |
| --- | --- | --- | --- |
| **Glass & performance** | | | |
| Replacing Kodi entirely; what LibreELEC and Kodi each do | `journal.md:5` 2026-12-11 — Pros and cons of replacing Kodi entirely | [considerations: Replacing Kodi entirely](considerations.md#replacing-kodi-entirely)<br>[overview.md](libreelec/overview.md) | `docs/logs/2026-12-11-kodi-replacement-libreelec-anatomy.md`<br>`docs/logs/2026-12-11-kodi-replacement-kodi-duties.md`<br>`docs/logs/2026-12-11-kodi-replacement-other-stacks.md` |
| No Kodi: `tern-shell`, Rust, milestone 0 | `journal.md:64` 2026-12-12 — No Kodi: the decision, the language, the team | [ADR-0008](decisions/0008-tern-shell-no-kodi.md)<br>[CLAUDE.md](../CLAUDE.md) | `docs/logs/2026-12-12-team-reconfigure.md` |
| `tern-shell` package, boot, SSH default, test media; playback recipe; pinned LibreELEC | `journal.md:87` 2026-12-12 — Kodi out of the image; the `tern-shell` package; the playback recipe | [ADR-0009](decisions/0009-libreelec-as-a-pinned-base.md)<br>[architecture.md](tern-shell/architecture.md)<br>[build.md](workflows/build.md) | `docs/logs/2026-12-12-os-no-kodi.md`<br>`docs/logs/2026-12-12-m0-playback-recipe.md` |
| Repository layout: pinned LibreELEC, patches, `make` and cargo commands | `journal.md:131` 2026-12-12 — LibreELEC as a pinned base; its tree leaves the branch | [ADR-0009](decisions/0009-libreelec-as-a-pinned-base.md)<br>[build.md](workflows/build.md) | `docs/logs/2026-12-12-pinned-libreelec.md` |
| `tern-shell` playback: decode, KMS, HDR, mode switching, A/V sync, passthrough | `journal.md:172` 2026-12-12 — Milestone 0 in code: playback, input and the test UI | [ADR-0008](decisions/0008-tern-shell-no-kodi.md)<br>[architecture](tern-shell/architecture.md) | `docs/logs/2026-12-12-m0-media-dev.md`<br>`docs/logs/2026-12-12-review-m0-playback.md`<br>`docs/logs/2026-12-12-m0-playback-recipe.md` |
| `tern-shell` input (keyboard, CEC), test UI, main loop | `journal.md:172` 2026-12-12 — Milestone 0 in code: playback, input and the test UI | [architecture](tern-shell/architecture.md) | `docs/logs/2026-12-12-m0-shell-dev.md` |
| Images without Kodi: builds and offline checks | `journal.md:227` 2026-12-12 — The first image without Kodi: `d8d8d85`<br>`journal.md:356` 2026-12-12 — Image `b7be7c6` on the Pi: the shares show their contents<br>`journal.md:437` 2026-12-12 — Image `d589b53` on the Pi: the first-playback changes | [build.md](workflows/build.md) | `docs/logs/2026-12-12-image-d8d8d85.md`<br>`docs/logs/2026-12-12-image-2a79401.md`<br>`docs/logs/2026-12-12-image-b7be7c6.md`<br>`docs/logs/2026-12-12-image-d589b53.md` |
| `tern-shell` on the Pi: first boot, probe of the TV and sound system | `journal.md:255` 2026-12-12 — First boot on the Pi; network shares are read-only by construction | | `docs/logs/2026-12-12-pi-first-boot.md` |
| Network shares: read-only mounts, automount, no writes by the program | `journal.md:255` 2026-12-12 — First boot on the Pi; network shares are read-only by construction | [build.md](workflows/build.md)<br>[architecture](tern-shell/architecture.md) | `docs/logs/2026-12-12-pinned-libreelec.md`<br>`docs/logs/2026-12-12-m0-media-dev.md` |
| Network shares: several shares, one mount each; the layout under `/storage/network` | `journal.md:309` 2026-12-12 — Image `2a79401` on the Pi; one mount per share; the TV waking after boot | [build.md](workflows/build.md) | `docs/logs/2026-12-12-pinned-libreelec.md` |
| Display hot-plug, a TV in standby at boot, EDID re-check | `journal.md:309` 2026-12-12 — Image `2a79401` on the Pi; one mount per share; the TV waking after boot | [architecture](tern-shell/architecture.md) | `docs/logs/2026-12-12-m0-media-dev.md`<br>`docs/logs/2026-12-12-pi-first-boot.md` |
| `tern-shell` on the Pi: first playback, the journal flood, journal size | `journal.md:381` 2026-12-12 — First playback on the Pi; audio by language, chapters, resolution match | — | `docs/logs/2026-12-12-pi-first-playback.md` |
| `tern-shell` audio track by language, chapter steps, display resolution follows content | `journal.md:381` 2026-12-12 — First playback on the Pi; audio by language, chapters, resolution match | [architecture.md](tern-shell/architecture.md) | `docs/logs/2026-12-12-m0-audio-chapters-resolution.md` |
| Network shares: NFS never below v3 (kernel without NFSv2) | `journal.md:381` 2026-12-12 — First playback on the Pi; audio by language, chapters, resolution match | [considerations.md](considerations.md) | `docs/logs/2026-12-12-nfs-min-version.md` |
| Sleep with the TV on the no-Kodi branch: off, the Pi stays awake | `journal.md:462` 2026-12-12 — The Pi stays awake with the TV off | [considerations.md](considerations.md)<br>[ADR-0007](decisions/0007-sleep-with-the-tv.md) | — |

Logs are named `docs/logs/YYYY-MM-DD-<topic>-<what>.md` (or `.log`), local only, never secrets.
