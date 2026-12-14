# ADR-0009: LibreELEC as a pinned base, not a fork and not rewritten

- **Status:** accepted, 2026-12-12. The user asked which course is best and to start on it;
  the choice below is Claude's, for the user to reverse. Done the same day (journal,
  "LibreELEC as a pinned base"), with two differences from the text below: Tern's
  directories are copied into the checkout on each build, not linked, and the private
  options file is read in place, never copied.
- **Replaces:** ADR-0008's point that LibreELEC's Kodi package files stay in the tree.

## Context

Until then Tern's repository was a fork of LibreELEC: its whole tree, with Tern's files added
and a few of LibreELEC's files edited. With Kodi gone (ADR-0008) the user asked whether Tern
still has to change LibreELEC at all, whether the repository could hold only Tern's files and
take LibreELEC at a set commit when building, or whether Tern should do everything LibreELEC
does itself.

What Tern changes in LibreELEC's own files, measured against the LibreELEC commit Tern was then
based on (2026-12-07, the first value of `libreelec.pin`): five files, 37 lines
(`config/options`, the `init` and `fs-resize` scripts, `packages/linux/package.mk`,
`projects/RPi/options`). Everything else of Tern's is in its own directories. LibreELEC's build
system accepts the build, source and target directories from the environment (`BUILD_DIR`,
`SOURCES_DIR`, `TARGET_DIR`).

## Decision

### Tern's repository holds only Tern

- LibreELEC's tree leaves Tern's repository, which keeps `distributions/Tern/`,
  `packages/tern/`, `tools/tern/`, the docs, and a small set of patches for the LibreELEC
  files Tern has to change (`patches/libreelec/`), fewer where a setting passed to the build
  does the same.
- A pin file names LibreELEC's repository and one commit. The build fetches that commit into
  a directory git ignores, copies Tern's directories into it, applies the patches and runs
  LibreELEC's build there, with the build, source and target directories kept in Tern's
  repository root.
- Taking a newer LibreELEC is: change the pin, re-apply the patches (fixing any that no
  longer apply), build, check the image. No rebase, no merge conflicts in files Tern never
  touched.

### Tern does not rebuild what LibreELEC does

LibreELEC is not a Linux distribution Tern sits on at run time; it is the recipe set that
builds the image from source: the toolchain, about 180 packages, the Pi 5 kernel
configuration and firmware, the FFmpeg build with the Pi's decoder patch, the boot and
update scripts. Writing that again would give the same image with Tern's name on every file
and the upkeep of all of it (each kernel, firmware and FFmpeg bump that LibreELEC's
developers make and test today), for no gain in speed or leanness on the box: nothing of
LibreELEC's runs in the foreground, and the packages Tern doesn't need are already left out
by the image's own options. What is worth owning is the program, and that is ADR-0008.

Revisit if LibreELEC drops the Pi 5, or if Tern needs something its build system can't be
patched to do.

## Consequences

- The repository becomes small and all Tern's. Its history still contained LibreELEC's
  until the user started a fresh repository from it, which this layout made possible: this
  one, on 2026-12-14.
- A first build needs the network (to fetch LibreELEC at the pin) or a local copy of it.
- The patches are a place where a LibreELEC change can break the build; the fewer the
  better, and each says why it exists.
- `libreelec-sync`'s work changes from rebasing to moving the pin. The rest of the team
  stays as it is.
