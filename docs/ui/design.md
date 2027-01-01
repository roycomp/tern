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
  30 %), sets how frosted every piece of glass is: at 100 % fully blurred and tinted, at
  0 % nearly clear (barely blurred, a faint tint) but still glass (the bend, the rim of
  light, the specular).
- **Dark over a light picture** (the user, 2027-01-01: "bubbles are hard to read on a light
  or white background. Make them darken whenever whatever is [behind] them is very light"):
  a piece of glass brings what is behind it down to 45 % light where it is lighter, all of
  the piece alike, so over white it comes out half as bright as the white; over anything
  darker it is as it was. Its own shader measures it, at the piece's corners and not for each
  pixel (24 points of the blurred picture it samples anyway, the lighter ones counting for
  more), in every frame that is drawn: no timer, nothing read back from the GPU, and it
  follows a cross-fade and a moving bubble smoothly. `shaders::glass_vs`, the numbers in
  `lens.rs` (`SHADE_*`); `TERN_SHOT_BACKDROP=white` draws the worst case. Glass over playing
  video samples nothing and is dark enough as it is.
- **Control:** the TV remote's direction keys, OK and Back over CEC, or a USB keyboard and
  mouse. No gamepads.

## Scroll bars (the user, 2026-12-28)

"Add scroll bars anywhere there are long lists that the user needs to go up and down
through such that the scrollbar can be selected and moved up and down in larger steps. [...]
clicking up or down once should move the list by the number of visible items on screen -1,
so that one of the items of the last page is visible still so its easier to visually see the
scroll."

One piece for every list: what a bar does is decided in `ui/home/src/scrollbar.rs` (what is
in sight, a page, the thumb) and `home/bars.rs` (its keys), drawn in `layout/scrollbar.rs`;
each list only says how long it is and where its bar goes.

- **Where:** the full library, Search's results, the folder browser, a show's episodes,
  Settings' rows (a setup part's on the TV too), and every pop-up list that can be longer
  than its panel: the player's Audio, Subtitles and languages, Settings' pick lists and time
  zone, the seasons to request, a film's versions. Only while the list doesn't fit. Not on
  the pages of rows (Home, Explore), nor on what goes sideways. Settings' column of sections
  has one that only shows where it is, never the focus.
- **Reached** by Right from the list's right edge: a row's end, in a grid its last tile (a
  short last row's too). A fresh press: a held Right stops at the edge. **Left, Back or OK**
  go back to the list, on an item in sight, the nearest to the row and column it was on; Back
  there closes nothing.
- **On it Up and Down move a page:** the last row in sight, even partly (a tenth of it, or
  over half where a list fades out), becomes the first; going up, the first the last. A held
  key goes on. At an end nothing moves and the focus stays on the bar. The page and channel
  keys leave it and do what they always do; a digit types on Search; over a file the play and
  skip keys keep their meaning; other keys do nothing.

  | List | A press moves |
  |---|---|
  | The full library | 1 row of 7 (a row and most of the next are in sight) |
  | Search | 1 or 2 rows of 4 (whether its heading is in sight) |
  | The folder browser | 3 rows of 5 |
  | A show's episodes | 4 |
  | Settings' rows | what is in sight less one (rows and headings differ in height) |
  | Settings' lists, a film's versions | 7 of the 8 showing |
  | The seasons to request | 6 of 7 |
  | The player's lists | 5 of 6 |

- **Look:** at rest a thin white thumb (6 px) in a faint groove, with a soft shade round it so
  it reads over a bright picture; with the focus it widens (14 px), lit as the focus is
  everywhere, in a groove of smoke, and the list's own lens or grown tile goes: one focus on
  the screen. The thumb is as long as the share in sight (56 px at least). It lies in the
  frame's right margin, beside Search's results, or in a panel's rim: over no words, and the
  list keeps its layout. While it has the focus a list's edge rows don't fade (the row a page
  kept is there). Settings' line under the rows says "Up and Down move a page, Left returns
  to the list".
- **Motion:** the list's own scroll (the same spring) and the bar's widening, nothing else;
  over video it fades instead of widening. It makes no capture (its glass samples nothing).
- **A list left where the bar put it** stays there until the focus needs it moved. A list
  that changes under its bar keeps it while it still doesn't fit; else the focus is back in
  the list.

## Home

Tern boots into Home with the Movies tab open.

### The top bar

Left to right: **Search, Movies, TV, Explore**; at the far right **Settings, Power**. Each
is an icon. The two glass bubbles have names (the user, 2026-12-17): the top-left one
(Search, Movies, TV, Explore) is the **quad-bar**; the top-right one (the clock, Settings,
Power) is the **clock bar**.

- Moving the selection up into the bar highlights an icon, which widens smoothly to show
  its word ("Movies", "TV" and so on).
- Moving the selection from one tab to the next changes the tab shown below: one fades out
  as the other fades in, and nothing moves (the user, 2026-12-29; it slid up a little until
  then), a page left scrolled included.
- OK on an icon acts:

| Icon | Moving onto it | OK |
|---|---|---|
| Search | shows the Search tab | puts the selection on its keyboard (below, "Search") |
| Movies | shows the Movies tab | opens the full movie library, sortable in several ways |
| TV | shows the TV tab | opens the full TV library (every episode, for now), sortable |
| Explore | shows the Explore tab (films and TV from TMDB) | puts the selection down into the tab's main area |
| Settings | (no tab) | opens Settings, a view of its own outside Home |
| Power | (no tab) | drops down a list: Update library, Reboot, Shut down |

**Update library** asks the core to scan every place now; "Updating the library…" shows at
once, and when the scan ends a message says what it found ("Library updated: 412 videos, 12
new, 1 missing"). The core's own scans (at start, daily) say nothing.

**Scanning and downloading** (the user, 2027-01-01: "add some little progress circles whenever
there is some library scan happening and metadata is being downloaded. make it pretty
nonintrusive"): the clock bar opens to its left for a small circle (24 px, white on a faint
whole one, filling clockwise) before the time, and closes again after it. Two of them, each
only while its work goes on: nearest the time what TMDB is asked for (titles matched, pictures
fetched), left of it a scan of the places (by the files of the last whole scan or by its
places, whichever is further). Quiet: one shows only once its work has lasted 0.9 s, never goes back, moves by
twenty-fourths (so a long download draws a frame now and then), and stays full for 0.7 s at the
end. The artwork's reset starts the downloads' circle over.
Nowhere but in that bar, and nothing moves for them under a film or Settings
(`crate::busy`, `View::sync_busy`). The arrival notice keeps clear of the bar at its widest.

### The rows, as the user set them (2026-12-15)

This replaces what the two sections below say where they differ; it is not built yet.

- **The hero follows the focus:** while the focus is on a poster, the hero shows that
  title (its backdrop, logo and details). On the bar or the hero's buttons it rotates and
  holds as before.
- **Continue sits beside Recently added, in one row.** With something in progress, a
  **Continue** section is at the row's left, then a gap, then **Recently added**, moved
  right. More than three in progress: three show, the third half faded to say "more to
  the right". Moving right through Continue reaches Recently added, which then takes the
  whole width as it does alone, with a small left arrow by its title; Left from its first
  tile, or Back, returns to Continue. Nothing in progress: Recently added alone.
- **A title shows once: in Continue, or in Recently added** (the user, 2026-12-30 of series,
  2026-12-31 of films: "if a movie is in the continue area, it should not show in the recently
  added area too"). One rule for both views (`home::same_title`): the same film, by whichever of
  its versions, or the same series, by whichever of its episodes. Played from Recently added, it
  goes to Continue and the hero and the focus go with it; watched to its end, or its place
  cleared, it is back in its place. The hero picks among the Recently added left, and from
  Continue when every one is in progress (the row is then Continue alone). A collection's card
  stays while a film of it is in Continue: the core gives the film itself there, and the card
  stands for its other films too.
- **TV shows only series:** every TV tile is the series' poster, never an episode's
  still. Recently added lists a series once (by its newest episode), and not at all while it
  is in Continue (above; its episodes are at Details, Episodes). **Continue** is in
  recently-watched order, one tile per series: the episode in progress (with its progress
  bar), or the next episode after the last one watched; a small `S01E02` tag sits just under
  the poster (the user, 2026-12-31: "just underneath the poster instead of on it"), flush with
  its left edge as the row's title is, 8 px below it (`layout::tag_under`); for a series that
  waits for its next episode, that one's number.
- **OK on any TV tile brings its series' hero down** (the user, 2026-12-30: "clicking a poster
  should do the same thing as it does in the movies view"; until then it played Continue's
  episode and opened the episodes of the others), from Continue, Recently added and Top rated
  alike, as "OK on Recently added…" below says of a film: the focus lands on Play (Resume,
  Continue), or on Details for a series that waits for its next episode. Details there opens
  the series' details, with Options and Episodes ("A series' screen"); Back goes back up to the
  tile. The Play key on a tile still plays at once. A file not recognised, of no series, plays
  by OK too.
- **Play for a whole series plays its next episode, never its newest** (2026-12-30): for one not
  in Continue, on TV's hero, by the Play key on its tile and on its own screen alike, the episode
  in progress, else the first not watched, else the first. The core chooses it, given the show's
  own item; Recently added gives a series as its newest episode, so that item is asked first and
  played as it comes (`Home::play_show`). Any other key that acts lets the wait go; a failed
  answer says "Couldn't play …" and why. A series in Continue plays its episode there.
- **What TV's hero says goes by the row** (the user, 2026-12-30: "the hero view for a whole
  series should show info (description, ratings, etc) for the whole series, not one random
  episode. the continue watching section is fine"): for a tile of Recently added or Top rated,
  and as it changes by itself among those, the show's own title, facts, ratings and overview,
  as its details say them, watched or not (`Home::says_series`, `Words::of_series`); for one of
  Continue its episode's number, name and overview. The words stay the same as the hero comes
  down, and turn into the show's as Details opens.
- **Rows peek:** while the focus is on the bar or the hero, the rows sit low with only
  their top fifth showing. Moving down to a row brings it up to where it sits today.
  Whether there are rows above or below shows in the screen's corner (below, "The
  corner's carets").
- Posters are plain square images, no glass (the user, 2026-12-15).

- The hero's cluster (logo, details, buttons) sits just above the rows while they peek at
  the bottom, and moves up with them (the user, 2026-12-15).

### The Movies tab

Top to bottom:

1. **The hero view:** one random movie at a time, changing about every 5 s (the time is a
   setting). It shows the movie's logo, its details beneath (year, runtime, rating,
   genres and a line of plot), and under those two buttons, **Play** and **Details**.
   - While the selection is on the hero view it holds its title.
   - Left and Right there step back and forward through the titles shown recently.
2. **Resume:** movies in progress; the row is absent when there are none.
3. **Recently added.**
4. **Top rated** (was "Top of the last 12 months" until 2026-12-18): the library's best
   rated released in a window chosen at the row's title, as Explore's Top rated row (the
   user, 2026-12-18): the same window chooser (This week, This month, This year, All time;
   This year first), the same "by IMDb" note of the score it is ranked by (Settings'
   `explore.top_rated_by`). Driven by the core's `Row::TopRated(window)`; titles without
   the score are left out. Up from the row's posters reaches the chooser, where Left and
   Right change the window at once (the row asked again; what it showed stays until the
   answer comes, then from its start), Down returns to the posters, Up goes to the row
   above. The window is kept for the session, each shelf its own (Movies', TV's), as
   Explore's halves keep theirs; it is a UI choice, not a setting. A window with nothing
   rated keeps the row, its chooser and a line ("No films from the last 7 days are
   rated."), the focus on the chooser; the row is left out while the core can't rank yet
   (no ratings fetched) or the shelf has nothing else. TV's shelf has the same row.

Each row scrolls to the right through about 50 titles.

Up from the first row goes to the hero's buttons, and from there to the top bar.

**As built (2026-12-15), from the core's library (ADR-0013, step 1):**

- The rows are the library's own (`Row::Resume`, `RecentlyAdded`, `TopOfYear`), 50 asked
  each. A row that is empty, or that the core can't answer yet ("not yet": the year's best
  waits for ratings), is left out without a word. When the core says a row changed (a file
  started or finished, a scan) it is asked again; the focus stays on its row and its item,
  and if its row went, on the row now in its place.
- **A tile** is a **poster** (2:3, 224 x 336 at 1080p) for films and for episodes outside
  Resume (the show's poster): seven a row, on one column pitch (250) shared by every row so
  columns line up. The poster fills the tile's glass inside the same G2 corners (clipped by
  the same distance field as the glass) and fades in over 150 ms over the generated
  pattern, which stays as the placeholder (seeded by the item's id, so a title keeps its
  look). Where there is no poster (not matched, none on TMDB, not fetched yet) the pattern
  carries the item's name in two lines, as before; on TV's Continue only the
  series' name, where the others have theirs: the tag says the episode (2026-12-31). **Nothing
  but that tag is written under a poster** of Movies' or TV's rows, the focused one included (the user, 2026-12-30: "its already shown in
  the hero view so its redundant") and of a collection's view (2026-12-30); the full list's
  focused poster keeps its caption (its title and its year or episode). A resume point with a
  known length: a thin white progress bar along the tile's foot; watched: a green tick at its
  top right.
- **A focused poster grows as one thing** (the user, 2026-12-30: "make it grow with the poster
  in unison"): by 8 % about its middle, and all that stands on it by the same factor in every
  frame: TV's `S01E02` tag under it, the progress bar, the tick, the name on a poster not there yet, the
  fade over Continue's third (`layout::row_tile`, `Growing`; its small letters are drawn from
  letters of the grown size, `text::Face::SmallGrown`, so they are sharp grown too).
- **The posters sit 18 px lower than their row's title band** (`TILE_DROP`, on both tabs), in
  the room the caption had, so a focused one, grown, is clear of "Continue" or "Recently added":
  11 px from the letters' lowest point to its outline (the user, 2026-12-30: "only move the
  poster row down, keep everything else where it is"; it lay over the title by 7 px). The row
  titles, the rows' pitch, the page's scroll and the hero are where they were, with TV's tag under
  the posters too (2026-12-31): under a focused one, grown, it ends 27 px above the frame's foot,
  in the half room (24 px) that the captions of the full list, Search and Explore keep. The
  18 px come in as the rows rise: while they peek as much of the posters shows as before
  (`layout::tile_drop`).
- **TV's Resume** shows **wide tiles** (16:9, two columns wide, 474 x 267): the episode's
  still, else the show's backdrop, darkened toward the foot under the show's name, the
  episode (`S01E02 · title`) and the progress bar. The focus moves by what is on screen
  (one wide tile is two columns of the row below).
- **The hero** shows one of the recently added, picked at random, and a new one every
  *Hero rotation* seconds (Settings, Interface: the core's `interface.hero_seconds`, 4 to
  30 s, 8 by default, followed at once) while the focus is elsewhere (the interval starting
  again when the tab comes into view); while Play or Details has the focus it
  holds. Left on Play steps back through the last ten shown, Right on Details forward again
  (past the last: a new pick, remembered). Its **backdrop fills the screen behind Home**
  (the generated background only where there is none), slightly dimmed at the foot for the
  rows and at the left for the words, cross-fading over about 0.7 s when the hero
  changes. **The backdrop on screen is held whole until the new one is there** (the user,
  2026-12-18: "just hold the old background till the new one is ready and then fade to
  it"): the new one fades in over it as it arrives (or over the change, if it was there
  already), never through black; moving on quickly, only the focused title's is faded to,
  one that comes after its title was left is never drawn (and one more than half in when
  the focus moved stays as the held one); a title with no backdrop at all (none, or none
  to be had) has the held one fade to the generated background. Two backdrops are drawn at
  most (the held and the coming; the next hero's is still fetched ahead, unseen). Explore's
  hero does the same (`layout::follow_backdrop`); the glass refracts it (it is drawn into the background the glass blurs). The
  next hero's backdrop and logo are fetched ahead. On it: the title's **logo** (TMDB's, in
  a 640 x 160 box at its bottom left) or, without one, the title in large type; then year ·
  runtime · certification · up to three genres (an episode's number and title first, the
  state last: "Resumes at 40:00 of 2:12:00", "Watched"), the rating's place left empty
  until ratings come; then two lines of the overview, cut with "…" (all of it on the title's own
  hero: "The whole overview", below). Under all of the cluster, over the
  backdrop, lies one **shade** (the user, 2026-12-30, of the soft-edged rectangle there
  before: "a pretty ugly hard cornered rectangle"; "a single shape that shifts right and up
  to cover the whole screen in the details page"; "the feather should be nice and gradual"):
  a hill of darkness from the frame's bottom left corner (`layout/shade.rs`), a quarter of
  an ellipse about 600, 860 that reaches 1300 px right and 580 px up, whole left of and
  below its middle. It takes 54 % of the backdrop's light where it is whole (46 % over the
  details, on the same spring, for the backdrop to stay a picture), nine tenths of
  that at 0.44 of its reach, half at 0.71, nothing at the end, on a curve with no edge. The
  longest logo, overview and bubbles lie in nearly all of it; only the longest facts and
  titles reach into the feather. It is the same whatever the words, so a change of hero
  leaves it as it is (a title's own hero, its words higher for its whole overview, has it as much
  higher). It rises and lowers with the cluster on the same springs, whole beneath
  it to the frame's foot, and goes as the cluster goes up under the bars. As the details
  open its middle goes to the frame's top right corner on their spring, which leaves the
  whole frame evenly dark; Back is the same backwards; a cross-fade of two screens moves the
  one shade from the old place to the new (`View::blend`). A title's own screens, a series'
  episodes (even, as over details) and a collection's have it too. With it the backdrop's
  darkening toward the left went (the picture is clear beside the hill, as in the user's
  drawing); the one toward the foot stays, for the rows. What the left gave the quad-bar, whose
  focused word is white on light glass, a small shade in the frame's top left corner still
  gives (30 %, to nothing 1000 px right and 330 px down), there while Home's bars are. It is no
  layer: the backdrop's own draw darkens by it (`shaders::GROUND_FS`), dithered, since so long
  and dark a ramp would band in 8 bits. Its first button reads **Resume** for
  an item in progress, else **Play**; on TV, by the core's Continue row (one item per
  series played: its episode in progress, else the next after the one watched last),
  **Resume** for a series with an episode in progress (that episode, from its place) and
  **Continue** for one part watched (the next episode, from its start); else **Play** (the
  user, 2026-12-18). Details opens the title's own screen (below). The hero's motion (its
  cross-fade, its cluster rising and lowering with the rows, its buttons lighting), on Home
  and Explore, takes 1.5 times as long as the rest's (`motion::speed::HERO_SLOWER`, the
  user, 2026-12-17); the rotation's time and the frame rate are unchanged.
- **No motion ends with a jump** (the user, 2027-01-01: "a weird clunk toward the end" of a
  bubble opening). A spring rests on its target in one last step, so how near it must be says
  how big that step is (`motion::SETTLE`): three thousandths for what grows, widens or moves
  (`Spring::new`, 0.4 px of the longest word's pill; until then a twentieth, 7.7 px), a
  hundredth for a fade (`Spring::fade`: nothing fainter is drawn), a twentieth of a pixel for
  a scroll (`Spring::pixels`). A pill opening and the fades beside it end in the same frame.
- **A button bubble with the focus is 10 % bigger than at rest** (the user, 2026-12-28; 5 %
  until then; `layout::BUTTON_GROW`): Play or Resume, Details, Options, Request, Request
  more, a show's bubbles. It grows about its middle, its word and icon
  with it, drawn from letters of the grown size (`text::Face::Grown`, `IconSize::Grown`), so
  they are sharp at rest and grown alike (`layout::Growing`). Two bubbles of a row stand
  28 px apart (`BUTTON_GAP`; 22 until then, 18 beside a show's bar of seasons): at least
  8 px stay clear whichever has the focus, with the longest words a button shows. Over
  video nothing grows, as before.
- **Play** on a tile, or the hero's Play, plays the item by its
  id: the core opens its file from its resume point, less 5 s. A refusal (its file missing, its
  share offline, the player busy) is a message in words, and Home stays where it was.
- **Nothing to show yet:** "Loading the library…" until the core answers; while a scan runs
  and the shelf is still empty (the first scan), "Scanning…" with its counts (videos and
  folders found so far, places done); an empty library says "No films yet" (or "No TV yet")
  and that Settings' Media sources hold the shares it is found on; a library that can't be
  read says why.

### The TV tab

The same as Movies, except the first row, **Resume / Continue**, which joins two cases:

- **An episode stopped partway:** it shows with a progress bar matching how far it got; its
  Resume, or the Play key, resumes it where it stopped.
- **Several series in progress:** one entry per series, the most recent first.
- **Nothing unfinished:** the series watched last shows with its poster, fanart or image
  and a **Continue** label; its Continue plays the episode after the last one watched.

As built (2026-12-15): Resume is the core's (episodes stopped partway) as wide stills (see
Movies); Continue comes later.

**A series waiting for its next episode** (the user, 2026-12-29: "it should show in the
resume list, just with the play/resume button greyed out and a tag saying when the next ep
is available"): a series whose episodes on the box are all watched stays in Continue while
the season's next is to come (the core says which and when, `Details::awaited`; never for a
new season's first).

- **Its tile** is tagged with the coming episode (`S01E03`), with no progress bar and no
  watched mark.
- **The hero** says that episode's number and name and the show's overview. **Continue** is
  greyed and never has the focus, which starts on Details; beside the buttons a dark capsule,
  Explore's "Not in your library" one, says when: "Next episode today", "tomorrow", "Monday"
  (two to six days on), "14 January" (later; its year when it isn't this one), and once its
  day has passed with it not on the box, "Episode 3 came out Monday". The day is its air
  time's in the box's time zone, else TMDB's date; the words change as midnight passes.
- **Nothing plays for it**, wherever the series stands (its tile, the hero here and on
  Explore, its own screen, Search): the Play key says the same line as a message. OK on its
  tile brings its hero down, the focus on Details; any of its episodes can be played again from
  Details, Episodes.

### A show's seasons and episodes

Opened by OK on a show in the full TV list (Play there plays its next episode at once) or on
its Explore poster, or by **Episodes** on its own screen ("A series' screen"), which Back
returns to.
Over the show's backdrop: its logo (else its name, large) and year · runtime ·
certification · genres; under them the **season chooser**, a glass capsule of the seasons
like the sort chooser (the one shown on a faint fill, a lens of brighter glass while it has
the focus); under it the season's **episodes** as a list, each its still (16:9, with its
resume bar and watched mark) and beside it `S01E02 · title`, its length · air date · state,
and two lines of its overview; the focused one on a capsule of brighter glass.

- Opens on the episode to watch next (the one half seen, else the first not watched) in its
  season.
- At the chooser's left, a lone **Options** bubble (glass, the bar's tint, a lens while it
  has the focus): the series' options, as a film's (below).
- At the chooser's right, while Sonarr has seasons of the show not all there, a
  **Request more** bubble (the same glass): the seasons to request ("A show's seasons",
  under Explore).
- **Keys:** Up and Down move through the episodes (the page keys by three); Up from the
  first reaches the chooser, where Left and Right change the season at once, Left from the
  first season reaches the Options bubble, Up opens the season's options, and Down or OK
  return to the list. On the bubble OK opens the series' options, Right returns to the
  chooser's first season, Down to the list. On an episode Left or Menu open its options, and
  so does Right unless the list has a scroll bar (more than four episodes), which it then
  goes onto ("Scroll bars"); OK or Play plays it. Back closes an open menu, else returns to
  where the show was opened from.
- **Options** (a menu of smoked glass, the film screen's):
  - the series' (under the bubble): mark the series watched or unwatched (every episode of
    every season, the specials among them; the show's item, one request; "Mark series as
    unwatched" only once all of them are watched, and it takes the series out of Continue too), choose
    its poster and fanart (the film's chooser, for the show), remove the series from Tern's library (every episode; OK, then OK again;
    the view closes);
  - a season's (under the chooser's lens): mark the season watched or unwatched (a season
    partly watched is offered as watched, and all of it is marked), remove
    the season from Tern's library (OK, then OK again): one request for the season, the
    core changing all of its episodes or none (Specials and the episodes known only by
    date are seasons too); the view asks the episodes again when the core says they
    changed;
  - an episode's: mark it watched or unwatched, start from the beginning
    (an episode with a resume point, not watched), remove the episode from Tern's library.
    **Not a menu** (the user, 2027-01-01): a small arrow and a cog, close together in the margin
    left of the focused episode, say that its options lie that way. Opened, the row slides to
    the right, partly out of the frame, and a bubble as high as it, of the same glass and
    corners, comes forward from behind it into its place at the left: from 84 % of its size and
    dark to its own, a line a choice, the lens on the first. The row's light goes over to it,
    the scroll bar fades. Left, Right, Back or Menu put all of it back; the focus moving on
    meanwhile waits for nothing. Motion: one spring (`View::aside`), turned round where it is.
  Removing is Tern-side only, as a film's: the files stay, and the next library update
  finds them again.
- **Whose options** (2026-12-28): what is asked of the whole series is asked of the show's
  own item, which comes with the core's answer, whatever the screen was opened from. TV's
  Recently added gives a series as its newest episode, and "Mark series as watched" from there
  used to mark that episode alone. Until the answer there is no series' menu (the screen says
  "Loading…", with neither the bubble nor the bar); its backdrop is the same before and after.
- While asked: "Loading…"; a refusal says why, and OK asks again.

## The full library (Movies, TV)

Opened by OK on the Movies or TV icon. Sortable by title, year, date added, rating and
runtime.

As built (2026-12-15): under the bar in place of the tab, the shelf's name in large type
and how many it holds ("18 films"); at the right on the same line, the sort chooser, a glass
capsule of **Title, Year, Date added, Rating, Runtime** (the order shown in full ink on a
faint fill; all five can be chosen, 2026-12-17). Under
them every item as a grid of the rows' posters, seven a row in the rows' columns, the
focused one's caption under it, scrolling to keep the focused one whole and fading under
the head. TV's holds **one tile a show** (its poster); OK opens the show (below, "A show's
seasons and episodes"). It opens sorted as it was last. By **Rating** the best first (IMDb
users' score, more votes first among equals), titles without a score last; until any ratings
were fetched the core answers "not yet", shown as "The list can't be shown" over "That needs
ratings, which haven't been fetched yet. OK tries again; Back returns."

- **Keys:** Left and Right along a row; Up and Down by a row in the same column (into a
  shorter last row at its last tile); Right from a row's last tile onto the scroll bar
  ("Scroll bars"); the page and channel keys by three rows; OK or Play plays the tile. Up from the first row reaches the chooser: Left and Right move a lens of
  brighter glass between the orders that can be chosen, OK chooses (the list is asked again,
  from its first tile), Down returns to the grid where it was. Back, from either, returns to
  the bar's icon.
- The list follows the core: asked again when it says the list changed and after a scan;
  an item's state changes in place.

## Search

Opened by OK on the Search icon (or Down from it): a keyboard on the left, and on the right
the results, which change as the user types (the user, 2026-12-17: "Search should give
results dynamically as type. Results should come from both media I have as well as tmdb.
Results which are local should play from local. Clicking a result shows the info screen not
plays it.").

**As built (2026-12-17):**

- **The keyboard** is Settings' (the same component and keys), unmasked, in a glass panel
  under the quad-bar at the left: the field at its top (the text typed, a caret while the keys
  have the focus; "Type a title" dimly while empty), a line under it, then the keys, six a
  row, the letters in their order then the digits (`a`-`f` ... `y z 1 2 3 4`, `5`-`0`), and
  **Space, Delete, Clear**. No Shift (a search ignores case), no Cancel and no Done: each key
  that changes the text searches again at once. The remote's number keys type their digit
  wherever the focus is on the tab. A USB keyboard's letters can't be typed yet (the core's
  input carries keys by meaning only: open, below).
- **The line under the field** says where TMDB's half stands: "Searching TMDB…" while TMDB
  is asked; "Only your library: no TMDB key", "TMDB refused the key", "TMDB not reachable"
  when it can't be; "Type 2 letters to search TMDB too", dimly, for one letter; nothing once
  TMDB answered.
- **The results**, at the right, a grid of the rows' plain posters, four a row, each with its
  name and a line under it: its year and "In your library" for the library's (with their
  resume bar and watched mark), its year and TMDB's users' score ("TMDB 7.4") for TMDB's. The
  library's come first, in the core's order; TMDB's start a row of their own under the heading
  **More on TMDB** ("On TMDB" when the library found none). A title both have shows once, as
  the library's. The grid scrolls to keep the focused poster whole, fading out under the bar;
  the pictures come as everywhere else (below, "Pictures"). The results shown stay until the
  answer to the text as it now is comes, so typing doesn't flash. With nothing typed: "Search"
  and "Type a title: your library and TMDB are searched as you type."; nothing found: "Nothing
  found"; the library failing: "Search failed" and why.
- **Keys:** on the keyboard the arrows move between keys (rows don't wrap round), OK presses;
  Right from a row's last key goes over to the results (to the one focused last), Up from the
  top row to the quad-bar. In the results Left and Right along a row (Left from its first back
  to the keyboard, Right from its last onto the scroll bar, "Scroll bars"), Up and Down by a
  row in the same column (as far as the row is long), Up
  from the first row to the quad-bar. **OK on a result opens its screen, never plays it**,
  even for a film in progress: a library film its own screen (Play there plays the library's
  file, from where it stopped), a library show its seasons and episodes, a TMDB title its "Not
  in your library" screen (as Explore's). Back from that screen returns to the Search tab as it
  was (text, results, focus). The Play key on a library result plays it; on TMDB's it says it
  isn't in the library. **Back** from the tab (or from the quad-bar's Search) returns to the
  tab shown before Search, the query cleared.
- The text typed is never logged; each key typed is a new search, and only the last one's
  answers are shown.

## Explore

**As built (2026-12-17), from the core's Explore lists (TMDB, ordered with MDBList's
ratings), split in two halves, Movies and TV (the user, 2026-12-17: "explore should work
like movies/tv does"):** each half is the page of the Movies tab, top to bottom:

1. **The switch**, a small glass capsule, **Movies · TV** (the half shown on a faint fill,
   a lens of brighter glass gliding to it while it has the focus), just under the
   **quad-bar**, centred on the quad-bar's glass at rest (icons only: no item focused,
   no word shown; `layout::quad_rest`, so the switch doesn't move as the bar's items open
   and close; the user, 2026-12-18), a small gap below it (26 px at 1080p: wide enough
   that the two glasses don't bend each other). It stays there and stays visible whatever
   has the focus (the user, 2026-12-17); the page rising under it (to Top rated) fades out
   before it reaches the switch's foot, over 20 px (`PAGE_FADE`), and the hero's logo never
   goes under it: at least 22 px stay between them with the focus anywhere from the bar to
   Popular, and on the way (the user, 2026-12-28). Movies at start; the half chosen is kept
   for the session.
   Changing it cross-fades the page as a change of tab does (its content slides in a
   little here), the switch itself staying as it is.
2. **The hero cluster**: the first Popular title at first, then, as on Movies, a new one
   of the half's **Popular** picked at random every *Hero rotation* seconds (each of them
   before any again; never one of Top rated) while the focus is on the quad-bar, the switch
   or a window chooser; it holds while Play or Details has the focus, where Left on Play
   steps back through the last ten shown and Right on Details forward again (past the last:
   a new pick). On a poster it follows the title the focus rests on, after the Movies tab's
   delay (250 ms), and holds there; once the focus leaves the rows it rotates again from
   Popular an interval on. The half not shown waits (its interval starts when it shows).
   The next hero's backdrop and logo are fetched ahead. A title the library hasn't has its
   **logo** and fuller facts from TMDB's details (the user, 2026-12-29), asked once for each
   title the hero settles on (at once on the poster the focus rests on, else after 250 ms)
   and for the next one, the last 64 kept (`explore::Told`): the logo cross-fades from the
   title in large type, the facts line and ratings from the list's; the list's overview
   stays, so nothing under them moves. No logo, or no answer: the title in large type. Its
   text (logo or title, facts with ratings, overview) over its backdrop, which cross-fades
   from title to title. Under it, for a title the library has, the Movies hero's **Play** and
   **Details** (Play reads "Resume" for a film in progress); for one it hasn't, **what its own
   screen shows** (the user, 2026-12-28; a dimmed Play until then): **Request** with the word of
   its state (dimmed when it takes no OK), **Request more** for a show that has it, **Details**,
   the dark "Not in your library" capsule, and the state's line under them ("Request", below).
   One function draws that row for both (`layout::explore::title_row`). The cluster sits low
   while the rows peek (the focus on the bar, the switch or the hero) and goes up with them, as
   on Movies.
3. **Popular** and **Top rated** of the half's kind, up to 40 plain posters each, scrolling
   like Movies' rows, the corner's carets as Movies'; a library title
   carries its watched tick and progress bar. Popular's focused poster has **no caption**
   (the user, 2026-12-28: the hero above says it all), and no room is kept for one: with the
   focus there the page isn't lifted, the hero stands whole under the switch, the line under
   its buttons, Popular's title and the posters under one another without touching, the
   focused poster grown whole over 40 px of the frame's foot, and nothing of Top rated below
   it. Top rated's focused poster keeps its caption (title, "year · In your library"): the
   hero is out of sight there, so nothing else says them. Top
   rated's title carries a **window chooser**, a capsule as the switch (This week, This
   month, This year, All time; This year at start, each half its own, kept for the session),
   and a note of the score it is ordered by ("by IMDb", following `explore.top_rated_by`).

Explore has no Folders row (the user, 2026-12-17, ADR-0014): the folder browser is reached
from a media source's editor in Settings (Browse).

Keys, following the picture: Down from the quad-bar reaches the switch (entering Explore
leaves the focus on the quad-bar); Down (or OK) from the switch returns to where the focus
was in the half shown, else the hero's first button (else its rows, with no title to
show); Up from
the hero reaches the switch, Up from it the quad-bar; on the switch Left and Right change
the half (its lists asked at once). Left and Right on the hero move between its buttons, two
or three of them, and past the first and the last through the heroes shown (above); a
dimmed Request takes the focus too, and OK on it does nothing; when the buttons change under
the focus (an answer, a title that comes into the library) it stays on one that is there.
Down from the hero reaches
Popular where its focus was; Left and Right along a row; Down from Popular to Top rated on
the same column on screen (nothing under Top rated); Up from Top rated reaches its chooser (Left and
Right change the window, Up goes to Popular); Up from Popular the hero; Back anywhere goes
to the quad-bar. Each half keeps its own focus, rows' scroll, window and hero. A half's lists are
asked each time it is shown, and again when the core says one of either half's changed (a
key set, the order's source changed).

States: while a list is on its way its row shows dim stand-ins; a list that can't be had
says what to do in a line in its place ("Explore's films come from TMDB: set a TMDB key in
Settings, Media, Library", the key refused, TMDB unreachable), each half on its own; when
neither list of a half has titles there is no hero, the rows move up under the switch and
nothing peeks. "Updating…" stands by a title while the core
refreshes a list it already showed; a failure later keeps the titles shown.

**A title from Explore:** one the library has is that library item everywhere. A film: OK
on its poster opens its own screen, or plays it if in progress (as on Movies); the hero's
Details opens its screen; Play (the button or the key) plays it from where it stopped. A
show: OK on its poster opens its seasons and episodes (the TV tab's series view), the
hero's Details its own screen ("A series' screen"); Play plays its next episode ("Resume" or
"Continue" when it is in TV's Continue; greyed while it waits for one). A title the library
hasn't opens **its own screen** (OK on its poster, or Details), in the film screen's look
(backdrop, logo or title, facts with ratings, overview, who directed and who is in it, once
TMDB's fuller details come; what the list carried until then), with no Options, a dark
capsule saying **"Not in your library"**. A show's facts there: its seasons, its years
("2019–2023", or "2019–" while it runs), certification and genres; "Created by" its
creators. Back returns to where it was opened from. The Play key on such a poster says it
isn't in the library. A TMDB search result opens the same screen.

**OK on a poster brings the hero down, as on Movies' Recently added** (the user, 2026-12-28;
it cross-faded until then): for a film the library has and for any title it hasn't, in both
halves, from Popular and from Top rated, the same motion (`layout::film_slide`, below: "OK on
Recently added…"): the hero, already that title's, comes down to its low place with its
buttons, the rows go down and out of the frame, the bars, the switch and the carets fade out,
the backdrop stays; from Top rated the page goes back to its top in the same motion. The
screen's buttons and line are the hero's own, so nothing cross-fades under them. Back runs it
backwards, the focus on the poster; Details part way opens the details from there. A show the
library has cross-fades into its seasons, as on the TV tab, and so does a title chosen before
the hero has followed it (under 250 ms).

**Request (ADR-0015, 2026-12-18; the instance's state, 2026-12-18).** Where Play would be, the
screen's first button, a glass button, the capsule beside it; a line under them. The same row
stands on Explore's hero for the title it shows (the user, 2026-12-28), and does the same.
The button shows the title's state **as its instance says it**, not as Home remembers it
(`ArrTitleState`, by kind and TMDB id: Radarr for a film, Sonarr for a show;
`ui/home/src/requests.rs`):
- Not known yet: **Request**, dimmed, until the first answer or for 1.5 s at most
  (`requests::ANSWER_WAIT`), so it never turns from an active Request into "Requested" under
  the finger (2026-12-28).
- Not there (and with no answer in that time): **Request**, active; the line "Asks Radarr to
  add this film" ("Asks Sonarr to add this show"). OK asks the core (`RequestTitle`); while its
  answer comes the button reads **"Requesting…"**, dimmed, and takes no OK. Its answer shows
  ("Requested" / "Already in Radarr", inactive) until the instance's state, asked again at
  once, replaces it.
- Wanted: **"Requested"**, inactive; the line "Radarr is looking for it".
- Downloading: **"Downloading 45%"**, inactive; the line the time left when given ("About
  12 min left", "About 1 h 30 min left", "Less than a minute left") and for a show its
  episodes first ("3 of 10 episodes, about 12 min left"); neither: "Radarr is downloading it".
  At 0 % (in the download queue, nothing fetched yet): **"Queued"**, the line "Waiting in
  Radarr's download queue" (the user, 2026-12-18).
- Downloaded: **"Downloaded"**, inactive; the line "It shows in your library after the next
  scan" (a show: "8 of 10 episodes; it shows in your library after the next scan").
- Not monitored: **"In Radarr, not monitored"**, inactive; the line "Radarr has it but won't
  fetch it: monitor it in Radarr".
- The instance can't answer (not set up, not answering, key refused), or a request failed:
  **Request**, active (OK asks again), and the line says why: "Set up Radarr in Settings ›
  Radarr and Sonarr", "Radarr isn't answering", "Radarr refused the API key", "Radarr
  couldn't match this title", "Radarr said: <its words, cleaned by the core>", "Try again in
  a moment". Sonarr for a show.
Asked when the screen shows, and on Explore's hero once it has shown a title for 400 ms
(`home::ASKS_AFTER`: moving along a row asks nothing), one question at a time; every 5 s
while a download shows; at once after a request's answer and on the core's news of that title
(`ArrTitleGone`, `ArrTitleChanged`); 2 s after a busy core. Never while neither shows (another
tab, or covered by Settings, the player, the wizard). What was last answered is kept for the
session for the last 100 titles (`requests::KEPT`) and shown until the new answer, so going
from the hero into the screen and back, or back to a title seen before, shows its state at
once (2026-12-28). Explore's hero doesn't rotate while one of its buttons has the focus, its
seasons are open or its request is on its way. The button isn't on a poster or a search
result.

**A show's seasons (the user, 2026-12-18).** A show is asked of Sonarr by its seasons
(`RequestSeasons`; `ui/home/src/seasons.rs`), from a short list in the Options menu's look
(smoked glass, a lens on the focused row): **"All seasons"** first ("And those to come" at
its right: every season but the specials, and the seasons to come), then each season in
order, the specials last (only when the show has any), its state at the right, dimmer. Up
and Down move, seven rows showing (a longer list scrolls, its edge rows dimmed); OK asks for
the row; Back, Left, Right or Menu close it (with more than seven rows Right goes onto its
scroll bar instead, "Scroll bars"). It hangs over the words above the button it came
from (Explore, its hero and its title's screen alike), or under the bubble (a show's screen).
- **Request** on a show not on Sonarr opens it with every season TMDB counts ("Season 1"
  · "8 episodes"), so one season can be tried first; a show whose seasons aren't known yet
  (Sonarr's answer not there, or TMDB not asked) is asked whole (`RequestTitle`), as before.
- **Request more**: a show Sonarr has with any season not complete (as Sonarr counts it:
  `ArrSeason::complete`) has it beside its state, focused, on Explore's screen (the state
  button stays, inactive; Play stays where the box has the show: the show's own screen), and
  on the TV's **show screen** as a bubble at the bar of seasons' right (the bar gives it room
  as it fades in; Right off the last season reaches it, Left returns, Down to the list). It
  lists only the seasons not complete: "Downloading · 4 of 8", "3 of 10", "Not requested"
  ("2 of 10, not requested" with some files).
- After OK the button reads "Requesting…" and Request more goes until the answer; the
  state is asked again then and the buttons and the list follow it (a season asked for
  reads "0 of 10" until its files come). The show's screen asks its state as Explore's does,
  only while it is on top.

## Ratings (2026-12-17)

Wherever a title's facts line shows (the hero, a film's screen, an Explore film's screen;
the series view has no facts line), the ratings follow the facts on the same line, left to
right: **Rotten Tomatoes critics, Rotten Tomatoes audience, IMDb**, each an icon then its
score ("92%", "7.4"); a score missing is left out, with no gap. Posters carry no ratings.

The icons are Tern's own, drawn in the shape shader (signed distances, crisp at any size;
34 px at 1080p, on the text's middle), none traced from the sources' marks: a **tomato**
(red, a green leaf star) for critics, a green **splat** under 60; a striped **popcorn tub**
for the audience, **tipped over** and muted under 60; a rounded amber **badge with a dark
star** for IMDb. `ui.ratings.icons` (Settings, Interface, "Rating icons": Colour or Black and
white) draws them all in white instead, each part cut apart by a thin gap and the star cut
out of its badge.

## The folder browser

Browse in a media source's editor (Settings, Media sources) opens the source's folder
(`/storage/network/<name>`) under the bar in place of Settings:
the path as a breadcrumb (where it began, the folders above, then the folder's name in
large type) and the folder's entries as a grid of tiles, five a row, scrolling to keep the
focus whole and fading out under the breadcrumb; a folder's tile carries a small "Folder"
capsule. OK on a folder opens it below; OK or Play on a video plays it; Back goes up a
folder, and from the first back to the source's editor as it was; Right from a row's last
tile goes onto the scroll bar ("Scroll bars"). A listing that fails says
why; OK asks again. When the file ends, Home is back in the browser where it was.

## The player

Over the video, glass is for now the still translucent fallback (no tap sampled), dark
enough that white text reads over a bright picture. The keys are the text UI's, as the user
arranged them (2026-12-13):

- **OK** (or Play/Pause) while playing pauses at once and brings up the overlay; it stays
  while paused. Info shows or hides it without pausing; it goes 5 s after the last key while
  playing (never while a list or the Info panel is open).
- **Left/Right** with nothing up, and **Rewind/Fast forward** whatever shows, skip back and on
  by the steps that are on in **Skip steps** (10 s each way at first; the user, 2026-12-31):
  - The presses are counted, and the skip is the step the count comes to, the shortest first;
    past the longest, the longest once more for each press.
    With 10 s only: 10, 20, 30 s. With 10, 30 and 60 s: 10, 30, 60, 120, 180 s. That is the whole
    way from where the skipping began, not a sum of the steps. A press the other way takes one
    off; back at none, nothing is skipped.
  - The video jumps once, **Skip delay** (750 ms) after the last press; until then the bar shows
    where it will land. Home wakes for it by itself, playing or paused. With no delay it jumps at
    each press, and presses within 1 s of each other count on.
  - A held key counts as a press every 300 ms, and the skip waits until it is let go.
  - A direction with no step on: its keys do nothing, and no bar comes up.
  - A skip that waits is made first when a skip key or Up/Down is pressed, and still made after a
    pause or a choice in a list. Stop, Back out of the film, its end, the next episode or
    another file drop it. OK on Skip intro goes to the titles' end in one jump.
- **Up/Down** step to the next chapter and back (the user, 2026-12-28), in a file with fewer
  than two chapters as far as the setting **Skip without chapters** says (5 minutes at first; the core tells it with the
  file, `Media::step_without_chapters`). Up never ends the film: it does nothing in the last
  chapter, or with less than a step left; Down always gets back to 0:00, also when the first
  chapter starts later (the user, 2026-12-29). The skip keys go 60 s at each press. Every skip
  brings up only the thin bar (a glass capsule with a white fill, the times over it, the
  chapter after a chapter step) for 3 s, never the overlay, so presses keep skipping; the bar
  shows where the skips go at once.
- **The chapters' marks** (the user, 2026-12-28: "little lines in the seek bar"; on the
  overlay's bar and the thin one; `layout/player.rs`, `chapter_marks`): an upright line 2 px
  wide and as high as the bar at each chapter's start, dark (62 %) over the white part done,
  light (80 %) over the glass still to come, so it reads over bright and dark video. None with
  fewer than two chapters or before the length is known; none at the file's start, its end or
  past it, nor in the bar's round ends. Two are at least 16 px apart, the first of a tight
  group kept, so a file with hundreds of chapters shows a hundred ticks at most rather than a solid
  bar. A mark where the white part ends isn't drawn, so its round end stays plain; after
  a chapter step that end itself stands at the chapter. They are fills like the bar's own and
  are drawn only when the bar is: nothing is redrawn for them.
- **Fades only over video** (the user, 2026-12-18: "motion looks bad at 24hz, fading is
  better"): during playback the display often runs at 23.976 or 24 Hz, where anything that
  slides judders. So everything drawn over the video (the title and its logo, the bottom
  panel, the facts' panel, the lists, the thin bar a skip brings up, a message) comes,
  goes and changes by its opacity alone, with the same fades as before: no slide, no
  growing, no glide. A control's focus fades in on it at its own size; a list's focus
  fades from the item it left to the one it is on, and the list's window jumps to keep
  it. Home and Settings, with no video behind, keep their motion. A test asserts that no
  frame part way through a change puts anything anywhere but where it was or where it goes
  (`over_video_everything_only_fades_nothing_moves_or_grows`).
- **The overlay** (the user, 2026-12-17: less going on): at the top left the title's
  clearlogo (a film's own, an episode's show's; fitted in a 520 by 150 box, from its top
  left) with a shadow of its own shape: its alpha blurred, black at 55 %, 3 px below it,
  reaching 12 % of its height round it, made once per logo as it is uploaded
  (`silhouette.rs`, `Fit::Shadow`; the user, 2026-12-18); else its name in large type over a
  soft shade. At the bottom one glass panel, 174 px high (224 with an episode's line; was 210
  and 260 until 2026-12-18, the user: "a lot of dead space"), 22 px above its first row and
  20 below the controls, 16 from the times to the bar and 20 from the bar to the controls: for
  an episode only, a first line with its number and TMDB's name ("S01E02 · The Long Pier",
  the show's name not repeated); a film has nothing of its title there. A show's item
  played (its next episode) shows the show's logo until the core says which episode plays
  (`LibraryEvent::Playing`, before the file opens), then that episode's line and its
  show's logo. Then one row over
  the progress bar: the position and the length after it ("41:12 / 2:11:07", the length
  dimmer) centred on the bar's middle, and "Ends at 22:34" ending at the bar's right end;
  then the bar; then the controls: Play/Pause in the frame's middle (icon and word), Audio
  to its left (when the file has any) and Subtitles to its right (always, once the file is
  open: with none of its own the list still offers to get some; ADR-0021), as wide as each
  other, the others keeping their places, and a small round Info (an "i") at the bar's right
  end. No chapters button and no stop button: Up/Down still step chapters, whose marks
  the bar carries, Stop and Back still stop. Left/Right move along the controls; OK acts;
  Audio and Subtitles open a list above
  the button (Up/Down move, OK chooses, Back closes, and Left; Right too, or it goes onto the
  scroll bar of a list of more than six, "Scroll bars"; what plays is marked with a dot, what
  can't play is dimmed and says why). Subtitles' list is below. Choosing applies through the
  core and the overlay follows its answer.
  The remote's audio and subtitle keys (green, yellow) step the tracks and show the overlay
  on that button. While opening, "Opening…" stands where the position goes.
- **The Subtitles list** (ADR-0021, 2026-12-22; `player/online.rs`): Off, Forced only,
  **Get more subs…** (always the third row, so in sight however many tracks there are), the
  file's tracks, the files beside it, those got online. **Off is
  the default: nothing shows, forced ones neither, until the person picks some**, and nothing
  is searched for online before a language is picked. A row's detail tells where a track is
  from: its format, "beside the file", or "Got online" and the release it was made for. The
  list opens on what is on, or on Get more subs… when the file has no subtitles, so there OK,
  OK, OK gets them.
  - **The languages** (OK on Get more subs…; the same panel, scrolled as the other lists): a
    **Forced only** switch first, then the languages the person prefers (the settings'), then
    the likeliest if it isn't one of them, then the rest by name. The focus is on the
    likeliest: the one last got since Home started, else the first preferred, else the titles'
    language, else English. A language with variants names its country ("Portuguese
    (Brazil)"); one a subtitle was got in already says "Got one: this gets another". Back
    returns to the list.
  - **A search** says its step in the panel ("Searching…", "Downloading…", "Checking that it
    fits…", under each "Back cancels") while the film plays on: OK and the arrows do nothing, the play,
    skip and Stop keys keep their meaning.
  - **Found:** a subtitle made for the file or its release, or timed to it, closes the panel
    with a message ("Subtitles on, made for this file"). One only likely this film's is on
    too, but the panel says so, that it may be out of sync, and how many downloads are left
    today, with **Keep it** (focused) and **Get another**; it closes itself 20 s after the
    last key, whichever that was.
  - **Not found:** the reason in a few words, a line on what to do, and the rows that help
    (Another language, Try again, Close), for each reason the core has: no key or one refused,
    an account needed or refused (each with where to set it: Settings > Media > Library, or
    the phone page of the Setup wizard), the day's limit and when it ends, none in the
    language (or no forced ones), every one tried, none that fits, no network, the service
    failing, the file unreadable.
- **A list's panel** has a nearly opaque body (0.97; 0.86 until 2026-12-22, when the times
  under it showed beside a short row's words), and the dot stands level with a row's name.
  Six rows show; where a list goes on, its edge row fades into the body (toward the bottom
  with more below, toward the top with more above; still, nothing animated). The focus is
  never on a faded row: the list scrolls one row ahead of it. Dimming the row, as a show's
  seasons do, would read as "can't be shown" here. A list opens at its top,
  scrolled only as far as what is on needs.
- **The Info panel:** OK on Info shows (and again hides) a glass panel above the bottom one
  with the file's facts: the chapter ("Chapter 5 of 13"), then two columns (video: codec,
  size, rate, depth, HDR kind; audio: language, format, channels, passed through or decoded
  and why; subtitles | the TV's mode; the decoder; the frames shown, dropped and repeated,
  A/V). Info is lit a little while it shows. It keeps the overlay up while playing, as a
  list does; it is off each time the overlay comes up again.
- **Back** cancels a subtitle search, goes from the languages to the Subtitles list, closes a
  list, then the Info panel, then the overlay; with nothing up it stops the
  file and Home is back where it was. Stop stops at once.
- **Messages** at the top of the frame: why a file stopped (the TV's standby, another input,
  a mode the TV no longer takes), why it couldn't play, a fallback (no sound, SDR, the TV's
  usual mode), a track the core refused.

### Skip intro and Up next (the user, 2026-12-30; ADR-0022)

What an episode offers over the video, by the marks the core gives it
(`LibraryEvent::Marks`; `player/upnext.rs`, `layout/player.rs`). One shows at a time, alone at
the bottom right: its right end at the frame's margin (96 px), its foot 914 px down, over the
thin bar's times and their shade, so a skip's bar and it show together. It is drawn focused:
a list's dark glass (0.92) with the light lens of a focused control over it and a shadow.

- **Skip intro:** a capsule 64 px high, 34 px round its words, while the position is in the
  title sequence. OK goes to the sequence's end, with no bar and no pause, and the button is
  gone at once, wherever the seek lands. It goes by itself with less than 3 s of the sequence
  left. An intro whose time isn't known has no button.
- **Up next:** a card 732 by 180 px, corners 36, from the credits on when an episode follows.
  Its picture (256 by 144, 18 px from the card's edges) is the lists' (the episode's still, else
  its show's backdrop), asked for while nothing shows yet; without one a plain dark ground with a
  dim play mark, never the lists' coloured pattern. Beside it, 400 px wide: "Up next" (small,
  78 %) level with the picture's head, the episode's number and name ("S01E03 · The Long Pier";
  heading type, two lines at most, then cut), and level with the picture's foot "Starts in 0:41",
  what is left of the file. OK plays the next episode at once, in this one's place: Home never
  shows between them, and the overlay says the new episode's line from the first frame, while
  the card fades out as it was.
- **The end:** a file played to its end goes on to the next episode, whether or not the card
  was seen. Put away, it goes Home, as it does with no next episode and after any other end. A
  next episode the core can't play goes Home with the message a refused play has.
- **Keys:** OK is the offer's, the card's and the button's alike, only once it has been up for a
  second, each time it comes up; before that OK pauses, as with nothing there (the user,
  2026-12-30). **Back** puts it away until the file is played again (it doesn't stop the file;
  the next Back does). Every other key keeps its meaning. The overlay, a
  list, the facts, the subtitles' panel and a pause hide the offer, and OK means there what it
  means there; it comes back after. Skipping back before the mark hides it and it comes again when
  reached; skipping past the credits shows the card at once.
- **Fades only**, as everything over the video. The card's countdown is the one thing that
  changes while it shows: a frame a second at most.
- **Nothing drawn while nothing shows.** The position is reckoned from the core's last answer;
  the core is asked once more 2 s before the mark it runs to (a stall may have held it back),
  every 5 s while an offer shows alone or the clock stands still, and else never, so an episode
  with nothing over it draws no frame and keeps its loop asleep.
- **Settings** (Player, Videos): **Up next** and **Skip intro button**, both on at first, from
  the next video on. Off, the core leaves that part out of the marks.

## Settings

A glass pane over Home, opened by OK on the Settings icon. It shows every setting the core
has (through `tern-api`'s settings, nothing else), and the old Kodi and LibreELEC settings
Tern has nothing for yet, where they used to be (Home's copy of the settings catalogue). What
was about optical discs, music (music videos and AirPlay among it) and pictures isn't listed
(the user, 2026-12-31): Player's Discs, Music and Pictures, Media's Music and Pictures, and the
single rows about them elsewhere, 66 in all.

- **Layout:** the sections as a column on the left (each with its count of active
  settings; sections with none dimmed); the chosen section's rows on the right, scrolling
  under a fade: **Active** first, by category (an Auto group under its heading with where
  its values come from, its switch first, its members indented), then **Inactive**, the old
  settings dimmed with their old default. Rows are capsules; the focus is a lens of brighter
  glass that glides; the line under the rows says what the focused row does or why it can't
  be changed.
- **Keys:** in the column Up/Down choose a section, Right or OK go into its rows, Back or Left
  close Settings. In the rows Up/Down move, and **Left goes back to the column, Right goes
  onto the rows' scroll bar when there is one ("Scroll bars"), else does nothing: neither
  ever changes a setting** (the user, 2026-12-15); Back returns to the
  column too. OK changes the focused row:
  - a switch (an Auto switch too) toggles;
  - a choice, a text's suggestions, the allowed modes or the skips' steps open a small glass
    list (Up/Down move, OK picks or switches a mode or a step, Back or Left close it, Right goes onto its scroll bar
    if it is longer than eight);
  - a number (a slider shows where it is) starts **adjusting**: Left/Right step it live, OK
    or Back end it, Up/Down end it and move. While adjusting, the slider's track is thicker,
    its knob larger in a halo of light, its value in full ink, and the line under the rows
    says "Left and Right change it; OK or Back when done".
- **Locks:** a row held by Auto, fixed by the box's configuration or read from the TV is
  greyed and takes no change; OK on it says why for a moment (a locked number doesn't start
  adjusting). A change the core refuses goes back and says why. A switch for something the box
  can't do reads "Not available" in place of the switch, greyed, its line saying why.
- **Suspend with CEC** (System, Power saving, just after the CEC device type; 2026-12-31; it
  stands for the old "When the TV is switched off" row, so that one isn't listed under
  Inactive): a switch, on by default. Its line: "The box sleeps when the TV is switched off and
  wakes with it; while asleep it can't be reached over the network". On a box that can't
  sleep: "Not available", "This box can't sleep: it stays on when the TV is switched off".
- **Glass frost** (Interface, Skin): a number like any other, adjusted in steps of 10 %, the
  glass following at once. **Hero rotation** (Interface, Skin) the same, in seconds (4 to
  30, by 1).
- **Time zone** (Interface, Regional; it stands for LibreELEC's old Timezone row, so that
  one isn't listed under Inactive): the row shows "Automatic" for the core's empty name (the
  box looks its zone up) or the zone's name in words ("Europe / Paris"). OK opens a glass
  list in two steps: first Automatic, the zones of no region (UTC) and the regions (the
  first part of the names the core suggests: Africa, America, Europe...); OK on a region
  (Right too while the regions have no scroll bar, which it else goes onto) lists its zones (the rest of the name: "Argentina / Buenos Aires"), Back or Left
  return to the regions on the one left, and Back there closes the list. Both steps scroll
  (eight items show); the zone held and its region carry the dot, and the list opens on
  them. OK on a zone or on Automatic sets it; a refusal goes back and says why.
- **Skip without chapters** (Player, Videos; the user, 2026-12-28): 1, 2, 5, 10, 15 or 30
  minutes from a list, 5 at first; its line says that it applies from the next video and is how
  far Up and Down skip in a video without chapters.
- **Skip steps** and **Skip delay** (Player, Videos, just after it; the user, 2026-12-31;
  they stand for the old rows of the same names, so those aren't listed under Inactive;
  applied at once, also to the file playing): the steps open the list of switches the
  allowed modes have, from "1 hour back" to "1 hour forward" (26: 5, 10, 15, 30, 45 s, 1, 2,
  3, 5, 10, 15, 30 min and 1 h each way), on the first that is on. The row says how long
  with one at most each way ("10 s back, 10 s forward"), else how many ("3 back, 4
  forward"), "None" with none. The delay is a number, 0 to 3000 ms by 250, 0 reading "None".
- **Network** (2026-12-22, the user: what works doesn't live in a section named after
  LibreELEC; just before Interface, after the old Services): what Tern has for the network,
  by category: **WireGuard**, **SSH** (both below), **At start**
  (the wait for the network). It has no Inactive part. The sections named "LibreELEC: …"
  hold inactive rows only, whatever the state of SSH and WireGuard: a new setting that works
  gets its place in a section of Tern's own, and a test holds that
  (`libreelec_s_sections_hold_inactive_rows_only_in_every_state`). An answer that brings
  or takes rows leaves the focus on its row.
- **Wait for the network at start** (Network, At start; it stands for LibreELEC's old
  "Wait for network before starting Kodi" row, so that one isn't listed under Inactive): a
  switch, on by default. Its line says it applies when the box next boots, not when Tern
  restarts, and that On waits up to 10 s for the network before the shares are mounted.
- **The keyboard:** OK on a key's row (TMDB, MDBList) or on a text the core suggests
  nothing for opens a glass keyboard over the rows, in the style of the small lists: the
  setting's name, a field with the text and a caret, and a grid of rounded keys under it,
  the focus a lens of brighter glass gliding from key to key. A key's grid: digits, the
  letters (Shift turns them to capitals until pressed again), `-` `_` `.` `:`, then Shift,
  Delete, Clear, Cancel and Done; a text's has Space, `,` and `/` instead of Clear and of
  `.` `:`. The arrows move (Up and Down to the key under the same place, Left and Right
  round a row), OK presses the key focused, and a digit key (the remote's or a
  keyboard's) types its digit wherever the focus is. Back or Cancel leave it with nothing
  changed; Done sets the text. A key is typed afresh (the one set is never shown) and shows
  as dots, its last character in the clear for 1.5 s; Done with nothing typed keeps the
  key set and says so ("Nothing typed: the key set is kept. Type one, or Cancel"), so a
  stray Done never drops a working key. Removing a key isn't offered in Home yet (open,
  below). The keyboard is Home's own component, given a layout and a mask: Search uses it
  with its own layout (above, "Search"). A keyboard's letters can't be typed on it yet: the core's input
  carries keys by meaning, digits among them, but no characters (open, below).
- **Explore's settings** (Media, Library, after Top rated by): **English-language titles
  only** (a switch, the core's `explore.english_only`: "Explore shows only titles whose
  original language is English") and **Explore's country** (`explore.region`: "Automatic"
  for the core's empty value, else the country's name and code, "Japan (JP)", or the code
  alone for one Home has no name for). OK opens the core's suggestions (Automatic first)
  with **Another country…** last, which opens the keyboard on the value: two letters, any
  case (the core keeps them in upper case and refuses anything else, said as any refusal).
- **Picture cache size** (Media, Library; the user, 2027-01-01): its slider says how full the
  cache is too. Right of the track the size given, left of it what the cache holds ("113 MB");
  on the track a vertical line instead of the knob, where the size is, and the track in a warm
  yellow, full from its left as far towards the line as the cache is full, so that it reaches
  the line when the cache is. From nine tenths full on the line is red. The line's place is the
  square root of the size's part of the largest: in proportion, the usual sizes would leave no
  room to see how full it is. The bytes come with the core's `Matching` counts
  (`MatchProgress::picture_bytes`): nothing left of the track before the first.
- **Reset artwork** (Media, Library, after its settings, an action rather than a setting):
  "Reset artwork and download it again", the line under the rows "Forgets the artwork you
  chose, empties the picture cache and fetches every picture again; this takes a while".
  OK asks for OK again ("Press OK again to reset the artwork", as a source's Remove; any
  other key lets it be), the second asks the core (`LibraryRequest::ResetArtwork`); the row
  reads "Resetting…", dimmed, until the core answers, then "Artwork reset: N titles" for a
  moment. Home lets go of every picture it holds (textures and asks on their way) and draws
  the generated pattern until the new ones come; the rows and lists come again as the core
  says they changed, and an open film's, series', Explore title's or the playing item's
  details are asked again. A refusal ("Tern is busy...", "TMDB can't be reached just now")
  is said in the line under the rows.
- **Check the library database** (Media, Library, after Reset artwork, the last row;
  `crate::store`): OK checks at once, a check changing nothing ("Checking…", dimmed), then the
  line under the rows says "No problems found.", or the row becomes **Repair the library
  database**, its line saying whether watched marks or resume points may be lost and that
  Tern restarts. That needs OK twice ("Press OK again to repair and restart Tern"; any other
  key lets it be), then reads "Repairing…" until the program ends. The program started next
  says on Home how it went, for 8 s (a common message's 3.5 s is short for two sentences):
  repaired, how many files' marks were lost ("some" when that can't be told, or all), a new
  database started, or nothing changed. A
  refusal is said under the rows. What a check found is kept while Settings stays open and
  forgotten as it closes; a check still running then goes on, and its answer waits there for
  the next opening.
- **Media sources** (ADR-0014; the section second in the column, before Media, its count
  the number of sources): the network shares the box mounts read-only, as the core lists
  them, a capsule each, `name · type host path`, ending with the source's state, a word
  after a dot of its colour: **Mounted** (green), **Waiting for first use** (blue: set up,
  mounted on the first access), **Not connected yet** (amber: in the list, and nothing set up
  for it on the system; the core has it tried again), **Offline** (amber: the last library update
  couldn't reach it), **Invalid** (red; the line under the rows says why, the core's identifier worded or
  the helper's reason as written). A source still the image's has a small "from the image"
  before its state, and is edited like any other. Under them "Add a source"; with none,
  "No media sources yet: add one" above it. While the section shows the list is asked every
  3 s (a state changes as the mounts happen) and at once when the core says it changed;
  never once Settings closes, another section shows or the browser covers it.
  - **The editor:** OK on a source (or on Add) opens a glass panel over the rows (the rows
    fade nearly out under it): the source's name and its state (a new one: "A new source"),
    then rows as capsules with the lens gliding over them: **Type** (OK opens a small list,
    NFS or SMB, beside the row), **Host**, **Path**, for SMB **User** (empty: "Guest") and,
    with a user, **Password** ("Set" or "Not set", never the password) and **Clear
    password** while one is set, **Name** (a new source only: a source's name is fixed once
    made, it is the panel's title), then **Save**, and for a saved source **Browse** and
    **Remove**. Under the rows a line for a refusal (in a warm red) and one for what the
    focused row is for (the path's says what it is for the type: "The export, like
    /srv/media" for NFS, "The share and the folder in it, like media/films" for SMB).
  - Text rows open the keyboard (above) with a source's layout: the key's letters, digits,
    `-` `_` `.` `:`, a row of `/ + @ = ~ ! # $ & *`, Shift, Space, Delete, Cancel, Done. A
    password is typed afresh and masked, no character ever in the clear; Done with nothing
    typed keeps it as it was.
  - **Save** sends the source as edited (Add, or Update of that name), its password only
    when one was typed or cleared; nothing changed says so and asks nothing. What the core
    would refuse is said before asking (the API's own check), the core's refusal after
    (a name taken, the box's storage failing): one plain line on the panel, every field
    kept as typed. Made: the panel closes and a message says it ("films saved: it is
    mounted when first used").
  - **Remove** asks OK twice (its row then reads "Press OK again to remove"; moving off
    forgets it) and says the files on the share are never touched. **Browse** opens the
    folder browser on the source's folder; Back from its first folder returns here.
  - **Back** closes the panel without saving and asks nothing (the keyboard or the type's
    list first, when open).
- **Radarr and Sonarr** (ADR-0015, ADR-0016; third in the column, after Media sources,
  before Media; only when the core has its settings): **Radarr (films)** then **Sonarr
  (shows)**, each **Address** (Off when empty; the line under the rows: "Where Radarr runs on
  your network: http://address:port (7878 unless changed); empty: off"), a **Status** row
  under it, **API key** (typed afresh, masked, "Set (…last 4)" or "Not set", never the key),
  **Quality profile** and **Root folder** ("The instance's default" when empty, the pick
  list's first item's words too; the line says to leave it empty for the instance's default
  profile or folder), **Search when added** (a switch). What the build pre-filled
  shows and stays editable; what it left empty shows empty for the user to fill. The address
  opens the keyboard with `http://` typed and a URL's layout: the key's letters, digits, `-`
  `_` `.` `:`, a row of `/ ? = & % ~ @ [ ] +`, no Space; a profile or a folder the source
  layout (with Space and `/`). The Status row says what the core's `ArrStatus` answered:
  **Connected (Radarr 5.x)** after a green dot, **Not answering** (amber), **API key
  refused** and **Not Radarr** (red: something else answers there), **Off** (no dot),
  "Checking…" before the first answer; its line says what to do. Both are asked when the
  section shows, every 10 s while it shows, 1 s after an address or a key changed (a few
  changes in a row: once), and at once after Tern's entry was added, updated or removed;
  never once Settings closes or another section shows.
  - **Quality profile** and **Root folder** (2026-12-18): OK opens a pick list of the
    instance's own beside the row (the settings' list, titled "Radarr quality profile",
    "Radarr root folder"), its choices asked only then (`ArrChoices`) and forgotten when it
    closes: **"Loading…"** (dimmed, no lens) until the instance answers, then **The
    instance's default** (the setting emptied) first, the profiles by name or the folders by
    path with their free space ("/movies (2,000 GB free)"), in the instance's order; the
    dot on the value set, the focus on it. A value set that the instance no longer has stays
    as an item, "<name> (not in Radarr now)". OK picks and closes; Back or Left close. An
    instance that can't answer: the reason in the editor's warm red as the list's first line
    ("Set Radarr's URL and API key first", "Radarr isn't answering", "Radarr refused the API
    key"), not focusable, then **Type it instead**, focused, which opens the keyboard as
    before. A busy core is asked again 2 s later, "Loading…" meanwhile.
  - **Tell Tern about new and deleted files** ends an instance's group while it is
    connected: Tern's notification entry on it (ADR-0016), its value **Not set up**, **On**,
    **Needs updating: address changed / changed in Radarr / new sender**, **Removed in
    Radarr** or **Radarr too old** (dimmed; OK says which version Tern needs). Nothing is
    ever sent to the instance by entering an address or a key, nor by opening the section:
    only OK on this row opens a dialog, and only its Add, Update or Remove writes.
  - **The dialog** is the source editor's glass panel, wider (1000 px), over the rows (which
    fade nearly out): the question as its title ("Add Tern's entry to Radarr?", "Update
    Tern's entry in Radarr?", "Remove Tern's entry from Radarr?"), the instance under it
    ("Radarr 5.14 at 192.0.2.10:7878", its own name too when it isn't "Radarr"), then what
    would be added, from the core's `ArrHookPreview`: the entry under Settings > Connect and
    its name, "A Webhook calling this box, at:" and the address in smaller type (no
    password in it), the events in a sentence ("It tells Tern when a film is imported, …"),
    and "Tern changes nothing else in Radarr." Its buttons are the editor's capsules, the
    lens gliding over them: **Cancel** first and focused, then **Add** (**Update**,
    **Remove**) a little brighter. Up/Left and Down/Right move, OK presses, Back closes at
    any stage (an answer still on its way updates the row when it comes). While the preview
    loads: "Asking Radarr what would change…" and Cancel; while an install runs: "Radarr
    tests the call to the box first…" and no buttons; then **Done** with a line, or the
    failure as one sentence in the editor's warm red ("Radarr didn't pass Tern's test call:
    check the box is reachable from Radarr", "The port Tern listens on is in use: …",
    "Radarr already has an entry with Tern's name, perhaps from before this box was set up
    again: …") and "Nothing was changed
    in Radarr.", with **Close** only. A preview that fails says why with Close only. The
    line under the rows says "Nothing is sent to the instance unless you choose Add, Update
    or Remove; Back closes".
  - The `›` of "Settings › General" isn't among the baked glyphs: these lines say
    "Settings > General" (2026-12-18).
- **OpenSubtitles.com's key and account** (Media, Library, after MDBList's key; ADR-0021):
  **OpenSubtitles key**, **OpenSubtitles user name** and **OpenSubtitles password**, the last
  two optional (more downloads a day). The key and the password show as the other keys do and
  are typed on the keyboard masked, or on the phone page; the password's keyboard has a
  source's layout and never shows a character, and the line under the rows points to the
  phone for characters it lacks. The user name shows as typed, or "Not set". The line on
  Player's Subtitles row says what Off means: "none, forced ones neither, until you pick some
  in the player".
- **The library's keys** (TMDB, MDBList) show as "Set (…last 4)" or "Not set", as the core
  gives them, never the key. No notice or credit of TMDB's or MDBList's is shown anywhere
  in the UI (the user, 2026-12-17): the credit is kept in the source, at the top of
  `ui/home/src/library.rs`. IntroDB's is kept there with them; whether it must show is open
  (ADR-0022 says "Credited in Settings").
- **Moving at the display's rate (2026-12-17).** The pane (the scrim, its shadow and its
  glass: about three screens of fill with the ground) was drawn again in every frame while
  only the focus glided over it; on the Pi that put a frame past the period, so the loop
  aimed every other flip and Settings moved at 30 fps where the rows moved at 60. The
  renderer now keeps the frame's still part, the run of what is drawn first unchanged since
  the frame before (`ui/home/src/still.rs`), as a copy at the frame's size once it is worth
  it, and a frame lays the copy and draws only what follows (the lens, the rows): about one
  screen of fill, pixel for pixel the same frame. Since 2026-12-20 the part is counted shape
  by shape, so it ends inside a draw call (the pane's shadow and glass stay in the copy while
  the chosen section's capsule, drawn in the same call, changes colour: going into the rows
  and opening a row's choice drew the pane's glass again in every frame until then); it is
  weighed by what its shapes cost on the Pi (glass six times a plain picture, a rounded fill
  twice, a shadow a third) and copied where it saves two plain screens; and the copy is made
  while nothing moves, through the last big shape (an eighth of the screen), so a move's
  first frame lays it too and no frame of a move draws the pane and a copy of it. It is
  made a fifth of a second after the move's last frame (`front::REST_AFTER`): the copy took
  up to 16.4 ms of the Pi's GPU, a whole refresh, and a key pressed as the move before it
  ends must not wait behind it; a move begun before the copy is made is drawn whole, or from
  the copy made before, the same pixels. It costs one frame-sized texture (8 MB at
  1080p, 33 MB at 2160p); the overlay's "kept still" counts the draws laid from it.

- **Setup wizard** (System, its own category Setup, first in the section; ADR-0017): a
  button, "Runs the first-start setup again: from your phone or on the TV". OK opens
  the wizard; Back from its Welcome returns to Settings. The box stays set up meanwhile
  (`setup.done`), so left early it doesn't come back at the next start (the user, 2026-12-31).
- **Backup** (System, category Backup, after Setup; ADR-0023, `crate::backup`; 2026-12-31): two
  rows, and under them in the warm red why no new backup was made, when the core holds it back.
  - **Back up now** (the user, 2026-12-31): OK asks for one at once, no second OK. Until the core
    answers it says "Backing up…", dimmed, and OK does nothing. At its right the day of the
    newest ("Last: 28 December", the year when it isn't this one's), nothing with none. Its line:
    Tern also makes one by itself once a week and keeps two, and with that many kept which one
    this replaces. How it went is a message wherever Home is by then: "Backup saved.",
    or why not (what is playing, the library being updated, the time not known, or what holds
    the weekly one back).
  - **Restore a backup** (the user, 2026-12-31: a selector, in place of a row a backup), "2 kept"
    at its right: OK opens the list a choice has, under the row's name, with one backup too: the
    newest first and focused, each by its day and time ("28 December at 03:00"), so two of a day
    are told apart. Back or Left close it. A list that changes meanwhile keeps the focus on its
    backup, the lens there at once; when that one went, on the one next to it; with none left it
    closes. With none kept, the list on its way or not to be read, the row is dimmed and says so
    at its right ("No backup yet"), and OK opens nothing.

  OK on a backup in the list puts its parts in the rows' place under its day as the pane's title
  ("Restore from 28 December", the time only when both are of one day), Back or Left return to
  "Restore a backup": a switch a part, all off at first ("Not in this backup" and "Can't be
  read" are dimmed), then **Restore**, dimmed until one is on, which needs OK twice. The line
  under the watched marks says what restoring them does now (how many titles go back, how many
  added since keep theirs, how many are no longer in the library). How it went is said as a
  message wherever Home is by then, for 8 s or longer by its length; a message too long for one
  line takes up to four, growing up from its place (down, over the video). After a repair of the
  library's database that lost marks its message also says that a backup has them, when one does.
- **SSH** (Network, category SSH, after WireGuard; LibreELEC's "Enable SSH" and "SSH
  Password" rows, which it replaces, left the catalogue, its "Disable SSH Password" stays
  among LibreELEC: Services' inactive rows): **SSH**, a switch (`SetupRequest::SshSwitch`;
  "Turning on…" while asked, "Checking…" before the core's first answer), its line "SSH
  lets a computer on your network control this box. Most people don't need it."; while it
  is on or the box has shared folders (ADR-0025: they open with the same login), with the
  image's password, a warning line in the warm red, "Anyone on your network can log in with
  Tern's default password. Change it."; another while the folders open for nobody
  (`SshSharing::PasswordNeeded`), "Shared folders stay closed until you set the password again.
  It can be the same one."; then **Change SSH password** (its
  value "Tern's default", "Changed" or "Unknown"): OK opens the keyboard (a source's
  layout, masked, no character ever in the clear), the password typed twice, the first
  checked as the helper checks it (`check_ssh_password`: "Too short: at least 8
  characters" in the warm red as the keyboard's title), a second that differs starts over.
  Done the second time asks the core (`SshPassword`); its answer is said for a moment
  ("SSH's password is changed", or why not). The status is asked each time the section
  comes into view; nothing else asks it.
- **WireGuard** (2026-12-21, ADR-0020; Network, its own category, first in the section;
  the catalogue had no old VPN row to take over). Nothing of a config but its server's
  address and the names of its unused lines ever shows. Its rows:
  - **WireGuard**, a switch with its state in words before it: "Not set up", "Off", "On,
    connecting…", "On, connected", and in the warm red "On, not connected"; "Turning on…",
    "Turning off…", "Removing…" while a change is on its way (the rows dimmed), "Checking…"
    before the core's first answer (this row alone then). OK switches it (off keeps the
    config); with no config it opens the phone's screen, as the next row does. Under it, in
    the warm red, why it isn't connected as soon as that is known, and what that means: "No
    answer from the VPN server. The internet is blocked until it connects; your local network
    works."; a config that can't be used says what is wrong with it, and that on a second
    line. Its line under the rows says what the state means, and while connected that things
    at home are reached by address: names only the router knows aren't found.
  - **Add a config from your phone or computer** (**Replace the config…** once there is one):
    the phone's screen alone (below), whose address opens on a computer too.
  - **Server**: the config's, to read only. Under it, quiet, "Lines of the config Tern
    doesn't use: PostUp, PostDown", when there are any.
  - **Remove**: OK twice ("Press OK again to remove" in the warm red, as a media source's;
    any other key lets it be).

  The state moves by itself, so it is asked as the section comes into view and again 2 s
  after each answer while the section shows with nothing over it, one request at a time;
  never otherwise. An answer that says what shows draws no frame. The journal has the state's
  changes only, never the server.

## The setup wizard (2026-12-18, ADR-0017)

Shown over Home at the start while the core's `setup.done` is off (a core without the
setting: never), and from Settings > System > Setup wizard. One large glass pane (the
Settings pane's glass and corner, 80 px from the top, Home and its bars faded out under a
scrim), the step's title at its top left in the title face, "Back goes a step back" small at
its top right; the step's words under the title; its buttons as capsules in a column (a
second line under the word where it says more), the lens gliding over them as in the
source editor. **One pane for the whole wizard** (the user, 2026-12-30): it stands still at
its full opacity from the first step to the last, its parts on the TV too, over one scrim
(0.55 of black), Home's page and bars out throughout; only what is on it changes. A new
step's title is there at once, its content comes in with a short fade, the old step's is gone
at once. A turn draws the one pane's glass, whose blur is kept, and captures at most the
focused lens's again in a frame. It fades in over Home or Settings; at the end it goes at
once and Home or Settings fades in. Remote first: Up/Down (and Left/Right) move, OK presses, Back goes one step back everywhere (at Welcome on the
first start it does nothing; opened from Settings it returns there). The steps:

1. **Welcome to Tern**: what is set and that every part can be skipped; **Begin**.
2. **How would you like to set up Tern?** **Use your phone (recommended)** (focused; "Scan a
   code; type the keys and addresses on your phone") or **Continue on the TV** ("Use the
   remote and the on-screen keyboard").
3. **Set up from your phone**: the QR code on the left (below), on the right "Scan the code
   with your phone's camera", the address in full ("or open this address on a phone or
   computer on the same network:"), "The page asks for this code:" and the code large in two
   groups of three, the time left beside it ("9:41 left", a frame a second, nothing else
   moving), then **From the phone**: each section of the page (Media sources, TMDB key,
   MDBList key, Radarr, Sonarr, SSH, WireGuard) with a dot and its last result ("Not yet"
   grey; "Saved and checked", "Saved", WireGuard's "Saved. Connecting…" green; "Saved, but
   the key was refused", "…doesn't answer", "…that isn't Radarr" amber dot, warm red words;
   "Not saved: …" red); seven rows 35 px apart, clear of the buttons. Its buttons side by side
   under them: **Done** (focused) and **Continue on the TV**. "Opening the setup page…"
   stands where the code goes until the core answers; a page that closed by itself (10
   minutes, 5 wrong codes, a failure) or couldn't open (no address on the network, another
   page open) says why there, in the warm red, and the buttons become **Open the page
   again**, **Continue on the TV**, **Done**. The session lives only while this screen
   shows: leaving it by any way (Back, Done, Continue on the TV, the wizard closing) ends it
   (`SetupRequest::End`), and a session the core opens after the screen was left is ended
   at once. Done goes on to SSH, or to the summary when the phone saved SSH's section.
   **The screen alone** (Settings' WireGuard rows): titled "Add a WireGuard config"
   ("Replace the WireGuard config"), the same code, address and time left; instead of the
   list "On the page, under WireGuard VPN" and what to do there, WireGuard's result alone,
   and in small type "Or over SSH: tern-wireguard import my-vpn.conf" (once saved: "Done
   shows in Settings whether it is connected."). Its one button is **Done** (**Open the page
   again** before it once the page closed); Done and Back end the session and return to the
   rows, the focus where it was. No other step, and `setup.done` stays as it is.
4. **On the TV**: Settings' column and rows on the wizard's pane (44 px higher than in
   Settings, the titles on the line of the other steps'), scoped to one part at a time: **Media
   sources** (the list, its editor, Add a source, Browse), **TMDB and MDBList** (the two key
   rows of Media > Library only), **Radarr and Sonarr** (the whole section, status rows and
   Tern's entry included). The pane's title reads "Set up Tern"; its column lists the parts
   and SSH, this one chosen (those before it in white, those after dimmed), the focus in the
   rows; no Inactive rows. From part to part the column stays and the rows, their title and the
   line under them come in with the fade. A source's Browse covers the wizard with the folder
   browser until it closes. The last row is **Skip** ("Skips this part: it can be set later in
   Settings") or, once something of the part is set, **Next**, its value naming the part
   after it ("Then: Radarr and Sonarr"). Back (from the rows, not from a list, the keyboard
   or an editor, which close first) goes a part back; Left does nothing.
5. **SSH** (unless the phone saved it): "SSH lets a computer on your network control this
   box. Most people don't need it." and "SSH is on now." (or off), **Off** (focused) or
   **On**. While the core answers, "A moment…" and the buttons dimmed; a refusal is said in
   the warm red at the pane's foot and the step stays.
6. With the password not changed, and SSH on or shared folders on the box (ADR-0025):
   **The box's password**, "SSH and the box's shared folders open with root / tern, which
   anyone can look up. Change the password? (strongly recommended)", **Change password
   (recommended)** (focused, "Typed twice on the on-screen keyboard") or **Keep the
   default** ("root / tern: anyone on your network could log in"). Keeping it is allowed,
   never refused; the summary warns.
7. **A new SSH password**: the keyboard panel of Settings in the middle of the pane, as in
   Settings > Network, SSH (typed twice, checked, masked). A refusal of the helper's types it
   afresh and says why.
8. **Ready**: what is set and what was skipped, a line each (label grey, value white when set,
   grey when skipped: "None yet: Settings > Media sources", "Not set: Explore and the pictures
   need it", "Off (optional)", "On, with Tern's default password"); while SSH or the
   shared folders open with the default password the warning line in the warm red and where to change it ("Settings >
   Network > Change SSH password"); **Finish** (`SetupRequest::Finish`): the wizard closes on
   the core's answer and "Tern is set up" shows for a moment.

### The QR code

Dark on a white square whatever the theme (a reader needs the contrast), the quiet zone of
the API's `QUIET_ZONE` modules inside the square on every side, the square's corners rounded
only within the quiet zone. Each module is a whole number of pixels of the 1080p frame (so
also of the 2160p one, at twice the size): the largest that fits 560 px (15 px for the 29
modules of a version 3 code: a 555 px square), centred in its room. It is drawn as plain
quads, one per run of dark modules in a row (about 250 for version 3, at most a few hundred
for version 10), in a layer of its own with no glass: one draw, no texture, nothing that
moves.

## Pictures

Home asks the core for each picture at the size it draws it (the 1080p size times the
buffers' scale: twice at 4K), at most eight asked at once, the latest wanted first. A
picture that comes is first looked through on a thread of Home's own (`home-pictures`,
`ui/home/src/prepare.rs`; 2026-12-20): whether every pixel is opaque, and for one that is
not (a logo) its shadow. That was the UI thread's work in the frame of the upload, 8 MB to
read for a 1080p backdrop. The picture and its shadow then go to the GPU in one upload, so
a logo never shows without its shadow. Each is
uploaded to the GPU at the start of a frame, **at most two a frame**, so a row scrolling
never waits on many; each upload is timed and the `gpu-home:` line says how many, their
times, the most in one frame, the textures' memory and how many were let go. Textures are
kept within **192 MB**: those go first that were longest neither drawn nor near the focus,
then what is near (never one drawn in this frame). "Being fetched" waits for the core's word that it is ready; "none" isn't asked
again until the item changes (matched again); "busy" is asked again a second later. The
pictures come premultiplied and are drawn so.

### Pictures ahead of the focus (2026-12-20)

A title first highlighted must not cost a frame: its backdrop and logo are asked, prepared
and on the GPU before the hero shows them (`Home::near`, `layout::near_keys`,
`Pictures::ahead`).

- **What is near**, the likeliest first: on a shelf's row and in a collection's row, the
  focused title (the hero follows it after a quarter of a second), then the titles along the
  row, three the way the focus last moved and one behind, then the tile the focus would land
  on in the row below and in the one above (the way it moves first). On the hero and on Top
  rated's window chooser, the tile Down lands on and those along its row; on the bar, the
  other shelf's hero (its tab shows a key away; both shelves' from Explore and Search)
  (2026-12-31). Of each: its tile's
  poster (a wide tile's still), its backdrop and its logo, by the very keys the layout asks
  with once they show. On a full list, the focused title's backdrop and logo, for its screen,
  and the posters alone of the next two rows the way the focus moves (2026-12-31). At most 16
  pictures. Only a title's own artwork, never one of its
  alternatives; nothing of Explore's titles (they are not the library's: none of their
  pictures is fetched before it shows, beyond the next hero's as before); nothing under a
  menu or a title's screen; while a file plays only the next episode's picture, for its card
  (asked and prepared then, uploaded with the card's first frame). The next hero pick is asked
  by the layout itself, unseen, as before.
- **After what is seen.** What a frame wants is asked first and has six of the eight
  requests to itself: at most two pictures ahead are with the core or the pictures' thread at
  a time, those no longer waited for counted until their answer comes (the core and the
  thread go on working on them), so a held key never queues more than two decodes in front
  of a frame's own and the title the focus rests on is asked at once. What a frame wants is
  uploaded as before (two a frame); a picture ahead goes up one at a time, never in a round
  that uploads what a frame wants and never while a picture a frame wanted waits to go up.
- **At the pace the GPU allows.** An upload's cost is reckoned from the last eight uploads
  (the dearest of them, a megabyte; 1 ms a megabyte before any was timed). With nothing
  moving one picture ahead goes up a refresh, and only one taken to cost 12 ms at most (a
  key pressed meanwhile waits that long for its frame to begin); no frame is drawn for it.
  In a frame, one goes up only where the frame can spare its cost and a millisecond more
  and still make the next flip; none while a frame waits for its flip. A picture too dear to
  upload ahead is still asked and prepared ahead, and uploaded when a frame wants it.
- **Within a budget.** What is uploaded ahead and not yet drawn holds **64 MB** at most
  (seven 1920x1080 backdrops with their logos and posters; one 3840x2160 backdrop and three
  of 1920x1080), and a picture is asked ahead only while its largest possible size fits
  beside what is ahead already (its real size is known once it comes).
- **In a full store** (its steady state: 192 MB are drawn full after some twenty heroes) a
  picture ahead takes the place of the picture that was longest neither drawn nor near the
  focus. Never of one the last frame drew, and never of one that is near now: the pictures
  near the focus do not push one another out (where they do not all fit, the likeliest are
  uploaded and the others wait decoded), and going back and forth between two titles
  uploads nothing after the first time. When a frame's own pictures need room the same
  order holds, and after it what is near goes: never drawn, the least likely first; then
  the least recently drawn.
- **No longer near, no longer waited for.** When the focus moves on, a picture that is not
  near any more and that no frame wanted is dropped: not asked if it was not yet, its
  answer ignored when it comes (and counted as asked until then), what was decoded freed.
  One already uploaded stays until its room is needed.
- **What changes on screen:** only when a picture first appears. One uploaded ahead shows
  whole in the first frame that draws it, as a picture drawn before does (a backdrop comes
  over the held one with the change's own cross-fade, a poster is there as it scrolls in).
  With every picture present, the frames are the same to the pixel as without any of this
  (the audit's `AUDIT_WARM` lock).

### After a sleep (2026-12-31)

The box sleeps with the TV and wakes with it (ADR-0024); the core then says
`PlaneEvent::Redraw`. The UI has no screen or state for it. The first frame after a wake is
drawn whole, an unchanged one too, with the time and the day read first: the clock bar, "Next
episode <day>" and the backups' days are right in it. The UI's own clock stands still in a sleep, so what
moved, a message's time and the hero's change go on from where they were to their end; a key
held repeats only as the core says it.

## Frames and flips (2026-12-20)

Every frame is drawn for one flip of the display and its motion is stepped to that flip's
time, so a frame that takes long never bends a curve: it only decides which flip gets it
(`ui/home/src/pace.rs`).

- **What a frame takes** is reckoned from the last four frames: the GPU's figure (which on the
  box runs from the renderer's first call to the GPU finishing, so the renderer's CPU time is
  in it and is not added again) and the front's own time to lay the scene out. One slow frame
  among the four is not taken for the rule: it costs its own flip, and the frames after it go
  out as before. The renderer's CPU time is kept beside each figure: the GPU's own part is
  between the figure less that time and the whole figure. The pictures of a frame are
  uploaded before the frame is aimed, so their time sends the frame to a later flip instead
  of making it late for the one it was drawn for; with a frame waiting for its flip nothing
  is uploaded unless the next frame could be drawn at all, and nothing more until it is.
- **One in flight** (the usual): a frame is drawn when the one before it is on screen, for
  the next flip. A key's frame is on screen at the next flip.
- **One ahead**: when a frame takes more than a period from its layout to the GPU finishing
  it, but the GPU's part alone fits a period, the next frame is drawn while the one before
  still waits for its flip and handed to the core once that one is on screen (the core keeps
  one waiting frame). The screen still gets a new frame at every flip; each was drawn a flip
  earlier, so a key shows a flip later than with one in flight. It begins at the cost of one
  flip, absorbs a slow frame without losing one, and ends without losing one once the
  slowest of the last four frames fits a period again with a millisecond to spare.
- **Every other flip**: when the GPU alone needs more than a period a frame, nothing is drawn
  ahead (the backlog would only grow) and the frames go out every other flip, evenly. "Alone"
  is the figure less the renderer's CPU time, the least the GPU's part can be. Where only
  that fits a period and the whole figure does not, one ahead is tried; if a frame ahead
  then cannot be drawn in time or comes late twice within 120 frames, the GPU was falling
  behind after all, and drawing ahead ends at that load until the GPU's part is a millisecond
  lighter: every other flip, evenly, rather than a lost flip every so many frames.
- **A frame ahead whose predecessor came late** goes out for the flip after the one that
  was shown, not for its own that is past: one slow frame is one late frame. A frame ahead
  that is never handed over (the plane taken off, its set revoked, the core refusing it) is
  dropped with its fence closed, and drawn again where a set takes it.
- **Nothing made in the middle of a move** (`ui/home/src/render.rs`): the targets a move
  first needs are made before it, the sheets' blurred copies and the cross-fade's at the
  start, the generated background and the still part's copy (8 MB at 1080p, 33 MB at 2160p,
  held from then on) when the buffers come; each program is drawn once at the start, so the
  driver compiles it then and not in the frame that first shows a picture. A frame's
  vertices go to the GPU in two uploads (all its shapes, all its glyphs) where each draw
  call had its own, and a program, texture or vertex array that is bound already is not
  bound again.

### The programs a frame is drawn with (2026-12-20)

The shapes are drawn with a program for each group of kinds (shadows, fills and progress
bars; pictures and stand-in art; glass; ratings) and for each curve of the output (sRGB, PQ,
HLG), the plain pictures, the text and the flat inside of a turning pane's glass (below)
with one a curve: 21 small programs and three full-screen ones, where one program switched on the kind and the curve for every pixel. On
the Pi 5 that is 6.09 ms of GPU a frame against 7.39 (2970 frames of every screen at 1080p,
none differing by a pixel). The driver compiles a program when it is first drawn with, so
each is drawn once, covering nothing, before a moving frame can need it: sRGB's and the
full-screen ones before the first frame (the first frame and every capture draw with them),
PQ's and HLG's once Home first rests after it, one each time the loop turns with nothing to
draw (fourteen turns, one straight after the other; a key pressed meanwhile waits for one
program). None is made while frames are drawn or while a file plays with nothing over it:
they wait for Home's next rest, and the loop does not turn for them meanwhile. A frame that
needs a curve's programs before that (the display in HDR from the start) makes them itself
and says so in the journal (`home-ui: frame N made ...`). A program the driver refuses is
said once and its curve not tried again (but for the flat inside's, which a curve does
without: a pane's turn is then drawn whole); a frame through one curve leaves what is made
of another. `ui/home/src/render.rs`.

### A backdrop under itself (2026-12-20)

A screen's turn lays the backdrop of the screen before under the new screen's, and Home's
hero stays under a show's backdrop: where the ground holds the same opaque picture twice in
a row, alike but for the opacity, it is laid once at the two's opacity together (`a` under
`b` is one at `a + b - a*b`), a full-screen picture fewer in each of those frames. On the
Pi 5 a show opens at 12.8 ms of GPU a frame (13.8 at worst) where it took 16.8 (18.0), and
closes at 12.2 (12.7) for 16.5 (17.2). The numbers are the same; they are rounded to 8 bits
once where they were twice, so those frames differ from before by up to 4 of 255 (86 of
2970 frames on the box, 87 on the build machine). `ui/home/src/ground.rs` (`merged`).

### Settings' turn from what is blurred once (2026-12-23)

While Settings comes in over Home, or goes, the page beneath fades and the scrim darkens from
frame to frame. Drawn whole, each frame of it draws everything beneath the pane a second time
and blurs it for the pane's glass, then the scrim over the whole frame and the glass over
three quarters of it. The turn is drawn from what is made ahead instead:

- **It blurs once.** What the pane's glass samples at any point of the turn is a mix of two
  blurred pictures that do not change while it turns: what lies beneath with the page there,
  and with the page gone, both darkened as the scrim darkens. They are made with nothing
  moving, one a turn of the loop, when the focus comes onto Settings' entry in the bar and
  again when Settings has come to rest (for the way back), where they changed.
- **The scrim and the pane's shadow are drawn round the glass's flat inside only**; what is
  beneath that inside is let through darker by what the two would have taken.
- **The glass is drawn in parts**: its rim (58 px) by the glass's program, its flat inside,
  where the lens bends nothing, by a small program that samples once.

On the Pi 5 (1080p SDR, 5 runs, ms of GPU a frame, mean and worst; Mesa 26.3.2, kernel
6.18.68) Settings opens at 11.9 and 20.8 where it took 22.4 and 22.7, and closes at 11.8 and
12.4 for 22.0 and 23.1. The worst of the opening is one frame of its 22, the one drawn whole
at rest after the turn; the other 21 are under 13.

The motion, the tint, the rims, the frost, the shadows and every pixel outside the pane's
glass are as they are drawn whole; a key during the turn turns it back from where it is.
Settings and Home at rest are drawn whole. Inside the pane's glass a frame of the turn differs
from the one drawn whole by 3 of 255 at most (42 of 2848 frames on the box, SDR and PQ).

A turn that was not made ready (a key within a few refreshes of arriving on the entry, the
page changed since, a backdrop cross-fading beneath) is drawn whole, and so is every frame
with the blur off, where nothing is made ahead. The pictures are made only once a move has
been over for the moment the rest waits for (200 ms), never while a file plays, and let go at
a rest where no turn can begin (two quarter-size pictures, 2.8 MB). `ui/home/src/once.rs`,
`render.rs` ("A pane's turn"), `front.rs`.

### A candidate: `parts` (2026-12-20)

Off in what ships (`AUDIT_CANDIDATE`), to be measured on the box:

- **`parts`**: any box-like glass's flat inside drawn by the small program in every frame,
  its rim by the glass's, from the shape's own vertices under scissors: the same
  arithmetic, 1 of 255 apart in a few pixels a frame on the build machine's driver.

`ui/home/src/candidate.rs`, `render.rs` (`glass_in_parts`).

## Open, for the user

- **Hero:** ten titles back; its time is now a setting (8 s by default; the design said
  about 5 s): the default to confirm. Behind the full list and a show the background is the
  generated one (the full list) or the show's backdrop.
- **TV's first row:** "Resume / Continue" as designed: Continue (the next episode of the
  series watched last) is not built yet; Resume shows episodes stopped partway.
- **TV's Recently added and Top rows** show episodes as their show's poster, so a show's
  new episodes look alike: one tile a show, or the episode's still, to choose.
- **Explore:** no Folders row (the user, 2026-12-17): the folder browser is reached from a
  media source's Browse in Settings; files on the SD card or a USB drive have no way in
  from Home for now. The window chooser is
  reached by Up from Top rated. Play for a title not in the library is dimmed and still
  focusable (OK says why): to confirm, or skip it. The rating icons' look (the IMDb badge especially) to
  confirm on the TV at 10 feet.
- **Requests:** OK on Request after "Set up Radarr in Settings › Requests" asks again rather
  than opening Settings there (Settings over a title's screen would need the screen to give
  up its keys while it shows): to confirm. A title requested shows nothing on its poster in
  Explore or Search, only on its screen.
- **TMDB text in other scripts:** the baked fonts cover Latin; titles and overviews in
  other scripts would show missing glyphs.
- **Watched mark and progress bar:** a word in a capsule and a white bar, to be confirmed
  (Phosphor's check icon isn't baked).
- **Power:** Sleep, when suspend is wired again?
- **Detail page:** not described yet.
- **Search:** four posters a row beside the keyboard, TMDB's on rows of their own under
  "More on TMDB", the keys in alphabetical order (no Shift): to confirm on the TV. Back
  returns to the tab shown before Search (moving along the quad-bar to Search passes Movies,
  so that is usually Movies). The Play key on a library result plays it (OK only opens): to
  confirm.
- **Player:** the browser is Home's own (2026-12-15), to be confirmed; the overlay is the
  user's (2026-12-17). The controls are words and the Info button an "i" (Phosphor's icons
  for audio, subtitles and info aren't baked yet). "Current time in the middle of the bar"
  is read as the position (not the time of day, which the clock bar has): to confirm. A
  The chapter list is gone with its
  button (Up/Down step chapters).
- **Subtitles online** (2026-12-22): a likely match closing itself after 20 s, and the lists'
  edge fade: to confirm on the TV.
- **Settings:** whether the old settings should stay listed under Inactive. Removing a
  service's key from Home (the core takes an empty text for none; Done with nothing typed
  doesn't send it): a "Remove key" item, or not at all? Typing letters from a USB keyboard
  needs characters in the core's input events (`tern-api` input: keys only today). The
  keyboard's look (keys as rounded squares, Shift as a word) to confirm on the TV.

### A series (the user, 2026-12-15)

- The bar of seasons is at the top of the screen in place of Home's two bars. It darkens
  what is behind it a little; the selector stays still and the seasons scroll left and
  right under it; Specials come last.
- Only the fanart is the background: no hero cluster.
- Each episode is on a panel with the same slight dark tint.
- ~~Left and Right on an episode move between seasons.~~ Replaced (the user, 2026-12-17):
  the bar is split, a lone Options bubble at its left with the film's options for the whole
  series. Left and Right change the season only while the bar of seasons has the focus;
  Left or Right on an episode open that episode's options (since 2026-12-28 Right goes onto
  the scroll bar of a season too long to fit); Up on a season (on the bar)
  opens that season's options. Up from the first episode still reaches the bar, Left past
  its first season reaches the bubble, Down or OK return to the list.

## The arrival notice (the user, 2026-12-18)

"An on screen notification when a file is imported ... both when other content is playing
and when on the home screen ... something fairly discreet." Built from the core's
`LibraryEvent::Arrived` (`ui/home/src/arrivals.rs`):

- **Words:** a title asked for through Tern (`Arrival::requested`) says **"Downloaded:
  Title"**, without the year; an episode "Downloaded: Show S02E05". Anything else says
  **"Added: Title (2024)"**, "Added: Show S02E05", "Added: Show, 4 episodes" (episodes
  imported together). The lead ("Downloaded:", "Added:") is a little dimmer than the title.
- **Where:** a small glass capsule (52 px high at 1080p, its words at most 620 px, longer
  titles ellipsised). On Home, Settings, Explore, Search and a title's screen it sits in the
  bars' band, centred on their line, its right end 26 px left of the clock bar at its
  widest (Settings' or Power's word open, the widest time of day), so it never touches the
  bars and never moves as they open and close. Over a file playing (no bars there) it sits
  at the top right, its right end at the margin, its top at 134 px: under the line the
  player's messages take, clear of the logo at the top left and the bottom panel; over the
  video it is the player's still smoked glass. The bottom-centre message (a toast) keeps
  its place.
- **Motion:** it fades in, stays 5 s, and fades out, at the design's fade pace; nothing of
  it moves or grows, anywhere (the player's rule over video, kept on Home too, so it reads
  as one thing). A change of screen while it shows cross-fades it with the rest.
- **Several:** one at a time, 0.6 s apart. When one goes and three or more wait, one notice
  says them all ("3 titles added"); at most 20 are kept waiting, the rest counted in it.
- **Focus and keys:** it takes neither; every key means what it meant.
- **Never over the setup wizard:** while the wizard shows (or the box goes down) the
  notices wait and show once it closes.

## The corner's carets, and rows waiting below (the user, 2026-12-18)

- **Nothing of a row waiting below shows.** A row below the focused one (below the first
  while the rows peek under the hero) is not drawn while its tiles would be cut by the
  frame's foot: no sliver of its title or posters at the bottom edge. It fades in as it
  comes up, over the last 90 px before its tiles end on screen (`layout::below_alpha`), so
  it is whole by the time it rests. Movies, TV and Explore alike. The deliberate peek of the
  first row under the hero (its top fifth, "Rows peek" above) stays as it is.
- **The corner's carets** replace the small arrows that sat at the focused row's left:
  Phosphor's `caret-up` and `caret-down` in the regular weight (the quad-bar's set and
  weight, baked into `data/icons.glyphs` with the others), white at 85 % on a soft dark
  haze, at the playback pill's icon size (34). They sit fixed in the bottom-left corner, in
  the gutter left of the rows' margin and inside the safe area (centred 52 px from the left;
  the down caret's middle 74 px above the foot, the up caret 30 px above it), and never move
  with the page. Each fades in and out on its own at the design's fade pace
  (`speed::FADE`): up while there is a row above the focused one, down while there is one
  below; both stacked when both apply. They show only with the focus on a row (Explore's Top
  rated chooser counts as its row's), never on the bars, the hero, the switch or under a menu,
  and fade with the page when another screen comes over it.
- The small left arrow by Recently added's title (more to the left, past Continue) stays
  where it is: it belongs to its row.

## Clock, "Ends at" and where the focus starts (the user, 2026-12-16)

- The bar's right-hand group shows the time of day, 24-hour, before Settings and Power.
  It is not a place for the focus.
- The player's overlay shows when the file ends ("Ends at 22:34") over the progress bar's
  right end (the user, 2026-12-17).
- At start-up the focus stays on Movies in the bar, so the hero cycles freely; Down
  reaches the hero's buttons.
- Home's background where no picture shows is plain black (the user, 2026-12-16).
- The full lists (the user, 2026-12-16): the order chosen stays until changed, across
  restarts, for Movies and TV each; OK on the order shown turns it round; a small arrow
  beside it shows the direction; each order keeps its own direction. Up, or Left off the
  first order, goes back to the top bar.

## A film's own screen (the user, 2026-12-16)

**The hero's card and the film's screen start alike** (the user, 2026-12-18; moved by
design since 2026-12-19). From the hero's Details the film's screen's first frame draws the
hero's cluster exactly where the card has it with the focus on the hero (the rows dropped
to peek: `ROWS_PEEK` below the hero's place, `layout::detail::DOWN`): logo or title, facts
and ratings, the overview's two lines and breaks, the shade, and the button row. From there
the cluster rises to the screen's top half (below). A test asserts the first frame from the
layout and the resting halves at 1080p and 2160p
(`the_film_s_screen_starts_as_the_hero_s_card_and_rests_in_two_halves`).

**Details becomes Options** by a morph, not a cross-fade: one capsule whose width goes from
Details' to Options' along the hero's spring (`View::morph`, `speed::HERO_MOVE`, about 0.5 s),
the focus staying on it (the screen opened from Details starts on Options; opened from a
tile, on Play). In it the letters both words share (t, i, s: their longest common run, in
order) slide from their place in the one word to their place in the other; the others ride
the word's stretch, Details' fading out over the first 60 % and Options' in over the last
60 %. Back runs it the other way. The cluster is one held layer on both screens
(`HERO_HOLD`), so the change draws it once, at full opacity, with no full-screen pass added;
a background that shows the same picture doesn't cross-fade either (a picture asked ahead,
unseen, no longer counts). A show's screen still cross-fades; Explore's hero does the same as
Movies' for a film of the library and, with Request in Play's place, for a title not in it.

- Selecting a film opens its own screen, not playback: the hero's look (logo, facts,
  overview) at the top over its fanart, with Play and Options, its information under
  it. One in progress too, with Resume lit (the user, 2026-12-30, of Movies' Continue, as
  TV's; it played at once until then), wherever its tile is; the Play key on a tile plays.
- Options: mark watched/unwatched; choose the poster and fanart; remove from Tern's
  library. Removing is Tern-side only (nothing on the source is ever written or deleted)
  and does not outlast a library update: a title still on the source comes back.

### A film's information (the user, 2026-12-18)

"Pressing down should show a bunch of info about the movie. Things like the director, the
cast, the source file name, the specs of the file like HDR formats, resolution, audio
formats, language, runtime. The cast can be a row at the bottom you can scroll through."
As built (`ui/home/src/detail.rs`, `layout/detail.rs`, `detail/words.rs`):

Reworked the same day (the user: "i meant i want the details page to come up immediately
when i press details instead of when i press down when already on the details page. also,
forget the side to side split. do top and bottom instead. with the further details under
the full description. you can also remove the functionality that wraps the info line under
the clearlogo as it can use the full width of the movie. keep the play and options buttons
visible on the details page though."; an earlier same-day version with a Down state of two
halves was replaced). That second version, one page scrolled by Down to the
information, was replaced in turn.

Third version (2026-12-19; the user: "the details page is still wrong. i shouldnt need
to click down. clicking the options button should change the screen to the details view
as i described it before. everything on one page with no need to press down. the hero
view should slide up to the top and the description expand to its full text. the further
details should slide up from below and take up half the screen."). As built:

- **One screen in two halves, all of it at once**: nothing scrolls and no key is needed
  to see any of it. Reached only by a Details button (2026-12-19, below: "Details only by
  Details").
- **The top half**: the logo's box at 64 px (inside the safe area; the bars hidden), the
  facts line with its ratings on the content's whole width (96 to 1824), the **whole
  overview** wrapped to the content's width (1728 px), as many lines as the half holds over
  the buttons (`PLOT_LINES`, 4 at 1080p: the buttons' foot at most 24 px above the halves'
  line); a longer one is cut with an ellipsis, its last line at 35 % of its ink and the
  one before at 70 %. **Play and Options** under it, always shown, the focus on them.
- **The bottom half**: the information, one glass pane exactly from the halves' line
  (540) to 1016 (inside the safe area), across the content (96 to 1824), two columns
  60 px apart: **the film** (Director(s), Writer(s), Runtime, Released "11 March 2016",
  Rated, Ratings; TMDB's, those it hasn't left out) and **the file** as the core reads it
  (`LibraryRequest::FileInfo`, **asked as the screen opens**): File (whole, over as many lines as
  it takes: below),
  Container ("Matroska · 58.4 GB"), Video ("HEVC Main 10 · 10-bit"), Picture ("3840×2160 ·
  23.976 fps"), Range ("Dolby Vision 8.1 (HDR10 base) · HDR10+", "HDR10", "HLG", "SDR"),
  Audio (a track a line; past three, "and 2 more"), Subtitles (two lines at most);
  "Reading the file…" meanwhile; a file that can't be read says why in plain words. Labels
  Semilight 22 at 60 %, values Semilight 26, 34 px apart; each column held to the pane's
  room (eleven lines).
- **From the hero's Details**, on the hero's morph spring while Details becomes Options:
  the cluster slides up from the hero's place to the top half; its facts line, cut to the
  hero's width, cross-fades into the whole line; the overview opens from its two lines (from a
  title's own hero: from all its lines) to the details' wider ones (what a line begins with alike
  stays, the rest of it coming in; one whose breaks differ goes before the wider one comes, so no
  two lines are ever drawn over each other; several change one after another from the top down;
  the lines past the hero's come in, and those past the details' go, as the buttons make or take
  their room); the buttons ride under it. At the same time the pane
  **comes up from below the frame** into the bottom half: it moves, it doesn't fade
  (`Layer::rises`).
- **Back** runs it backwards: the pane goes down out of the frame, the cluster slides back
  down to the hero's place, the overview closes to what the hero had, Options becomes Details
  again; frame for frame the opening's frames in reverse order (below, "Back is the
  opening run backwards").
- **Up and Down do nothing** on the screen (nothing is above or below the buttons; the
  focus stays where it is). Left and Right move between Play and Options, OK acts (Options
  opens the film's Options menu, as before), Play plays, Back leaves.
- **No cast row**: the core's credits are left as they are (an Explore title's pane names
  its cast, "With"); the screen shows no portraits and asks for none.
- **A show's screen** is the same ("A series' screen", below).

### Details only by Details, sliding both ways (the user, 2026-12-19)

"apply the same behaviour of the details page to everywhere else where its applicable. also
fix that the slide back when leaving the details page, like when pressing the back button,
is janky. it should be a smooth slide too, reverse of what it did to open the details page."
Then: "selecting a movie or episode in the library or in explore should never automatically
take me to the details page. it should show what it did before. the details page should
only show when the details button is pressed, never automatically. when a title is
selected, depending on context, it will either resume, continue next episode, or show the
hero view for that title, with play and details buttons, as they have been. in the details
view, which should do the sliding animation not the fading one, should have the layout i
described earlier. the two buttons should be play and options."

- **Selecting a title** does what it did: a film in progress resumes, an episode plays, a
  show opens its seasons and episodes; any other film opens **the title's hero**: its
  backdrop over the frame (cross-fading in, as a change of screen does), its cluster where
  Home's hero has it with the rows peeking (logo or title, facts and ratings, the whole
  overview: below), **Play** (Resume) and **Details**, the focus on Play. Rows, the full list,
  Search's results and Explore's posters alike. An Explore poster or a TMDB result not in
  the library opens its own hero the same way: **Request** (the instance's state, as
  before), Request more for a show with seasons not all there, **Details**, the "Not in
  your library" capsule, and the request's line under them.
- **The details open only by a Details button**: a hero's (Movies', TV's, Explore's) or a
  title's hero's. Always the slide, never a fade: the cluster rises into the top half as
  the overview opens to its whole, the pane comes up from below the frame into the bottom
  half, Details becomes Options, on the hero's spring (`View::openness`). From a title's
  hero it all happens on the one screen (nothing cross-fades, `DetailView::open`,
  `ExploreDetail::open`); from Home's or Explore's hero the hero's cluster is held through
  the change of screen (`View::morph_held`), the bars, rows and backdrop cross-fading round
  it.
- **Back** from the details: the slide run backwards, to the hero it came from (a title's
  hero, or Home's or Explore's with the focus on Details); Back from a title's hero leaves
  it as before (a cross-fade). Back, or Details again, part way through either slide turns
  it round from where it is, at the speed it had (`View::run_morph`).
- **The buttons on the details**: Play (Resume) and Options for a film. For a title not in
  the library (nothing to play) the title hero's first button, Request, stays, and Details
  becomes Options; Options there has nothing to set ("A title not in your library has no
  options"). From Explore's own hero the same: it shows the same buttons (2026-12-28, where
  its dimmed Play and its Details cross-faded into them), so they rise with the cluster and
  only the line under them goes out, over the first third (the pane says it). *Open*: what
  Options should hold for such a title.
- **An Explore title's details** (not in the library): the top half as a film's (its logo
  once TMDB's details bring it; facts and ratings on the whole width; the whole overview),
  the bottom half a pane of two columns: **the film** or **the show** (Directors, Writers,
  Runtime, Released, Rated, or Created by, Seasons, Aired "2019–2023", Rated; then With, the
  first six of the cast; Ratings), "Asking TMDB…" until TMDB's details come (or why they
  can't); and **your request**: Radarr's (Sonarr's) state ("Requested", "Downloading 45%")
  and its line. The seasons' list for a show opens under the buttons, over the pane. The
  hero and the screen say the same details (`ExploreView::told`), so opening it and going
  back change no word.

### The whole overview (the user, 2026-12-31)

"for all hero views, when a title is clicked and the hero view slides down into focus, show the
full summary. leave the truncated one in the normal hero view though." As built
(`layout/overview.rs`):

- **A title's own hero** (by OK from a row, a collection, the full lists, Search, Explore; a
  film's, a series', a title's not in the library) shows its overview whole, at the tab's hero's
  width (1040 px). **The tab's hero**, over a row or brought down by Up, keeps two lines and "…",
  and so does the details' turn from there.
- **The words grow upwards:** the buttons are where the tab's hero has them; the logo, the facts
  and the overview's first line stand 34 px higher for each line past the second. Two lines or
  fewer look as before.
- **13 lines at most** (`SUMMARY_LINES`), then "…": as many as leave the logo no higher than over
  the rows. TMDB's longest, 1000 characters, take about 12. (The details hold 4 wider ones, as
  before.)
- **It opens with the slide,** on its spring: the first two lines come down with the hero, less far
  than the buttons, and the rest comes in line by line in the room between, "…" giving way to the
  second line's end. Back is the same backwards, and part way either turns round where it is; Back
  twice from the details closes them and goes up in one motion.
- **Words that come late** or change language while the title is open: what was there goes, the
  words above move to their new place on the hero's spring, what is there now comes
  (`Overviews`).

### A series' screen (the user, 2026-12-29)

"add the same details page for series. the details button for a show that is in progress
should just show the details of the whole series. details of individual episodes are shown in
the episode list anyway." A hero's **Details** on any series of the library, TV's or
Explore's, opens a film's screen for the whole show, with the film's motion both ways:

- **Top half:** the show's logo, facts, ratings and whole overview, never an episode's: the
  hero's words for its episode cross-fade into them as they rise. **Play** says and plays
  what TV's Continue has of the series (Resume, Continue, greyed while it waits), else Play
  and the series from its next episode; **Options** is the series' menu (marks, artwork,
  removal, asked of the show's own item, so not before the core gave it).
- **Episodes**, a third button at Options' right, fades in as the screen opens and opens the
  seasons and episodes (a cross-fade, and back): from the hero OK, Right, OK.
- **Bottom half:** **the show** (Created by, First aired, Runtime, Rated, With, Ratings) and
  **in your library** (its episodes and how many are watched, then each season's; past the
  pane's room "and 3 more").

OK on a series' tile of TV's opens this screen with its details shut: the series' hero, whose
Details opens them (the user, 2026-12-30; it opened the episodes until then). Episodes is there
only while the details are, so Right from Details goes nowhere on the hero; Back from the
details returns to the hero, the focus on Details, and Back again to the tile.

**A file's name whole** (the user, 2026-12-19: "file names that are too long and get
truncated should just wrap to a new line so they are fully visible"): the File value wraps
onto as many lines as it needs, none of it left out, broken after a space, dot, underscore,
hyphen, comma, slash or closing bracket, or before an opening one; a run with none of those
is broken where the line ends (`Fonts::wrap_name`). The column still fits the pane's eleven
lines: a name over three or four lines takes its room first from the audio (one track and
"and N more" sooner), then from the subtitles (one line rather than two)
(`layout::detail::file_rows`). Past four lines (a name no one reads in one look) its first
two lines show and then its end after "…", so the start and the extension both show.

**OK on Recently added brings its film's hero down as Up does** (the user, 2026-12-19,
replacing a slide up from below the frame the same day: "when a movie is selected, slide the
poster row off the bottom of the screen, and in sync, slide the hero view down ... it should
be identical to the up press, except the poster row should slide down off screen, and the
top menu bars/bubble should fade out"): with the focus on a film of Movies' Recently added
(or, since 2026-12-30, of Continue beside it, which resumed until then) the hero is already that film's (it
follows the tile the focus rests on). OK opens the film's hero by moving what is on screen:
the hero's cluster comes down to the hero's place on Up's own springs (`View::peek` to
`ROWS_PEEK`, `View::page` to the top, held there while the film's hero shows), the rows go
down with it and on out of the frame (`layout::ROWS_AWAY`, at the hero's pace), and the
quad-bar, the clock bar and the carets fade out; nothing comes in from out of the frame and
nothing cross-fades (the backdrop is the film's all along; the film's own is laid over
Movies' as it goes). The first frame is Movies as it was, the last the film's hero as before
(`layout::film_slide`). Back runs it backwards (the cluster up as Down takes it, the rows
back up into place, the bars fading in, the focus on the tile), from wherever it is; Details
part way opens the details from where the cluster is (the slide has a spring of its own,
`View::slide`). A film chosen before the hero has followed it (under 250 ms on its tile)
opens with the cross-fade. Up keeps its own motion (the rows stay peeking). Explore's posters
do the same since 2026-12-28 ("A title from Explore"), and so do TV's, from all of its rows,
since 2026-12-30 ("OK on any TV tile…"; until then a series opened its seasons and episodes,
cross-fading); Movies' Top rated, the full list and every other place keep the cross-fade.

**Back is the opening run backwards** (what made it jank, 2026-12-19): Back drew the hero
under a fade meant for the page passing under the bar, so the logo's top half vanished at
the first frame and came back as it slid down; the pane sank from a still picture of the
last frame on a longer path than it rose on; the morph's spring called itself settled 5 %
from its end (a 0-to-1 value given a pixel's tolerance), so the last ~27 px of both slides
were a jump; the haze under the words grew to the screen's width the moment a wider line
came in and shrank back at the last frame; and Back part way through the opening restarted
the morph from fully open. Now the cluster and the pane are drawn live at every frame from
how far open the screen is (the screen going is kept and drawn as it goes,
`View::closing`); the morph's spring rests within a ten-thousandth (`Spring::fraction`);
the haze's size went from the card's to the screen's with the overview's growth (since
2026-12-30 the shade in its place is a function of how far open the screen is alone); a morph
turned round goes back from where it is with its speed. Tests
(`layout/tests.rs`): the close sampled a millisecond a frame, each shared rectangle (Play,
Options, the shade, the pane) moving one way, never more in a millisecond than the spring's
peak speed allows, the cluster and pane never faded; every 7th frame of the close equal to
the opening's frame as far open, to a hundredth of a pixel; the last frame equal to the
card; the same for Back part way through the opening and Details part way through going
back, and for a tile's title hero and its Details.

## A film's versions and collections (the user, 2026-12-19; ADR-0018)

"I also want support for multiple versions of the same movie as well as grouped collections.
For example two files which are the same movie but one is the theatrical cut and one is the
extended cut. For titles that have two versions locally this should be a selector when play
is pressed on that title. For titles with only one version locally, no selector should show.
The selector should smoothly morph out from the play button. If a movie belongs to a
collection, eg the loft trilogy, the collection should show everywhere instead of the
individual movies. When the collection is selected only then should the individual titles
show as a row on the bottom with their hero view above. Just like the movies home view looks
now really." The core decides what a film's versions are and which films a collection shows
in place of (`tern-api`'s "Versions and collections"); the UI shows them. As built
(`ui/home/src/versions.rs`, `collection.rs`, `layout/versions.rs`):

- **The version selector.** Play (Resume) on a film the core lists two or more versions of,
  on any hero (Movies', Explore's library film) or a film's own screen (its title hero, its
  details), doesn't play: the Play capsule **unfolds into a small list** of the versions,
  one row each: its label as the core gives it ("Extended", "Director's Cut 2160p", else
  the file's name), and at the right, dimmer, its length and where the user is with it
  ("2 h 11 min · Resumes at 30:00", "Watched") as far as known. One piece of glass, the
  capsule at the start and the list's panel at the end: its bottom left corner stays the
  capsule's, it grows up and to the right (its width leading its height) on the hero's
  morph spring (`speed::HERO_MOVE`, as Details becoming Options), its ends rounding into
  the panel's corners (40 px), the capsule's lit glass becoming the smoked glass of an
  Options menu; Play's icon and word fade out where they were over the first third, and the
  rows fade in from the bottom one up as the glass reaches them, the focused one on a lens
  of brighter glass. The list is an Options menu's width at least (400 px), wider for its
  words; it may lie over the Details (Options) button and the overview's last line, as a
  menu does.
  - The focus starts on the version played last (the one the core gives the film by),
    else the first. Up and Down move; OK (or Play) plays that version from its own resume
    point (its own item); of more than eight, Right goes onto the scroll bar ("Scroll
    bars"); **Back folds the list back into the capsule**, every frame a
    function of how far open it is, so the fold is the unfolding's frames in reverse order
    (a test: `layout::versions`, the close mirroring the opening to a thousandth, the glass
    where the opening had it at the same openness). Nothing else takes a key while it shows.
  - One version: Play plays at once, as before. **A tile** (the Play
    key on it) still plays at once: the version played last, from its
    place; the list is only ever unfolded from a Play button (the brief's choice, kept).
  - A film of several versions is the film, not a version: its tile and hero say its name
    without the edition of the version standing for it. A film's screen keeps the version
    it shows when another is played (the core then gives the film by that one): only the
    versions' states follow; Home's hero keeps the film the same way.
- **A collection's card.** Wherever the core lists a collection in its films' place (Movies'
  rows, the full list, Search's library half), its card is its poster, captioned with its
  name and "2 films" (or "2 of 3 films" when TMDB counts more); its hero, when it is
  Movies', says "Collection · 2 of 3 films · Drama" and its overview. OK on the card, or
  Details on its hero, opens the **collection's view**; Play (the card's Play key, the
  hero's Play) plays what the core picks (its film played last while unwatched, else its
  first not watched).
- **The collection's view is Movies' home with one row and no bars** (the user, 2026-12-30:
  "make it the same as the movies home view"). It is a page beside Movies' and TV's shelves
  (`home::COLLECTION`), drawn, moved and driven by the same code, so what this document says of
  Movies' hero, rows, shade, OK's slide and Details holds here; a test compares the two frame by
  frame. Its own:
  - The row's title is the collection's name; its films on the box stand in release order (asked
    of the core as it opens; "Loading the collection…" meanwhile, a line if they can't be had or
    none is left).
  - It opens on the row, on the film in progress (the one Continue has first), else the first
    not watched, else the first, the hero already that film's. The collection's backdrop, its
    card's, stays until the film's comes over it.
  - Nothing is above the hero: Up stays, and Back goes to the row, to the film it left. Back
    from the row leaves to where the view was opened, the focus on the card.
  - The hero never changes by itself, and Left and Right step through nothing.
  - The collection as a whole is played from its card.
- **Its motion**, in and (Back) out, is a plain cross-fade, wherever it is opened from (the
  user, 2026-12-28: "just be a fade to the new screen rather than a slide").
- **A film's information** (its details' pane): a film of a collection shows a
  **Collection** line with its name in the film's column (the name asked of the core by the
  collection's entry when the view isn't open); a film of two versions or more starts its
  file's column with a **Versions** line, the versions' labels in order, the one whose
  file the column shows (the version played last) at full ink and the others dimmer, the
  file's facts under it (its audio and subtitles taking less room when it is needed).
- **The player** keeps its fades only.
- *Open*: whether the selector should also come from a tile's OK for a film not in
  progress (it opens the title's hero today, whose Play offers it); and the liquid-glass look of
  the panel over video is unchanged (the selector never shows over the player).
