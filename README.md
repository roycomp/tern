# Tern

Tern is a media-centre OS for the Raspberry Pi 5. This branch (`study/replacing-kodi`) holds
only Tern's own files: its program `tern-shell` (Rust, in `packages/tern/tern-shell/`), its
packages and distro settings, and its tools. The base is LibreELEC, taken at the commit named
in `libreelec.pin` when building; there is no Kodi.

- Build an image: `make image` (see [docs/workflows/build.md](docs/workflows/build.md)).
- What is decided and why: [docs/decisions/](docs/decisions/), starting with
  [ADR-0008](docs/decisions/0008-tern-shell-no-kodi.md) and
  [ADR-0009](docs/decisions/0009-libreelec-as-a-pinned-base.md).
- The knowledge base: [docs/README.md](docs/README.md).

Tern's own files are licensed GPL-2.0-or-later ([LICENSE](LICENSE)), as LibreELEC's are.
The image built from them contains software under other licences, FFmpeg in its
GPL-3.0-or-later build among them.
