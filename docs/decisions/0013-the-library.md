# ADR-0013: The library

- **Status:** proposed by Claude, 2026-12-15, for the user to read; the user agreed the
  scope (scanning, matching, artwork and ratings, resume points and watched marks, all on
  the box). Facts are from `docs/logs/2026-12-15-library-research.md` (local): the two
  services' documentation and the image's contents, nothing yet run against either service.
- **Builds on:** ADR-0008 (no Kodi), ADR-0010 (settings), ADR-0011 (a core and a UI apart).

## Context

The UI's design (`docs/ui/design.md`) needs films and shows, not folders: a hero view with a
title's logo and details, rows (resume, recently added, top of the last 12 months), a
sortable full library, and for TV a row that resumes an episode or continues a series. The
core today lists folders and plays files; it keeps settings on the box and nothing else.

## Decision

### 1. Where it lives

A new core crate, `core/tern-library`, owned by the core and reached by a UI only through
`tern-api`. It scans, recognises, matches, fetches and stores; a UI asks for rows, titles
and pictures and is told when they change. Nothing of it is in a UI.

### 2. Sources

- **TMDB** for everything about a title: finding it from a name and year, its details,
  certification, cast and crew, posters, backdrops, **logos**, and for TV its seasons and
  episodes with stills and the next episode. One request per film; one per show and one per
  season.
- **MDBList** for ratings only (IMDb, TMDB, Trakt, Rotten Tomatoes, Metacritic, Letterboxd
  and its own score), looked up by id in batches of up to 200. It has no logos, episodes or
  cast.
- **Not fanart.tv** for now: TMDB has logos; it would be a third key.
- **Local files first:** an `.nfo` beside a file (read, never written) and an id in a name
  (`[tmdbid-680]`, `{tmdb-680}`, `[tmdb=680]`) are trusted before any guess from the name.

### 3. Keys, and what leaves the box

- Both keys are **the user's own**, never in the repository. MDBList's terms require it; for
  TMDB it is the safe reading. They are set at build time in the gitignored options
  (`TERN_TMDB_KEY`, `TERN_MDBLIST_KEY`) for the user's own image, and later also from
  Settings on the box.
- With no TMDB key the library still works from names alone: titles, years, episodes,
  resume points, but no artwork or details (and no Explore). With no MDBList key there are no
  ratings, and Explore's "Top rated" lists are in TMDB's order of votes.
- **What is sent out:** the title and year (or show name) parsed from a file's name, to
  TMDB, and ids to MDBList. Never a path, a file's full name, or anything about the share.
- **The services' terms are kept:** cached TMDB data and pictures are refreshed within 6
  months; ratings are kept 7 days and asked again no sooner than 48 hours; the notices
  ("uses TMDB … not endorsed", TMDB's logo, "Data via MDBList") are shown in About and
  where ratings appear. Use stays non-commercial.

### 4. Recognising files

Rules, not patterns a user edits: the folder layout first (`Show/Season 1/…`), then
`SxxEyy`, `1x02`, dates, multi-episode names, specials; for films `Title (Year)` and
`Title.Year.…`, cutting at the last year in the name; editions and parts kept as
attributes. Absolute episode numbering is a per-show choice, never a guess. A file that
can't be recognised stays in the library under its own name, playable, and can be matched
by hand later. Which place is films and which is TV comes from the place's content, with a
per-place setting to say so outright.

### 5. What is kept, and where

Everything on the box, nothing on a share:

- **A SQLite database** beside the settings store: files (place, path, size, modified
  time), what each was recognised and matched as, titles, seasons, episodes, people,
  ratings, and **the user's state**: resume point, watched mark, last played, per file.
  State is keyed so that it survives a rescan and a file moving within a place.
- **Pictures as files** in a cache folder on the box, fetched at the sizes a UI needs
  (poster w342, logo w500, still w300, a backdrop's preview in the chooser w780) and
  backdrops at the size set in Settings (`library.backdrop_size`): 720p (`w1280`, a size
  TMDB documents), 1080p (`w1920`, the default), 4K (`w3840_and_h2160_bestv2`) or the file as
  uploaded (`original`, 1280 to 3840 wide). The 1080p and 4K sizes are ones TMDB's image
  server answers but doesn't document (docs/logs/2026-12-17-ratings-discover-research.md,
  A2): where it refuses one (`400`), that backdrop is fetched at `original` instead. A new
  size fetches every backdrop again in the background, a backdrop the user picked kept. For
  500 films, 100 shows and 5,000 episodes the cache needs roughly 400 to 600 MB with 1080p
  backdrops (one measured 1080p backdrop: about 0.4 MB) and 1.5 GB or more with 4K or
  originals (one 4K backdrop: about 1.8 MB). The cache has a size limit (2048 MB by default,
  a setting) and drops the least recently used.
- The core writes a resume point at pause, stop, and every so often during playback.

### 6. The plumbing: nothing new in the image but SQLite's listing

The core has used no third-party Rust crates so far, and can keep to that:

- **HTTPS** through FFmpeg, which the core already links: its `https` protocol checks
  certificates against the image's bundle. No libcurl (it is not in the image).
- **Pictures** decoded by FFmpeg too (JPEG, PNG, WebP), scaled by swscale; the format is
  read from the file's first bytes.
- **The database** through a small binding to the image's own SQLite (3.54; `tern-shell`
  lists it as a dependency). `unsafe` only in that binding module.
- **JSON** with a small reader of Tern's own in `tern-core` (the image has no C JSON
  library): the two services' answers are plain objects and arrays.

The alternative is to allow a few well-known crates (`serde_json`, `rusqlite`, a TLS
client). It would be less code of Tern's own and more code not Tern's in every image.
Proposed: no crates, as above.

### 7. The API a UI sees

In `tern-api`: rows by name (resume, continue, recently added, top of the last 12 months,
random picks for the hero), a title's page (details, cast, the files it has), a show's
seasons and episodes with the next one to play, the full library sorted by title, year,
date added, rating or runtime, search by text, and "play this title", which resolves to the
file and its resume point. Pictures are handed over decoded, at the size asked for, so a UI
uploads them and never opens a file. Events say when a row or a title changed. The fake
core carries a small library for a UI's tests.

Added 2026-12-18: a title's page has its credits (20 of the cast, each with a portrait
fetched at `w185` only when a UI asks; a film's directors and writers, the jobs Screenplay
and Writer; a show's creators), and `FileInfo` answers what FFmpeg reads of an item's file
(container, size, duration, video with Dolby Vision, HDR10, HDR10+, HLG or SDR, audio with
Atmos and DTS:X, subtitles), probed read-only on a thread of its own at nice 19, one at a
time, `TimedOut` past 20 s, kept per file, size and time. `Row::TopRated(Window)` is the
library's "Top rated" with Explore's time scale (7, 30, 365 days, all time), ranked by
`explore.top_rated_by` as Explore is; `TopOfYear` stays as it was (12 months, IMDb's).

### 8. When it works

- A scan at start, on "Update library", and on a timer (a setting; daily by default). It
  only lists folders and compares sizes and times; unchanged files cost nothing.
- Matching and fetching run on their own thread at low priority, paced well under the
  services' limits (MDBList's free tier is 1,000 requests a day: batches make a 600-title
  library four requests), and step back while a file plays.
- A scan that finds a file gone marks it missing; it is dropped after it stays gone, so a
  share that is briefly offline loses nothing.

### 9. Ratings and Explore (step 3, built 2026-12-17)

**Ratings** (MDBList, with its key):

- **Asked:** after TMDB's work in each round of the `library-tmdb` thread (also without a
  TMDB key, for titles matched before), the matched films' and shows' ratings by TMDB id,
  `POST /tmdb/movie` and `/tmdb/show` with `{"ids":[…]}`, at most 200 ids a request, titles
  never rated first. A batch refused (a 4xx other than 401 and 429) makes the thread ask title
  by title (`GET /tmdb/{movie|show}/{id}`, 20 a step) until the key changes. Each request at
  the round's pace (250 ms apart, waiting while a file plays).
- **Limits:** at most 250 requests a UTC day, counted in the store (MDBList's free tier is
  1,000); `X-RateLimit-Remaining` at 20 or under stops it until `X-RateLimit-Reset`; a `429`
  waits its `Retry-After` when it is under 10 minutes, else MDBList isn't asked until then; a
  `401` is the key refused (nothing more until it changes); a failure of MDBList ends its part
  of the round only, never TMDB's.
- **Kept:** schema step 9, `ratings` (kind, TMDB id, IMDb's score and votes, Rotten Tomatoes'
  critics' and audience's, when fetched); a title MDBList has nothing for is kept with no
  score. Asked again after 6 days, dropped after 7 (MDBList's terms); a title rated in the last
  48 hours is never asked again for an Explore list. Read with the items: a film's and a
  show's `Details::ratings`, an episode's its show's; on a scale of 100 (IMDb's 7.4 is 74).
- **Read tolerantly:** sources `imdb`, `tomatoes` (critics), and the audience's under any of
  `popcorn`, `tomatoesaudience`, `audience` (its name is not documented); numbers or strings;
  a missing source is none. The journal says once a round which source names the answers
  carried, never the key.
- **Told:** `RatingsChanged { kind }` and the kind's rows changed, once a batch.

**Explore** (films and TV, split in two and alike, 2026-12-17; TMDB's key needed, MDBList's
for the scores). Each list is of one kind (`ExploreList::{Popular, TopRated(w)}` films',
`{PopularShows, TopRatedShows(w)}` shows'; `kind()`, `popular(kind)`, `top_rated(kind, w)`);
a show's list asks TMDB's and MDBList's `tv`/`show` paths where a film's asks `movie`, and
its window is the shows' first air dates:

- **Popular:** TMDB's `/movie/popular` (`/tv/popular`), two pages, in its order; their
  ratings in one MDBList batch (`POST /tmdb/movie`, `/tmdb/show`).
- **Top rated in a window** (this week, month, year, all time), by the score
  `explore.top_rated_by` names (IMDb's by default): MDBList's `GET /catalog/movie`
  (`/catalog/show`) with the window's release dates, its sort for the score, descending, with
  `ratings_all`; entries with too few votes for the score left out (IMDb 500, critics 10,
  audience 100); each title's text and pictures from TMDB in the library's language
  (`/movie/{id}`, `/tv/{id}`, once: another list of the kind reuses it). Answered `202`
  (being built): asked again after its `Retry-After` (30 s at most) three times; then, or
  refused (`403`, its query limit, or any other), TMDB's `/discover/movie` for the window
  (`primary_release_date`) with a vote floor (20 a week, 50 a month, 200 a year and all time)
  and genres 99 and 10755 left out, or `/discover/tv` (`first_air_date`, the same floors, no
  genre left out, as TMDB's own top rated shows), their ratings in one batch, sorted on the
  box by the score (those without it last); the catalogue isn't asked again that UTC day.
  Without MDBList: TMDB's order.
- **Kept:** `explore_lists` (a list's key with its score, its kind (schema step 10; shows'
  keys under `shows/`), its language, when fetched) and `explore_items` (each title's TMDB id,
  title, year, overview, poster and backdrop as rows of the picture cache, fetched only when a
  UI asks, evicted as any, swept with the rows nothing names; never library titles; their
  ratings those of their kind). Popular is fetched again when asked after 4 hours, Top rated
  after a day; lists are dropped after 7 days. A title's details (one TMDB request; a show's
  with its seasons and, once ended, its last year) are kept in memory by kind and id, the
  last 32.
- **Answered:** a UI's `Explore` request at once from the store (the list, `refreshing` when
  it is fetched again, `Loading` the first time, or why not: no key, refused, unreachable);
  `ExploreChanged` when a fetch ends (a list that failed isn't asked again for 2 minutes);
  `in_library` links a film to the library's item with the same TMDB id, a show to the show's
  item (as `All` of shows gives it: its episodes open from it). `ExploreDetails { kind,
  tmdb_id }`. A change of `explore.top_rated_by` says every window of both kinds changed.

## Order of work

1. The store, the scanner and the recogniser, with resume points and watched marks: the
   library from names alone. Home's rows become real (resume, recently added by the
   files' times), still without artwork.
2. TMDB: matching, details, pictures; Home's posters and hero with logos.
3. MDBList: ratings, the ratings-provider setting, "top of the last 12 months".
4. TV: seasons and episodes, the resume / continue row, next episode.
5. The full library view with sorting, search, the detail page.

## Settled by the user, 2026-12-15

- **Keys** are entered in Settings, and an image may carry them from the build's options
  (`TERN_TMDB_KEY`, `TERN_MDBLIST_KEY`) as the starting values: the user's own image does.
  A key is never shown in full on screen or written to a log.
- **Crates:** Tern's own code by default; a crate where it gives a real advantage over
  writing it. For step 2 none is needed (FFmpeg does HTTPS and pictures, the binding does
  SQLite, the two services' JSON is small); the question is asked again per need.

## Open, for the user

- **Language** of titles and descriptions: English, or a setting?
- **Adult titles** from TMDB's search: left out (proposed).
- **How often** the timed scan runs: daily (proposed).
- **TMDB and a key inside an image:** its terms don't say; only asking TMDB settles it.
  It doesn't matter while every image is the user's own.

## Later

- A film's versions (several files of one film) and its TMDB collection shown in its films'
  place: [ADR-0018](0018-versions-and-collections.md).
