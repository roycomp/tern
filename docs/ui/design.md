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
  highlight that doesn't react to what is beneath.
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

A placeholder for now.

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
  close Settings. In the rows Up/Down move; a switch: OK toggles, Left off, Right on; a
  number: Left/Right step (a slider shows where it is); a choice: Left/Right step, OK opens a
  small glass list (OK picks, Back closes); the allowed modes: OK opens their list of
  switches. Back returns to the column.
- **Locks:** a row held by Auto, fixed by the box's configuration or read from the TV is
  greyed and takes no change; a key on it says why for a moment. A change the core refuses
  goes back and says why.
- **Glass frost** (Interface, Skin): Left and Right in steps of 10 %, the glass following
  at once.

## Open, for the user

- **Hero:** how many recent titles Left steps back through (the earlier skin kept ten).
- **Power:** Sleep, when suspend is wired again?
- **Detail page, player overlay:** not described yet.
- **Settings:** text entry (a language list beyond the suggestions), and whether the old
  settings should stay listed under Inactive.
