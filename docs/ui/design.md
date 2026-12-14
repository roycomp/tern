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
| Explore | shows the Explore tab | puts the selection down into the tab's main area |
| Settings | (no tab) | opens Settings, a view of its own outside Home |
| Power | (no tab) | drops down a list: Update library, Reboot, Shut down |

### The Movies tab

Top to bottom:

1. **The hero view:** one random movie at a time, changing about every 5 s (the time is a
   setting). It shows the movie's logo, its details beneath, and under those two buttons,
   **Play** and **Details**.
2. **Resume:** movies in progress; the row is absent when there are none.
3. **Recently added.**
4. **Top of the last 12 months.**

Each row scrolls to the right without end.

### The TV tab

The same as Movies, except the first row, **Resume / Continue**, which joins two cases:

- **An episode stopped partway:** it shows with a progress bar matching how far it got; OK
  resumes it where it stopped.
- **Nothing unfinished:** the series watched last shows with its poster, fanart or image
  and a **Continue** label; OK plays the episode after the last one watched.

## Open, for the user

- **Hero:** does it hold while the selection is on it, and do Left and Right step back
  and forward through recent titles (as asked of the earlier skin)? What are "details":
  year, runtime, rating, genres, a line of plot?
- **Rows "without end":** wrap around to the start, or keep loading further titles?
- **"Top of the last 12 months":** by which rating, and released or added in that time?
- **Sort orders** of the full library: title, year, date added, rating, runtime?
- **Explore:** what the tab holds.
- **Search:** results beside a vertical keyboard as the user types (as asked of the
  earlier skin)?
- **The TV row** when several series are in progress: one entry per series, newest first?
- **Power:** Sleep, when suspend is wired again?
- **Detail page, player overlay, Settings:** not described yet.
