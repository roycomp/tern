# 0016: Radarr and Sonarr tell Tern about imports and deletions

Status: accepted 2026-12-18 (the user: Radarr and Sonarr "tell tern when a movie has been
downloaded and imported ... so tern can automatically add the title to its library too. same
goes for if i delete a title"; "the simplest config requiring the least manual
configuration"; "this should require confirmation from the user to allow tern to install the
connection helpers on sonarr and radarr. it should not happen automatically when
radarr/sonarr addresses and apis are entered into tern ... tern should also add as many
checks to make sure its adding the connection addons as safely as possible").

## Context

ADR-0015 lets Tern request titles; the library only learns of a fetched title at its next
scan (daily, at start, or "Update library"). Radarr and Sonarr can call an HTTP URL on their
events (a "Webhook" connection under Settings → Connect), and keep a history Tern can read
with the key it already has. Facts of their APIs (Radarr v5+, Sonarr v4.0.5+):
`docs/logs/2026-12-18-arr-webhooks-reference.md` (local).

## Decision

1. **The files on the share stay the truth.** An event never deletes or writes anything on a
   share and never adds a row by itself: it makes Tern look at the folder it names (a
   targeted scan). The worst a forged event can do is cause a rescan of a folder.
2. **Catch-up, read-only, always on** while an instance is set up (address and key): at
   start, at wake and every 5 minutes, `GET /api/v3/history/since` for imports, renames and
   file deletions after the last one handled (kept on the box; the first time: from now, no
   replay of old history). Whole titles deleted leave no history: once an hour (and at
   start) Tern compares the instance's titles (`GET /movie`, `/series`: ids and whether a
   file is there) with its own, and looks at the folders of those gone.
3. **The notification ("Tern" connection), only after the user confirms.** Entering an
   address and key changes nothing on the instance. Settings offers "Let Radarr tell Tern
   about new and deleted files"; picking it shows exactly what will be added (an entry named
   for the box, `Tern (<the box's name>)`, a Webhook to the box's address, the events) and
   adds it only on "Add".
   Updating it (the box's address changed, the entry was altered) and removing it are asked
   the same way, in Settings or on the phone's setup page (ADR-0017). No code path in the
   core installs, updates or removes an entry except an explicit request from a UI or a button
   of that page.
4. **Checks before anything is written to an instance** (each must pass, else nothing is
   written and the reason is shown):
   1. `GET /system/status`: the key is accepted and `appName` is the app the setting is for
      (Radarr for `radarr.url`), at least the minimum version (Radarr 5.0, Sonarr 4.0.5).
   2. The box's address for the URL is the local address of Tern's own connection to the
      instance, and must be a private one (IPv4 RFC 1918 or IPv6 ULA).
   3. `GET /notification`: Tern's own entry is found by the marker in its URL (its path,
      `/tern/<the box's id>/radarr` or `/sonarr`; the id random, kept on the box), never by
      name alone. An entry that isn't Tern's is never
      changed or removed; a name clash with one stops the install. A box set up again on a new
      card has a new id, so its own old entry is such a one: the message says to delete it there.
   4. The entry is built from the instance's own `GET /notification/schema` Webhook template:
      only the name, URL, method (POST), username and password, and the event switches are
      set (films: import, upgrade, rename, file deleted, film deleted; shows: likewise with
      series deleted; everything else off, `onImportComplete` included); other fields keep
      the template's values; `tags: []`.
   5. `POST /notification/test` first: the instance must answer success **and** Tern must
      have received that authenticated Test event. The instance tests the URL again when it
      creates or updates the entry (`forceSave` doesn't skip that), so the listener runs
      from before the test until the install ends.
   6. Create (or update Tern's own entry by its id), then read it back and compare; if it
      differs, Tern removes the entry it has just made and reports it.
   7. Removal reads the entry by id first and deletes it only if the marker is Tern's.
5. **The listener on the box** runs only while an entry is installed or an install is under
   way: HTTP on one fixed port, **8376** ("TERN" on a phone keypad), `POST` to the path of
   its marker only; HTTP Basic (user `tern`) with a random password per instance (32 random
   bytes, a secret on the box, never shown or logged); the sender's
   address must be the one the confirmed Test came from; body at most 1 MiB, 5 s per
   request, one at a time; anything else is refused without detail. Only the events above
   are read; others (and `Test` outside an install) are ignored.
6. **What an event does.** The instance's path is mapped to a place by matching its last
   folders and file name against the places (learnt once per instance, checked each time).
   Import: the folder is scanned a few seconds later (again later if the share doesn't show
   the file yet), the title matched by the instance's TMDB id (Sonarr: TVDB/TMDB). Upgrade and
   rename: the new file is added and the old one's watched mark, play count, last played
   and resume point are carried over to it (`user_state` is per file). File or title
   deleted: a row goes at once (not after the 30 days kept for offline places) only if its
   place is reachable and the file is really gone. A title removed with its files kept stays
   in Tern.

7. **What the box keeps and shows.** The box's id and, per instance, the secret, the entry's
   id, the address the confirmed Test came from and the URL installed are the core's state
   (a file of its own on the box, mode 0600), not settings. A UI asks `ArrHookPreview`
   (what would be added: name, URL without the password, events, the instance's name and
   version), then `ArrHookInstall` or `ArrHookRemove`, each answered once with done or the
   check that stopped it. `ArrStatus` gives each entry's state: not installed, installed,
   needs updating (the box's address changed, the entry altered in the instance, or calls
   from another sender), missing (removed in the instance), or unsupported (too old).
   Events a Sonarr names by a TVDB id alone get their TMDB id from TMDB's
   `/3/find/<id>?external_source=tvdb_id`; the ids an instance gave are kept with each file
   so a later recognition keeps them.
8. **The UIs hear of it too:** each event naming a title's TMDB id (a show's found by its
   TVDB id first) sends `LibraryEvent::ArrTitleGone` (the title deleted) or
   `ArrTitleChanged` (a file imported or deleted), and each hourly reading of the titles
   sends them for the titles missing, new or whose file came or went since the last reading
   of the run (at most 50 a time), so a UI showing a title's state (ADR-0015, 6) asks again.
9. **Arrivals** (2026-12-18): a row an import (not an upgrade) adds to its folder's scan is
   said once, `LibraryEvent::Arrived { arrival }`, when its title is matched (else after
   10 min by its file's name and the instance's TMDB id); a title's rows that came within
   8 s of each other are one arrival with a count and the first episode; `requested` when
   the title was asked for through Tern in the last 30 days (`RequestTitle`, kept in
   `arr-requested.conf` beside the entries' state, mode 0600). Ordinary scans say nothing.
   What an instance tells is carried out on a thread of its own at nice 19, also while a
   file plays (the whole scans still wait), and the TMDB thread goes on while an arrival
   waits for its title, so the notice comes over the video too.

10. **When the coming episodes air** (2026-12-29): with Sonarr's titles, hourly, its calendar
    too (`GET /api/v3/calendar`, 9 days back to 120 on; read-only): each episode's time by
    its show's TMDB id, for TV's Continue to say when the next one comes in the box's own
    time zone (TMDB has only the day where the show is from).

11. **Titles put right by the instance** (2026-12-31, `tern-library/src/arr/rematch.rs`): when an
    instance's title list is read, a file whose own match differs from the title the instance
    has its folder under takes the instance's. A name with an id of its own keeps it, and so
    does a show whose name or folder gives a year in which a title of that name began: Sonarr's
    source keeps a show and its later revival as one, TMDB has two. Marks and resume points are
    a file's, and stay.

## Consequences

- Without the notification, new titles show up within about 5 minutes (catch-up); with it,
  within seconds.
- Events the instance couldn't deliver (box off or asleep) are not resent; the catch-up and
  the scans cover them.
- A box that changes address shows "Needs updating" for its entry until the user confirms.
- An instance whose webhooks come from a different address than the confirmed Test (a
  container network change) is refused until the entry is updated.
