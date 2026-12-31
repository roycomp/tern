# Tern

Tern is a media-centre OS for the Raspberry Pi 5. It boots straight into its own program,
`tern-shell`, written from scratch in Rust, on top of a minimal LibreELEC base. There is no
Kodi.

This repository holds only Tern's own files: `tern-shell` (in `packages/tern/tern-shell/`),
its packages and distro settings, its tools and its docs. LibreELEC is fetched at the commit
named in `libreelec.pin` when building and is never edited, only patched through
`patches/libreelec/`.

## What it does

- **A library from your network shares and USB drives**, matched on TMDB, with posters,
  logos, backdrops, ratings (IMDb, Rotten Tomatoes and others through MDBList), resume
  points and watched marks. Shares are mounted read-only: Tern never writes next to your
  media.
- **Playback on the Pi 5's hardware decoder**, HEVC up to 4K with HDR, the display
  switched to the film's frame rate and HDR mode, and Dolby audio (AC-3, E-AC-3, TrueHD
  with Atmos) passed through bit-exact to a sound system.
- **A GPU home screen** (OpenGL ES on the Pi's V3D), for a TV remote over HDMI-CEC or a
  keyboard: Home, Movies, TV, Explore and search, a details page with the file's technical
  information, and an on-screen player.
- **Explore**: what's popular, top rated and new on TMDB, with where to stream it.
- **Radarr and Sonarr**: request a film or a show's seasons from Explore or search, see
  their download state, and, once you confirm it in Settings, let them tell Tern about new
  and deleted files so the library follows within seconds.
- **Setup from your phone**: the first-boot wizard (and Settings) shows a QR code; a small
  page, open only while that screen is up, takes your API keys, shares and SSH choice.

## Building

You need a Linux machine with LibreELEC's build dependencies (see its `README.md` once
fetched) and plenty of disk space; the first build takes hours, later ones minutes.

```sh
make image                  # Tern with its Home screen
TERN_UI=text make image     # the minimal one: the core's text front end, no GPU libraries
make generic                # Tern without your build-options (below), named -generic
```

The image (`.img.gz`, for a fresh SD card) and the update file (`.tar`) land in `target/`,
their names ending in the front end (`-home`, `-text`).

Optional: a gitignored `build-options` file at the repository root presets settings in the
image (`TERN_UI`, which there wins over the environment, the TMDB, MDBList and
OpenSubtitles keys, Radarr's and Sonarr's addresses and keys, the shares, the audio language). Anything left empty is set on the box instead. **An image
built with keys is personal: don't share it;** `make generic` builds one without them.

More: [docs/workflows/build.md](docs/workflows/build.md).

## Installing and updating

Flash the `.img.gz` to an SD card (for example with Raspberry Pi Imager) and boot the Pi 5.
To update an installed box, copy the `.tar` into its `/storage/.update/` and reboot; the
developer's helper `tools/tern/pi.sh update <file.tar>` does that over SSH.

SSH can be turned on or off in the first-boot wizard. Its default login is `root` / `tern`:
change the password (the wizard offers to). The box's file shares take the same login and no
guests, whether SSH is on or off.

## Documentation

- What is decided and why: [docs/decisions/](docs/decisions/), starting with
  [ADR-0008](docs/decisions/0008-tern-shell-no-kodi.md) and
  [ADR-0009](docs/decisions/0009-libreelec-as-a-pinned-base.md).
- The design of the home screen: [docs/ui/design.md](docs/ui/design.md).
- The knowledge base: [docs/README.md](docs/README.md).

## Data sources

This product uses the TMDB API but is not endorsed or certified by TMDB. Streaming and
rental availability is provided by JustWatch through TMDB. Ratings are provided by
[MDBList](https://mdblist.com/), subtitles found online by
[OpenSubtitles.com](https://www.opensubtitles.com/). Contains data from
[IntroDB](https://introdb.app/) (intro and credits times), available under the
[ODbL](https://opendatacommons.org/licenses/odbl/1-0/), which needs no key. The others need your
own free API key (TMDB is required, the rest optional), and their terms apply: Tern is for personal, non-commercial
use.

## Licence

Tern's own files are licensed MIT ([LICENSE](LICENSE)). Ten files are adapted from
LibreELEC's and stay under the GPL, version 2 ([LICENSES/GPL-2.0.txt](LICENSES/GPL-2.0.txt));
each says so in its header and names the LibreELEC file it comes from:

- the patches 0001-0003 in `patches/libreelec/`, `packages/tern/tern-system/package.mk` and
  `distributions/Tern/packages/samba/config/smb.conf`: GPL-2.0-or-later, as their LibreELEC
  files say (the `tern-system` package itself is GPL-2.0-only: it installs LibreELEC's
  backup-restore, which is);
- `distributions/Tern/options`, and `tern.target` and `tern-sshd-defaults.service` in
  `packages/tern/tern-shell/system.d/`, and `tern-network-wait.service` and
  `tern-share-wait.service` in `packages/tern/tern-sources/system.d/`: GPL-2.0-only, because
  their LibreELEC files carry no licence header of their own.

`patches/libreelec/0004-…` and `0005-…` each add an FFmpeg patch to LibreELEC's ffmpeg package;
each changes a file of the Raspberry Pi's FFmpeg code that is MIT-licensed (John Cox's and Paul
Kocialkowski's), and stays MIT with that file's copyright line.

`packages/tern/tern-shell/sources/core/tern-library/src/introdb/gunzip.rs` holds two functions
rewritten in Rust from zlib's `contrib/puff/puff.c` (Mark Adler), under the zlib licence, whose
notice is in its header.

The image a build produces contains LibreELEC's packages under their own licences; FFmpeg,
which `tern-shell` links, is built there as GPL-3.0-or-later.
