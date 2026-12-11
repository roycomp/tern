# Journal

Newest at the bottom. What was done, and the commits that did it.

## 2026-12-11 — Pros and cons of replacing Kodi entirely

Study only; nothing implemented, no code changed. Three agents: LibreELEC's anatomy in this
repo, what Kodi does for Tern besides the UI, other playback stacks on the Pi 5.

- **What LibreELEC is:** a build system that cross-compiles about 181 packages into one
  single-purpose image (glibc, systemd, a busybox initramfs): `KERNEL` and a read-only
  squashfs `SYSTEM` on the FAT `/flash`, a writable ext4 `/storage`, no package manager.
- **Its own work, which Tern needs:** the initramfs `init` (`.tar` updates, recovery, Tern's
  update guard); fs-resize, factory reset and backup restore; the Pi 5 kernel config, device
  trees, firmware, `config.txt`, rpi-eeprom and Mesa; FFmpeg with the Pi patch (24.6k lines:
  HEVC through the V4L2 request API, SAND frames); the network, Bluetooth, time, SSH, Samba
  and firewall services.
- **How the two are linked:** `MEDIACENTER` is one switch, and LibreELEC ships a distro
  without Kodi (`LEIoT`). With Kodi out, the image has no default target's program
  (`kodi.target` is `default.target`), no settings UI (the settings add-on runs inside Kodi,
  with the Wi-Fi passphrase and Bluetooth pairing agents; about 1,260 of its lines are free
  of Kodi and reusable, the D-Bus helpers and small system helpers, and about 6,000 are
  written against Kodi), and, as the packages stand, no FFmpeg or Mesa, which only Kodi
  pulls in. Tern's CEC wake units are ordered around `kodi.service`.
- **What Kodi does besides the UI:** it owns the display (DRM master, mode and HDR
  switching, the video plane), input, CEC, suspend, the audio device and passthrough, the
  library and scrapers, SMB and NFS, subtitles and Python add-ons. Kodi's own code on the
  Pi's path: video about 33k lines plus 5.8k of GBM and 11 Pi patches; audio 13.6k; library
  about 47k; filesystems 20k; settings and stream rules 20k; subtitles 8k; CEC 2.1k.
- **Hardest to redo on the Pi 5:** the video pipeline (only HEVC decodes in hardware, in a
  Pi-only frame layout; one atomic commit with the UI; the Pi patches fix start, seek and
  timestamps); audio passthrough (Kodi packs TrueHD and DTS-HD itself and doesn't use
  FFmpeg's `spdif` muxer; whether FFmpeg's packer, which mpv uses, copes with high-bitrate
  TrueHD wasn't tested); the library, by volume (a schema of 31 tables and 7 views, years of
  file-name rules). Low to medium: refresh-rate switching, subtitles with libass, shares.
  Easy: settings storage, power through logind.
- **Is there a Kodi core to attach to:** no, as the earlier study found; the libraries
  underneath (FFmpeg, libass, libcec, libsmbclient, libnfs, SQLite) are what can be reused.
- **Other stacks on the Pi 5:** FFmpeg's stateless HEVC decoding isn't upstream and the Pi's
  decoder driver isn't in mainline Linux, so every player rides the same downstream kernel
  and FFmpeg that LibreELEC ships. libmpv is closest: HDR metadata over DRM landed (merged
  2024-11, fixed up to 0.42.0 of 2026-11) for GPU-rendered video, not verified with video on
  its own plane; the Pi zero-copy hookup is an open pull request, there is no automatic
  refresh-rate switching, TrueHD passthrough on the Pi is untested, and Raspberry Pi doesn't
  support mpv. GStreamer is further behind. Two non-Kodi players have all of it in their
  source, with no Pi 5 report found for HDR or TrueHD: Raspberry Pi's VLC (40 patches) and
  the VDR `drmdevice` plugin, which ships in a LibreELEC-based image (VDRSternELEC).
- **Others who left Kodi:** Plex moved to mpv with about five core developers and mpv's main
  developer, and dropped its Pi build; Movian, one developer's own player, stopped in 2021.
- **Recommendation given:** don't replace Kodi now. The gain is control of the frame loop
  and no Kodi upkeep; the cost is redoing playback, passthrough, the library, the settings
  UI and CEC, losing add-ons, and writing and keeping the player's Pi-specific code alone,
  with no measurement yet that Kodi is what limits the Pi. If the question stays open, a
  small libmpv trial on a `MEDIACENTER=no` image (HEVC, HDR, TrueHD) would show whether it
  is possible at all.
- **Logs:** `docs/logs/2026-12-11-kodi-replacement-libreelec-anatomy.md`,
  `-kodi-duties.md`, `-other-stacks.md`. Open points: `considerations.md`, "Replacing Kodi
  entirely".
- **Review:** nothing blocking; eight accuracy fixes applied (among them: the video schema
  has 31 tables and 7 views, not the 43 one log gives; FFmpeg's TrueHD packer is untested,
  not known to fail).
- **Commits:** "docs: pros and cons of replacing Kodi entirely".
