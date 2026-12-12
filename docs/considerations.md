# Considerations: open questions and options being weighed

Nothing here is decided. When something is settled, write an ADR in `decisions/` and trim it
here.

## Tracking upstream

- `master`: keep Tern's delta a small commit stack rebased onto `upstream/master`. This
  branch: move the pin in `libreelec.pin` instead (ADR-0009, `libreelec-sync`).

## Images people other than the user flash

- **Build paths in the image:** like any LibreELEC build, the image carries the build checkout's
  absolute path, compiled into about 120 files (Python's sysconfig, `.pyc` files, binaries). It
  names the build user's home directory. That doesn't matter for the user's own images. Before
  publishing images, build from a neutral path (for example a dedicated build user or
  `/build/tern`) or look into LibreELEC's reproducible-build options.
  `tern-shell` has them too (2026-12-12): 21 paths from Rust's standard library as LibreELEC's
  `rust:host` builds it, which the recipe can't remap; a neutral build path covers these as well.

## Replacing Kodi entirely

**Decided 2026-12-12 for this branch: Kodi is replaced (ADR-0008).** What follows is the
2026-12-11 study's weighing, kept as the list of what the decision takes on; its "cheap
test" became milestone 0.

- **For:** Tern's own frame loop, threads and image handling; nothing of Kodi's to follow or
  work around; a smaller image.
- **Against:**
  - playback on the Pi 5, HD-audio passthrough and the library have to be redone or taken
    from libmpv, which Raspberry Pi doesn't support and which lacks the Pi decoder hookup;
  - the OS loses its settings UI and first-boot wizard, which run inside Kodi;
  - add-ons go (scrapers, subtitle services, anything from Kodi's repository); the remote
    apps go too, with Kodi's JSON-RPC;
  - the Pi-specific player code that Raspberry Pi's and LibreELEC's developers keep working
    in Kodi becomes Tern's to write and keep (the kernel and FFmpeg Pi patches still come
    with LibreELEC);
  - most of Tern's skin and fork code is written against Kodi and doesn't carry over;
  - the GPU cost of the glass stays the same.
- **What stays whichever way:** LibreELEC as the OS (boot, updates, Pi enablement, FFmpeg,
  services), the libraries under Kodi, Tern's CEC wake tool, the logic of the ratings and of
  the sleep rules.
- **A cheap test, if wanted:** an image built with `MEDIACENTER=no` and a libmpv program
  that plays one 4K HDR HEVC file with TrueHD passthrough and a mode switch. If any of the
  three fails, replacement is off the table for now.
- **Licences to check before a library of Tern's own:** TMDB is for non-commercial use with
  a cache limit and its logo shown; TheTVDB needs a licence or a per-user subscription;
  OpenSubtitles limits downloads per day.
