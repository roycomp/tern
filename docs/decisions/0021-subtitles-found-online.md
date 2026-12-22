# ADR-0021: Subtitles: off until asked for, and found online

2026-12-22. The user: subtitles built into the film and beside it are listed; more are searched for only
when "Get more subs…" in the player's subtitle list is pressed; only a language is picked, the rest is
automatic (the version that matches the film, so it is in sync), forced ones too; off by default.

## Decision

1. **Off by default** (`player.subtitles`, was Forced only): nothing shows, forced ones included, until
   the user picks something in the player or changes the setting. A value the user set stays.
2. **What is listed:** Off, Forced only, **Get more subs…** (after Off and Forced only, so it is always
   in sight), the file's own tracks, files beside it (also in a `Subs`, `Sub` or `Subtitles` folder beside it,
   and VobSub's `.idx` with `.sub`), those got online before.
3. **Nothing is asked online on its own.** Only that row, then a language, sends anything.
4. **The provider is OpenSubtitles.com** (its REST API): the only free one found that matches by the
   file's hash and says frame rate, forced, machine translated and trusted. SubDL may be a fallback later.
5. **The key** is an app key, handled as TMDB's: `library.opensubtitles_key` in Settings and on the setup
   page, or `TERN_OPENSUBTITLES_KEY` in the gitignored `build-options`; never in the repository. An account
   (name and password) is optional: it raises the free downloads a day (5 without, about 20 with). Without a
   key the row says what is missing.
6. **What is sent:** the file's hash (from 128 KB of it) and size, its TMDB id with season and episode, the
   language; the title only for a file with no TMDB id. Never the file's name or path, nor anything of the
   box; a generic `Tern v<version>` as User-Agent.
7. **The match:** the hash, then the same group, source and edition by the names, then source and edition,
   then frame rate, then trusted, then downloads. The names are compared on the box. Machine translations,
   several-disc ones and the wrong forced kind are left out. A file is checked before it shows: its last cue
   against the film's length and, where the film has a full track with timings, its cues against that
   track's, a constant offset or a frame rate's ratio corrected. At most 2 downloads a press.
8. **Forced or full** is one switch on the language list; full is the default.
9. **A wrong one:** picking the same language again gets the next best, never one already tried.
10. **Kept on the box** (`/storage/.cache/tern-shell/subtitles/`, a size limit, oldest out first), never
    beside the media; listed for that file from then on, and used without asking online again.

## Not taken

Matching by the sound (ffsubsync, alass): it reads the whole file over the share. Subtitles fetched ahead
of time or for a whole library: the user wants them only when asked for.
