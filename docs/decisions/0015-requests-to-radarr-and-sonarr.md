# 0015: Titles not in the library are requested from the user's Radarr and Sonarr

Status: accepted 2026-12-18 (the user: from Explore and from search results, a title not in
the library can be requested from the user's own Radarr (films) or Sonarr (shows); "the
path to the radarr/sonarr instances should be something the user sets in the settings ...
the radarr/sonarr lan ip addresses as well as their api keys ... either the tmdb or imdb id
would be used to tell sonarr/radarr which title to fetch").

## Context

Explore and search show TMDB's titles beside the library's. A title the library lacks could
only be looked at. Many users run Radarr and Sonarr on their LAN to fetch titles onto the
shares Tern reads; they take a title by its id over an HTTP API (v3) with an API key.

## Decision

1. **Settings, section "Requests"** (the core's, as the library's): `radarr.url` and
   `sonarr.url` (`TextRule::ArrUrl`: empty is off; else `http://` or `https://`, a DNS name,
   IPv4 or `[IPv6]` host, an optional port and base path of safe characters; no user info,
   query, fragment, space or control character; at most 200; kept less a trailing `/`),
   `radarr.api_key` and `sonarr.api_key` (secrets, shown "set (…last 4)"),
   `*.quality_profile` and `*.root_folder` (`TextRule::Plain`, by name or path; empty: the
   instance's first), `*.search_on_add` (on by default). Films are added with
   `minimumAvailability: released`; shows with season folders, every season monitored.
2. **The ids:** Radarr gets the film's TMDB id; Sonarr the show's TVDB id, asked of TMDB
   (`/3/tv/<id>/external_ids`). Nothing else leaves the box: no title, no path.
3. **The API** (`tern_api::library`): `LibraryRequest::RequestTitle { id, kind, tmdb_id }`
   answered once by `LibraryEvent::TitleRequested` (`RequestOutcome::{Added, AlreadyThere}`
   or a `RequestError`), and `LibraryRequest::ArrStatus { id }` answered by
   `LibraryEvent::ArrStatus` (an `ArrState` per instance) for the settings page.
4. **The HTTP** goes only to the configured host and port: plain TCP or TLS (FFmpeg's on the
   Pi, checked against the image's CA bundle), the key in `X-Api-Key`, 10 s per call, no
   redirect followed, answers at most 1 MiB, on a thread of its own (`library-arr`), one
   request at a time (another meanwhile: `Busy`). Logs name the host and port of a failure
   only; never the key, a URL's path, a title or an instance's message.
5. **The library doesn't change** when a title is requested: it shows up once the instance
   has fetched it and a scan finds its files. Tern still never writes to a share.
6. **A title's state is the instance's own** (the user, 2026-12-18: "show radarr's real
   state"), asked each time a UI shows it, never Tern's memory of a request:
   `LibraryRequest::ArrTitleState { id, kind, tmdb_id }` answered once by
   `LibraryEvent::ArrTitleState`, a `TitleState` (not there, unmonitored, wanted,
   downloading with its percentage and time left, downloaded; a show's episode files of its
   episodes) or a `RequestError`. One or two GETs (Radarr: `/movie?tmdbId=`, then
   `/queue/details?movieId=` when it has no file; Sonarr: `/series?tvdbId=`, then
   `/queue/details?seriesId=`); one state asked at a time (another: `Busy`), a
   `RequestTitle` going first. `ArrTitleGone` and `ArrTitleChanged` (ADR-0016) tell a UI
   to ask again.
7. **Pick lists for the profile and folder settings** (the user, 2026-12-18): when the user
   edits `*.quality_profile` or `*.root_folder`, a UI asks `LibraryRequest::ArrChoices`
   (`GET /qualityprofile`, `GET /rootfolder`) and shows them as a list; the setting still
   keeps the name or path chosen, empty for the instance's first.

8. **A show's seasons** (the user, 2026-12-18: "only request a specific season if i just
   want to try it out first ... a 'request more' button ... options of any seasons which
   are not fully downloaded ... an 'all' option"): `LibraryRequest::RequestSeasons { id,
   tmdb_id, seasons: SeasonPick::{All, Only(numbers)} }`, answered by `TitleRequested` as
   a `RequestTitle`. Sonarr not having the show: added with only those seasons monitored
   (the specials only if picked, `monitorNewItems: none`, each episode following its
   season's flag), searched when `sonarr.search_on_add` is on; `All` is the whole show's
   request. Sonarr having it: `GET /series/<id>`, those seasons (and the show) set
   monitored, nothing else of the object changed, `PUT` only when a flag changed, read
   back, then `SeasonSearch` per season (at most 5; more, or `All`: `SeriesSearch`) when
   the setting is on. Nothing is ever unmonitored or deleted. `ArrTitleState`'s answer
   carries a show's seasons (`ArrSeason`: number, specials, episodes Sonarr counts, all it
   lists, files, monitored, downloading, `complete`), Sonarr's, else TMDB's (one more GET
   of TMDB, kept an hour) while Sonarr hasn't the show; a season not `complete` is one to
   offer under "Request more". Seasons go by Sonarr's (TVDB's) numbers, which TMDB's match
   for most shows. `All` sets `monitorNewItems: all` too (on an add, and on a show Sonarr
   has, in the same read-modify-`PUT`; an `Only` add sets `none`). That an add with no
   `addOptions.monitor` makes each episode follow its season's flag is proven against the
   fake only: to be confirmed on a real Sonarr.

## Consequences

- An instance served over `https://` with a self-signed certificate, or by IP address, is
  unreachable (the certificate is checked by name against the CA bundle): such a setup uses
  `http://` on the LAN or a name with a valid certificate.
- A title Radarr or Sonarr already has is `AlreadyThere`, not an error, so a UI can mark it.
- A title removed in the instance (while downloading or after) shows as not there the next
  time a UI asks, and at once when the instance told the box (ADR-0016).
- A show whose TMDB and TVDB season numbers differ (some anime, some long-running shows)
  may offer a season Sonarr numbers otherwise: the request answers `NoMatch` when Sonarr
  has none of the numbers picked.
- The UIs place the settings and the request action; the GPU UI follows the API.
