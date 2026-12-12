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
