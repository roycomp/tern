# 0018: A film's versions and its collection

Status: accepted 2026-12-19 for the core (the user: "I also want support for multiple versions
of the same movie as well as grouped collections. For example two files which are the same
movie but one is the theatrical cut and one is the extended cut. For titles that have two
versions locally this should be a selector when play is pressed on that title. For titles with
only one version locally, no selector should show. The selector should smoothly morph out from
the play button. If a movie belongs to a collection, eg the loft trilogy, the collection should
show everywhere instead of the individual movies. When the collection is selected only then
should the individual titles show as a row on the bottom with their hero view above. Just like
the movies home view looks now really."). The UI's part (the selector, the collection's view)
is `ui-dev`'s, on the API below.

Extends [ADR-0013](0013-the-library.md) (the library).

## Decision

1. **Versions.** A film's files on the box that TMDB matched to the same film (and the same
   part: `cd1` and `cd2` stay two items, as before) are one film in every row and list. Each
   file is a **version**, with:
   - a **label** from its name: its edition (the recogniser's known editions, now also
     Director's Edition, Extended Director's Cut, Uncensored, Remaster(ed), Restored, IMAX
     Enhanced, Redux, Workprint, Despecialized, Open Matte, Rogue Cut, Assembly Cut,
     Producer's Cut, International Cut, Alternate Cut, Collector's Edition; case-insensitive;
     Plex's `{edition-…}` tags, a known edition by its usual name) followed by what its name
     says of its picture that the film's other versions' names don't (`2160p`, `1080p`, …,
     `DV`, `HDR10+`, `HDR`, `HLG`, `Remux`, `3D`); else the file's name without extension;
     the file's name too when two labels would be the same;
   - its own resume point and watched mark (kept per file, as before);
   - its **length** (`Version::runtime`), read by the file's probe (the one a UI's `FileInfo`
     uses: one file at a time, at nice 19) in the background after the TMDB thread's rounds,
     for every version of a film with two or more on the box (a film alone has TMDB's
     runtime), never while a file plays; kept with the file's size and time (a file
     changed is read again; schema step 17); the length a file played with is the fallback.
   **Order** (stable, as offered): the plain or theatrical version first, then by edition
   name; within an edition the higher resolution first; then by file name.
   **The version that stands for the film** (its item, state, "Resume" and what a `Play`
   plays) is the one played last, else the first in order. The film's details list its
   versions only when it has two or more; a UI offers a choice only then.
   A file not matched is its own film.
2. **Collections.** A film's TMDB collection (`belongs_to_collection`) is kept with it; the
   collection's own details (`/collection/{id}`: name, overview, parts; its images from
   `/collection/{id}/images`) are fetched once per collection shown, at the fetcher's pace,
   again after the titles' refresh age (150 days) or in another language. Schema step 16 fetches
   every matched film again for it.
   A collection with **two or more** of its films on the box is **shown** (Claude's choice,
   not the user's: the request says a collection shows everywhere instead of its films; a
   collection of one film on the box would put one film behind a collection's page; open
   below): in every row and
   list of films (Recently added, Top of the year, Top rated, the full list in every order, a
   search's library half) it replaces its films, once, **where the first of them would be** in
   that order (Recently added: its newest film's place; a Top row: its best film's; by year,
   date added, rating or runtime: its first film's in that order); in the list **by title at
   its own name**. Its genres are its films', its pictures its own (poster, backdrop, logo).
   A collection with one film on the box isn't shown: the film is (the same choice).
   The **films in progress** (Resume, and Continue of films) stay the films themselves, never
   their collection (what is being watched is one film), and a film is there only when its
   version played last is in progress.
   A `Play` of a collection's entry plays its film played last while that one isn't watched,
   else its first film not watched, else its first. Explore is TMDB-wide and unchanged.
3. **The API** (additive; `tern_api::library`'s comment, "Versions and collections"):
   `Details::versions: Vec<Version { item, label, edition, tags, runtime, state }>`,
   `Details::collection: Option<Box<Collection { tmdb_id, name, overview, films, parts,
   members }>>` (an entry: an `Item` with a `Title::Film` of the collection's name, so a UI
   that knows none shows it as a film), `Details::in_collection` (a film's entry),
   `Item::collection()`, `Item::versions()`. `Details` of an entry answers its films on the
   box in release order (`members`, each with its versions). No new request or event.

## Open, for the user

- **A collection with one film on the box:** shown as the collection (as the request reads:
  "the collection should show everywhere instead of the individual movies"), or as the film
  (Claude's choice, built: a collection is shown from two films on the box)? The threshold
  is a number in `store::films` (`shown`), `store::meta` (`collections_there!`) and the
  fake core (`fake/films.rs`).

- A plain version beside edition versions is labelled by its file name: say "Theatrical"
  instead?
- ~~A version's runtime is known once it was played: probe each version at scan time?~~
  Done 2026-12-19 (the main session's brief): the versions of films with two or more are
  read in the background (item 1); single films are not (TMDB's runtime; a read per file
  over a share would cost each film's opening on the server, for a length TMDB has).
- Collections' logos from `/collection/{id}/images` are read when TMDB gives them; whether it
  does for collections is to be seen on the box.
