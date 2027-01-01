// SPDX-License-Identifier: MIT
// Copyright (C) 2026-present Tern (https://github.com/roycomp/tern)

//! The library (docs/decisions/0013-the-library.md, step 1: the library from names alone):
//! films and episodes as the core recognised them from the files' names, with the user's
//! state, in rows and a full list per kind; a library item played by its id; the user's marks;
//! the scan and what it found, in counts.
//!
//! # Asking and being answered
//!
//! - A row ([`LibraryRequest::Row`]) or the full list ([`LibraryRequest::All`]) is asked under
//!   a [`QueryId`] the UI mints (a new one each time: a counter will do) and answered once,
//!   [`LibraryEvent::Row`] or [`LibraryEvent::All`] with that id: the items, or why there are
//!   none ([`LibraryError`]). The rows and sorts that need what later steps fetch answer
//!   [`LibraryError::NotYet`] with what they wait for.
//! - The core says when what it answered has changed: [`LibraryEvent::RowChanged`] (a row of a
//!   kind: ask it again), [`LibraryEvent::ListChanged`] (the full list of a kind) and
//!   [`LibraryEvent::Item`] (one item's state, as it is now: a UI may update it in place).
//! - [`LibraryRequest::Play`] plays an item: the core finds its file and opens it as a playback
//!   session under the UI's [`SessionId`], as a `PlaybackRequest::Open` would, at the item's
//!   resume point less [`RESUME_BACK`]; the session's events follow as for any `Open`
//!   (`crate::playback`'s comment), a seek to the resume point among them (its `Seeking` and
//!   `Seeked`, which no `SeekBy` asked). Just before the session's `Opening`, the core says
//!   which item plays ([`LibraryEvent::Playing`]): the item asked, or for a show's item the
//!   episode it chose (its next: the one in progress, else the first not watched, else the
//!   first). A UI never handles a library item's path. Refused, it is answered
//!   [`LibraryEvent::Refused`] (no session begins, no `Playing`): an item the core doesn't
//!   know or whose file is missing, or the playback refusal an `Open` would get
//!   ([`LibraryError::Playback`]). A playback request for the session may follow the `Play` at
//!   once, as after an `Open`. Rarely, for an item the core hasn't answered in this run (an id
//!   kept from elsewhere), the core looks the item up first: its `Opening` comes once found,
//!   and the playback requests for the session asked meanwhile are carried out after it, in
//!   order (refused `NotCurrent` if it doesn't open). A file opened meanwhile goes first: the
//!   `Play` is then refused `Playback(NotCurrent)`.
//! - [`LibraryRequest::SetWatched`] and [`LibraryRequest::ClearResume`] are answered with the
//!   item as it is then ([`LibraryEvent::Item`]), and the rows they change are said to have
//!   changed; or refused.
//! - [`LibraryRequest::Remove`] is answered with the rows and the full list of the item's
//!   kind said to have changed ([`LibraryEvent::RowChanged`], [`LibraryEvent::ListChanged`]);
//!   or refused.
//! - **What is asked for a whole show takes the show's item**, never the one a row stood for
//!   it with: [`Row::RecentlyAdded`] and [`Row::Continue`] give a show as one of its episodes,
//!   and a mark or a removal of that item is that episode's alone. The show's item comes with
//!   its seasons ([`ShowEpisodes::item`], the answer to [`LibraryRequest::Episodes`]; it is
//!   the one [`LibraryRequest::All`] of [`Kind::Shows`] gives), so a view of a show has it
//!   whatever item it was opened from: its [`LibraryRequest::SetWatched`],
//!   [`LibraryRequest::ClearResume`], [`LibraryRequest::Remove`], [`LibraryRequest::Artwork`]
//!   and [`LibraryRequest::SetArtwork`] are asked of it.
//! - A show's marks (its item's `SetWatched` and `ClearResume`) are one transaction over every
//!   episode of it on the box, its specials and those known by their date only among them (all
//!   of them or none: a refusal leaves the show as it was), answered by each episode as it is
//!   then ([`LibraryEvent::Item`]), the show's item ([`LibraryEvent::ItemChanged`]), its resume
//!   row and [`LibraryEvent::EpisodesChanged`].
//! - A season's marks and removal, [`LibraryRequest::SetSeasonWatched`] and
//!   [`LibraryRequest::RemoveSeason`], are each one transaction over the season's episodes on
//!   the box (all of them or none: a refusal leaves the season as it was). They are answered
//!   as their item requests are for a show's item ([`LibraryRequest::SetWatched`]: each
//!   episode as it is then, the show's item changed, its resume row and its episodes;
//!   [`LibraryRequest::Remove`]: the rows and the full list of shows), a removal too with
//!   [`LibraryEvent::EpisodesChanged`] for the show (a view that asked its
//!   [`LibraryRequest::Episodes`] asks again); or refused, [`LibraryError::NoSuchItem`] for a
//!   show the core doesn't know or a season with no episode on the box.
//! - [`LibraryRequest::Scan`] scans every place now (the Power menu's "Update library"): the
//!   scan's counts come as [`LibraryEvent::Scanning`] while it runs (merged while they wait:
//!   only the latest matters) and [`LibraryEvent::Scanned`] once it has been through every
//!   place; a `Scan` while one runs is that scan. The core also scans on its own: at start,
//!   once a day, and a place that was offline again after a while. Each scan's changes are
//!   said as rows and lists changed.
//! - [`LibraryRequest::Places`] lists the places the library scans, with what each holds;
//!   [`LibraryRequest::SetPlace`] says outright what a place holds (its files are recognised
//!   again at the next scan, which the core starts at once).
//!
//! # Details and pictures (step 2: TMDB)
//!
//! With a TMDB key (the setting `library.tmdb_key`), the core matches what it recognised to
//! TMDB's titles, after each scan and whenever the key or the language changes: a film by an
//! id in its name, else by its title and year; a show by its name. It never guesses: a title
//! with no clear answer stays [`MatchState::Unmatched`] (tried again weekly). Only the title
//! and year (or the show's name) parsed from a name leave the box, never a path or a file's
//! name. A match brings the item's [`Details`] (for an episode, the episode's own and its
//! show's) and its [`Artwork`]: [`PictureId`]s, each fetched once into the box's picture
//! cache. A match or a new detail is said by [`LibraryEvent::ItemChanged`] (and the rows and
//! lists it is in, as changed). Matching and fetching step back while a file plays. The whole
//! library is matched without a UI asking, the posters as it goes and the other pictures
//! after; where it stands comes as [`LibraryEvent::Matching`] (counts, and whether it runs,
//! is done, has no key or waits for the network), for a UI's "Matching 120 of 140".
//!
//! - **Pictures:** [`LibraryRequest::Picture`] asks for one decoded, at most `max_width` by
//!   `max_height` (its aspect kept, never enlarged), answered once by [`LibraryEvent::Picture`]:
//!   an [`Image`] (RGBA, 8 bits a channel, **premultiplied alpha**, rows packed), or
//!   [`LibraryError::NotYet`]`(`[`NotYet::Picture`]`)` while it is being fetched (a
//!   [`LibraryEvent::PictureReady`] follows when it is there: ask again), or
//!   [`LibraryError::NoPicture`] when there is none to be had (unknown, failed, not a
//!   picture). Decoding runs on a thread of its own; a UI uploads what it gets and never
//!   opens a file.
//! - **Shows grouped:** [`LibraryRequest::All`] of [`Kind::Shows`] answers one item per show
//!   ([`Title::Show`], with its episode count; its [`Item::show`] the show), then the files of
//!   that shelf not recognised as episodes. [`LibraryRequest::Episodes`] answers a show's
//!   own item with its seasons and their episodes in order ([`LibraryEvent::Episodes`],
//!   [`ShowEpisodes`]). A show's item plays its next episode (the one in progress, else the
//!   first not watched, else the first); marks on it apply to every episode of it on the box.
//! - **A title's page:** [`LibraryRequest::Details`] answers one item as it is now, with all
//!   its details ([`LibraryEvent::Details`]): for a film its directors and writers, for a
//!   show its creators, and the top-billed cast (at most [`MAX_CAST`]) with each one's part
//!   and picture ([`CastMember::profile`], fetched only when a UI asks for it).
//! - **The notice** TMDB's terms require, for a UI's About: [`TMDB_NOTICE`] (with TMDB's logo,
//!   less prominent than the UI's own marks).
//! - **Resetting the artwork:** [`LibraryRequest::ResetArtwork`] undoes every choice of a
//!   poster or a backdrop the user made ([`LibraryRequest::SetArtwork`]), empties the box's
//!   picture cache (its files and what it knew of them; nothing outside the cache is
//!   touched, never a file on a share) and fetches every matched title's details again at
//!   the library's usual pace, which chooses its artwork as for a title matched anew. It is
//!   answered [`LibraryEvent::ArtworkReset`] once done, then every row and full list of each
//!   kind is said changed ([`LibraryEvent::RowChanged`], [`LibraryEvent::ListChanged`]) and
//!   every Explore list ([`LibraryEvent::ExploreChanged`] for each of
//!   [`ExploreList::ALL`]): until a title is fetched again its items have no artwork, then
//!   [`LibraryEvent::ItemChanged`] brings it, and each picture is fetched again as it is
//!   asked for. Every [`PictureId`] known before is gone ([`LibraryError::NoPicture`]).
//!   Refused [`LibraryError::Busy`] while one is under way, [`LibraryError::Unreachable`]
//!   when TMDB can't be asked at all (a build without HTTPS, or no store). A reset cut short
//!   (the box going off) leaves a working library: what it did is whole or not done, and the
//!   cache's files left are removed at the next start.
//! - **Checking and repairing the database** (the user, 2026-12-30, after the box's card
//!   damaged it): [`LibraryRequest::CheckStore`] reads the whole of the library's database and
//!   changes nothing; it is answered [`LibraryEvent::StoreChecked`], also when the database
//!   can't be opened at all. [`LibraryRequest::RepairStore`] is answered
//!   [`LibraryEvent::StoreRepairing`], and the program then restarts itself: before anything
//!   opens the database, all that still reads is put in a new one, which takes the damaged
//!   one's place once it was checked; the damaged one is kept beside it. The program started
//!   then says once how it went, [`LibraryEvent::StoreRepaired`]. What TMDB and the others
//!   gave and was lost is fetched again; the user's marks and resume points are kept as far
//!   as they read. Refused [`LibraryError::Busy`] while a file is open or one is under way.
//!
//! # Ratings (step 3: MDBList)
//!
//! With an MDBList key (the setting `library.mdblist_key`), the core asks MDBList for the
//! ratings of every matched film and show, by their TMDB ids only, in batches, after TMDB's
//! work in each round, and again once they are 6 days old (MDBList's terms let them be kept 7
//! days: older ones are dropped, never shown). They come in a title's [`Details::ratings`]:
//! a film's in its `details`, a show's in its item's `details`, an episode's in its
//! `show_details` ([`Item::ratings`] picks the right one). Each [`Score`] is on a scale of
//! 100 (IMDb's 7.4 is 74, Rotten Tomatoes' 93 % is 93) with its votes when MDBList gives
//! them; a source MDBList has nothing from is none. When ratings come,
//! [`LibraryEvent::RatingsChanged`] says so for the kind, with its rows said changed: a UI
//! asks again what it shows of the kind (its rows, a full list, a title's details). The
//! notice MDBList asks for: [`MDBLIST_NOTICE`]. The library's titles are ranked by one score,
//! [`Ratings::audience`] (IMDb's users'): [`Row::TopOfYear`] and [`Sort::Rating`], which
//! answer [`NotYet::Ratings`] only while no ratings of the kind have been fetched;
//! [`Row::TopRated`] by the score `explore.top_rated_by` names, as Explore's "Top rated".
//!
//! # Explore (films and shows)
//!
//! Lists of films and of shows beyond the library, for a UI's Explore page ([`ExploreList`],
//! its kind [`ExploreList::kind`]): for each kind, the popular ([`ExploreList::Popular`],
//! [`ExploreList::PopularShows`]: by TMDB's popularity, the most popular first) and the top
//! rated in a window ([`ExploreList::TopRated`], [`ExploreList::TopRatedShows`]: released, or
//! for a show first aired, this week, month, year, or of all time), ordered by the score the
//! setting `explore.top_rated_by` names (IMDb's by default; [`Explore::by`]). The two kinds
//! behave the same.
//!
//! **Only what can be had now** in a country: every list holds only titles TMDB knows to be
//! on a streaming service there (with a subscription, free, or with ads) or to rent or buy as
//! a download, or, for films, released there on disc or as a download in the last 18 months
//! (TMDB's data; its streaming and rental offers come from JustWatch). The country is the
//! setting `explore.region`, or, automatic, the country of `library.language` (`ja-JP`: JP),
//! else the country of the box's time zone, else the US. With `explore.english_only` (on by
//! default) the lists hold only titles first made in English. A change of either says every
//! list changed ([`LibraryEvent::ExploreChanged`] for each of [`ExploreList::ALL`]). Each [`ExploreItem`] carries its kind, TMDB id, title, year, overview, poster and
//! backdrop (pictures asked for as any other, [`LibraryRequest::Picture`]; kept in the box's
//! picture cache as any picture, never as a library title), its ratings, its place in the
//! list, and [`ExploreItem::in_library`]: the library's title with the same TMDB id, when
//! there is one (a UI treats it as that item: a film's item plays and opens its details; a
//! show's item is the show as `All` of [`Kind::Shows`] gives it, which opens its episodes).
//!
//! - [`LibraryRequest::Explore`] is always answered at once, [`LibraryEvent::Explore`]: the
//!   list as kept on the box ([`Explore::refreshing`] when it is being fetched again), or
//!   [`ExploreError::Loading`] while it is fetched the first time, or why it can't be had
//!   (no TMDB key, the key refused, the services unreachable). A list kept longer than
//!   [`EXPLORE_POPULAR_FOR`] (Popular) or [`EXPLORE_TOP_FOR`] (Top rated) is fetched again
//!   when asked. When a fetch ends, [`LibraryEvent::ExploreChanged`] says so (ask again), or
//!   why it failed (what was kept stays).
//! - [`LibraryRequest::ExploreDetails`] answers one title's details by its kind and TMDB id
//!   (a film's runtime, genres, cast; a show's seasons, years, genres, cast and creators: as
//!   for a library title, with its ratings), asked of TMDB the first time,
//!   [`LibraryEvent::ExploreDetails`]. For a title in the library, a UI asks
//!   [`LibraryRequest::Details`] of its item instead.
//! - A change of `explore.top_rated_by` is said by [`LibraryEvent::ExploreChanged`] for each
//!   window of [`ExploreList::TopRated`] and of [`ExploreList::TopRatedShows`].
//!
//! Only TMDB ids leave the box for MDBList; for TMDB, the list asked, a date window, the
//! language, the country, the English switch and the adult switch.
//!
//! # Search
//!
//! [`LibraryRequest::Search`] looks for films and shows by what the user typed
//! ([`SearchQuery`]), in the library and on TMDB (no people, no episodes). Each answer,
//! [`LibraryEvent::Search`] with the request's id, is the whole list to show
//! ([`SearchResults`]): the library's titles first ([`SearchEntry::Local`], the item as `All`
//! gives it: a film's first file, a show's item), then TMDB's ([`SearchEntry::Remote`]: those
//! first made in English first, each part in TMDB's order; none left out), and where TMDB's
//! half stands ([`TmdbSearch`]).
//!
//! - **The library's half** is answered at once: titles whose every word the query's words
//!   begin (a word of the title for each word typed, without regard to case or accents), a
//!   title the query is the whole of or the start of first; then the titles that hold the
//!   words elsewhere in a word, last. Among equals, the latest year first, then by title. A
//!   title's name on TMDB in its own language counts as its title too. At most
//!   [`SEARCH_LOCAL`]. An empty query (or only spaces) answers an empty list.
//! - **TMDB's half** is asked [`SEARCH_WAIT`] after the last `Search` (typing on doesn't ask),
//!   for a query of [`SEARCH_TMDB_FROM`] characters or more, one request at a time, in the
//!   library's language and with its adult switch. The answer at once says
//!   [`TmdbSearch::Pending`] and another follows with the same id once TMDB answers: the
//!   whole list again, [`TmdbSearch::Done`] (or [`TmdbSearch::Unavailable`], and the
//!   library's titles alone). A query asked lately in this run (the last [`SEARCH_KEPT`]) is
//!   answered whole at once. At most [`SEARCH_REMOTE`] of TMDB's titles. **A title of TMDB's
//!   the library has (by its TMDB id) is the library's entry, never both**: it plays from the
//!   box. One the library's half didn't list comes after the library's titles.
//! - **A newer `Search` supersedes every earlier one** (a UI has one search field): the core
//!   answers only the latest further, and a UI shows only the answers to the last id it sent.
//! - A remote entry's details are [`LibraryRequest::ExploreDetails`] by its kind and TMDB id
//!   (its own screen, "not in your library"); a local entry's are its item's, as anywhere.
//!   Pictures are asked for as any other ([`LibraryRequest::Picture`]).
//!
//! What the user types is theirs: it is sent to TMDB (that is the search), and nowhere else;
//! the core never writes it down, never keeps it past the run's memory of the last queries,
//! and never puts it in its journal ([`SearchQuery`]'s `Debug` gives its length only).
//!
//! # Requests to Radarr and Sonarr
//!
//! (docs/decisions/0015-requests-to-radarr-and-sonarr.md) A film or a show not in the library
//! (an Explore entry's, a search's remote entry's) can be asked of the user's own Radarr
//! (films) or Sonarr (shows), as the settings name them (`crate::settings`' comment,
//! "Requests"): [`LibraryRequest::RequestTitle`] by its kind and TMDB id, answered once by
//! [`LibraryEvent::TitleRequested`]: [`RequestOutcome::Added`] (added, monitored, and
//! searched for when the setting says so) or [`RequestOutcome::AlreadyThere`] (the instance
//! has it already), or why not ([`RequestError`]). Radarr is told the film's TMDB id; Sonarr
//! the show's TVDB id, which the core asks TMDB for. Nothing else leaves the box: no title, no
//! path. The library doesn't change: a title asked for shows up in it once the instance has
//! fetched it and a scan finds its files.
//!
//! **A show's seasons:** [`LibraryRequest::RequestSeasons`] asks Sonarr for some seasons of a
//! show ([`SeasonPick`]), answered by [`LibraryEvent::TitleRequested`] as a `RequestTitle` is.
//! A show Sonarr doesn't have is added with only those seasons monitored (specials only when
//! picked; [`SeasonPick::All`] as a `RequestTitle`: every season but the specials, and the
//! seasons to come) and searched for when `sonarr.search_on_add` says so. A show it has gets
//! those seasons monitored (the show too, if it wasn't), nothing else changed, and a search
//! for each (one for the whole show for `All`), when the setting says so:
//! [`RequestOutcome::Added`] when anything was changed or searched for,
//! [`RequestOutcome::AlreadyThere`] when every season was monitored already and no search
//! was asked. Nothing is ever unmonitored or deleted. Seasons are numbered as Sonarr numbers
//! them (TVDB's; TMDB's are the same for most shows); [`RequestError::NoMatch`] when Sonarr
//! has none of those picked.
//!
//! The requests run on a thread of their own, one at a time (each a few calls to the
//! instance, each within 10 s): a `RequestTitle` or `RequestSeasons` while another waits or
//! runs is answered [`RequestError::Busy`].
//!
//! [`LibraryRequest::ArrStatus`] asks each instance whether it answers with its URL and key
//! (a cheap call), for a settings page to show beside them: [`LibraryEvent::ArrStatus`], an
//! [`ArrState`] for each, and the state of Tern's notification entry there ([`HookState`]).
//! It waits behind a `RequestTitle` under way.
//!
//! **A title's state there** is the instance's own, asked each time, never Tern's memory:
//! [`LibraryRequest::ArrTitleState`] by its kind and TMDB id, answered once by
//! [`LibraryEvent::ArrTitleState`] with a [`TitleState`] (not there, unmonitored, wanted,
//! downloading with its progress, downloaded) and, for a show, its seasons ([`ArrSeason`]:
//! Sonarr's, else TMDB's while Sonarr hasn't the show; a season not [`ArrSeason::complete`]
//! is one a UI offers to request), or why it can't be told ([`RequestError`]:
//! `NotConfigured`, `Unreachable`, `KeyRefused`; `Busy` while another state is asked or
//! answered: ask again once that one is answered). One or two GETs (a show's TVDB id asked of
//! TMDB first, and its seasons when Sonarr hasn't it), each within 10 s; a `RequestTitle`
//! goes before a state that waits.
//! [`LibraryEvent::ArrTitleGone`] and [`LibraryEvent::ArrTitleChanged`] say a title's state
//! there has changed (taken out of the instance; a file imported or deleted, or the title
//! added), from what the instance told or the core's hourly look at its titles: a UI showing
//! it asks again.
//!
//! **The settings' choices:** [`LibraryRequest::ArrChoices`] asks an instance for its quality
//! profiles and root folders ([`InstanceChoices`]), answered once by
//! [`LibraryEvent::ArrChoices`], for the editors of `radarr.quality_profile`,
//! `radarr.root_folder` and Sonarr's alike: asked when the user opens one. The settings keep
//! a name or a path (`crate::settings`' comment, "Requests"), which a UI sets from the choice.
//!
//! Nothing but GETs goes to an instance for these (the states and the choices).
//!
//! # Radarr and Sonarr telling Tern
//!
//! (docs/decisions/0016-radarr-and-sonarr-tell-tern.md) The core reads each instance's
//! history and titles on its own (read-only) and changes the library as they say. An
//! instance can also tell the box at once, through a "Webhook" connection Tern adds to it,
//! **only when the user confirms**: a UI shows [`LibraryRequest::ArrHookPreview`]'s answer
//! ([`HookPreview`]: the entry's name, the URL, the events, the instance and its version)
//! and asks [`LibraryRequest::ArrHookInstall`] on the user's "Add" (it updates Tern's entry
//! when there is one); [`LibraryRequest::ArrHookRemove`] removes Tern's own entry. Each is
//! answered once ([`LibraryEvent::ArrHookPreview`], [`LibraryEvent::ArrHookDone`]): done, or
//! the check that stopped it ([`HookFailure`]); nothing is written to the instance unless
//! every check passed. No other request writes anything to an instance.
//!
//! # Arrivals
//!
//! The core keeps on the box the titles asked for through Tern ([`LibraryRequest::RequestTitle`]
//! answered `Added` or `AlreadyThere`: kind, TMDB id, when), each for [`REQUESTED_FOR`]. When
//! an instance's import (told by its notification entry or read from its history; not an
//! upgrade of a file the library had) makes the library add a file's row, and the file's
//! title is matched (at once for a title the library has, else once TMDB answers; past a few
//! minutes without a match, under the name its file gives), the core says so once:
//! [`LibraryEvent::Arrived`] with the title's kind, TMDB id, title and year, the first
//! episode, how many files came together (a season's episodes imported in one burst are one
//! arrival) and whether the title was asked for through Tern. Rows and lists are said changed
//! as for any change. Nothing an ordinary scan finds is an arrival.
//!
//! # A file's information
//!
//! [`LibraryRequest::FileInfo`] reads what a film's or an episode's file is ([`FileInfo`]):
//! its name, container, size and length; the video's codec, profile, size, frame rate, bit
//! depth and dynamic range (SDR, HDR10, HLG; Dolby Vision with its profile, level and base
//! layer; HDR10+ when the first frames carry its metadata); each audio track's codec (TrueHD
//! and E-AC-3 with Atmos, DTS-HD MA, DTS:X), channels, language, title and flags; each
//! subtitle track's format, language and flags. The file is opened read-only through FFmpeg
//! on a thread of its own at the lowest priority, one file at a time, so a file playing is
//! never disturbed; answered once by [`LibraryEvent::FileInfo`]: within [`PROBE_WITHIN`], or
//! [`ProbeError::TimedOut`]. The answer is kept for the run per file while its size and time
//! stay as the library has them, so asking again is answered at once. Refused
//! [`LibraryError::NoSuchItem`] for an item that isn't one file (a show's), [`LibraryError::Missing`]
//! for a file missing, [`LibraryError::Busy`] while too many wait.
//!
//! # Versions and collections
//!
//! (docs/decisions/0018-versions-and-collections.md) **A film's versions:** its files on the
//! box that TMDB matched to the same film (and the same part: `cd1` and `cd2` stay two items)
//! are one film in every row and list: one item, the file of its **version played last**
//! (else the first in order), whose state is the film's (in progress, watched) and which a
//! `Play` of the item plays. With two or more, its [`Details::versions`] ([`Item::versions`])
//! lists them all, in the order to offer them (the plain or theatrical version first, then
//! by edition, the higher resolution first), each with its own item, label, edition, tags,
//! resume point and watched mark (kept per file: a `SetWatched` or `ClearResume` of a
//! version's item is that file's alone); one version alone lists none, so there is nothing
//! to choose. A file TMDB hasn't matched is its own film. [`LibraryRequest::Details`] of any
//! version's item answers it with the versions, and so do [`LibraryEvent::Item`] and
//! [`LibraryEvent::ItemChanged`] of a version: a UI showing the film by another version's item
//! (its versions name both) takes the film as it is then, and the rows are said changed when
//! another version comes to stand for the film (one played).
//!
//! **Collections:** a film's TMDB collection with two or more of its films on the box is
//! shown as one **entry** in place of its films, once, in every row and list of films
//! ([`Row::RecentlyAdded`], [`Row::TopOfYear`], [`Row::TopRated`], [`LibraryRequest::All`] of
//! films, a search's library half), where the first of its films would be in that order (its
//! newest's in Recently added, its best's in a Top row; in the list by title at its own name).
//! The entry is an [`Item`] whose [`Item::collection`] is set ([`Details::collection`]: its
//! TMDB id, name, overview, how many films it has on the box and in all); its title a
//! [`Title::Film`] with the collection's name (so a UI that knows no collections shows it as a
//! film), its artwork the collection's poster, backdrop and logo, its genres its films',
//! no state of its own. [`LibraryRequest::Details`] of the entry answers it with its films on
//! the box in release order ([`Collection::members`], each as a row gives a film, with its
//! versions). A `Play` of the entry plays its film played last while that one isn't watched,
//! else its first film not watched, else its first; its marks, removal, artwork and file's
//! information are refused [`LibraryError::NoSuchItem`] (they are its films'). A film of a
//! shown collection names the entry ([`Details::in_collection`]). The films in progress
//! ([`Row::Resume`], and [`Row::Continue`] of films) are the films themselves, never their
//! collection. A collection with one film on the box isn't shown: the film is. Explore and
//! its [`ExploreItem::in_library`] (a film's own item) are as before.
//!
//! # Up next
//!
//! (docs/decisions/0022-up-next-and-skip-intro.md) For an episode played through the library,
//! the core says once, after its session's [`crate::playback::PlaybackEvent::Media`] and
//! usually before it plays, where its title sequence and its end credits are and which episode
//! follows ([`LibraryEvent::Marks`]). What to do with them is the UI's: a button to skip the
//! intro while the position is in [`Marks::intro`] (a `SeekBy` to its end); from
//! [`Marks::credits`] on, the next episode offered (a [`LibraryRequest::Play`] of
//! [`Marks::next`] under a new session, which ends this one [`End::Replaced`]), and the same
//! `Play` once the session has ended [`End::Finished`], unless the person put the offer away.
//! The settings `player.up_next` and `player.skip_intro` are the core's to apply: off, `next`
//! or `intro` is none. A film, and a file not played through the library, get no `Marks`.
//!
//! # What the core records
//!
//! For every file played (through the library or the browser), the core keeps where it
//! stopped: at a pause, at a stop (the UI's, the TV's policies'), every [`SAVE_EVERY`] of
//! playback, and at the end. A file is watched once played past [`WATCHED_SHARE`] of it (or,
//! for a file longer than [`WATCHED_LAST_ABOVE`], into its last [`WATCHED_LAST`], whichever
//! comes first; an episode also once its end credits start, [`Marks::credits`]), or to its
//! end; a watched file has no resume point. A position in the first
//! [`NO_RESUME_BEFORE`] leaves none either, nor does any position in a file shorter than
//! [`RESUME_FROM_LENGTH`] ([`Recording::of`]); but only a stop the user asked of the file (a
//! `Stop`, another file opened) takes a resume point away so: the records while it plays and
//! the ends it didn't ask (a failure, the TV's policies, the display mode gone) keep the one it
//! had ([`Recording::at`]). A new resume point of a watched file (played again, stopped part of
//! the way) takes its watched mark away: it is being watched again.

use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use crate::playback::{End, Refusal, SessionId};

/// The fake library, for a UI's tests: behind the `fake` feature (`crate::fake`).
#[cfg(any(test, feature = "fake"))]
pub mod fake;
mod info;

pub use info::{AudioInfo, DolbyVisionInfo, FileInfo, SubtitleInfo, VideoInfo};

/// A row's or a list's request id, minted by the UI; the answer carries it back.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct QueryId(pub u64);

/// A library item: one file. Stable while the core runs and across its restarts: the same
/// file keeps its id through rescans, and through a move or rename within its place.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct ItemId(pub u64);

/// A place the library scans (a share, the SD card's videos, a USB drive).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct PlaceId(pub u64);

/// Which shelf: films, or TV (episodes). A file not recognised goes where its place says.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Kind {
    Films,
    Shows,
}

/// The rows, by name.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Row {
    /// Files started and not finished, the last played first.
    Resume,
    /// The files added last; for TV one item per show (its newest file: an episode's item, not
    /// the show's, which its [`ShowEpisodes::item`] is), the show with the newest first.
    RecentlyAdded,
    /// The best rated of the last 12 months, from the library: its matched films (for TV, its
    /// shows, one [`Title::Show`] item each, as [`LibraryRequest::All`] gives them) released
    /// (a show first aired) from the same day a year before to today (UTC), by
    /// [`Details::date`] (one with a year only: when it is this year's); ranked by
    /// [`Ratings::audience`], the best first, more votes first among equals, then by title;
    /// those without that score left out; at most [`MAX_TOP_OF_YEAR`] (a film once, whatever
    /// its files). [`NotYet::Ratings`] while no ratings of the kind have been fetched (no
    /// MDBList key); once some have, possibly empty.
    TopOfYear,
    /// TV: one item per show played, the show played last first: its episode in progress,
    /// or the next not yet watched after the one watched last; when none is left on the box
    /// and the season's next is to come (or came out less than [`AWAITED_LATE`] ago), the
    /// episode watched last, its show's details saying which is waited for
    /// ([`Details::awaited`]): nothing of it to play. Films: those in progress (as
    /// [`Row::Resume`]).
    Continue,
    /// The library's best rated released (a show first aired) in the window, as Explore's
    /// "Top rated" ([`ExploreList::TopRated`]) but of the library: [`Row::TopOfYear`]'s
    /// rules (its matched films, one item each; for TV its shows; [`MAX_TOP_OF_YEAR`] at
    /// most; [`NotYet::Ratings`] while no ratings of the kind have been fetched), its span
    /// the window's ([`Window::days`] up to today, UTC, by [`Details::date`]; a title with a
    /// year only: in [`Window::Year`] when it is this year's, in no shorter window; no
    /// limit for [`Window::AllTime`]), ranked by the score `explore.top_rated_by` names
    /// ([`Ratings::get`]), the best first, more votes first among equals, then by title;
    /// those without that score left out. A change of the setting says these rows changed
    /// ([`LibraryEvent::RowChanged`] naming each window).
    TopRated(Window),
}

impl Row {
    /// Every row, each "Top rated" window once.
    pub const ALL: [Row; 8] = [
        Row::Resume,
        Row::RecentlyAdded,
        Row::TopOfYear,
        Row::Continue,
        Row::TopRated(Window::Week),
        Row::TopRated(Window::Month),
        Row::TopRated(Window::Year),
        Row::TopRated(Window::AllTime),
    ];
}

/// The full list's order.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Sort {
    /// By title (without regard to case; a show's episodes in order), then year.
    Title,
    /// The newest first; those without a year last.
    Year,
    /// The files added last first.
    DateAdded,
    /// The best rated first by [`Ratings::audience`] (an episode by its show's), more votes
    /// first among equals, then by title; those without that score last, by title.
    /// [`NotYet::Ratings`] while no ratings of the kind have been fetched (no MDBList key).
    Rating,
    /// [`NotYet::Details`] until the titles' details come.
    Runtime,
}

/// What an item is.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum ItemKind {
    Film,
    Episode,
    /// A show, its episodes together ([`LibraryRequest::All`] of [`Kind::Shows`]).
    Show,
    /// Not recognised: shown under its file's name.
    Unknown,
}

/// A show on the box: its episodes as one ([`Title::Show`], [`LibraryRequest::Episodes`]).
/// Stable as an [`ItemId`] is.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct ShowId(pub u64);

/// A day (an episode's air date, as its file names it).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct Date {
    pub year: u16,
    pub month: u8,
    pub day: u8,
}

/// What an item is called, in parts, for a UI to word.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum Title {
    /// A film: its title, and the edition and part a file may be ("Director's Cut", part 2).
    Film {
        title: String,
        edition: Option<String>,
        part: Option<u8>,
    },
    /// An episode: its show, its season and number(s) when the name says (several for a
    /// multi-episode file; none for a dated one), the title its name hints at, its air date
    /// for a dated episode.
    Episode {
        show: String,
        season: Option<u16>,
        episodes: Vec<u16>,
        hint: Option<String>,
        aired: Option<Date>,
    },
    /// A show: its name, and how many of its episodes the box has, in how many seasons.
    Show {
        name: String,
        episodes: u32,
        seasons: u16,
    },
    /// Not recognised: the file's name without its extension.
    Unknown { name: String },
}

/// The user's state of an item.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct UserState {
    /// Where it resumes (where it stopped; playing starts [`RESUME_BACK`] before); none: from
    /// the start.
    pub resume: Option<Duration>,
    /// Its length, once it has been played (none before: a later step knows it from the
    /// title's details).
    pub duration: Option<Duration>,
    pub watched: bool,
}

/// A picture of the library (a poster, a backdrop, a logo, a still), asked for with
/// [`LibraryRequest::Picture`]. Stable while the core runs and across its restarts.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct PictureId(pub u64);

/// An item's pictures, each none when TMDB has none. An episode has its show's poster,
/// backdrop and logo, and its own still.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct Artwork {
    /// 2:3, about 342 pixels wide as fetched.
    pub poster: Option<PictureId>,
    /// 16:9, at the size the settings say (`library.backdrop_size`: 1280, 1920 or 3840
    /// wide, or TMDB's own file); asked for at the size it is shown.
    pub backdrop: Option<PictureId>,
    /// The title's name as a picture, with alpha; about 500 wide.
    pub logo: Option<PictureId>,
    /// An episode's frame, 16:9, about 300 wide.
    pub still: Option<PictureId>,
}

/// A title's pictures to choose from ([`LibraryEvent::Artwork`]), the best first; at most
/// 40 of each.
#[derive(Clone, Debug, Default, PartialEq, Eq, Hash)]
pub struct ArtworkChoices {
    pub posters: Vec<ArtworkChoice>,
    pub backdrops: Vec<ArtworkChoice>,
}

/// One picture to choose: `picture` is what [`LibraryRequest::SetArtwork`] takes (and what
/// the item's [`Artwork`] names once chosen); `preview` is the one to show of it small (a
/// backdrop's is about 780 wide; a poster's is the poster itself).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct ArtworkChoice {
    pub picture: PictureId,
    pub preview: PictureId,
}

/// Where an item is with TMDB.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum MatchState {
    /// Not tried yet: waiting its turn, or no TMDB key is set.
    Pending,
    /// Matched: its details and artwork are TMDB's.
    Matched,
    /// Tried, and no answer was clear enough (never a guess): tried again weekly.
    Unmatched,
    /// Not something TMDB is asked about (a file not recognised).
    NotAsked,
}

/// One of a title's people.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct CastMember {
    pub name: String,
    /// The part played, as TMDB words it; none when it doesn't say.
    pub character: Option<String>,
    /// Their picture (a portrait, 2:3, about 185 wide as fetched), when TMDB has one: asked
    /// for as any other ([`LibraryRequest::Picture`]), fetched only once a UI asks for it.
    pub profile: Option<PictureId>,
}

/// A score, on a scale of 100: IMDb's 0.0 to 10.0 as 0 to 100 (7.4 is 74: tenths, exact),
/// Rotten Tomatoes' percentages as they are (93 % is 93).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct Score {
    /// 0 to 100.
    pub value: u8,
    /// How many gave it, when MDBList says: IMDb's users, the critics' reviews, the audience's
    /// ratings.
    pub votes: Option<u32>,
}

/// Where a score comes from (the setting `explore.top_rated_by` names one).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum RatingSource {
    /// IMDb's users.
    #[default]
    Imdb,
    /// Rotten Tomatoes' critics (the Tomatometer).
    RtCritics,
    /// Rotten Tomatoes' audience.
    RtAudience,
}

/// A title's ratings (from MDBList), each none when MDBList has none from that source.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct Ratings {
    pub imdb: Option<Score>,
    pub rt_critics: Option<Score>,
    pub rt_audience: Option<Score>,
}

impl Ratings {
    /// The score of `source`.
    pub fn get(&self, source: RatingSource) -> Option<Score> {
        match source {
            RatingSource::Imdb => self.imdb,
            RatingSource::RtCritics => self.rt_critics,
            RatingSource::RtAudience => self.rt_audience,
        }
    }

    /// The one score the library ranks its titles by ([`Row::TopOfYear`], [`Sort::Rating`]):
    /// IMDb's users' (its votes breaking ties). An audience's own mean rating, kept in tenths,
    /// the source MDBList has for the most titles and with the most votes, and Explore's
    /// default ([`RatingSource::Imdb`]). Sources aren't mixed: a mean of whichever scores a
    /// title has would rank titles on different scales. A title without it has no rank.
    pub fn audience(&self) -> Option<Score> {
        self.imdb
    }

    /// None of the three.
    pub fn is_empty(&self) -> bool {
        self.imdb.is_none() && self.rt_critics.is_none() && self.rt_audience.is_none()
    }
}

/// Rotten Tomatoes' line between its two marks (fresh or rotten, a full or a tipped bucket): a
/// score of this or more is the first (its own published threshold).
pub const FRESH: u8 = 60;

/// The notice MDBList asks for where its ratings are shown.
pub const MDBLIST_NOTICE: &str = "Ratings data via MDBList";

/// What TMDB says of a film, a show or an episode, in the library's language (TMDB's text,
/// not the UI's words).
#[derive(Clone, Debug, Default, PartialEq, Eq, Hash)]
pub struct Details {
    pub title: String,
    /// The title in its own language, when it differs.
    pub original_title: Option<String>,
    /// A film's release year, a show's first year.
    pub year: Option<u16>,
    pub overview: Option<String>,
    /// A film's or an episode's length (for a show: a typical episode's).
    pub runtime: Option<Duration>,
    pub genres: Vec<String>,
    /// The certification in the library language's country (`PG-13`, `12`), as TMDB has it.
    pub certification: Option<String>,
    /// The top-billed cast, in billing order (at most [`MAX_CAST`]).
    pub cast: Vec<CastMember>,
    /// A film's directors (none for a show or an episode).
    pub directors: Vec<String>,
    /// A film's writers: TMDB's crew of the jobs "Screenplay" and "Writer", in its order,
    /// each once (none for a show or an episode).
    pub writers: Vec<String>,
    /// A show's creators, "Created by" (none for a film or an episode).
    pub creators: Vec<String>,
    /// An episode's first air date, a film's release date, a show's first air date.
    pub date: Option<Date>,
    pub tmdb_id: Option<u64>,
    pub imdb_id: Option<String>,
    /// A film's or a show's ratings, once MDBList gave them (an episode's own details carry
    /// none: its show's do).
    pub ratings: Ratings,
    /// A show's seasons as TMDB counts them (its specials not counted); given for an Explore
    /// show's details ([`LibraryRequest::ExploreDetails`]), none otherwise (a library show's
    /// seasons on the box are its [`LibraryRequest::Episodes`]).
    pub seasons: Option<u16>,
    /// A show's last year, once it has ended (TMDB's status "Ended" or "Canceled": the year
    /// its last episode aired); none while it runs, and none but for an Explore show's
    /// details. With [`Details::year`], its years: "2015–2019", or "2015–" while it runs.
    pub last_year: Option<u16>,
    /// A film's versions on the box, when it has two or more (the module's comment,
    /// "Versions and collections"), in the order to offer them; the item's own among them.
    /// Empty for a film with one version (no choice to offer), and for anything else.
    pub versions: Vec<Version>,
    /// A collection's entry: what the collection is (the item stands for it, not for a
    /// film; [`Item::collection`]). None for anything else.
    pub collection: Option<Box<Collection>>,
    /// A film of a collection shown on the box: the collection's entry's item (as rows and
    /// lists give it in the film's place). None for a film of no collection, or of one with
    /// one film on the box.
    pub in_collection: Option<ItemId>,
    /// An Explore title's logo ([`LibraryRequest::ExploreDetails`]), about 500 wide; none
    /// when TMDB has none, and for a library title (its [`Item::artwork`] has it).
    pub logo: Option<PictureId>,
    /// In the details of the show of an item of [`Row::Continue`] ([`Item::show_details`]):
    /// the next episode, not out yet or not on the box yet, of a show whose episodes on the
    /// box are watched. None anywhere else.
    pub awaited: Option<Box<Awaited>>,
}

/// The episode a show in [`Row::Continue`] waits for: the one after the last watched, in the
/// same season (a new season's first is never waited for).
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct Awaited {
    pub season: u16,
    pub episode: u16,
    /// Its name, once TMDB has one of its own (never "Episode 3").
    pub name: Option<String>,
    /// The day it airs where the show is from, as TMDB has it.
    pub date: Date,
    /// When it airs, in seconds since 1970 (UTC), as the user's Sonarr has it; none without
    /// one. A UI goes by this one's day in the box's time zone, else by `date`: an evening's
    /// episode may be the next day's here.
    pub at: Option<u64>,
}

/// How long after its day an episode not on the box is still waited for ([`Awaited`]).
pub const AWAITED_LATE: Duration = Duration::from_secs(7 * 24 * 3600);

/// One of a film's versions: one of its files on the box ([`Details::versions`]).
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct Version {
    /// The file's item: played, marked and asked about as any item.
    pub item: ItemId,
    /// What tells it from the film's other versions, from its file's name: its edition and
    /// what its name says of its picture that the others' don't ("Extended", "Director's
    /// Cut 2160p", "2160p HDR Remux"), else the file's name. The name's own words, for a UI
    /// to show as they are.
    pub label: String,
    /// Its edition, as its file's name says ("Extended", "Director's Cut", "Theatrical").
    pub edition: Option<String>,
    /// What its name says of its picture and source, in this order: the resolution
    /// (`2160p`, `1080p`, `720p`, `576p`, `480p`), `DV`, `HDR10+`, `HDR`, `HLG`, `Remux`, `3D`.
    pub tags: Vec<String>,
    /// Its length, once known: as its file's probe read it (the core reads each version's
    /// in the background soon after the file is scanned and matched, never while a file
    /// plays), else from playing it (as `state`'s duration); none before either (a UI may
    /// ask its [`LibraryRequest::FileInfo`]).
    pub runtime: Option<Duration>,
    /// Its own resume point and watched mark (kept per file).
    pub state: UserState,
}

/// A TMDB collection shown on the box: two or more of its films there ([`Details::collection`]
/// of its entry).
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct Collection {
    /// TMDB's id of the collection (not a film's).
    pub tmdb_id: u64,
    /// TMDB's name ("The Loft Collection"), in the library's language.
    pub name: String,
    pub overview: Option<String>,
    /// Its films on the box, each once whatever its versions.
    pub films: u32,
    /// The films TMDB counts in it, once the core has its details.
    pub parts: Option<u32>,
    /// Its films on the box in release order, each as a row gives a film (with its
    /// versions): only in the answer to [`LibraryRequest::Details`] of the entry; empty in
    /// rows and lists.
    pub members: Vec<Item>,
}

/// One of a show's seasons on the box, with its episodes in order.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct Season {
    /// Its number (0: specials); none for episodes known by date only.
    pub number: Option<u16>,
    /// TMDB's name of it ("Season 1", "Specials"), once matched.
    pub name: Option<String>,
    pub poster: Option<PictureId>,
    pub episodes: Vec<Item>,
}

/// A show on the box with all of its episodes: the answer to [`LibraryRequest::Episodes`].
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct ShowEpisodes {
    /// The show's own item ([`Title::Show`]), as [`LibraryRequest::All`] of [`Kind::Shows`]
    /// gives it: what every request for the whole show takes, whatever item a UI opened the
    /// show from (the module's comment).
    pub item: Item,
    /// Its seasons on the box in order: the specials (0) first, the episodes known by their
    /// date only last. Never empty.
    pub seasons: Vec<Season>,
}

/// A decoded picture: `width` by `height` pixels, RGBA 8 bits a channel, premultiplied alpha
/// (each colour already multiplied by its alpha), rows of `width * 4` bytes top to bottom.
/// Shared, so the event's clones copy no pixels.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct Image {
    pub width: u32,
    pub height: u32,
    pub rgba: Arc<Vec<u8>>,
}

/// One item of a row or a list.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct Item {
    pub id: ItemId,
    pub title: Title,
    /// A film's year, or its show's.
    pub year: Option<u16>,
    pub state: UserState,
    /// Its pictures, once matched (none before, and none for what TMDB isn't asked about).
    /// Boxed, as the details are: an item stays small to move in events.
    pub artwork: Option<Box<Artwork>>,
    /// An episode's show, a show's own (none for a film or a file not recognised).
    pub show: Option<ShowId>,
    pub matched: MatchState,
    /// What TMDB says of it, once matched: a film's, a show's, an episode's own.
    pub details: Option<Box<Details>>,
    /// An episode's show's, once matched.
    pub show_details: Option<Box<Details>>,
}

impl Item {
    /// Its title's ratings: a film's or a show's own, an episode's show's; none before it is
    /// matched.
    pub fn ratings(&self) -> Option<&Ratings> {
        match self.kind() {
            ItemKind::Episode => self.show_details.as_deref().map(|d| &d.ratings),
            ItemKind::Film | ItemKind::Show | ItemKind::Unknown => {
                self.details.as_deref().map(|d| &d.ratings)
            }
        }
    }

    /// The collection it is the entry of (the module's comment, "Versions and
    /// collections"); none for a film or anything else.
    pub fn collection(&self) -> Option<&Collection> {
        self.details.as_deref()?.collection.as_deref()
    }

    /// A film's versions on the box when it has two or more (empty otherwise: nothing to
    /// choose).
    pub fn versions(&self) -> &[Version] {
        self.details
            .as_deref()
            .map_or(&[], |d| d.versions.as_slice())
    }

    /// What it is: a film, an episode, or unknown (a collection's entry: a film).
    pub fn kind(&self) -> ItemKind {
        match self.title {
            Title::Film { .. } => ItemKind::Film,
            Title::Episode { .. } => ItemKind::Episode,
            Title::Show { .. } => ItemKind::Show,
            Title::Unknown { .. } => ItemKind::Unknown,
        }
    }
}

/// The full list as answered: at most [`MAX_ITEMS`], and whether there were more.
#[derive(Clone, Debug, Default, PartialEq, Eq, Hash)]
pub struct List {
    pub items: Vec<Item>,
    /// More than [`MAX_ITEMS`]: the list stops there.
    pub truncated: bool,
}

/// What a later step brings, that a row or a sort waits for.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum NotYet {
    /// Ratings (step 3).
    Ratings,
    /// The titles' details, a runtime among them (step 2).
    Details,
    /// A show's seasons and episodes (step 4).
    Episodes,
    /// A picture being fetched: [`LibraryEvent::PictureReady`] says when it is there.
    Picture,
}

/// Why a library request has no answer but this.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum LibraryError {
    /// Not yet: a later step brings what it needs.
    NotYet(NotYet),
    /// The core has no library: its store couldn't be opened (no SQLite, the card not
    /// writable), or none is set up (a test's core).
    NoLibrary,
    /// The store failed on it (SQLite's result code).
    Store { code: i32 },
    /// Too many library requests wait for the store; ask again.
    Busy,
    /// No item has this id (nor show, for [`LibraryRequest::Episodes`]; nor season with an
    /// episode on the box, for a season's request).
    NoSuchItem,
    /// No picture to be had: an id the core doesn't know, a fetch that failed for good, or a
    /// file that isn't a picture it decodes.
    NoPicture,
    /// The item's file is missing (its place offline, or the file gone since the last scan).
    Missing,
    /// TMDB couldn't be asked just now: no key is set, the network is down, or TMDB fails.
    Unreachable,
    /// The `Open` the `Play` became was refused, as a `PlaybackRequest::Open` would be.
    Playback(Refusal),
    /// The core never saw the request: [`crate::ui::REQUESTS`] waited already. Ask again
    /// (the same in every area: [`crate::playback::Refusal::Backlog`]).
    Backlog,
    /// The item's file couldn't be read for [`LibraryRequest::FileInfo`], and why.
    Probe(ProbeError),
}

/// What a check of the library's database found ([`LibraryRequest::CheckStore`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum StoreHealth {
    /// Every part of it reads, and its parts agree.
    Sound,
    /// Some of it doesn't. `marks`: whether the user's own part (the files, what was watched
    /// and where each was left) reads whole, so that a repair loses none of it.
    Damaged { marks: bool },
}

/// What a repair of the library's database did ([`LibraryEvent::StoreRepaired`]).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct StoreRepair {
    /// Entries of what was fetched (titles, episodes, pictures...) that couldn't be read:
    /// fetched again.
    pub refetched: u32,
    pub marks_lost: MarksLost,
}

/// The user's watched marks and resume points a repair couldn't read ([`StoreRepair`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum MarksLost {
    /// Those of this many files.
    Files(u32),
    /// Some: how many can't be told.
    Some,
    /// All there were.
    All,
    /// All, as nothing of the database read: a new one was started, and the scan finds the
    /// files again.
    Anew,
}

impl Default for MarksLost {
    fn default() -> MarksLost {
        MarksLost::Files(0)
    }
}

/// Why a file's information ([`LibraryRequest::FileInfo`]) can't be had.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum ProbeError {
    /// The file isn't there (gone since the last scan).
    NotFound,
    /// It can't be read (its place offline, no permission, a read failing).
    Unreadable,
    /// FFmpeg doesn't read it as media.
    NotMedia,
    /// No answer within [`PROBE_WITHIN`] (a share slow or stuck): the core keeps reading and
    /// keeps the answer, so a later ask may be answered at once.
    TimedOut,
    /// This build has no FFmpeg (it is not a build for the Pi).
    NoProbe,
}

/// What a place holds, as the user says.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum PlaceSetting {
    /// By its content: each file as recognised; one not recognised under what the place
    /// mostly holds.
    Auto,
    Films,
    Shows,
}

/// A place the library scans.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct PlaceInfo {
    pub id: PlaceId,
    /// Its folder on the box (the last part names it: the share's, the drive's).
    pub root: PathBuf,
    pub setting: PlaceSetting,
    /// What its files mostly are, by its last whole scan; none: neither, or not scanned yet.
    pub holds: Option<Kind>,
    /// Its files there now.
    pub files: u64,
}

/// A scan's counts so far (or in all, once done), across every place.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct ScanCounts {
    /// Places to scan in this round, and done (scanned, or offline).
    pub places: u32,
    pub places_done: u32,
    /// Places that couldn't be listed (a share offline, a drive gone): tried again later.
    pub offline: u32,
    pub folders: u64,
    /// Video files found.
    pub files: u64,
    pub new: u64,
    pub changed: u64,
    pub moved: u64,
    pub missing: u64,
}

/// One kind's titles as matching with TMDB has them (films, or shows: each show one).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct MatchCounts {
    /// Titles with a file on the box that TMDB is asked about.
    pub total: u32,
    /// Matched to a TMDB title.
    pub matched: u32,
    /// Tried, and no answer was clear (tried again weekly).
    pub unmatched: u32,
    /// Waiting their turn: never tried, or due again (a matched one due again counts among
    /// the matched too). "Matching 120 of 140" is `total - to_do` of `total`.
    pub to_do: u32,
}

/// What matching with TMDB does now ([`MatchProgress::activity`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum MatchActivity {
    /// A round runs: titles matched and pictures fetched (it steps back while a file
    /// plays).
    Running,
    /// Nothing left to do until new files come or something is due again.
    Done,
    /// No TMDB key is set: nothing is matched.
    NoKey,
    /// TMDB refused the key: nothing more until it changes.
    KeyRefused,
    /// TMDB can't be reached (the network isn't up yet, or TMDB fails): the next round in
    /// `retry_in`, sooner once a share mounts.
    Offline { retry_in: Duration },
}

/// Where matching with TMDB stands ([`LibraryEvent::Matching`]): counts only.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct MatchProgress {
    pub activity: MatchActivity,
    pub films: MatchCounts,
    pub shows: MatchCounts,
    /// Pictures in the box's cache.
    pub pictures: u32,
    /// Their bytes: how full the cache is, against `library.picture_cache_mb`
    /// ([`crate::settings`]).
    pub picture_bytes: u64,
    /// Pictures of matched titles still to fetch (posters, backdrops, logos).
    pub pictures_to_fetch: u32,
}

/// The time a "Top rated" list covers: films released in it, shows first aired in it.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Window {
    /// The last 7 days.
    Week,
    /// The last 30 days.
    Month,
    /// The last 365 days.
    Year,
    AllTime,
}

impl Window {
    pub const ALL: [Window; 4] = [Window::Week, Window::Month, Window::Year, Window::AllTime];

    /// Its days back from today (7, 30, 365); none: all time.
    pub const fn days(self) -> Option<u16> {
        match self {
            Window::Week => Some(7),
            Window::Month => Some(30),
            Window::Year => Some(365),
            Window::AllTime => None,
        }
    }
}

/// An Explore list: films' or shows' ([`ExploreList::kind`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum ExploreList {
    /// The popular films available, the most popular first.
    Popular,
    /// The best rated films released in the window, by the score `explore.top_rated_by`
    /// names.
    TopRated(Window),
    /// The popular shows available, the most popular first.
    PopularShows,
    /// The best rated shows first aired in the window, by the score `explore.top_rated_by`
    /// names.
    TopRatedShows(Window),
}

impl ExploreList {
    /// Every list: the films', then the shows'; in each the popular, then the top rated by
    /// window.
    pub const ALL: [ExploreList; 10] = [
        ExploreList::Popular,
        ExploreList::TopRated(Window::Week),
        ExploreList::TopRated(Window::Month),
        ExploreList::TopRated(Window::Year),
        ExploreList::TopRated(Window::AllTime),
        ExploreList::PopularShows,
        ExploreList::TopRatedShows(Window::Week),
        ExploreList::TopRatedShows(Window::Month),
        ExploreList::TopRatedShows(Window::Year),
        ExploreList::TopRatedShows(Window::AllTime),
    ];

    /// The popular list of a kind.
    pub const fn popular(kind: Kind) -> ExploreList {
        match kind {
            Kind::Films => ExploreList::Popular,
            Kind::Shows => ExploreList::PopularShows,
        }
    }

    /// The top rated list of a kind in a window.
    pub const fn top_rated(kind: Kind, window: Window) -> ExploreList {
        match kind {
            Kind::Films => ExploreList::TopRated(window),
            Kind::Shows => ExploreList::TopRatedShows(window),
        }
    }

    /// Whether it lists films or shows.
    pub const fn kind(self) -> Kind {
        match self {
            ExploreList::Popular | ExploreList::TopRated(_) => Kind::Films,
            ExploreList::PopularShows | ExploreList::TopRatedShows(_) => Kind::Shows,
        }
    }

    /// A top rated list's window; none for a popular list.
    pub const fn window(self) -> Option<Window> {
        match self {
            ExploreList::Popular | ExploreList::PopularShows => None,
            ExploreList::TopRated(w) | ExploreList::TopRatedShows(w) => Some(w),
        }
    }
}

/// A film or a show of an Explore list.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct ExploreItem {
    /// A film or a show (its list's kind): with the TMDB id, what names it.
    pub kind: Kind,
    pub tmdb_id: u64,
    /// TMDB's title, in the library's language.
    pub title: String,
    /// A film's release year, a show's first.
    pub year: Option<u16>,
    pub overview: Option<String>,
    /// About 342 wide, as a library title's.
    pub poster: Option<PictureId>,
    /// At the size the settings say, as a library title's.
    pub backdrop: Option<PictureId>,
    pub ratings: Ratings,
    /// Its place in the list, from 1 (Popular: its rank in popularity).
    pub rank: u16,
    /// The library's title with the same TMDB id, if there is one: a UI treats the entry as
    /// that item. A film's: its first file's item; a show's: the show's item, as `All` of
    /// [`Kind::Shows`] gives it ([`ItemKind::Show`]; its episodes by its [`Item::show`]).
    pub in_library: Option<ItemId>,
}

/// An Explore list as answered.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct Explore {
    /// In the list's order; at most [`EXPLORE_ITEMS`].
    pub items: Vec<ExploreItem>,
    /// The score the list is ordered by ([`ExploreList::TopRated`]); none for Popular.
    pub by: Option<RatingSource>,
    /// Being fetched again: [`LibraryEvent::ExploreChanged`] follows.
    pub refreshing: bool,
}

/// Why an Explore answer has nothing (else).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum ExploreError {
    /// Being fetched: [`LibraryEvent::ExploreChanged`] follows.
    Loading,
    /// No TMDB key is set (Explore's titles and pictures are TMDB's).
    NoKey,
    /// TMDB refused the key.
    KeyRefused,
    /// TMDB (or MDBList) can't be reached now, or answers nothing usable; asked again when a
    /// UI asks.
    Unreachable,
    /// The library failed (no store, too much asked at once: [`LibraryError`]'s words).
    Library(LibraryError),
}

/// What the user typed into a search ([`LibraryRequest::Search`]), its first
/// [`SEARCH_MAX_CHARS`] characters (the rest is dropped as it is made: nothing longer is
/// searched or sent to TMDB). Its `Debug` says only how long it is: the text never reaches a
/// log.
#[derive(Clone, Default, PartialEq, Eq, Hash)]
pub struct SearchQuery(String);

impl SearchQuery {
    pub fn new(text: impl Into<String>) -> SearchQuery {
        let mut text = text.into();
        if let Some((end, _)) = text.char_indices().nth(SEARCH_MAX_CHARS) {
            text.truncate(end);
        }
        SearchQuery(text)
    }

    /// The text as typed.
    pub fn as_str(&self) -> &str {
        &self.0
    }

    /// Its length in characters.
    pub fn chars(&self) -> usize {
        self.0.chars().count()
    }
}

impl From<String> for SearchQuery {
    fn from(text: String) -> SearchQuery {
        SearchQuery::new(text)
    }
}

impl From<&str> for SearchQuery {
    fn from(text: &str) -> SearchQuery {
        SearchQuery::new(text)
    }
}

impl std::fmt::Debug for SearchQuery {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "SearchQuery({} chars)", self.chars())
    }
}

/// A film or a show TMDB found that the library hasn't ([`SearchEntry::Remote`]).
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct SearchTitle {
    /// A film or a show: with the TMDB id, what names it ([`LibraryRequest::ExploreDetails`]).
    pub kind: Kind,
    pub tmdb_id: u64,
    /// TMDB's title, in the library's language.
    pub title: String,
    /// The title in its own language, when it differs.
    pub original_title: Option<String>,
    /// A film's release year, a show's first.
    pub year: Option<u16>,
    pub overview: Option<String>,
    /// About 342 wide, as a library title's.
    pub poster: Option<PictureId>,
    /// At the size the settings say, as a library title's.
    pub backdrop: Option<PictureId>,
    /// MDBList's, when the box keeps some for the title (an Explore list's, say); else empty.
    pub ratings: Ratings,
    /// TMDB's own users' mean vote, on a scale of 100 (7.4 is 74), with how many voted; none
    /// when nobody has.
    pub tmdb_vote: Option<Score>,
}

/// One title a search found.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum SearchEntry {
    /// The library's: a film's item (its first file), or a show's item (as `All` of
    /// [`Kind::Shows`] gives it: [`ItemKind::Show`], its episodes by its [`Item::show`]).
    Local(Item),
    /// TMDB's, not in the library.
    Remote(SearchTitle),
}

/// Why TMDB's half of a search can't be had.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum TmdbUnavailable {
    /// No TMDB key is set.
    NoKey,
    /// TMDB refused the key.
    KeyRefused,
    /// TMDB can't be reached: no network, TMDB failing, or a build without HTTPS.
    Unreachable,
}

/// Where TMDB's half of a search stands.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum TmdbSearch {
    /// TMDB will be asked, or is being asked: another answer with the same id follows.
    Pending,
    /// TMDB answered: its titles are in the list (possibly none).
    Done,
    /// The query is shorter than [`SEARCH_TMDB_FROM`]: TMDB isn't asked.
    TooShort,
    /// TMDB can't be asked, or failed: the library's titles alone.
    Unavailable(TmdbUnavailable),
}

/// A search's answer ([`LibraryEvent::Search`]): the whole list to show.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct SearchResults {
    /// The library's titles first (each [`SearchEntry::Local`]), then TMDB's.
    pub entries: Vec<SearchEntry>,
    pub tmdb: TmdbSearch,
}

/// What a request to Radarr or Sonarr did ([`LibraryEvent::TitleRequested`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum RequestOutcome {
    /// Added, monitored, and searched for if `radarr.search_on_add` (`sonarr.search_on_add`)
    /// is on. For [`LibraryRequest::RequestSeasons`]: the show added, or its seasons
    /// monitored or searched for.
    Added,
    /// The instance has the title already (added before, by Tern or otherwise). For
    /// [`LibraryRequest::RequestSeasons`]: every season picked monitored already, nothing
    /// searched for.
    AlreadyThere,
}

/// Why a request to Radarr or Sonarr wasn't carried out.
///
/// Its `Debug` gives [`RequestError::Refused`]'s text by its length only: an instance's
/// message may name a title or a path.
#[derive(Clone, PartialEq, Eq, Hash)]
pub enum RequestError {
    /// The instance's URL or key isn't set, or the quality profile or root folder the
    /// settings name isn't one the instance has (or it has none at all).
    NotConfigured,
    /// The instance can't be reached, gives no answer in time, or answers as no Radarr or
    /// Sonarr would (a redirect, a page that isn't its API); for a show, TMDB couldn't be
    /// asked for its TVDB id either.
    Unreachable,
    /// The instance refused the key (`401`, `403`).
    KeyRefused,
    /// The instance knows no title by that id (for a show: TMDB knows no TVDB id of it; for
    /// [`LibraryRequest::RequestSeasons`]: Sonarr has none of the seasons picked).
    NoMatch,
    /// The instance refused to add it, with its own message (its first, at most 120
    /// characters, control characters taken out; the status code's digits when it gave
    /// none). A UI shows it as the instance's words.
    Refused(String),
    /// Another request is waiting or under way: ask again once it is answered.
    Busy,
    /// The core never saw the request (as [`LibraryError::Backlog`]).
    Backlog,
}

impl std::fmt::Debug for RequestError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            RequestError::NotConfigured => f.write_str("NotConfigured"),
            RequestError::Unreachable => f.write_str("Unreachable"),
            RequestError::KeyRefused => f.write_str("KeyRefused"),
            RequestError::NoMatch => f.write_str("NoMatch"),
            RequestError::Refused(m) => write!(f, "Refused(<{} characters>)", m.chars().count()),
            RequestError::Busy => f.write_str("Busy"),
            RequestError::Backlog => f.write_str("Backlog"),
        }
    }
}

/// Whether an instance answers ([`LibraryEvent::ArrStatus`]).
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum ArrState {
    /// Its URL or its key isn't set.
    Off,
    /// It answered with its key: its version, as it gives it (at most 32 characters).
    Connected { version: String },
    /// No answer, or none in time.
    Unreachable,
    /// It refused the key.
    KeyRefused,
    /// Something answers there, but not as that instance would (another program, a Sonarr
    /// where the Radarr should be, a redirect).
    Invalid,
}

/// A title's state on its instance ([`LibraryEvent::ArrTitleState`]), as the instance has it
/// now.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum TitleState {
    /// The instance doesn't have it (a [`LibraryRequest::RequestTitle`] would add it).
    NotThere,
    /// The instance has it, not monitored, with no file and nothing downloading: it won't
    /// fetch it on its own.
    Unmonitored,
    /// Monitored, no file, nothing downloading: the instance waits for a release.
    Wanted,
    /// In the instance's download queue (one download or more, a show's episodes together;
    /// those failed left out).
    Downloading {
        /// How much is downloaded, 0 to 100 (0 while queued).
        percent: u8,
        /// How long the download client thinks it takes still, when it says (the longest of
        /// a show's downloads).
        eta: Option<Duration>,
        /// A show's episodes on the instance so far; none for a film.
        episodes: Option<EpisodeCount>,
    },
    /// The instance has a file of it (a show: one or more episodes, nothing downloading).
    /// Tern's library may not have it yet (until a scan or the instance's word).
    Downloaded {
        /// A show's episodes; none for a film.
        episodes: Option<EpisodeCount>,
    },
}

/// A season of a show ([`LibraryEvent::ArrTitleState`]'s `seasons`): Sonarr's, or TMDB's
/// while Sonarr hasn't the show (then none monitored, no files, `complete` false).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct ArrSeason {
    /// Its number as Sonarr has it (TMDB's while Sonarr hasn't the show); 0 is the specials.
    pub number: u16,
    /// The specials (season 0): never monitored unless picked.
    pub special: bool,
    /// The episodes Sonarr counts as wanted or had (aired and monitored, or with a file: its
    /// own "5/10"); TMDB's episodes while Sonarr hasn't the show.
    pub episodes: u32,
    /// Every episode Sonarr lists, aired or not (TMDB's episodes while it hasn't the show).
    pub total: u32,
    /// Episodes with a file on the instance.
    pub files: u32,
    /// Sonarr monitors the season.
    pub monitored: bool,
    /// Episodes of it in Sonarr's download queue (those failed left out).
    pub downloading: u32,
    /// Every episode of it is there: monitored, a file of each aired one (`files` ≥
    /// `episodes`); unmonitored, a file of each one listed (`files` ≥ `total`). A season not
    /// complete is one a UI offers to request ([`LibraryRequest::RequestSeasons`]).
    pub complete: bool,
}

/// The most seasons an [`LibraryEvent::ArrTitleState`] carries, and a [`SeasonPick::Only`]
/// names (more are left out).
pub const MAX_SEASONS: usize = 200;

/// Which seasons of a show [`LibraryRequest::RequestSeasons`] asks for.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum SeasonPick {
    /// Every season but the specials, and those to come (as a `RequestTitle`).
    All,
    /// These seasons only, by their numbers ([`ArrSeason::number`]; 0 the specials); at
    /// most [`MAX_SEASONS`], the same one twice counted once.
    Only(Vec<u16>),
}

impl SeasonPick {
    /// The seasons named in their order, each once, at most [`MAX_SEASONS`] (the lowest
    /// kept); none for [`SeasonPick::All`].
    pub fn named(&self) -> Option<Vec<u16>> {
        match self {
            SeasonPick::All => None,
            SeasonPick::Only(list) => {
                let mut list = list.clone();
                list.sort_unstable();
                list.dedup();
                list.truncate(MAX_SEASONS);
                Some(list)
            }
        }
    }
}

/// A show's episodes on its instance: `files` of `episodes` (the episodes it counts as
/// wanted or had: aired and monitored, or with a file, as its own "5/10" shows).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct EpisodeCount {
    pub files: u32,
    pub episodes: u32,
}

/// What an instance offers the settings ([`LibraryEvent::ArrChoices`]), in its order: at
/// most [`MAX_CHOICES`] of each; a name or a path a setting couldn't hold (over 200
/// characters, a control character) is left out.
#[derive(Clone, Debug, Default, PartialEq, Eq, Hash)]
pub struct InstanceChoices {
    pub profiles: Vec<QualityProfile>,
    pub folders: Vec<RootFolder>,
}

/// A quality profile: `name` is what `radarr.quality_profile` (`sonarr.quality_profile`)
/// takes.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct QualityProfile {
    pub id: u32,
    pub name: String,
}

/// A root folder: `path` (the instance's, as it shows it) is what `radarr.root_folder`
/// (`sonarr.root_folder`) takes.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct RootFolder {
    pub path: String,
    /// Its free space in bytes, when the instance says.
    pub free_bytes: Option<u64>,
}

/// The most quality profiles, and root folders, an [`InstanceChoices`] carries.
pub const MAX_CHOICES: usize = 100;

/// One of the user's instances.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum ArrApp {
    Radarr,
    Sonarr,
}

/// Tern's notification entry on an instance (the module's comment, "Radarr and Sonarr
/// telling Tern").
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum HookState {
    /// None there: the instance doesn't tell the box (the catch-up still reads it).
    NotInstalled,
    /// There, as Tern made it.
    Installed,
    /// There, but to be updated (asked as an install, with the user's confirmation).
    NeedsUpdate(HookChange),
    /// Tern made it, and it is gone from the instance (removed there).
    Missing,
    /// The instance's version is older than Tern needs: its version.
    Unsupported { version: String },
}

/// Why Tern's entry needs updating.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum HookChange {
    /// The box's address changed: the entry calls the old one.
    BoxAddress,
    /// The entry was changed in the instance.
    EntryAltered,
    /// The instance's calls come from another address than the confirmed test's (its
    /// container's network changed): refused until updated.
    Sender,
}

/// An event an entry tells.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum HookEvent {
    /// A file imported.
    Import,
    /// A file replaced by a better one.
    Upgrade,
    /// Files renamed.
    Rename,
    /// A file deleted.
    FileDeleted,
    /// A film or a show deleted.
    TitleDeleted,
}

/// What an install would add (or update), for the user to confirm.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct HookPreview {
    pub app: ArrApp,
    /// The instance's own name (its `instanceName`, at most 64 characters).
    pub instance_name: String,
    /// Its version (at most 32 characters).
    pub version: String,
    /// The entry's name (`Tern (<the box's name>)`).
    pub name: String,
    /// The URL the instance will call (the box's address and port; no password in it).
    pub url: String,
    pub events: Vec<HookEvent>,
    /// Tern's entry is there already: it is updated.
    pub update: bool,
}

/// What a [`LibraryEvent::ArrHookDone`] answers.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum HookAction {
    Install,
    Remove,
}

/// Which check stopped a preview, an install or a removal; nothing was written to the
/// instance (an install whose entry didn't read back as made removed it again:
/// [`HookFailure::ReadBackDiffers`]).
///
/// Its `Debug` gives [`HookFailure::Refused`]'s text by its length only.
#[derive(Clone, PartialEq, Eq, Hash)]
pub enum HookFailure {
    /// The instance's URL or key isn't set.
    NotConfigured,
    /// No answer, none in time, or not the API's.
    Unreachable,
    /// `401` or `403`.
    KeyRefused,
    /// Another program answers there (a Sonarr where the Radarr is set, say).
    WrongApp,
    /// Older than Tern needs (Radarr 5.0, Sonarr 4.0.5): its version.
    TooOld { version: String },
    /// The instance offers no Webhook connection.
    NoWebhook,
    /// The box's address toward the instance can't be told.
    NoBoxAddress,
    /// The box reaches the instance from an address that isn't a private one (IPv4 RFC 1918,
    /// IPv6 ULA): no entry calls it.
    NotPrivate,
    /// An entry of someone else's has Tern's name.
    NameTaken,
    /// The entry to remove isn't Tern's.
    NotOurs,
    /// No entry of Tern's to remove.
    NotInstalled,
    /// The instance's test of the URL failed.
    TestFailed,
    /// The instance said its test worked but the box never received it.
    TestNotReceived,
    /// The entry read back isn't the one sent (it was removed again).
    ReadBackDiffers,
    /// The instance refused, with its first message (at most 120 characters).
    Refused(String),
    /// Another hook request is waiting or under way.
    Busy,
    /// The box can't listen on its port for the instance's calls (another program has it).
    PortInUse,
    /// The box couldn't make or keep its own part (its id, the instance's secret, the file
    /// they are kept in).
    BoxState,
    /// The core never saw the request (as [`LibraryError::Backlog`]).
    Backlog,
}

impl std::fmt::Debug for HookFailure {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            HookFailure::Refused(m) => write!(f, "Refused(<{} characters>)", m.chars().count()),
            HookFailure::TooOld { version } => write!(f, "TooOld({version})"),
            HookFailure::NotConfigured => f.write_str("NotConfigured"),
            HookFailure::Unreachable => f.write_str("Unreachable"),
            HookFailure::KeyRefused => f.write_str("KeyRefused"),
            HookFailure::WrongApp => f.write_str("WrongApp"),
            HookFailure::NoWebhook => f.write_str("NoWebhook"),
            HookFailure::NoBoxAddress => f.write_str("NoBoxAddress"),
            HookFailure::NotPrivate => f.write_str("NotPrivate"),
            HookFailure::NameTaken => f.write_str("NameTaken"),
            HookFailure::NotOurs => f.write_str("NotOurs"),
            HookFailure::NotInstalled => f.write_str("NotInstalled"),
            HookFailure::TestFailed => f.write_str("TestFailed"),
            HookFailure::TestNotReceived => f.write_str("TestNotReceived"),
            HookFailure::ReadBackDiffers => f.write_str("ReadBackDiffers"),
            HookFailure::Busy => f.write_str("Busy"),
            HookFailure::PortInUse => f.write_str("PortInUse"),
            HookFailure::BoxState => f.write_str("BoxState"),
            HookFailure::Backlog => f.write_str("Backlog"),
        }
    }
}

/// What an episode has to skip, and what follows it (the module's comment, "Up next"), on the
/// position's timeline.
#[derive(Clone, Debug, Default, PartialEq, Eq, Hash)]
pub struct Marks {
    /// The title sequence, from its start to its end; none when not known (or the setting
    /// off): never guessed.
    pub intro: Option<(Duration, Duration)>,
    /// Where the end credits start: always before the file's end; none only for a file whose
    /// length isn't known.
    pub credits: Option<Duration>,
    /// The episode that follows, on the box, as the lists give it; none when there isn't one
    /// (or the setting is off).
    pub next: Option<Item>,
}

/// What a UI asks of the library.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum LibraryRequest {
    /// A row of a kind, at most `limit` items (a UI asks 50; [`MAX_ROW`] at most).
    Row {
        id: QueryId,
        row: Row,
        kind: Kind,
        limit: u16,
    },
    /// Every item of a kind, in an order.
    All { id: QueryId, kind: Kind, sort: Sort },
    /// Play the item, as a new playback session (the module's comment).
    Play { session: SessionId, item: ItemId },
    /// Mark the item watched (its resume point goes) or not; a show's item: every episode of
    /// it, all of them or none. A show marked not watched starts over: it leaves
    /// [`Row::Continue`] until an episode of it is played (an episode's or a season's mark
    /// doesn't take it out).
    SetWatched { item: ItemId, watched: bool },
    /// The item starts from the beginning next time; a show's item: every episode of it, all
    /// of them or none.
    ClearResume { item: ItemId },
    /// Take the item out of the library (a show's item: every episode of it): what the box
    /// knows of its files goes (their marks and resume points too); the files themselves are
    /// never touched. A later scan that finds them adds them again, as new.
    Remove { item: ItemId },
    /// Mark every episode of a show's season on the box watched (their resume points go) or
    /// not, as [`LibraryRequest::SetWatched`] marks one: all of them or none. `season` is
    /// the season's [`Season::number`] as [`LibraryEvent::Episodes`] gave it (0: specials;
    /// none: the episodes known by their date only).
    SetSeasonWatched {
        show: ShowId,
        season: Option<u16>,
        watched: bool,
    },
    /// Take a show's season out of the library, as [`LibraryRequest::Remove`] takes an item:
    /// what the box knows of the season's files goes, all of them or none; the files
    /// themselves are never touched, and a later scan that finds them adds them again, as
    /// new. `season` as for [`LibraryRequest::SetSeasonWatched`].
    RemoveSeason { show: ShowId, season: Option<u16> },
    /// Every poster and backdrop TMDB has for the item's title (a film's; an episode's or
    /// a show's item: the show's), to choose from: asked of TMDB now, and only for this.
    /// Answered once by [`LibraryEvent::Artwork`]. The pictures are fetched as each is asked
    /// for ([`LibraryRequest::Picture`]).
    Artwork { item: ItemId },
    /// The user's choice of the item's title's poster, backdrop or both (each one of
    /// [`ArtworkChoices`]'): kept when the title is fetched again. Answered by
    /// [`LibraryEvent::ItemChanged`] for each item of the title, or refused
    /// ([`LibraryError::NoPicture`]: not a picture of that kind).
    SetArtwork {
        item: ItemId,
        poster: Option<PictureId>,
        backdrop: Option<PictureId>,
    },
    /// Every title's artwork back to TMDB's default, the picture cache emptied and filled
    /// again (the module's comment, "Resetting the artwork"). Answered by
    /// [`LibraryEvent::ArtworkReset`], or refused.
    ResetArtwork,
    /// The library's database read whole, nothing changed (the module's comment, "Checking and
    /// repairing the database"). Answered by [`LibraryEvent::StoreChecked`], or refused.
    CheckStore,
    /// The library's database made anew from what reads of it, by a restart of the program.
    /// Answered by [`LibraryEvent::StoreRepairing`], then by the program started next with
    /// [`LibraryEvent::StoreRepaired`]; or refused.
    RepairStore,
    /// Scan every place now.
    Scan,
    /// The places, with what each holds.
    Places { id: QueryId },
    /// Says what a place holds.
    SetPlace {
        place: PlaceId,
        setting: PlaceSetting,
    },
    /// A picture, decoded to fit `max_width` by `max_height` (0: no limit that way), and
    /// never more than 3840 by 2160 (a 4K screen's) whatever is asked.
    Picture {
        id: QueryId,
        picture: PictureId,
        max_width: u16,
        max_height: u16,
    },
    /// A show's own item, with its seasons and episodes on the box ([`ShowEpisodes`]).
    Episodes { id: QueryId, show: ShowId },
    /// One item as it is now, with all its details (a title's page).
    Details { id: QueryId, item: ItemId },
    /// An Explore list (the module's comment, "Explore").
    Explore { id: QueryId, list: ExploreList },
    /// A film's or a show's details by its kind and TMDB id, for an Explore entry not in the
    /// library.
    ExploreDetails {
        id: QueryId,
        kind: Kind,
        tmdb_id: u64,
    },
    /// Films and shows by what the user typed, in the library and on TMDB (the module's
    /// comment, "Search"); a newer one supersedes it.
    Search { id: QueryId, query: SearchQuery },
    /// Ask the user's Radarr (a film) or Sonarr (a show) for a title by its TMDB id (the
    /// module's comment, "Requests to Radarr and Sonarr"). Answered once by
    /// [`LibraryEvent::TitleRequested`].
    RequestTitle {
        id: QueryId,
        kind: Kind,
        tmdb_id: u64,
    },
    /// Ask the user's Sonarr for some seasons of a show by its TMDB id (the module's
    /// comment, "Requests to Radarr and Sonarr"). Answered once by
    /// [`LibraryEvent::TitleRequested`] (`kind` [`Kind::Shows`]).
    RequestSeasons {
        id: QueryId,
        tmdb_id: u64,
        seasons: SeasonPick,
    },
    /// Whether Radarr and Sonarr answer with the settings' URLs and keys. Answered once by
    /// [`LibraryEvent::ArrStatus`] (refused [`LibraryError::Backlog`] or
    /// [`LibraryError::Busy`] when it can't be asked).
    ArrStatus { id: QueryId },
    /// What adding (or updating) Tern's notification entry on `app` would do, for the user
    /// to confirm; read-only. Answered once by [`LibraryEvent::ArrHookPreview`].
    ArrHookPreview { id: QueryId, app: ArrApp },
    /// Add Tern's notification entry to `app`, or update Tern's own: only at the user's
    /// confirmation of a preview. Answered once by [`LibraryEvent::ArrHookDone`].
    ArrHookInstall { id: QueryId, app: ArrApp },
    /// Remove Tern's own notification entry from `app`. Answered once by
    /// [`LibraryEvent::ArrHookDone`].
    ArrHookRemove { id: QueryId, app: ArrApp },
    /// A title's state on its instance (Radarr for a film, Sonarr for a show), read-only
    /// (the module's comment, "Requests to Radarr and Sonarr"). Answered once by
    /// [`LibraryEvent::ArrTitleState`].
    ArrTitleState {
        id: QueryId,
        kind: Kind,
        tmdb_id: u64,
    },
    /// `app`'s quality profiles and root folders, for the settings' editors; read-only.
    /// Answered once by [`LibraryEvent::ArrChoices`].
    ArrChoices { id: QueryId, app: ArrApp },
    /// What a film's or an episode's file is (the module's comment, "A file's
    /// information"): its container, streams and tracks, read from the file. Answered once by
    /// [`LibraryEvent::FileInfo`].
    FileInfo { id: QueryId, item: ItemId },
}

/// What the library tells a UI.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum LibraryEvent {
    /// The answer to [`LibraryRequest::Row`].
    Row {
        id: QueryId,
        row: Row,
        kind: Kind,
        items: Result<Vec<Item>, LibraryError>,
    },
    /// The answer to [`LibraryRequest::All`].
    All {
        id: QueryId,
        kind: Kind,
        sort: Sort,
        list: Result<List, LibraryError>,
    },
    /// The answer to [`LibraryRequest::Places`].
    Places {
        id: QueryId,
        places: Result<Vec<PlaceInfo>, LibraryError>,
    },
    /// The answer to [`LibraryRequest::SetPlace`]: the place as it is now.
    Place { place: PlaceInfo },
    /// An item as it is now: the answer to a mark, or its state changed as it played.
    Item { item: Item },
    /// A row of a kind changed: ask it again to show it.
    RowChanged { row: Row, kind: Kind },
    /// The full list of a kind changed (files came, went, or were recognised again).
    ListChanged { kind: Kind },
    /// A scan runs: its counts so far.
    Scanning { counts: ScanCounts },
    /// A scan has been through every place: its counts.
    Scanned { counts: ScanCounts },
    /// The item a [`LibraryRequest::Play`] plays under `session`, as the lists give it: the
    /// item asked, or for a show's item the episode the core chose. Sent once per `Play` that
    /// opens, just before the session's `Opening`; never for a refused `Play`.
    Playing { session: SessionId, item: Item },
    /// Where the episode playing under `session` has its title sequence and its credits, and
    /// the episode after it (the module's comment, "Up next"; boxed: an event stays small to
    /// move).
    Marks {
        session: SessionId,
        marks: Box<Marks>,
    },
    /// A request not carried out, and why.
    Refused {
        request: LibraryRequest,
        refusal: LibraryError,
    },
    /// The answer to [`LibraryRequest::Picture`].
    Picture {
        id: QueryId,
        picture: PictureId,
        image: Result<Image, LibraryError>,
    },
    /// A picture answered [`NotYet::Picture`] is there now: ask again.
    PictureReady { picture: PictureId },
    /// The answer to [`LibraryRequest::Episodes`] (boxed: an event stays small to move).
    Episodes {
        id: QueryId,
        show: ShowId,
        episodes: Result<Box<ShowEpisodes>, LibraryError>,
    },
    /// A show's seasons or episodes changed by a request for a season of it
    /// ([`LibraryRequest::SetSeasonWatched`], [`LibraryRequest::RemoveSeason`]) or for all of
    /// it (its item's [`LibraryRequest::SetWatched`], [`LibraryRequest::ClearResume`]): a view
    /// showing its [`LibraryRequest::Episodes`] asks again.
    EpisodesChanged { show: ShowId },
    /// The answer to [`LibraryRequest::Details`].
    Details {
        id: QueryId,
        item: ItemId,
        details: Result<Item, LibraryError>,
    },
    /// The answer to [`LibraryRequest::Artwork`]: [`LibraryError::NotYet`]`(`[`NotYet::Details`]`)`
    /// for an item not matched, [`LibraryError::Unreachable`] when TMDB can't be asked.
    Artwork {
        item: ItemId,
        choices: Result<ArtworkChoices, LibraryError>,
    },
    /// An item's details or artwork came (it was matched, matched again, or its artwork
    /// chosen): the item as it is now.
    ItemChanged { item: Item },
    /// The answer to [`LibraryRequest::ResetArtwork`]: the choices undone and the cache
    /// emptied; `titles` matched titles are being fetched again (their artwork comes with
    /// [`LibraryEvent::ItemChanged`]), `pictures` of the cache's files were removed.
    ArtworkReset { titles: u32, pictures: u32 },
    /// The answer to [`LibraryRequest::CheckStore`].
    StoreChecked { health: StoreHealth },
    /// The answer to [`LibraryRequest::RepairStore`]: the program restarts in a moment.
    StoreRepairing,
    /// How the repair at this start of the program went (said once, as the library opens):
    /// none for one that couldn't be done, the database then as it was.
    StoreRepaired { repair: Option<StoreRepair> },
    /// Where matching with TMDB stands: at most once a second while a round runs, and at
    /// each round's end (merged while they wait: only the latest matters).
    Matching { progress: MatchProgress },
    /// Ratings of titles of a kind came: the kind's rows are said changed too
    /// ([`LibraryEvent::RowChanged`]); a UI showing a full list of the kind or one title of
    /// it asks for it again (merged while they wait; a batch at a time, never one per title).
    RatingsChanged { kind: Kind },
    /// The answer to [`LibraryRequest::Explore`].
    Explore {
        id: QueryId,
        list: ExploreList,
        explore: Result<Explore, ExploreError>,
    },
    /// A list was fetched again (`error` none: ask it again), or couldn't be (what was kept
    /// stays; a list never had: asked again when a UI asks). Merged while they wait.
    ExploreChanged {
        list: ExploreList,
        error: Option<ExploreError>,
    },
    /// The answer to [`LibraryRequest::ExploreDetails`].
    ExploreDetails {
        id: QueryId,
        kind: Kind,
        tmdb_id: u64,
        details: Result<Box<Details>, ExploreError>,
    },
    /// An answer to [`LibraryRequest::Search`]: the whole list as it stands (the module's
    /// comment, "Search"); another with the same id follows while `tmdb` is
    /// [`TmdbSearch::Pending`].
    Search {
        id: QueryId,
        results: Result<SearchResults, LibraryError>,
    },
    /// The answer to [`LibraryRequest::RequestTitle`] or [`LibraryRequest::RequestSeasons`],
    /// with what it asked.
    TitleRequested {
        id: QueryId,
        kind: Kind,
        tmdb_id: u64,
        result: Result<RequestOutcome, RequestError>,
    },
    /// The answer to [`LibraryRequest::ArrStatus`]: each instance's state, and its
    /// notification entry's when it answered.
    ArrStatus {
        id: QueryId,
        radarr: ArrState,
        sonarr: ArrState,
        radarr_hook: Option<HookState>,
        sonarr_hook: Option<HookState>,
    },
    /// The answer to [`LibraryRequest::ArrHookPreview`].
    ArrHookPreview {
        id: QueryId,
        app: ArrApp,
        result: Result<HookPreview, HookFailure>,
    },
    /// The answer to [`LibraryRequest::ArrHookInstall`] or [`LibraryRequest::ArrHookRemove`].
    ArrHookDone {
        id: QueryId,
        app: ArrApp,
        action: HookAction,
        result: Result<(), HookFailure>,
    },
    /// The answer to [`LibraryRequest::ArrTitleState`], with what it asked.
    ArrTitleState {
        id: QueryId,
        kind: Kind,
        tmdb_id: u64,
        state: Result<TitleState, RequestError>,
        /// A show's seasons in their order (at most [`MAX_SEASONS`]); none for a film, when
        /// the state couldn't be told, or (Sonarr not having the show) TMDB couldn't be asked.
        seasons: Vec<ArrSeason>,
    },
    /// The answer to [`LibraryRequest::ArrChoices`].
    ArrChoices {
        id: QueryId,
        app: ArrApp,
        choices: Result<InstanceChoices, RequestError>,
    },
    /// A title was taken out of its instance (Radarr for a film, Sonarr for a show): a UI
    /// showing its state asks again ([`LibraryRequest::ArrTitleState`]). Merged while they
    /// wait.
    ArrTitleGone { kind: Kind, tmdb_id: u64 },
    /// A title's state on its instance changed (a file imported or deleted there, the title
    /// added): a UI showing it asks again. Merged while they wait.
    ArrTitleChanged { kind: Kind, tmdb_id: u64 },
    /// The answer to [`LibraryRequest::FileInfo`] (boxed: an event stays small to move).
    FileInfo {
        id: QueryId,
        item: ItemId,
        info: Result<Box<FileInfo>, LibraryError>,
    },
    /// Something Radarr or Sonarr fetched is in the library now (the module's comment,
    /// "Arrivals"): for a UI's discreet notice, on Home and over a file playing. Never
    /// merged; never for what an ordinary scan finds.
    Arrived { arrival: Arrival },
}

/// A film, or episodes of a show, that Radarr or Sonarr imported and the library now has
/// ([`LibraryEvent::Arrived`]).
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct Arrival {
    pub kind: Kind,
    pub tmdb_id: u64,
    /// The film's or the show's title as the library has it (TMDB's, in the library's
    /// language), without its year.
    pub title: String,
    /// The film's year, the show's first.
    pub year: Option<u16>,
    /// The first episode that came, by season and number (none for a film, or an episode
    /// known by its date only).
    pub episode: Option<(u16, u16)>,
    /// How many files of the title came together (1 for a film; a season's episodes
    /// imported within a few seconds are one arrival).
    pub count: u32,
    /// The library's item of the first file that came: opens or plays it as any item.
    pub item: ItemId,
    /// The title was asked for through Tern ([`LibraryRequest::RequestTitle`]) in the last
    /// [`REQUESTED_FOR`]: a UI says "Downloaded: <title>".
    pub requested: bool,
}

/// A title asked for through Tern counts as [`Arrival::requested`] this long.
pub const REQUESTED_FOR: Duration = Duration::from_secs(30 * 24 * 3600);
/// A file's information not read within this is answered [`ProbeError::TimedOut`].
pub const PROBE_WITHIN: Duration = Duration::from_secs(20);

/// The most library titles a search answers.
pub const SEARCH_LOCAL: usize = 30;
/// The most of TMDB's titles a search answers (those the library has left out first).
pub const SEARCH_REMOTE: usize = 20;
/// TMDB is asked this long after the last `Search` (typing on doesn't ask it).
pub const SEARCH_WAIT: Duration = Duration::from_millis(300);
/// The shortest query TMDB is asked about, in characters.
pub const SEARCH_TMDB_FROM: usize = 2;
/// TMDB's answers to this many queries are kept in memory for the run.
pub const SEARCH_KEPT: usize = 20;
/// The longest query, in characters ([`SearchQuery`] keeps no more).
pub const SEARCH_MAX_CHARS: usize = 256;

/// The most films, or shows, an Explore list has.
pub const EXPLORE_ITEMS: usize = 40;
/// How long the Popular list is kept before it is fetched again (when asked).
pub const EXPLORE_POPULAR_FOR: Duration = Duration::from_secs(4 * 3600);
/// How long a Top rated list is kept before it is fetched again (when asked).
pub const EXPLORE_TOP_FOR: Duration = Duration::from_secs(24 * 3600);

/// The notice TMDB's terms require where its data is shown (a UI's About), with TMDB's logo.
pub const TMDB_NOTICE: &str =
    "This product uses the TMDB API but is not endorsed or certified by TMDB.";
/// The credit IntroDB's licence asks for where its data is shown (a UI's About): episodes'
/// marks are partly its ([`Marks`]).
pub const INTRODB_NOTICE: &str =
    "Contains data from IntroDB (introdb.app), available under the ODbL.";
/// The most cast members an item's [`Details`] carries.
pub const MAX_CAST: usize = 20;
/// The most writers or directors a [`Details`] carries.
pub const MAX_CREW: usize = 10;

/// The most items a row carries, whatever its `limit`.
pub const MAX_ROW: u16 = 200;
/// The most items [`Row::TopOfYear`] (and [`Row::TopRated`]) carries, whatever its `limit`.
pub const MAX_TOP_OF_YEAR: u16 = 20;
/// The most items the full list carries ([`List::truncated`] beyond).
pub const MAX_ITEMS: usize = 10_000;
/// An item plays from this much before its resume point (to find the thread again).
pub const RESUME_BACK: Duration = Duration::from_secs(5);
/// The core records where a playing file is this often.
pub const SAVE_EVERY: Duration = Duration::from_secs(30);
/// A file played past this share of it (in percent) is watched...
pub const WATCHED_SHARE: u32 = 90;
/// ...or, if it is longer than [`WATCHED_LAST_ABOVE`], into its last this much, whichever
/// comes first.
pub const WATCHED_LAST: Duration = Duration::from_secs(180);
/// Only a file longer than this is watched by [`WATCHED_LAST`] (in a short one the last 3
/// minutes are much of it).
pub const WATCHED_LAST_ABOVE: Duration = Duration::from_secs(20 * 60);
/// A position before this leaves no resume point.
pub const NO_RESUME_BEFORE: Duration = Duration::from_secs(60);
/// A file shorter than this has no resume point at all (it plays from its start again).
pub const RESUME_FROM_LENGTH: Duration = Duration::from_secs(5 * 60);

/// What the core records for a file stopped at a position.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Recording {
    /// Where to resume.
    Resume(Duration),
    /// In its first minute: no resume point (any there was goes).
    NoResume,
    /// Watched: no resume point, one more play.
    Watched,
}

impl Recording {
    /// The core's rule (the module's comment) for `position` of a file of `duration` (none, or
    /// zero, when the file doesn't say: never watched by position then, and resumable by its
    /// position alone).
    pub fn of(position: Duration, duration: Option<Duration>) -> Recording {
        if let Some(d) = duration.filter(|d| !d.is_zero()) {
            if position >= watched_from(d) {
                return Recording::Watched;
            }
            if d < RESUME_FROM_LENGTH {
                return Recording::NoResume;
            }
        }
        if position < NO_RESUME_BEFORE {
            Recording::NoResume
        } else {
            Recording::Resume(position)
        }
    }
}

impl Recording {
    /// What the core records (the module's comment) at a record while the file plays (`end`
    /// none: a pause, every [`SAVE_EVERY`]) or at its `end`, for `position` of a file of
    /// `duration`: [`Recording::of`], except that only a stop the user asked records
    /// [`Recording::NoResume`] (none else: nothing is recorded).
    pub fn at(end: Option<End>, position: Duration, duration: Option<Duration>) -> Option<Self> {
        let user_stop = match end {
            Some(End::Finished) => return Some(Recording::Watched),
            Some(End::Stopped | End::Replaced) => true,
            Some(End::TvStandby | End::SourceLost | End::ModeGone | End::Failed(_)) | None => false,
        };
        match Recording::of(position, duration) {
            Recording::NoResume if !user_stop => None,
            r => Some(r),
        }
    }
}

/// Where a file of `duration` counts as watched: [`WATCHED_SHARE`] of it, or, for a file
/// longer than [`WATCHED_LAST_ABOVE`], its last [`WATCHED_LAST`] if that comes first.
pub fn watched_from(duration: Duration) -> Duration {
    let share = duration * WATCHED_SHARE / 100;
    if duration > WATCHED_LAST_ABOVE {
        share.min(duration.saturating_sub(WATCHED_LAST))
    } else {
        share
    }
}

/// Where a file resumed at `resume` starts playing.
pub fn start_at(resume: Duration) -> Duration {
    resume.saturating_sub(RESUME_BACK)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A query keeps its first characters, cut between two of them, however it is made.
    #[test]
    fn a_query_keeps_at_most_its_first_characters() {
        let short = "Harbour é".to_string();
        assert_eq!(SearchQuery::new(short.clone()).as_str(), short);
        let exact = "a".repeat(SEARCH_MAX_CHARS);
        assert_eq!(SearchQuery::from(exact.as_str()).as_str(), exact);
        // two-byte and four-byte characters past the most: cut at a character's start
        for c in ['é', '🌊'] {
            let long: String = std::iter::repeat_n(c, SEARCH_MAX_CHARS + 7).collect();
            let q = SearchQuery::from(long.clone());
            assert_eq!(q.chars(), SEARCH_MAX_CHARS);
            assert!(long.starts_with(q.as_str()));
            assert_eq!(SearchQuery::new(long), q);
        }
        assert_eq!(SearchQuery::default().chars(), 0);
    }

    #[test]
    fn the_recording_rule() {
        let film = Some(Duration::from_secs(7200));
        let s = Duration::from_secs;
        // 90 % of two hours is 6480 s, before its last 3 minutes (7020 s)
        assert_eq!(watched_from(s(7200)), s(6480));
        // 25 minutes (longer than 20): its last 3 minutes (1320 s) come before 90 % (1350 s)
        assert_eq!(watched_from(s(1500)), s(1320));
        // 20 minutes exactly, or ten: 90 % only, whatever the last 3 minutes say
        assert_eq!(watched_from(s(1200)), s(1080));
        assert_eq!(watched_from(s(1201)), s(1021));
        assert_eq!(watched_from(s(600)), s(540));
        // two minutes: 90 % still, not watched from the start
        assert_eq!(watched_from(s(120)), s(108));
        assert_eq!(Recording::of(s(30), film), Recording::NoResume);
        assert_eq!(Recording::of(s(59), film), Recording::NoResume);
        assert_eq!(Recording::of(s(60), film), Recording::Resume(s(60)));
        assert_eq!(Recording::of(s(6479), film), Recording::Resume(s(6479)));
        assert_eq!(Recording::of(s(6480), film), Recording::Watched);
        // ten minutes: 430 s is in its last 3 minutes, but it's no longer than 20: resumable
        assert_eq!(
            Recording::of(s(430), Some(s(600))),
            Recording::Resume(s(430))
        );
        assert_eq!(Recording::of(s(540), Some(s(600))), Recording::Watched);
        assert_eq!(Recording::of(s(1330), Some(s(1500))), Recording::Watched);
        // shorter than 5 minutes: never a resume point, watched at 90 %
        assert_eq!(Recording::of(s(200), Some(s(299))), Recording::NoResume);
        assert_eq!(Recording::of(s(270), Some(s(299))), Recording::Watched);
        assert_eq!(Recording::of(s(10), Some(s(100))), Recording::NoResume);
        // five minutes exactly: resumable past the first minute
        assert_eq!(
            Recording::of(s(200), Some(s(300))),
            Recording::Resume(s(200))
        );
        // no duration: never watched by its position
        assert_eq!(Recording::of(s(9000), None), Recording::Resume(s(9000)));
        assert_eq!(
            Recording::of(s(9000), Some(Duration::ZERO)),
            Recording::Resume(s(9000))
        );
        // at a record or an end: a resume point goes only at a stop the user asked
        let early = s(30);
        assert_eq!(Recording::at(None, early, film), None);
        assert_eq!(
            Recording::at(Some(End::Stopped), early, film),
            Some(Recording::NoResume)
        );
        assert_eq!(
            Recording::at(Some(End::Replaced), early, film),
            Some(Recording::NoResume)
        );
        let failed = End::Failed(crate::playback::Failure {
            kind: crate::playback::FailureKind::Unreadable,
            errno: Some(5),
        });
        for end in [End::TvStandby, End::SourceLost, End::ModeGone, failed] {
            assert_eq!(Recording::at(Some(end), early, film), None, "{end:?}");
            assert_eq!(
                Recording::at(Some(end), s(900), film),
                Some(Recording::Resume(s(900)))
            );
            assert_eq!(
                Recording::at(Some(end), s(7000), film),
                Some(Recording::Watched)
            );
        }
        assert_eq!(
            Recording::at(Some(End::Finished), early, film),
            Some(Recording::Watched)
        );
        assert_eq!(
            Recording::at(None, s(900), film),
            Some(Recording::Resume(s(900)))
        );
        assert_eq!(start_at(s(600)), s(595));
        assert_eq!(start_at(s(3)), Duration::ZERO);
    }

    #[test]
    fn an_item_says_its_kind() {
        let item = |title| Item {
            id: ItemId(1),
            title,
            year: None,
            state: UserState::default(),
            artwork: None,
            show: None,
            matched: MatchState::NotAsked,
            details: None,
            show_details: None,
        };
        let film = item(Title::Film {
            title: "Ten Lanterns".into(),
            edition: None,
            part: None,
        });
        assert_eq!(film.kind(), ItemKind::Film);
        let episode = item(Title::Episode {
            show: "Harbour Lights".into(),
            season: Some(1),
            episodes: vec![2],
            hint: None,
            aired: None,
        });
        assert_eq!(episode.kind(), ItemKind::Episode);
        assert_eq!(
            item(Title::Unknown { name: "x".into() }).kind(),
            ItemKind::Unknown
        );
        assert_eq!(
            item(Title::Show {
                name: "Harbour Lights".into(),
                episodes: 3,
                seasons: 1
            })
            .kind(),
            ItemKind::Show
        );
    }
}
