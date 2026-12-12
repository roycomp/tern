# Requests log

Newest at the bottom. Each entry: date, what was asked (close to the user's words), and how it
was interpreted.

## 2026-12-11 — Pros and cons of replacing Kodi entirely

- Investigate fully replacing Kodi: how interlinked Kodi and LibreELEC are, and what each is
  responsible for in the whole system; what LibreELEC really is (just a very stripped-back
  Linux?) and whether it does anything custom Tern needs; whether Kodi does anything custom
  Tern needs beyond showing the UI, and if so whether there is a Kodi core to attach to
  (the earlier study says no).

## 2026-12-12 — Replace Kodi with Tern's own program (this branch)

- Work happens on `study/replacing-kodi` from now. Aim: remove Kodi completely and replace it
  with a lean, fast program of Tern's own; LibreELEC is the only foundation, everything above
  it is written from scratch. Kodi's source may be read for guidance on problems it has
  already solved, no more: no non-essential Kodi concepts are to be inherited.
- Consider the best language; would Rust be better than C/C++?
- Start with the bare minimum: 4K UHD HDR HEVC playing with hardware decoding on the Pi 5,
  with Dolby audio up to 5.1 TrueHD Atmos passed through losslessly to the sound system. HDR
  content switches the TV into HDR mode by itself, and the refresh rate follows the content
  so every frame is shown in step with the TV's refresh. CEC control on the Pi's first HDMI
  port (only that port is needed). A barebones UI, just to test these.
- Reconfigure the subagents for the new aim: rename, re-target, add or remove, for an
  efficient and effective team.

## 2026-12-12 — Tern's own repository, or its own OS?

- Does Tern need to change LibreELEC itself, or can the repository hold only Tern's files
  and pull a set LibreELEC commit at build time, taking new LibreELEC releases now and then?
  Or is there a point in doing what LibreELEC does inside the project, for an OS that is
  Tern's from top to bottom?
- Either way: prune everything this branch doesn't need, and start on the best course. If
  that is to drop LibreELEC too, rebuild the subagent team again; if LibreELEC stays, keep
  the team.

## 2026-12-12 — The test share's path; never write to network shares

- The user flashed the first image without Kodi (their own build of the same code,
  `c8649d7`); it runs and SSH is reachable.
  The test media doesn't show: the share path in the build options was wrong. The user gave
  the right export (in `docs/private.md`); it holds two folders, use those.
- Both are read-only on the server. Even so: "make sure that tern has no ability to write
  to nfs shares, or at the very least, will never try to do so."

## 2026-12-12 — The share's two folders are two exports

- After the update the share mounts read-only, but its two folders are empty:
  on the server they are separate exports below the one the user named. "Use those": mount
  each folder's export by itself (Claude's reading), so `TERN_MEDIA_MOUNT` takes a list.
- Seen in the same check: with the TV in standby at boot the program opens the display at
  a fallback mode and gets no CEC address. It must take the TV's mode and an address when
  the TV wakes.
