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

## 2026-12-12 — First playback on the Pi: what to change

The user played the three test files on image `b7be7c6`. All three played: hardware HEVC,
exact 23.976 Hz, HDR10 signalled and shown by the TV, Dolby Digital Plus and TrueHD Atmos
confirmed by the sound system, the remote's controls working. Changes asked for:

- The 1080p file "played great but the display stayed at 4k": switch the display to the
  content's resolution as well as its refresh rate (Claude's reading of the remark).
- The 4K HDR10 file played its Dolby Digital track, not the TrueHD Atmos one in the wanted language:
  "Enable automatic audio track selection based on language."
- "Up and down should jump through chapters, not a blanket 60s."
- "NFS should be at least v3 or above."

## 2026-12-12 — No suspend with the TV for now

- "For now disable the cec suspend feature if its there": the Pi's light stays on when the
  TV goes off, so it doesn't seem to suspend anyway. "For now we want the pi to stay awake
  so you can talk to it with the tv off."

## 2026-12-12 — CEC device type: Playback

- Asked whether a more suitable CEC device type exists than Recording (the TV shows a
  recorder icon); Claude recommended Playback. "Do it": switch Tern to Playback and install
  it on the Pi, with the one-time write of the new wake address to the bootloader's
  settings.

## 2026-12-12 — Privacy audit; settings with auto-detection; a settings screen

- "My network share is of course private, so ensure that that is never committed to the
  repository. Go through and check again that there is nothing in our project repository
  which is private or personal information about me or my lan or my system that is being
  committed. All of that should stay local and ignored from git."
- Can the Pi read the TV's resolutions and refresh rates itself and build its own
  whitelist (Kodi needed it done by hand)? If so, the settings default to **auto**:
  - Video: auto detects the modes, detects whether the TV takes HDR and enables it; the
    frame-rate adjustment is on by default.
  - Audio: auto reads the formats the TV or sound system accepts and aims for the best
    quality: passthrough on for every accepted format, off for the rest (a system with
    Dolby but no DTS gets Dolby passed through and DTS not).
  - With auto on, every setting is visible but greyed out, showing the value auto set.
    With auto off, the values stay as auto left them and become editable, so the user
    changes only what they want.
- "On our barebones homescreen add a settings option which shows all of the same settings
  as kodi/libreelec used to", whether or not they have a control endpoint yet or ever
  will. Each settings view is split: active settings (they apply to Tern) at the top,
  inactive ones (no endpoint yet, or maybe never) at the bottom. The UI is temporary;
  "keep things simple".

## 2026-12-12 — Next: the playback gaps, then a core and a UI apart

- "The next steps are: playback gaps: subtitles, codecs other than HEVC (H.264, VC-1,
  AV1), DTS audio, and a decoded-audio path for tracks your sound system can't take."
- "Once that is done, prepare for work on the UI. The architecture that I want is one that
  decouples all UI from the core. These are the two parts of Tern I want."
  - Changing the UI must not require any edit to the core.
  - The core is fully functional but ugly, "as it is now, just a text interface".
  - Not customisable at run time: "everything will be baked in at build time".
  - "The repo should reflect this structure, and the core should expose as much as
    possible such that it must not be edited to make changes to the UI."
  - "Anything that is not controlled by the user through the UI, or by the UI itself,
    should be tied off or handled in the UI side."

## 2026-12-13 — First test of the restructured images on the Pi

The user played four files on image `a5e1344` (titles and equipment: `docs/private.md`
only) and reported:

- **Works:** a 4K HDR film at 24p with TrueHD Atmos passed through; a 1080p SDR episode
  with the TV switched to 1080p24 and Dolby Digital Plus 5.1 passed through; a 1080p SDR
  film whose audio arrives as multichannel PCM 5.1.
- **Audio resumes late after a pause:** the picture resumes at once, the sound a little
  under a second later (less with PCM). Find out whether Tern or the sound system causes
  it. Tern should have a "keep the audio device alive" setting, on by default.
- **Stutter at the very start of the first file:** 39 frames reported dropped the first
  time, 3 after closing and reopening (with seeks). Questions: how should 23.976 fps
  content be handled, does the TV take it, should it be stretched to 24, how does Kodi
  do it, and are doubled refresh rates useful.
- **Skip keys during playback:** Left, Right, Up and Down must skip (10 s, chapters) and
  show only a thin progress bar, so repeated presses keep skipping; today they bring up
  the full UI, which then takes the keys. Only pause brings up the full UI.
- Asked which other files to test for specific combinations.

## 2026-12-13 — Pause after the running agents finish

- "lets put a pause on things when the subagents finish their current task. we need to
  do some admin before continuing": let the two running agents finish, start nothing
  new (no review, commit, image or Pi update), and leave the state written down so the
  work resumes from it.

## 2026-12-14 — A repository of its own

- Tern is to be a project of its own, not a copy of LibreELEC's or Kodi's repository. The
  user made a new, empty repository on GitHub, with an MIT licence file. Wanted: a fresh
  repository holding only the work on Tern without Kodi; early commits may be edited so
  that things line up; no work may be lost. **Plan first, nothing done before the user
  agrees.**
- The user agreed (2026-12-14): go ahead; the new repository is public; early commit
  messages reworded so they describe what each adds; MIT for Tern's own code,
  GPL-2.0-or-later kept on the few files derived from LibreELEC. The docs from before, the
  Kodi-based work's, stay behind with the working repository.

## 2026-12-14 — Agents free of what is no longer needed

- After the push: check the agents' briefs so that none refers to things Tern no longer
  has or needs.

## 2026-12-14 — The pause lifted: finish the playback fixes

- The user lifted the pause of 2026-12-13: finish the sync fixes, the audio keep-alive and
  its setting (review, commits, an image, the update on the Pi), then their listening test.

## 2026-12-14 — Keep-alive defaults to Always; the metadata keys stay

- The default of "Keep audio device alive" is to be Always, not 15 minutes.
- The keys for metadata services in the private build options stay: the UI will need them.
  (The briefs' rules for them stay as they are.)
- Asked for the list of what is next.

## 2026-12-14 — The TV's standby and a change of input stop playback

- Playback is to stop when the TV goes into standby and, if possible, when the TV's input
  changes from the box to something else.

## 2026-12-14 — What is left, and what comes next

- While the user tests image `fc63503` on the Pi: work out what is left to do and what
  should be done next.

## 2026-12-14 — Test of image `fc63503`: a hang at held Up, audio dropping, the late resume

- Holding Up (chapter steps) froze the player: the list comes back, but nothing else
  plays and the frozen picture shows.
- Skipping around in a 4K TrueHD film: the audio then drops in and out about once a
  second.
- The delay before the sound at a resume is still there.
- Read the Pi's logs for what went wrong; the box has not been restarted.

## 2026-12-14 — ADR-0012's three points, answered

- Glass over video: yes, with the refraction and the rest, reacting to the content under
  it. The fallback, if needed, is the effects off on the playback UI: a transparent layer
  with a fixed specular and reflection that does not react to what is under it.
- The UI is rendered at 1080p for now; 4K perhaps later. "i would prefer a smooth
  1080p60hz ui to a 4k30hz ui… the priority is smoothness and responsiveness while keeping
  the fancy stuff that kodi could not do."
- The GPU UI should not fail; the text UI is the fallback, with a home menu entry to
  restart the GPU UI. Asked whether a full reboot would be better there.

## 2026-12-14 — What is next: the GUI, or more to prepare?

- While testing image `d4e9a57`: "whats next. do we start work on the gui? or is there
  more stuff to prepare before that?" Answered: the GPU test program of ADR-0012 first
  (its numbers shape the design), started now; the library beside it.
- The user, after a brief test of image `d4e9a57` (2026-12-14): "i had no issues in the
  brief testing that i did just now".

## 2026-12-14 — The sound still late after a TrueHD resume: low-volume noise for the keep-alive

- From the test of `d4e9a57`, remembered afterwards: "the audio still being slow to
  restart on truehd". Wanted: "sending super low volume noise as an option for the
  keepalive setting. this is what i used on kodi and it seemed to work well."

## 2026-12-14 — Iterations take too long

- "iteration times are taking far too long i think. what is taking so long, is it the
  build times or the test suite? we need to cut down on how long it takes between
  prompts."

## 2026-12-14 — Agents at high effort; the test of image `0f2b09c-spike`

- "lower the subagents to high": every project subagent that ran at `xhigh` effort now
  runs at `high`; models unchanged.
- The user's answers and test results: on Kodi the sound system showed TrueHD and Atmos
  when each was true (so Kodi was passing TrueHD through), E-AC-3 with Atmos and plain
  TrueHD 5.1 also showed correctly, and the sound system's app confirms it. On Tern a
  DTS-HD MA film showed multichannel PCM 5.1, as it should. Changing the TV's input and
  switching the TV off both stopped playback correctly.
- The Pi is idle: "if you want to do the second test or anything else you wanted to check
  on it".

## 2026-12-14 — Less reviewing and checking per change

- "reduce the amount of reviewing and checking that we do with each change, its far too
  excessive … remove any excessive double checking and reviewing, keep it to the minimum
  necessary". A round like the GPU test's should take about 10 to 15 minutes, not 30 to
  40, with the same models and efforts: the method changes, and only the necessary checks
  stay.

## 2026-12-14 — TrueHD's late resume: noted, left for later

- The user's test on image `89d4d8c-spike`, a TrueHD film on "Empty TrueHD frames": the
  sound is still late after a 5 s pause, and now there is a second short gap of silence
  about a second after it returns. "make a note of this and leave it for now, we will
  tackle this at a later date."

## 2026-12-14 — The UI's design language and Home; the core's GPU pieces; the library

- Start the design document and the core's GPU pieces; the library "yes to all of that"
  (scanning, matching, artwork and ratings, resume points and watched marks on the box).
- The design, as the user gave it ("this should be a start, i will tell you more things as
  we go"): glass for all panels, pills, buttons and panes, with G2 corners and refraction
  of what is beneath, as liquid glass does on iOS and tvOS 26/27. Home has a top bar: left
  to right search, movies, TV, explore, and at the far right settings and power; it boots
  into movies. A highlighted icon expands smoothly to show its word; moving between tabs
  changes tab; clicking acts: movies and TV open the full sortable library, search opens
  a keyboard, explore puts the selection into the tab's main area, settings opens its own
  view, power drops down update library, reboot, shutdown. Movies and TV have a hero view
  (a random title about every 5 s, adjustable; logo, details, Play and Details) above rows
  that scroll right without end: resume (if anything is in progress), recently added, top
  of the last 12 months. TV has a combined resume/continue row first: an unfinished
  episode with its progress bar resumes where it stopped; otherwise the last series
  watched shows with a Continue label and plays the episode after the last one watched.
- The user's answers to the design's open points (2026-12-14): the hero holds while
  selected and Left/Right step through recent titles; its details are year, runtime,
  rating, genres and a line of plot; rows hold about 50 titles, not without end; "top of
  the last 12 months" is by release date, ranked by the ratings provider chosen in
  Settings; sort orders title, year, date added, rating, runtime; Explore stays a
  placeholder; search has the keyboard on the left and live results on the right; one
  entry per series in progress, most recent first.

## 2026-12-15 — A first Home on the GPU; which metadata sources

- "is the ui ready to be enabled on the pi build yet?" No; then: "yes start work on that
  now": a first version of Home on the GPU (top bar, glass, focus movement, rows) with
  the shares' folders and files as placeholder tiles, beside the library's decision record.
- "for metadata we will use MDBlist only? or do we also need tmdb for artwork, fanart and
  descriptions?"
- The user (2026-12-15): Up from the first row going to the hero's buttons, then the bar,
  is right. Font and icon set: suggest some, "clean and minimal similar to ios".
- The user (2026-12-15): the top bars fully rounded at their sides (capsules), and any
  other element of a similar aspect ratio rounded the same way, not rectangular.

## 2026-12-15 — Glass frost as a setting; Segoe UI and Phosphor; Home onto the Pi

- How frosted the glass is becomes a setting, if it costs no performance: the look in the
  first screenshots is the maximum; the minimum is almost transparent with barely any frost.
- The font: Segoe UI Light or Semilight. The icons: Phosphor.
- The HDMI is plugged back in and the TV is on: build and install Home.

## 2026-12-15 — Home: truly round capsules, Settings and Power for real, shares unavailable

- The capsules still have a side edge: their ends are to be fully rounded from top to
  bottom.
- Populate Settings and the Power menu and connect them to the core, with the active and
  inactive settings shown; first of all, so the user can reboot at will and look at the
  settings. "the ui should show everything that the core ui did btw, just in a nicer way.
  this should have been a given."
- The shares can't be opened from Home: it says unavailable.

## 2026-12-15 — Auto mode capped at 1080p60; glass that layers; the player's features back

- Answers: keep listing the inactive settings in Home for now; categories as headings in
  one list is fine; green for a switch that is on is fine.
- "the tv res should auto set only up to 1080p60hz, and auto settings should be on by
  default. if the user wants more, they need to manually set them."
- Glass panels don't layer: a panel on top of another only distorts the background and
  ignores the panel beneath. They should affect each other. "check if that is true."
- "the player is missing all the features from the text coreui that we arranged. bring it
  back."

## 2026-12-15 — Settings: Left and Right don't change a value

- In Settings, with a row on the right highlighted, Left goes back to the sections list
  on the left and Right does nothing; neither cycles the setting.

## 2026-12-15 — The library

- "ok lets work on point 1": the library in the core (scanning the shares, matching
  films and episodes, artwork and ratings, resume points and watched marks, all kept on
  the box), starting with its decision record; then Home's hero and rows on it.

## 2026-12-15 — The glass's look, from a reference

- The user gave two screenshots from their laptop (a glass panel over a black band above
  a blue one, and the same area without it; kept locally in
  `docs/logs/2026-12-15-glass-reference/`) as how Tern's glass should look: "Take note of
  how 3d it looks." The blue of the lower half shows on the panel's top edge; the very
  bottom of the panel reflects the black upper half, then fades into what is directly
  behind; text beneath is rendered the same way. "Replicate this as best you can."
- A second pair of screenshots (same folder, `2-*.png`): the panel's left end over an
  orange round avatar. "Take careful note of the behaviour again."

## 2026-12-15 — The library's keys and crates

- Asked whether TMDB and MDBList are in use yet (no: step 1 works from names alone).
- The user added a TMDB key to the private build options. Keys are to be enterable in
  Settings, and prepopulated at build time for the user's own image.
- Crates: "if there are some particularly useful or well optimized rust libs available
  then i guess we can use those. otherwise write things yourself. if there is something
  that exist that really gives an advantage over doing it yourself then yes use that."

## 2026-12-15 — Posters without glass; a blur toggle; a debug overlay

- After the first image with artwork (slow frames on the Pi): no glass effect on film and
  episode posters: "just a normal sharp edged and sharp cornered 2d image is fine."
- A setting that turns the background blur off completely, to test its cost.
- A small debug overlay, with a settings toggle, showing CPU and GPU render times, CPU
  and GPU usage, "and anything else that might be useful."
- The agents hit the weekly Opus limit mid-task; the user (2026-12-15): the main session finishes both pieces itself ("yes do option 2").

## 2026-12-15 — Home's rows: series posters, the hero follows the focus, Continue beside Recently added

After trying image `bac9910-home`:
- TV's Recently added shows the series' poster or logo once, not each episode.
- On both pages the hero shows whatever tile is highlighted once the focus is on a
  poster under it.
- Films in progress sit to the left of Recently added in the same row, separated by a
  gap, Recently added moved right. Several: a short row of three, the rightmost half
  faded to say "scroll right". Going far enough right enters Recently added, which then
  takes the whole width as now, with a small left arrow by its title; Back also returns
  to the Continue section. The same for TV when an episode is half done.
- TV's Continue is in recently-watched order, mixing episodes in progress and the next
  episode after the last one watched of a series; only the series' poster is shown, with
  a small sNNeNN tag at the bottom of the poster.
- On both pages the rows sit lower, only their top 20 % visible; moving down to a row
  brings it up to where it is now. Small up and down arrows at the row's left whenever
  there are rows above or below.

## 2026-12-15 — The hero moves with the rows

- "the hero cluster should move with the recently added row. it should be further down just above the row and then move up with it."

## 2026-12-15 — The series view

- Specials last in the bar of seasons; the bar darkens what is behind it a little; it
  scrolls left and right with the selector staying still; it sits at the top of the screen
  in place of Home's two bars; the series' hero cluster goes from the view, only the fanart
  stays as the background; each episode panel gets the same slight dark tint.
- The user, mid-round: "moving right and left while on an episode should move between seasons".

## 2026-12-16 — Watched tick, progress bar haze, smoked focus, metadata in the background

- The watched mark is a green tick at the upper right of the poster or still; the progress
  bar gets a thin black haze round it; the highlighted episode keeps the dark look, like
  smoked glass.
- Metadata is to be downloaded from TMDB in the background for all media, not when a title
  shows on screen; asked whether everything is kept locally in a database so TMDB is only
  called for what is new.

## 2026-12-16 — The titles TMDB did not match

- "we need to address the match failures. give me the list of them."

## 2026-12-16 — The matcher's six changes

- After the list of unmatched titles: make all six changes (extras folders kept off the
  shelves; sequel numerals and "Episode N"; each side of AKA; punctuation and accents;
  the show's year from its folder; the folder's name as a second candidate). "using folder
  names for help is good as radarr/sonarr will already preprocess the names somewhat."

## 2026-12-16 — Ends at, a clock, and the start-up focus

- The player's OSD shows an "ends at" time; Home's right-hand bubble (Settings, Power)
  shows the current time, 24-hour, not selectable; at start-up the focus stays on Movies
  in the top-left bubble, so the hero cycles freely.

## 2026-12-16 — Time zone set by itself; a plain black background

- The time zone sets itself wherever the box is, with summer time and the like; Home's
  default background is plain black, not the coloured swirls.

## 2026-12-16 — From the sort bar back to the top bar

- In the full Movies/TV list, with the focus on the sort bar: Up, or Left off its first
  entry, goes to the top-left bar.

## 2026-12-16 — The sort order stays, and each order has its direction

- For Movies and TV: the sort chosen stays until changed by hand; OK on the active sort
  flips ascending/descending, a small arrow beside it shows which; each sort option
  keeps its own direction.

## 2026-12-16 — A film's details screen, with options

- Selecting a film opens its details screen (the hero's look, at the bottom left), not
  playback; a film in progress still plays at once. The screen has an Options button:
  mark watched/unwatched, choose the poster/fanart, remove from Tern's library (Tern-side
  only: nothing on the source is touched; the next library update brings it back).

## 2026-12-16 — Choose artwork

- "add fetching of all posters and backdrops from tmdb, but only when the "choose artwork"
  button is pressed, and build the "choose artwork" menu."

## 2026-12-17 — The same fade between every screen

- "in some places there is no fade animation between screens. it just pops to the next
  screen abruptly. check where this occurs and make sure everywhere has a consistent
  animation. use the same one that we have currently and add it anywhere that is
  appropriate and is currently missing it."

## 2026-12-17 — Sharper artwork

- "the artwork, particularly the backdrop images, are quite blocky and low res. are we
  downloading and displaying the high res versions of them? they should be 4k at least."

## 2026-12-17 — Cache size, backdrop size, ratings, Explore

- The picture cache's default: something reasonable for a library the size of the user's.
  A setting for the backdrop's size: if a given size (1920x1080) can be downloaded, the
  default 1920x1080, with 720p, 4K and original as the other choices.
- Ratings from MDBList, shown for all media. Films: Rotten Tomatoes critics, Rotten
  Tomatoes audience, IMDb, left to right, as icons not text; colour and black-and-white
  icons for each, the choice a setting.
- The discover (Explore) page: currently popular films (by decreasing popularity) and top
  rated films (this week, month, year, all time), the top rated sorted by one of the three
  scores, chosen in Settings, IMDb by default.
- A film on Explore that is in the library behaves as a library item does on Movies/TV; one
  that is not shows its details only.

## 2026-12-17 — Subagent models and efforts; a coder agent; usage per agent

- Asked for the best changes to the subagents' models and efforts for token use, and
  whether a generic Sonnet-medium coder handed tasks by the other agents would help. Then:
  "yes apply the proposed subagent changes": `ui-dev` Opus medium; `os-dev` and
  `reference-reader` Sonnet high; `pi-inspector`, `package-builder` and `image-inspector`
  Sonnet medium; a new `coder` (Sonnet medium) for mechanical, fully specified tasks given
  by the main session; the rest unchanged.
- "is there a way we can also keep track of token usage per agent and per model?"

## 2026-12-17 — Explore in two: films and TV, working like Movies/TV

- "explore should be split into two: movies and tv. Each should behave broadly the same.
  explore hero should have play and details buttons, just as the movies/tv hero does. ok
  on the poster should open the details view, also as is currently done in the movies
  view. explore should work like movies/tv does."

## 2026-12-17 — The Explore switch under the quad-bar; names for the two bars

- "the movies/tv toggle should sit just under then main quad-bar. this is what we will
  call the top left bar/bubble. the bubble on the top right will be the clock bar."

## 2026-12-17 — A handover package

- "prepare a handover package including a prompt for a new fresh session. also tell me
  what model would be be suited to this main thread": the handoff rewritten for the
  state of 2026-12-17, a prompt for a new session, and a recommendation of the main
  session's model.

## 2026-12-17 — A new session picks up from the handoff

- The handoff's prompt for a new session: read CLAUDE.md, the handoff and the README; start
  with the two items under "Needs the user" (what is needed about the Pi; whether to rewrite
  the unpushed commits before the user pushes), then summarise what is next and ask which to
  do.

## 2026-12-17 — Cut the tokens spent on logging

- "yes do points 1 to 4 and add them so theyre used in future sessions. all the logging and
  journaling should be done with a shell append command, dont reread every file before
  appending to it. only ever read those logs and journals if i ask you about them or if you
  specifically need to reference back to something weve already done. avoid reading those
  large files as much as possible." (Points: batch the writes, quiet builds, continue agents,
  tight briefs, never read the big files whole.)

## 2026-12-17 — A smaller start for new sessions

- "optimize the system promp for this project so that new sessions dont start with 10% of
  their context already used up before i even send the first message."

## 2026-12-17 — A second handoff

- "make a handoff package and give me a handoff prompt"

## 2026-12-17 — New session: the open questions first

- "Start with the two items under "Needs the user" in docs/handoff.md: tell me what you need
  from me about the Pi, and ask me whether to rewrite the unpushed commits before I push.
  Then summarise what is next from the handoff and ask me which to do."

## 2026-12-17 — Settings additions

- Chosen from the handoff's list: "Settings additions" (a time-zone switch, the hero's rotation
  time, entering the TMDB and MDBList keys with an on-screen keyboard); then "go".
- "if its possible to auto-set the time zone then do tht": it already is (tern-timezone); the
  new setting is only a manual override, empty = automatic.

## 2026-12-17 — Top of the last 12 months, then Search

- "Do both. top of the last 12 months first. Then search. Search should give results
  dynamically as type. Results should come from both media I have as well as tmdb. Results
  which are local should play from local. Clicking a result shows the info screen not plays it"
- Search was built as asked (live, local plus TMDB, local plays from the library, OK opens the
  info screen); see the journal.

## 2026-12-17 — Slower hero transitions, no affiliation notices in the UI, backdrops with logos

- "All the hero views should transition 1.5x slower but keep the sample rate. Remove all
  disclaimers in the ui about tmdb and mdblist not being affiliated with this product. that
  sort of thing only needs to be in the source code. I also notice that all the background
  images contain the logo of the movie. When I look on tmdb the first n number of backdrops
  don't have any logos they're just the images. Where are the background images being pulled
  from that they don't seem to exist on tmdb webpage anywhere?"

## 2026-12-17 — The series view: an Options bubble, Left/Right only on the season bar

- "When a tv series is selected the top bar should be split on the left so a lone 'options'
  button/bubble exists. This should have the same options as the movies options button for
  the whole series. Also change the left right behaviour from working anywhere to change
  season in the series view to only working when the series bar is selected. Pressing right
  or left on an episode should open the options for that episode. Pressing up on a season
  should open the options for that season."

## 2026-12-17 — No Folders in Explore; media sources in Settings

- "The folders section should not be present in explore. Media sources should be in settings.
  That's where I should be able to add and remove media sources and configure and edit
  existing ones."
- "Also don't auto build images unless I ask you to, or ask you to update the pi. Also reduce
  the frequency of the commit reviewing. This should be done once every 20 commits and
  batched together for efficiency or just before pushing when I ask you to push."

## 2026-12-17 — Settings at 30 fps; Explore only what can be watched or bought; artwork reset

- "The settings page seems to be capping itself at 30fps. Explore should only show media which
  is currently available on streaming platforms or to rent or has physical media available to
  purchase. figure out what tmdb provides and use as many of those options as possible. also
  limit the results to english language movies. search should still give all movies, but
  english results should be ranked higher. the explore heros should also rotate through the
  popular list. also add an option to reset the artwork preferences and cache and redownload
  it all. this reset should also reset any manual choices of artwork made by the user back to
  just useing the default option."

## 2026-12-17 — The player's OSD simplified

- "the player osd has too much going on. the current view should only show when a button is
  pressed. this button should be a little info button on far right of the current player
  buttons. it should reveal all the video, audio, subtitle, tv, decoder, frames info lines.
  the default player osd should not have any of those, just the buttons on the bottom, with
  play/pause in the middle, audio to its left, subtitles to its right, no chapters button.
  ends at should be on top of the progress bar on the far right. the current time should show
  in the middle of the progress bar. for episodes, the proper episode name should be used from
  TMDB instead of just the series/snnenn, with the series clearlogo shown in the top left of
  the pause screen. for movies, it should just be the clearlogo in the top left, nothing in
  the player osd bottom bubble"

## 2026-12-18 — Request titles from Radarr/Sonarr; Explore switch alignment; hero haze; missing Rotten Tomatoes

- "did a background task get stuck? do this: * from the discover page, or from the search
  results, any items which are not in my library, I want to be able to request them from my
  radarr/sonarr instances. the path to the radarr/sonarr instances should be something the user
  sets in the settings. i suppose this would need the radarr/sonarr lan ip addresses as well as
  their api keys to allow tern to make a request to add titles to the library? and i suppose
  that either the tmdb or imdb id would be used to tell sonarr/radarr which title to fetch.
  * also on the discover page, the movies/tv selector should be centre-aligned with the quad
  bubble when the quad bubble is in its 'resting' state, ie when its just icons, un-highlighted,
  no text. * Also add a dark cast behind the text description of media in the hero view so it
  stands out from the backdrop image. It should be like a 20% shadow/haze. * some movies dont
  seem to have a rotten tomatoes rating for some reason. they only have imdb. check why this is
  the case. one example i saw was matrix reloaded."

## 2026-12-18 — Build and install the newest image

- "Build and flash it" (taken as: build the home image and install it on the Tern box with
  `tools/tern/pi.sh update`).

## 2026-12-18 — Power-cycling the box through Home Assistant

- The user has Home Assistant on the LAN and a smart switch on the Tern box's power (its name
  and entity id are in the private notes). "check if you are able to see its
  state, and if you can see a way to toggle its state. this would let you power cycle tern if
  and when it gets stuck again". Checking only; nothing switched yet.

## 2026-12-18 — Power-cycle the hung box (token added)

- "token added. try again. make sure you do this safely. only toggle the [plug]. you can do
  other read-only activities, but the [plug's] toggle should be the only a control/write
  action."

## 2026-12-18 — Wait for the network at boot

- "lets institute a wait-for-network-on-boot feature and setting, default on, with a sensible
  but short timeout"

## 2026-12-18 — Check the Home Assistant automations

- "check the homeassistant automations i disabled the ones affected. check i didnt miss
  anything"

## 2026-12-18 — Outstanding work; Radarr/Sonarr wrap-up

- "ok give me a list of outstanding work"
- "lets get radarr/sonarr integration wrapped up. whats left on that specifically?"
- "are there any connection addons already available for both radarr and sonarr that we could
  reuse for tern? i have the kodi connections set up from my old libreelec box. do these
  support our req of tern being able to request movies for download?"

## 2026-12-18 — Radarr/Sonarr tell Tern about imports and deletions (plan)

- "i want radarr and sonarr to get requests from tern to add new titles to their library and
  auto-search for a download, but also for them to still be able to tell tern when a movie has
  been downloaded and imported to their libraries so tern can automatically add the title to
  its library too. same goes for if i delete a title in sonarr/radarr, i want them to be able
  to tell tern to remove that title from its library. plan what the best way to implement this
  would be"
- "i want the simplest config requiring the least manual configuration."
- "so tern would edit my sonarr/radarr installs itself?"
- "ok this sounds good, but in tern this should require confirmation from the user to allow
  tern to install the connection helpers on sonarr and radarr. it should not happen
  automatically when radarr/sonarr addresses and apis are entered into tern. of course there
  needs to be a radarr/sonarr connection settings page, with entries for the user to type in
  their radarr/sonarr ip addresses and api keys. tern should also add as many checks to make
  sure its adding the connection addons as safely as possible."
- "as before, i can put the addresses and api keys into a secure private file that stays local
  and does not get pushed to the remote. lemme know where i should put this stuff"

## 2026-12-18 — build-options at the root; Radarr/Sonarr keys there; HA token file renamed

- "i think the rr addresses and api keys should live in the repo, and gitignored. they arent
  relevant to my [workstation] like the tern-ha.env file was, which shouldnt be called that
  since its not related to tern. it was used by claude to connect to ha. also the existing
  .libreelec/options file should be somewhere else really as its more related to tern than
  libreelec no? perhaps it can just live in the repo root and be called build-options. i also
  see some things in there which we no longer have a need for. prune it, keeping only what we
  need, and including the new lines for the arr connections."
- "all these keys should pre-populate the settings in tern during a build if their value are
  populated in the build-options file. if they are empty then those fields in the settings
  should be left blank and for the user to fill in on-device."
- "keys are in" (the Radarr and Sonarr keys, in `build-options`): taken as the go for the
  read-only checks from this machine against their instances.

## 2026-12-18 — Typing API keys with a remote

- "are the api keys needed for normal usage/function? im thinking that it is very annoying to
  type such long keys in with a tv remote, so would be better if the connections can be
  installed by the users manually and only type in the arr addresses into tern. since people
  wont be building their own images"
- "is it safe and secure to ask the user to ssh into tern and paste their api keys in that
  way? would a text file on tern be a safe way to do this? how are the api keys stored on
  rudarr/sonarr? are they just normal files? would it be better to implement a command which
  the user would run when ssh-ed into tern to paste their api keys in? specifically so that
  you can not retrieve the api keys through ssh after they have been entered."
- "how would a phone setup page work?"

## 2026-12-18 — Phone setup, first-boot wizard, SSH choice

- "yes lets do the phone setup. this should also be the default setup method in the first
  boot wizard. with an option to continue on-tv. it should also include choosing if ssh is
  turned on or off, and if on, ask if the default password should be changed. default ssh
  user/pass should remain root/tern and should not be forced to be changed, but should be
  highly encouraged."
- "keep the server as light as possible. ultrlightweight, bare minimum, and make sure it only
  ever runs when invoked from the frist boot wizard, or from a setup-wizard button in the
  settings"

## 2026-12-18 — Build and install the image (Radarr/Sonarr events, phone setup, wizard)

- "build and flash it" (taken as: build the home image and install it on the Tern box with
  `tools/tern/pi.sh update`).

## 2026-12-18 — A film removed in Radarr while downloading still shows "Requested"

- "radarr connection is very nice, and works very quickly but i just tried to delete something
  from radarr and its downloader while it was downloading, hoping that tern would get the
  message that the movie got removed, but it still says requested on the discover page. can
  you check why tern did not see that the movie got removed from the radarr library? was it
  because it was in progress of downloading?"
- "yes, show radarr's real state and fix the password check. also, for the quality profile
  setting, is it possible for tern to pull the available profiles from radarr/sonarr and show
  them as a drop down list? this list should be fetched when the setting is selected for
  editing (if its possible to do this)"
- "i added mu public keys from this machine to tern so you should be able to connect to it
  again. when its done build and flash it."
- (build and install once that is done, as asked above)

## 2026-12-18 — Wording; the hero card and the details screen aligned, Details morphs to Options

- "- The instance's default - Yes queued - The alignment of all the elements of the hero card
  on the home screen and those after you click details on the hero card is off. Make sure all
  the text and logo and everything is in the same place between the two. The button name will
  change from details to option and this should be a nice morph of the buttons rather than a
  simple fade between them"
- "If the hero card is a movie in progress or series of which an episode is in progress it
  should say resume instead of play. If it's a series that in progress but no a episode is
  mid playing then it should say continue and play the next episode after the last watched."
- "Also change the shadow of the clear logo in the player osd such that it dynamically adapts
  to the shape of the clear logo. And make the osd bottom bar less tall. There's a lot of
  dead space."
- "does tern show an on screen notification when a file is imported? both when other content
  is playing and when on the home screen? if not, add one. something fairly discreet. also in
  the player ui, remove all the motion from animations, only keep the fading. motion looks bad
  at 24hz, fading is better."
- "if the notification comes from a movie which was recently requested from tern, the
  notification should say "Downloaded: Movie Name" without the year."

## 2026-12-18 — A film's details: more information below (crew, cast, file)

- "when on a movie's details page, pressing down should show a bunch of info about the movie.
  things like the director, the cast, the source file name, the specs of the file like hdr
  formats, resolution, audio formats, language, runtime. the cast can be a row at the bottom
  you can scroll through."

## 2026-12-18 — Movies' "Top of" row like Explore's; no peeking title; fixed arrow icons

- "in the movies view the "top of ..." section should look like the one in the explore view,
  with the time scale selectable. also when that row is off screen at the bottom before its
  brought up, you can just barely see the top of the"top of the last 12 months" title. it would
  be nicer if it was not visible. The arrow on the left should be indication enough. also
  everywhere there are those indicator arrows, i want proper arrow icons in the bottom left
  corner that dont move with the screen, they just fade in and out as appropriate."
- "leave it as is" (the first row under the hero keeps showing its top fifth).
- "when its done build and flash it"

## 2026-12-18 — The details page reworked: logo and info line up, full plot left, information right, no cast row

- "lets change the details page. the clearlogo should slide up to the top, along with the info
  line as it exists now. if the line that has the year, runtime, rating etc is too long to fit
  into exactly half the width of the screen then whatever does not fit should slide down and to
  the left right under the line to form a new line. the plot summary should expand to show the
  full plot summary. the detailed information panel should fade in on the right hand side,
  leaving the left hand side for the full description. remove the cast row altogether."
- "when everything is done build and flash"
- "i meant i want the details page to come up immediately when i press details instead of when
  i press down when already on the details page. also, forget the side to side split. do top
  and bottom instead. with the further details under the full description. you can also remove
  the functionality that wraps the info line under the clearlogo as it can use the full width
  of the movie. keep the play and options buttons visible on the details page though."
- "when scrolling through any titles, instead of going to an intermediate black screen for the
  background before the new background downloads, just hold the old background till the new
  one is ready and then fade to it instead of fading to black and then from black to the new
  background"
- "when requesting series, is it possible to only request a specific season? ... it would be
  good to just be able to request one specific season if i just want to try it out first. if
  a series doesnt have all seasons, it should show a 'request more' button both in the explore
  and tv views. it should also have the play button though. when 'request more' is clicked it
  should give options of any seasons which are not fully downloaded. there should also be an
  'all' options there. if none of this is easily possible then forget about it."

## 2026-12-19 — Review all unpushed commits and push

- "run a thorough review of all the unpushed commits and push them. make sure none of them
  have any private or personal info." (A one-time permission to push `main`; the `backup/*`
  branches stay local.)

## 2026-12-19 — Delete the backup branches; update the README; the build command

- "delete the backup branches. update the readme too. is the build command just `make image` ?"
- "no. i just built again. copy the latest build to the box and reboot it to update."
- "the details page is still wrong. i shouldnt need to click down. clicking the options button
  should change the screen to the details view as i described it before. everything on one
  page with no need to press down. the hero view should slide up to the top and the
  description expand to its full text. the further details should slide up from below and
  take up half the screen."
- "when its done build and flash it"
- "change the ui dev to be opus high."
- "i rebooted and there was a lot of failed to start errors on the loading screen"

## 2026-12-19 — The details behaviour everywhere; a smooth slide back

- "apply the same behaviour of the details page to everywhere else where its applicable. also
  fix that the slide back when leaving the details page, like when pressing the back button,
  is janky. it should be a smooth slide too, reverse of what it did to open the details
  page."
- "yes i reflashed it. accept its new key"
- "key added, try again"
- "selecting a movie or episode in the library or in explore should never automatically take
  me to the details page. it should show what it did before. the details page should only
  show when the details button is pressed, never automatically. when a title is selected,
  depending on context, it will either resume, continue next episode, or show the hero view
  for that title, with play and details buttons, as they have been. in the details view,
  which should do the sliding animation not the fading one, should have the layout i
  described earlier. the two buttons should be play and options."
- "build and flash it"

## 2026-12-19 — Long file names wrap; Recently added slides to the hero

- "On the details view, file names that are too long and get truncated should just wrap to a
  new line so they are fully visible. Also when going through the recently added movies on
  the movies home view and I select one it should animate to the hero view with a slide
  instead of a fade. A fade should be kept when selecting a movie from the library or from
  the "top of..." row."
- "The tv view should stay as it is because it's not a single file"

## 2026-12-19 — Versions of a film; collections

- "I also want support for multiple versions of the same movie as well as grouped
  collections. For example two files which are the same movie but one is the theatrical cut
  and one is the extended cut. For titles that have two versions locally this should be a
  selector when play is pressed on that title. For titles with only one version locally, no
  selector should show. The selector should smoothly morph out from the play button. If a
  movie belongs to a collection, eg the loft trilogy, the collection should show everywhere
  instead of the individual movies. When the collection is selected only then should the
  individual titles show as a row on the bottom with their hero view above. Just like the
  movies home view looks now really."
- "when its done build and flash it"

## 2026-12-19 — Selecting from Recently added: the Up motion, the row sliding off

- "no the slide is all wrong. when selecting the movie from the recently added row, the hero
  view should not slide up from offscreen, its already there on screen. the poster row should
  just slide down off-screen, and the hero view should slide down to the bottom, where it
  ends up currently. the start position of everything is good, and the end position of
  everything is good. keep both. only change the animation in between. ... pressing up
  already does exactly what i want, except it leaves the poster row visible at the bottom.
  this is fine keep that for when up is pressed, only change what happens when select is
  pressed. it should be identical to the up press, except the poster row should slide down
  off screen, and the top menu bars/bubble should fade out"
- "also, collections dont have a clearlogo. fix this. where are we pulling clearlogos from
  btw?"
- "keep as is for now" (collections keep their name as text; no fanart.tv for now).

## 2026-12-19 — Backend work that needs no screen

- Asked for the backend work on the list that needs no inspection on the TV, then: "Do all of
  the first group of no-screen work." (An install gate as an ordinary check of every update;
  shares after boot, version runtimes, flaky tests, CAP_SYS_ADMIN, FFmpeg's formats, build
  paths, stray share folders, the idle player thread.)

## 2026-12-19 — A /handoff command

- "I want a new / command called /handoff. It should create a short handover note for a new
  session to be able to pick up seamlessly. The key is to be concise and short but keep all
  relevant information. /handoff should also automatically run / clear and paste in the
  handover note into the new session."

## 2026-12-19 — /handoff's note isn't shown

- "i am not seeing anything get pasted in, but the handoff note does get renamed from
  handoff-next.md to handoff-last.md. fix this. it should also get picked up when i launch
  claude again, but again nothing gets pasted, it only gets renamed." (Done.)

## 2026-12-20 — /team

- "make a command called `/team` which just prints a table of the subagents in the current
  project, one line about their responsibility, their set model and effort."
  (Done.)

## 2026-12-20 — The UI as smooth as it can be

- "begin work on squeezing out as much performance from the ui as possible. it must be as
  smooth as possible. no stuttering. smooth 60fps (unless content is playing and the tv is at
  set to a different hz). be thorough in your investigations and search for the most optimal
  ways to do what we currently do. its very important that the look of the ui as is is now not
  change. try to evaluate what is most costly in the ui rendering, and start your deep
  investigations into how to increase those parts performance."

## 2026-12-20 — Default posters and backdrops fetched ahead, for all media

- "after youre done with that: default poster and backdrop images should download for all media
  in the background instead of only when the media is first selected/hovered
  over/higlighted so the download doesnt cause a lag spike later during navigation to it. dont
  download all the images possible, those are only needed when the change artwork option is
  used, just download the default ones that you already do when a title is first selected."
  (Done, 2026-12-20: they were all downloaded already; now they are decoded and uploaded ahead.)

## 2026-12-20 — Measure the UI on the box

- "Yes. And give me the same before/now table as above" (build an image with the measuring tool,
  install it on the Tern box with one reboot, run the tool there over SSH; a before/now table
  from the box).

## 2026-12-20 — Measure round 3 on the box

- "yes, and give me the before/now table again" (build a new image with the measuring tool, install
  it on the Tern box with one reboot, run the tool there over SSH).

## 2026-12-20 — Merged backdrops, and Settings' background blurred once

- "Yes. Using a single blurred background for the settings makes sense. Don't render each frame,
  render once and maybe just use the glass elements to reveal the blurred version. Also do point 1:
  merged backdrops." (Ship `merged`; build Settings' turn with one blurred background, off until the
  user has seen before/after pictures.)

## 2026-12-20 — Work that needs no testing in person

- "Let's focus on things we can do without needing me to test in person" (the wizard's page turn from the box's figures, the flaky Explore test, the
  batched review).

## 2026-12-21 — Agents on Opus 5.6 and Sonnet 5.6

- "make sure all agents currently using opus are set to use opus 5.6, and all those using sonnet are
  set to use sonnet 5.6."
- "those using fable should be using fable 5.2"
- "change all xhigh agents to just high"

## 2026-12-21 — WireGuard for the whole box

- (Work that needs no look at the TV.) "I need
  wireguard support for tern. i need to be able to add a wireguard config through both the ui and ssh
  and if wireguard is enabled, tern should always use it after boot. it shoul auto enable and auto
  connect to the wireguard connection given to it. the vpn should act on the whole of the tern box, as
  in all connections to and from the internet should be routed through the wireguard vpn."

## 2026-12-21 — Agents' efforts up

- "Increase efforts of any agents currently on high to xhigh and tern-reviewer to fable5.2 xhigh.
  Also set the coder agent effort to xhigh"

## 2026-12-22 — Working settings out of the LibreELEC tabs

- "There should be a Gui method in the settings to add a wire guard config too for users who don't want
  to use ssh." (there already: Settings, from a phone or a computer's browser)
- "No USB stick option but rename the row. Also in the settings any settings we enable from the
  libreelec settings should be moved to another section named appropriately so they don't live in a
  setting tab named libreelec. The libreelec settings tabs should all only contain inactive settings."
- "Also once these changes are in place, wrap up any remaining loose ends on the things we've done
  (don't start any new tasks), then run a review on the outstanding commits and checkpoint/tag the
  topmost commit as v0.1 so it's easy to find and get back to if things go wrong further down the line."

## 2026-12-22 — No personal information pushed, ever; the image

- "Check the commit history and the whole repo for any private information that is not ignored. Make sure
  no personal info ever gets pushed. Then build the image and install it."

## 2026-12-22 — WireGuard's small fixes, the latest LibreELEC, subtitles, `make image` with Home

- "dont worry about the reboot hangs. only revisit this if it happens again."
- "do these small wireguard fixes. its important that tern can still access lan addresses normally."
- "lets update to the latest libreelec. libreelec-sync presumably handles this? im guessing it will do some
  sort of diff between the current pinned commit were using and the latest one to see the changes which have
  been made and checks how they affect tern? figure out the best way to do this as painlessly as possible."
- "yes we need subtitle support, but its already there at least a bit? tern should be able to list subs which
  are built into the movie file, as well as subs which are located in the same folder as the movie file, and
  also support third party subtitle search. what is the best free movie subtitle provider? ideally i just want
  to pick the language, and then the rest should be automatic. ie the correct movie version is chosen so the
  subs match, as well as support forced subs. by default tern should have subs disabled, and only search for
  subs when a 'get more subs...' button is pressed in the player osd subtitle menu."
- Built images stay with the user, so their paths are fine. "the repo is the important thing. it is public so
  no commits should ever contain any private info, and the repo should also not contain any private info."
- "the default build command should use the default tern ui we have. doing `make image` should build tern with
  our ui. to build tern with just the core ui could use a build option or an envvar or something"

## 2026-12-22 — The image with the subtitle key

- "i added the key into `build-options`": the go-ahead for the image offered just before: built and
  checked on this PC, not installed.

## 2026-12-22 — Settings' faster page turn approved

- Shown the pictures of `once` beside today's: "yes" to its look, and to timing it on the box after
  the new image is installed and works.

## 2026-12-22 — Install and benchmark it yourself

- "install and benchmark it yourself", then "do a new full build with the new libreelec etc, and
  install all of it onto the pi if it wont break it all": one image of everything with the measuring
  tool (`TERN_AUDIT=yes`), checked, installed in one go, then Settings' faster turn timed on it. The
  gate's override for the new kernel is typed by the user (ADR-0019).

## 2026-12-23 — Settings' faster turn switched on, a normal image

- "Yes" to: switch `once` on though one frame at rest is over 13 ms, build a normal image, install it
  with one reboot.

## 2026-12-28 — Tested on the TV; scroll bars; watched for seasons and series

- 4K playback, built-in subtitles, "Get more subs…", Settings' turn and Settings > Network: "all good".
  WireGuard to be tested another time.
- "add scroll bars anywhere there are long lists that the user needs to go up and down through such that
  the scrollbar can be selected and moved up and down in larger steps": on the bar, Up or Down moves the
  list by the items visible less one, so that one item of the page before still shows.
- "marking a season as watched should mark all episodes as watched, and also marking a series as watched
  should mark all seasons and all episodes in all seasons as watched too"; on one show "only episode 4
  seems to get affected by the mark series as watched button".
- No updates to the box for now: it is in use.

## 2026-12-28 — Nothing plays after Up was held; the box is off the smart plug

- "i just held down the up button while playing and now cant play anything. read the logs from tern now and
  see what the issue was and make a fix in the repo"
- The smart plug no longer powers the box: it isn't power-cycled from here any more.

## 2026-12-28 — Unwatched leaves Continue; the next image

- "yes" to: marking a series unwatched also takes it out of Continue.
- "yes" to: once the review is clean, build the new image and check it on this PC; not installed until the user says so.

## 2026-12-28 — Chapters on the seek bar; Up and Down without chapters

- "is there chapter detection? if yes chapters should be shown as little lines in the seek bar in the player osd
  and up and down should go to the next and last chapter. if a video file has no chapter markers then up and down
  should skip by 5 minutes, configurable in settings though."

## 2026-12-28 — Install the image

- "install it": the image e4d7ddd-home on the box, one reboot.

## 2026-12-28 — Bubbles that grow, transitions and Explore's hero

- "when a button bubble is highlighte[d] like the play or details bubbles it should be about 10% bigger than it is":
  read as 10% bigger than at rest (it grew by 5%).
- A collection opened from the Recently added row: a fade to the new screen, not a slide.
- Explore: a title opened there fades; make it the same animation as in the Movies view (the slide down).
- Explore's hero shows only Play and Details for the highlighted title, while the next screen has the right request
  details and "not in library" tags: show all of those in the hero.
- "fix all this, build it and update the pi": an image and one install are approved.
- Added the same evening, Explore: the Movies/TV switch covers the top of the logo; the name, year and "In your
  library" under the poster row aren't needed (the hero has them): "move everything down a bit so that the movies/tv
  bubble doesnt cover the top of the clearlogo and everything fits nicely".

## 2026-12-29 — Streaming titles that aren't in the library (research only)

- The best way to stream, with the fewest extra subscriptions: a debrid service, or straight from Usenet. Up to remux
  quality, the first frame in about 2 s and certainly under 5 s, skipping fairly free of lag; light on the hardware,
  sensibly sized buffers. In Search and Explore only, a Stream bubble for a title not available locally, chosen by a
  quality profile or scoring list as Radarr and Sonarr do. "we will discuss the details later when implementing this, for
  now just research what the best method of streaming is". On a new feature branch, merged into `main` later.
- Then: would a debrid service start faster and skip more steadily? If so its price is fine, for popular and recent titles
  only, the rest the existing way.
- Then: "create a handoff package for a new session".

## 2026-12-29 — Four small changes, then an image on the box

- "the small short slide up animation when going between the main home screen views can go. it should just be a fade."
- The same details page for series: "the details button for a show that is in progress should just show the details of the
  whole series. details of individual episodes are shown in the episode list anyway."
- "clearlogos dont seem to be loading for new media anymore? perhaps they are missing but in the explore view, most that
  are not local do not show, only a text title shows."
- A series in progress and still being released stays in the TV view's Continue, saying when the next episode comes out:
  all episodes out so far are watched, the next comes out in days, and it went back to Recently added. "it should show in
  the resume list, just with the play/resume button greyed out and a tag saying when the next ep is available. this should
  only happen within series, not when waiting for a new season's first episode."
- "build and update the pi": an image and one install are approved.

## 2026-12-29 — WireGuard on the box, checked

"wireguard is connected, thoroughly check it. make sure all traffic goes through wireguard". Streaming: the debrid
service's side of the test first, once this holds.

## 2026-12-29 — A show twice in the library, then an image on the box

"there is also one bug which should be addressed on the main branch where [a show] is showing up twice. both are [the same
season] but one has the first [episodes], and the other has the rest. figure out the cause of this and fix it. once fixed, build from main
and update the pi. also, just to check, updating the library also cleans the library right?"

## 2026-12-30 — Up next, and a skip button for intros

"One more thing to add to the main branch: - Implement an up next feature. Would it be possible to somehow either pull data
from some database which says when the credits start for an episode and show a next episode popup when they start? Or somehow
detect this from the video and audio? On a per episode basis? The fallback being the regular dumb version which just sets a
certain time before end value depending on episode length. If there is a database or it can cheaply be done audiovisual then
perhaps it would also be possible to detect when the intro/title sequence plays at the start and shoe a skip button for it
too?"

"once done, build from main and update the pi" (2026-12-30, of Up next and Skip intro).

"all good for points 1,2,3. run a review and push" (2026-12-30: Up next, Skip intro and the lit screen between episodes work on the TV; the push of `main`, this once, is asked of Claude).

## 2026-12-30 — The Up next card takes OK only after half a second

"maybe add a small delay before the up next card accepts being selected. ie it needs to be on screen for 0.5 seconds before
being clickable. pressing select for the frist 0.5 seconds that the next card is up will still just pause the media". Asked
too: why the intro database could get damaged, and what is outstanding.

## 2026-12-30 — No series twice on TV, the wizard's fixed pane

"logos in explore work. series detail page looks good. series waiting for next ep also good. any in progress series should not be
shown in the recently added row. we dont want to see it twice. the full episode list for a series in progress can be reached
through the details->episodes bubbles. setup wizard smoothness: yes do that. fixed pane with only content changing. dont worry
about the intro database. for now keep the weekly download and replace and assume it wont go wrong. [...] dont spend too long on
this as there is something else we need to address afterwards"

## 2026-12-30 — Fewer commits

"reduce the number of individual commits you make. we are making very many. bundle changes together a bit more to reduce the
commit count"

"build from main and update the pi" (2026-12-30, of `3c2d0f3`).

## 2026-12-30 — The TV view as the films' view, posters without captions, the hero's shadow

Of the three to try on the TV: a series in one row "good", the wizard "good too"; the Up next card's half second: "make this 1
second. same applies to the skip intro popup." Then:

1. "on the tv view, clicking a poster should do the same thing as it does in the movies view. ie it should take you to the hero
   view. this applies both to titles/posters in the continue section and the recently added section. selecting either should just
   slide everything down to focus on the hero view, just as it does in the movie view. with the selector landing on the play or
   continue button."
2. "the hero view of a series in the home tv view'r recently added row, when highlighted, shows info for some random episodes, even
   when all episodes are watched for that series. the hero view for a whole series should show info (description, ratings, etc) for
   the whole series, not one random episode. the continue watching section is fine. it should stay as is."
3. "the continue section of the tv view has a little tag on the poster which does not scale with it when highlighted and it grows.
   make it grow with the poster in unison. also remove the series name, sNNeNN, and episode name from underneath the highlighted
   poster. its already shown in the hero view so its redundant. also remove the series names from under the posters in the recently
   added section too as they are also unnecessary. this should free up some space under the posters allowing them to move slightly
   further down. currently when a poster is highlighted and it grows, it slightly overlaps onto the "continue" and "recently added"
   labels, so only move the poster row down, keep everything else where it is."
4. "also remove all the info from underneath the highlighted poster in the movie home view in the same way as in the tv view. also
   move the posters down by the same amount as in the tv view."
5. "the shadow around the hero view info is a pretty ugly hard cornered rectangle right now which makes it very noticeable when it
   moves and expands. ive attached a crude drawing of how i want the shadow to look normally (top frame) and after the details
   bubble is pressed. the transition should be animated smoothly between them. i presume you can just use a single shape that shifts
   right and up to cover the whole screen in the details page. the top frame's shadow should cover the whole area where the hero view
   shows text. the bottom frame has shadow everywhere. the feather should be nice and gradual, and the shadow strength can be a
   little stronger than currently." (The drawing: top, a rounded hill from the left edge at about 56% of the height, falling to the
   bottom edge at about 72% of the width, under logo, ratings, synopsis and bubbles; bottom, the whole screen.)

## 2026-12-30 — /team in every session

"make the `/team` command available to any session in any path. make it global to any claude session"

## 2026-12-30 — Movies' Continue opens the hero too; the update without a reboot

Asked whether OK on a film in Movies' Continue should go to the hero first, as TV's does: "yes.
then build from main and push to the pi but dont reboot it yet as im using it. i will just
reboot it later to apply the update."

## 2026-12-30 — The library database: repair it, and a check and repair in Settings

After a restart the library's database had two damaged pages (its list of pictures). "yes, repair
it and replace it on the pi. build in a check and repair database function into tern in the
settings."

## 2026-12-30 — A collection as the Movies view

"the ui in a collection should look like the ui in the home view. ie no text under the posters,
hero view of the highlighted title with the same play etc... bubbles, selecting a title slides
things down to focus on the play bubble in the hero view. etc. etc. make it the same as the
movies home view. after that build it and update the pi"

## 2026-12-31 — A film in progress only in Continue

"before you build it, fix the movies home view in the same way that tv was done to not show
in-progress titles both in continue and in recently added. if a movie is in the continue area,
it should not show in the recently added area too."

## 2026-12-31 — A weekly backup, restored in parts; the wizard only on a first boot

"backup once a week only, keeping only 2 backups. make the backup restorable in parts, like if i
only want to restore my watch statuses. this should also account for any missing titles post
restore compared to pre-restore. or say if i want to only restore my settings, but not the watch
status. idk what other parts there could be, but i think we can ignore the media artwork from
the backup as we can re-download it. only include things in the backup which are non recoverable
from the internet. the setup wizard should not come back after a restart if it was left early
from settings. it should only popup on first boot, and once its been completed/exited should not
come back on boot."

Added while it was under way: "also in the tv home view, move the SNNENN tag to be just
underneath the poster instead of on it. also, for all hero views, when a title is clicked and
the hero view slides down into focus, show the full summary. leave the truncated one in the
normal hero view though."

"Yes" (2026-12-31: build from `main` and update the Pi, of `2396916`).

"check for sd card errors now. posters arent loading up for some movies. or at least not for some time" (2026-12-31, on `2396916`).

"is there anything in tern, our code, which could be causing these issues? or wearing the sd card down more than necessary? i am using one of these sd cards" (2026-12-31, with a picture of the card).

## 2026-12-31 — Artwork and details there before a title is focused; suspend with the TV

"yes, lets load posters opportunistically into memory, but also prefetch the main chosen poster and backdrop for all the media
in our local library in the background. every title should have its one poster and one backdrop downloaded before they are ever
highlighted. same with its description and ratings and clearlogo. tern should pre-download everything needed to display when a
movie is focussed/highlighted before it gets focussed. check that this is the case. after that, implement "suspend to memory"
the pi5 has had this added in a recent update, I enabled it on my pi already. tern should suspend whenever the tv is powered
off and sends a cec signal to tern to state so. tern should then wake through cec too. i believe it should be a very simple
change as the command is simply `systemctl suspend`. to wake, im not sure, but hopefully also simple. add a setting to
enable/disable 'suspend with cec'. default on."
(The yes: also fewer saves of the tunnel's handshake, and one film's wrong match put right; the box not updated yet.)

## 2026-12-31 — `make generic`

"how can i build but in a generic way not using any of my build options? as someone would do when they clone the repo and built it themselves", then "yes, add the make generic command" (ignores `build-options`, `-generic` in the file name).

"yes" (2026-12-31: run `make generic` and check that the image holds nothing personal).

## 2026-12-31 — Back up now, a selector for restoring

"an update should install on tern regardless of if its generic or not right?" (yes; answered). Then: "add a setting to make a backup now. also for restoring backups, open a selector for the user. do backups go into the backup folder in the home/root dir?"

"fix the keys problem too. settings should be kept on the pi separate from the os, and files which get updated. new os updates should read the settings, applying all those which still apply. any which are no longer present should be ignored and pruned as to keep the settings tidy, and not let it bloat and cause issues later." (2026-12-31: the settings a box has only from its image, `keys.conf` and `defaults.conf`, kept in the box's own store; unknown ones pruned.)

"file sharing should remain on but only with the admin credentials. just like are needed for ssh. it should not be browsable as a guest" (2026-12-31, after hearing that LibreELEC's Samba server shares the settings folder with no login).

"Yes" (2026-12-31: build a personal image of `24d3afe` and update the Pi).

## 2026-12-31 — The Pi never wakes the TV

"I've just turned the tv off. Will the pi come back after 2m on its own or wait for me to turn the tv back on? I can wait. Also
the pi should never send a wake command to the tv. It should only ever listen for sleep and wake"

## 2026-12-31 — Review and push

"Details page is fine. At full screen width I don't think any summaries will need more than 4 lines. Review the commits and push"

## 2026-12-31 — No discs, no music, no pictures; skip steps

"In the settings there are some dvd and blue ray settings. Do they relate to physicals discs playing through a player or digital
discs too?" (answered: discs, all placeholders). "Yes remove all dvd and BluRay disc, as well as all music related settings and
capabilities and features. Also remove the pictures settings and features. Also implement the skip steps settings. Both the step
and delay. Steps should be a selectable list like it was in Kodi. Default ±10s."

"yes, build from main and update the pi" (2026-12-31, of `7aee63c`).

"I just rebooted it" (2026-12-31, after the card spoiled the start of `7aee63c`).

## 2027-01-01 — Bubbles that darken over a light picture

"bubbles are hard to read on a light or white background. Make them darken whenever whatever is being them is very light. Can we do this cheaply and dynamically? Like just sampling a rectangle of area behind each bubble like once every second and applying a 50% shadow. If there's a more performant method then feel free to use that instead"

## 2027-01-01 — The safer start, then an image and the update

"Yes. Then build main and update the pi" (to: add the safer start to `main`, which loads the system file into memory and checks it, then build an image and update the Pi with it and the darker bubbles).

"I want startup to be quick. Remove this startup change. I will get a new card" (2027-01-01: the safer start comes off `main`; the image and the update are of the darker bubbles alone).

## 2027-01-01 — A bubble's growth has a clunk near its end

"The bubble expand animation is not smooth. There's a weird clunk toward the end of the animation. It used to be smooth I think" (after the image of `dfa7e20`).

"Yes" (2027-01-01: build an image of `d7f3a40` and update the Pi).

## 2027-01-01 — An image of an SD card

- Make an image of the SD card attached to this PC (LibreELEC on it), flashable onto a new card so everything carries on as it was; shrunk to the occupied size if possible.

## 2027-01-01 — The setup page on a fresh card: Save scrolls up, the helper's buttons, what a source holds

"tern crashed, file system got corrupted. i flashed a new sd card now and installed the generic image to test setting it up through the web ui. all pretty good except that every time save is clicked in the web wizard it scrolls back up to the top of the page. fix that. also add buttons under sonarr and radarr sections to ask if to install the tern helper in each. also, and this is not just for the web ui, but sources dont get marked as containing either movies or tv series. i dont see any setting for this in tern or in the setup. does this make any difference? would there be any benefit to having the user specify what source contains what? you might not be able to access the pi anymore as i might need to re-add the ssh keys to it"

"i am now seeing an issue mounting the tv source. movies mounted fine and i can play media, but tv says waiting for first use. what is the issue?" … "no, i will restart the pi. you make the fix in the source code, then build and push an update" (2027-01-01: the path units' fix is in `536f1bc`; with it "Not connected yet" for a source nothing is set up for, tried again by the core; then an image and the box's update).

## 2027-01-01 — Episode options as a second bubble; scan and download progress by the clock

"on the left side of an episode in the episode list, add a tiny gear icon with an arrow pointing left. the same sort of arrow as we use in the home view to show the up and down but pointing left. tuck the two together neatly and tightly. this is the options indicator for that episode. also instead of the episode options being a little popup, make that episode slide over to reveal another identical square bubble with the options. this options bubble should also come forward towards the screen as if it was sitting in the background waiting. automatically have the focus move to that list. to get out of that list the user can press left again or back. the episode row should slide back to its original place. also add some little progress circles whenever there is some library scan happening and metadata is being downloaded. make it pretty nonintrusive. perhaps in the settings bubble to the left of the clock. the bubble can expand and contract as needed to encompass the status. make the changes, then build and update the pi"

## 2027-01-01 — The remote after a wake

"cec is a little slow to start after a wake. around 2 seconds before tern accepts a cec input. is there a way to speed
this up? might be from the tv side, but check if there is anything in tern that causes this."

## 2027-01-01 — How full the picture cache is, on its slider

Asked before it (answered): whether a new backdrop size fetches all artwork again; whether the artwork's reset stops a
download under way; "does the circle reset back to zero whenever it needs to restart?" (at a reset it didn't: put right).

"the picture cache setting slider should show how full the cache currently is. the circle should change to a vertical line,
the number on the right should remain showing how much is given, and on the left of the line should be another number saying
how much is currently used. the slider should be a warm yellow and reflect the fill level, relative to the selector line. if
the fill level is within 10% of the total size the line should turn red."

"yes" (2027-01-01: build an image of `51d58d3` and update the Pi).

## 2027-01-01 — Clearlogos for collections

"where can we find clearlogos for collections?" (a question; nothing asked to be built).

"Could collection clearlogos be improvised from movie ones? Does tmdb only have one clear logo per movie or choices like for posters and backdrops?" (looked at on the box's own logos: a film named as its collection fits every time; of the others about half have the series' name large over the film's own subtitle).

"Forget it" (2027-01-01: collections keep their name as text; nothing built).

## 2027-01-01 — After a wake, media never started

"Cache slider, episode options, skipping, sound all good. Waking seems to have some issues though. It woke and I tried to play some media but it never started then some warning showed up. I needed to restart tern to get it working again. Check why and fix it."

"Yes" (2027-01-01: build an image of `87e7548` and update the Pi).

## 2027-01-01 — Review and push

"Yes" (review the eight commits on `main` and push it to GitHub).
