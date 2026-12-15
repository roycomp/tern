# Tern's UI: design

The design of Tern's real UI, as the user gives it. It is a start (2026-12-14) and grows as
the user adds to it. What the GPU can afford is in
[ADR-0012](../decisions/0012-gpu-prerequisites.md); the UI is drawn at 1080p and 60 Hz, and
smoothness and responsiveness come before effects.

## Design language

- **Glass everywhere:** every panel, pill, button and pane is glass.
- **Refraction:** glass bends and blurs whatever is beneath it, with a rim light and a
  specular highlight, as liquid glass does on iOS and tvOS 26 and 27. Over video too; if
  that can't be kept smooth, the fallback is a still transparent layer with a painted
  highlight that doesn't react to what is beneath. Glass on glass affects the glass
  beneath it: a menu over a pane, a focused capsule on a bar or a list, a list over the
  Settings pane bend and frost the lower glass and what is on it, not just the background
  (at 0 % frost the lower panel shows through, bent; at 100 % it is frosted like the
  rest).
- **The lens** (after two references the user gave, 2026-12-15): each piece of glass is a
  thick slab whose rim is rounded over, a bevel about a third of half its smaller side wide
  (34 px at most), following its own outline, capsule ends and G2 corners included.
  Through the flat middle what is beneath shows nearly in place, a touch magnified, frosted
  and tinted; through the bevel the view bends steeply inward, past the middle towards the
  far side, easing in from the flat, so the rim shows what lies under the opposite part of
  the glass, mirrored: the top edge a thin line of what is under the bottom, the bottom edge
  what is above, then back to what is right behind. A rounded end bends round its own
  centre, so what lies under it is wrapped round the end as one unbroken band, brightest at
  the rim. The rim is always soft, a glow even through clear glass, never crisp mirrored
  words. The bevel gathers light: what it bends in keeps its colour and is a little
  brighter, while the flat is frosted; dark beneath leaves the rim neutral with only its thin
  light line (brightest top left). Words beneath go through the same lens. The bevel's tilt
  is lit from the top left, darker where it turns away, and a soft shadow lies under the
  glass. The numbers are in `ui/home/src/lens.rs`; `shot glass-ref` and `glass-ref2` draw the
  references' set-ups.
- **Corners:** G2 (curvature-continuous) curves on every rounded shape, never a plain arc.
- **Capsules:** a bar, pill, button or row that is long and low has ends rounded over
  from top to bottom with no flat side, and still G2: the curvature falls to zero where an
  end meets the straight side, which a true half circle's does not. No G1 joins anywhere.
- **Type and icons:** clean and minimal, in the manner of iOS (the user, 2026-12-15).
  - **Type:** the user asked for Segoe UI Light or Semilight; Segoe UI can't be shipped,
    so Home uses Selawik, Microsoft's open family metric-compatible with it (SIL OFL 1.1,
    release 1.01): Light for large titles (the hero's, a pane's), Semilight for body text
    and labels, Semibold for row titles. Selawik carries no kerning.
  - **Icons:** Phosphor (MIT, 2.0.8): the regular weight in the top bar, the fill weight
    for the focused item and the tab shown, and for Play and Pause.
- **Frost:** one setting, *Glass frost* (0 to 100 %, the core's `ui.glass_frost`, default
  50 %), sets how frosted every piece of glass is: at 100 % fully blurred and tinted, at
  0 % nearly clear (barely blurred, a faint tint) but still glass (the bend, the rim of
  light, the specular).
- **Control:** the TV remote's direction keys, OK and Back over CEC, or a USB keyboard and
  mouse. No gamepads.

## Home

Tern boots into Home with the Movies tab open.

### The top bar

Left to right: **Search, Movies, TV, Explore**; at the far right **Settings, Power**. Each
is an icon.

- Moving the selection up into the bar highlights an icon, which widens smoothly to show
  its word ("Movies", "TV" and so on).
- Moving the selection from one tab to the next changes the tab shown below.
- OK on an icon acts:

| Icon | Moving onto it | OK |
|---|---|---|
| Search | shows the Search tab | opens a keyboard to search the media |
| Movies | shows the Movies tab | opens the full movie library, sortable in several ways |
| TV | shows the TV tab | opens the full TV library, sortable in several ways |
| Explore | shows the Explore tab (a placeholder for now) | puts the selection down into the tab's main area |
| Settings | (no tab) | opens Settings, a view of its own outside Home |
| Power | (no tab) | drops down a list: Update library, Reboot, Shut down |

### The Movies tab

Top to bottom:

1. **The hero view:** one random movie at a time, changing about every 5 s (the time is a
   setting). It shows the movie's logo, its details beneath (year, runtime, rating,
   genres and a line of plot), and under those two buttons, **Play** and **Details**.
   - While the selection is on the hero view it holds its title.
   - Left and Right there step back and forward through the titles shown recently.
2. **Resume:** movies in progress; the row is absent when there are none.
3. **Recently added.**
4. **Top of the last 12 months:** movies released in that time, ranked by the ratings
   provider chosen in Settings.

Each row scrolls to the right through about 50 titles.

Up from the first row goes to the hero's buttons, and from there to the top bar.

### The TV tab

The same as Movies, except the first row, **Resume / Continue**, which joins two cases:

- **An episode stopped partway:** it shows with a progress bar matching how far it got; OK
  resumes it where it stopped.
- **Several series in progress:** one entry per series, the most recent first.
- **Nothing unfinished:** the series watched last shows with its poster, fanart or image
  and a **Continue** label; OK plays the episode after the last one watched.

## The full library (Movies, TV)

Opened by OK on the Movies or TV icon. Sortable by title, year, date added, rating and
runtime.

## Search

Opened by OK on the Search icon: a keyboard on the left, and on the right the results,
which change as the user types.

## Explore

A placeholder for now. Until it has something to explore, it shows the places (network
shares, the SD card's videos, USB drives) as a row of tiles; OK opens one in the folder
browser, so every file is reachable as in the text UI.

## The folder browser

OK on a folder tile (or on a place on Explore) opens it under the bar in place of the tab:
the path as a breadcrumb (where it began, the folders above, then the folder's name in
large type) and the folder's entries as a grid of tiles, five a row, scrolling to keep the
focus whole and fading out under the breadcrumb; a folder's tile carries a small "Folder"
capsule. OK on a folder opens it below; OK or Play on a video plays it; Back goes up a
folder, and from the first back to the tile it was opened from. A listing that fails says
why; OK asks again. When the file ends, Home is back in the browser where it was. Play on a
folder tile (not OK) still plays its first video.

## The player

Over the video, glass is for now the still translucent fallback (no tap sampled), dark
enough that white text reads over a bright picture. The keys are the text UI's, as the user
arranged them (2026-12-13):

- **OK** (or Play/Pause) while playing pauses at once and brings up the overlay; it stays
  while paused. Info shows or hides it without pausing; it goes 5 s after the last key while
  playing (never while a list is open).
- **Left/Right** with nothing up skip 10 s back and on, **Up/Down** step chapters (or 60 s in
  a file without chapters), fast forward and rewind 10 s, skip keys 60 s: each brings up only
  the thin bar (a glass capsule with a white fill, the times over it, the chapter after a
  chapter step) for 3 s, never the overlay, so presses keep skipping; the bar shows where the
  skips go at once.
- **The overlay:** a glass panel at the bottom: the title and the state, the chapter, the
  file's facts in two columns (video: codec, size, rate, depth, HDR kind; audio: language,
  format, channels, passed through or decoded and why; subtitles; the TV's mode; the
  decoder; the frames shown, dropped and repeated, A/V), the progress with its times, and the
  controls Play/Pause, Audio, Subtitles, Chapters, Stop (those the file has), moved along
  with Left/Right. OK acts; Audio, Subtitles and Chapters open a list above the button (Up/Down
  move, OK chooses, Back closes; what plays is marked with a dot, what can't play is dimmed
  and says why). Subtitles' list starts with Off, then Forced only, then each track. Choosing
  applies through the core and the overlay follows its answer. The remote's audio and
  subtitle keys (green, yellow) step the tracks and show the overlay on that button.
- **Back** closes a list, then the overlay; with nothing up it stops the file and Home is back
  where it was. Stop stops at once.
- **Messages** at the top of the frame: why a file stopped (the TV's standby, another input,
  a mode the TV no longer takes), why it couldn't play, a fallback (no sound, SDR, the TV's
  usual mode), a track the core refused.

## Settings

A glass pane over Home, opened by OK on the Settings icon. It shows every setting the core
has (through `tern-api`'s settings, nothing else), and the old Kodi and LibreELEC settings
Tern has nothing for yet, where they used to be (Home's copy of the settings catalogue).

- **Layout:** the sections as a column on the left (each with its count of active
  settings; sections with none dimmed); the chosen section's rows on the right, scrolling
  under a fade: **Active** first, by category (an Auto group under its heading with where
  its values come from, its switch first, its members indented), then **Inactive**, the old
  settings dimmed with their old default. Rows are capsules; the focus is a lens of brighter
  glass that glides; the line under the rows says what the focused row does or why it can't
  be changed.
- **Keys:** in the column Up/Down choose a section, Right or OK go into its rows, Back or Left
  close Settings. In the rows Up/Down move, and **Left goes back to the column, Right does
  nothing: neither ever changes a setting** (the user, 2026-12-15); Back returns to the
  column too. OK changes the focused row:
  - a switch (an Auto switch too) toggles;
  - a choice, a text's suggestions or the allowed modes open a small glass list (Up/Down
    move, OK picks or switches a mode, Back or Left close it);
  - a number (a slider shows where it is) starts **adjusting**: Left/Right step it live, OK
    or Back end it, Up/Down end it and move. While adjusting, the slider's track is thicker,
    its knob larger in a halo of light, its value in full ink, and the line under the rows
    says "Left and Right change it; OK or Back when done".
- **Locks:** a row held by Auto, fixed by the box's configuration or read from the TV is
  greyed and takes no change; OK on it says why for a moment (a locked number doesn't start
  adjusting). A change the core refuses goes back and says why.
- **Glass frost** (Interface, Skin): a number like any other, adjusted in steps of 10 %, the
  glass following at once.

## Open, for the user

- **Hero:** how many recent titles Left steps back through (the earlier skin kept ten).
- **Power:** Sleep, when suspend is wired again?
- **Detail page:** not described yet.
- **Player:** the overlay's layout and the browser are Home's own (2026-12-15), to be
  confirmed; the controls are words (Phosphor's icons for audio, subtitles, chapters and stop
  aren't baked yet); Explore stands in as the places until it has its own content.
- **Settings:** text entry (a language list beyond the suggestions), and whether the old
  settings should stay listed under Inactive.
