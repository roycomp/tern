# Tern

Tern is a media-centre OS for the Raspberry Pi 5. This repository holds only Tern's own
files: its program `tern-shell` (Rust, in `packages/tern/tern-shell/`), its packages and
distro settings, and its tools. The base is LibreELEC, taken at the commit named in
`libreelec.pin` when building; there is no Kodi.

- Build an image: `make image` (see [docs/workflows/build.md](docs/workflows/build.md)).
- What is decided and why: [docs/decisions/](docs/decisions/), starting with
  [ADR-0008](docs/decisions/0008-tern-shell-no-kodi.md) and
  [ADR-0009](docs/decisions/0009-libreelec-as-a-pinned-base.md).
- The knowledge base: [docs/README.md](docs/README.md).

## Licence

Tern's own files are licensed MIT ([LICENSE](LICENSE)). Eight files are adapted from
LibreELEC's and stay under the GPL, version 2 ([LICENSES/GPL-2.0.txt](LICENSES/GPL-2.0.txt));
each says so in its header and names the LibreELEC file it comes from:

- the patches 0001-0003 in `patches/libreelec/` and `packages/tern/tern-system/package.mk`:
  GPL-2.0-or-later, as their LibreELEC files say (the `tern-system` package itself is
  GPL-2.0-only: it installs LibreELEC's backup-restore, which is);
- `distributions/Tern/options`, and `tern.target` and `tern-sshd-defaults.service` in
  `packages/tern/tern-shell/system.d/`, and `tern-network-wait.service` in
  `packages/tern/tern-sources/system.d/`: GPL-2.0-only, because their LibreELEC files carry
  no licence header of their own.

`patches/libreelec/0004-…` adds an FFmpeg patch to LibreELEC's ffmpeg package; it changes a
file of the Raspberry Pi's FFmpeg code that is MIT-licensed (John Cox's), and stays MIT with
that file's copyright line.

The image a build produces contains LibreELEC's packages under their own licences; FFmpeg,
which `tern-shell` links, is built there as GPL-3.0-or-later.
