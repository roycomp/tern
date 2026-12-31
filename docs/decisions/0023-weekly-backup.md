# 0023: A weekly backup, restored in parts

2026-12-31. Status: accepted. Asked for by the user after the box's card damaged the library's
database (2026-12-30): once a week, two kept, restorable in parts, only what can't be had from
the internet again, titles gone or come since then accounted for.

## Decision

1. **What is in it**, in five parts, each restored by itself:

   | Part | Holds |
   |---|---|
   | Watched | per title: watched, times and last played, where it was left; and every title known then, so "not watched" is known too; the marks that wait for a title |
   | Settings | the store's lines that this version uses, but what the box is or learns (`setup.done`, `cache.*`); the keys and accounts among them, those that came with the image too ([0010](0010-settings-store-and-auto.md), "Kept through updates"); the time zone; whether the start waits for the network |
   | Sources | the box's list of media sources and their passwords |
   | WireGuard | its config, and whether it was on |
   | Library | artwork picked (TMDB's path, not the picture), when each file was added, a folder's kind, titles asked for |

   Left out: pictures, details, ratings, IntroDB's data (fetched again); Radarr's and Sonarr's
   entries for Tern (Settings makes them again); SSH's password and keys.
2. **Where and how.** `/storage/.config/tern-shell/backups/`, mode `0700`, a file each, mode
   `0600`, since they hold keys and passwords; never on a share. One file a backup, text, a
   format version, each part with its own checksum: a card that gives back wrong data spoils
   a part, not the backup. Written beside, flushed, read back and checked, then renamed.
3. **When.** The newest is 7 days old, or there is none: made in the background, not while a file
   plays, a scan runs or the clock isn't set. The oldest goes only after the new one was
   read back whole. Not made, and nothing removed (`Held`): the database is damaged; nothing is
   marked though a backup kept has marks; it couldn't be written. Also at once when the user
   asks, whatever the newest's age, by the same rules: it counts as any other, so the oldest goes
   for it and the next weekly one is a week after it. Refused while a file is open, the library is
   scanned, another is being made or a restore or a repair runs; the box doesn't sleep before it
   is made.
4. **Restoring watched marks.** A title is known by its file's path, else by TMDB's id (season
   and episode), else by its name and year. Every title the backup knew is as it was then, also
   what was watched since; a title added since keeps its marks. The marks of a title not in the
   library wait in the database without limit, are in later backups, and are put on it once it
   is found and known again, unless it has marks of its own by then.
5. **Restoring the rest** goes by the ways the phone's setup page saves by, so nothing new
   writes a setting, a source or a config. Restoring WireGuard never switches it off. The
   settings are put in order as at a start (0010): what this version doesn't use is left out, and
   what the backup lacks and the image has is taken from the image at once.
6. **On the screen:** Settings, System, Backup: the backups by date, the parts ticked, what the
   marks' restore would do, OK twice.

## What it doesn't do

The backups are on the box's own card: they help against a damaged database, a mistake or a
reset, not a card that fails whole. For that they are to be copied off it (over SSH; put back in
the same folder of a new box, Tern finds them).
