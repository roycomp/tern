# Handoff: where work stands (2026-12-17, late evening)

Read [CLAUDE.md](../CLAUDE.md) first, then this, then [README.md](README.md). The journal
([journal.md](journal.md)) has each piece of work; [topics.md](topics.md) finds an entry by
topic; requests as the user worded them are in [requests.md](requests.md). A prompt for a
new session is at the end.

## Needs the user before anything else

0. **The Pi did not come back after the update to `4c5aea3-home` (2026-12-17, night)**, the
   second unanswered Pi after an update (`3c651df` was the first). The offline check found
   nothing in the image that blocks boot (journal, same date). Needs: power-cycle; what the TV
   shows; else reflash the known-good `*6c42117-home*` image from `target/` (or try another SD
   card). Nothing from `4c5aea3` has been seen on the Pi: media sources, the series view,
   backdrops, step 11.

1. **The Pi is unreachable.** After the update to `3c651df-home` (2026-12-17, early
   afternoon) it never answered again: no ping, no SSH. The offline check
   (`logs/2026-12-17-image-3c651df-check.md`) found that image differs from the last one
   that booted (`b0894d5-home`) only in `tern-shell` and the version strings: kernel,
   update script, network, SSH and units identical. Cause unknown (the update's install
   step, the SD card, a changed address, or the Pi being off). The user is to say whether
   it is powered and what the TV shows; then power-cycle, or reflash from `target/`.
   **Nothing built since `b0894d5` has run on the Pi.**
2. **History rewritten (2026-12-17); not pushed.** The user chose a rewrite and it is done and reviewed
   (journal: "The unpushed history rewritten"). Pre-rewrite hashes cited in the docs exist only on the
   local `backup/*` branches: delete those before any `git push --all`. Open: the user may want the
   "weekly limit" remarks and a quote naming two library-manager programs gone as well.

## Tern today

- **What it is:** `tern-shell` (Rust, `packages/tern/tern-shell/sources/`: `core/` and
  `ui/`, apart by ADR-0011) on a pinned LibreELEC, no Kodi. The image is built with
  `TERN_UI=home make image` (the GPU UI, Home) and installed with
  `tools/tern/pi.sh update <tar>`.
- **Playback:** 4K HDR HEVC with hardware decoding, refresh-rate and HDR switching,
  passthrough audio (TrueHD, DTS-HD, E-AC3), decoded audio, subtitles, CEC on HDMI0. The
  TV's standby and a change of input stop playback.
- **Library** (ADR-0013): the shares are scanned read-only; TMDB matches films and shows
  and gives details and artwork; everything is kept in a SQLite database and a picture
  cache on the box (schema 10; an older image cannot open it). Backdrop size is a setting
  (1080p by default); the cache's default is 2 GB.
- **Ratings** (new, 2026-12-17): IMDb and Rotten Tomatoes critics and audience from
  MDBList, by batch, refreshed after 6 days. Shown with icons of Tern's own (no
  trademarked logo is in the repository; the user has not yet said whether their own
  image should carry the real ones from a private folder).
- **Home** (`ui/home`, design in [ui/design.md](ui/design.md)): the **quad-bar** (top
  left: Search, Movies, TV, Explore) and the **clock bar** (top right: clock, Settings,
  Power), the user's names. Movies and TV tabs with a hero and rows; the full sortable
  list; the series view; a film's details screen with Options (watched, choose artwork,
  remove from the library); Settings; the player overlay; one cross-fade for every
  change of screen.
- **Explore** (new, 2026-12-17): a Movies/TV switch under the quad-bar; each half has a
  hero with Play and Details, Popular (TMDB) and Top rated by week, month, year or all
  time, ordered by the score chosen in Settings (MDBList's catalogue, with TMDB's
  discover as the fallback). A title in the library behaves as it does on Movies/TV;
  another opens a "Not in your library" screen.
- **Time zone:** set by `tern-timezone` from the box's public address (two lookup
  services; `considerations.md`, "Time zone lookups").

## State of the tree

- `main`, HEAD `6eb265e` plus this handoff's commit. 1351 tests pass (last run before the
  docs-only commits since `66ba209`); fmt and clippy clean.
- Newest image: `target/*15cad13-home.*` (same product code as HEAD). Last image known
  to boot: `*b0894d5-home.*`. Images are personal (keys, share mounts): never shared.
- One flaky test: `the_files_missing_for_30_days_go_after_a_round` (tern-host) times out
  about one run in six; not looked into.

## Session set-up (changed 2026-12-17, late evening; not yet tried in a fresh session)

- **Token economy** ([CLAUDE.md](../CLAUDE.md), [README.md](README.md#writing-the-knowledge-base-cheaply)):
  knowledge-base writes are shell appends in one or two calls, with no read first; the journal,
  topics, requests, considerations and logs are not read unless the user asks or earlier work
  must be referred back to (`grep -n`, then `sed -n 'A,Bp'`). Agents carry the same rule.
- **Smaller start:** agent descriptions and the README were cut, and `.claude/settings.json`
  sets `disableClaudeAiConnectors` (Gmail, Calendar, Drive, Docs off here; `/mcp` re-enables).
  The user should run `/context` in the new session to see what still takes the window. Not
  done: the account's skills list (about 30, none used by Tern) could be set `off` through
  `skillOverrides` in settings, whose format is unchecked; whether `claude-artifacts` is a
  connector and so now off is unknown.
- **Models:** the main session on a cheaper model works for this routine work (Sonnet 5.5
  wrote this session); use the specialists above for risky or large changes.

## Not yet seen on the Pi (everything since `b0894d5`)

When the Pi is back, install the newest image and read its journal for:
- the schema steps 9 and 10 applying; no restarts;
- `library: MDBList: … sources answered: …` (the name of the audience source; "a batch
  was refused" must not appear);
- whether MDBList's free tier answers `/catalog/movie` and `/catalog/show` (200, 202 or
  403) or the TMDB fallback is used; how the TV lists look (no genres are excluded, a
  show's window is its premiere);
- the backdrop size change keeping old backdrops until the new ones arrive;
- frame times on Explore and during the cross-fades (Settings › Interface › Debug
  overlay); the rating glyphs' cost in the shader.

Checklists: `logs/2026-12-17-core-ratings-explore.md`, `-core-ratings-explore-fixes.md`,
`-core-explore-tv.md`, `-home-ratings-explore.md`, `-home-explore-split.md`.

## Added 2026-12-17 (after the late-evening handoff)

Settings: hero rotation, time zone (follows `/storage/.config/tern-timezone`, empty =
automatic) and an on-screen keyboard for the TMDB/MDBList keys are built and reviewed
(`journal.md`, "Settings: hero rotation..."). Key events are no longer logged by name
(`TERN_TRACE_KEYS`). Pushed to GitHub once by the user's leave: `7db0fab`; later commits are
local. Open: real-keyboard letters need character events in `tern-api`; no "Remove key" item
(user's call); frame time of the keyboard and zone list untried on the Pi; delete the
`backup/*` branches before any `git push --all`.

Also built 2026-12-17: Top of the last 12 months and the Rating sort (IMDb users' score), and
Search (live; the library's titles and TMDB's; OK opens the info screen, Play key plays a
local result). Open for the user: Play key on results, Back's target, the look, whether the
ranking follows `explore.top_rated_by`, a minimum vote count, a midnight refresh; `afb611f`
mixes core and UI (ADR-0011). Still not seen on the Pi, like everything since `b0894d5`.

## Next, in order

1. The two items under "Needs the user" (both still open: the user has not answered either).
2. The Pi checks above; fix what they show.
3. Asked for and not built yet:
   - "Top of the last 12 months" rows on Movies and TV and the Rating sort in the full
     list (the core still answers `NotYet(Ratings)`; ratings now exist);
   - ratings on the series view wherever facts are shown (check what Home shows today
     before building);
   - the Search tab (keyboard on the left, live results on the right);
   - a details screen for series and episodes; extras on a title's page;
   - Settings: a time-zone switch, the hero's rotation time, entering the TMDB and
     MDBList keys with an on-screen keyboard;
   - a fallback to the text UI when the GPU UI fails.
4. Open design points the user has been asked or should be: where the Folders row lives
   (it is the last row of both Explore halves, the only way to the folder browser); the
   dimmed Play on Explore taking focus; the hero's logo fading under the switch when the
   rows rise; TV vote floors and genre filtering on Explore.
5. Performance: which Home screens cost 18 to 27 ms of GPU a frame (the overlay's "GPU by
   pass" line, from the user); picture uploads on the main thread.
6. Parked: the TrueHD resume delay; glass over live video (about 20 ms a frame); the
   "late" frame accounting; the FFmpeg decoder bug report
   (`logs/2026-12-14-ffmpeg-decode-queue-patch.md`).

## Reviews

Two reviewer passes on 2026-12-17 (`logs/2026-12-17-review-owed.md`,
`-review-ratings-explore.md`); their blocking and should-fix findings are fixed, except
the history rewrite (above) and commit-message style. Left open: `ui.sort.*` declared as
a percent. TV Explore and Home's Explore split (`12cb8b1`, `368e550`, `15cad13`) have had
no reviewer pass.

## How the work is done

- Rules: [CLAUDE.md](../CLAUDE.md). The Pi is read-only except
  `tools/tern/pi.sh update`; never push; Tern never writes to a share; no secrets or
  private details in the repository (`docs/private.md` and `docs/logs/` are gitignored).
- The team and its models: [README.md](README.md#project-subagents). Each agent run's
  tokens go in the local `logs/agent-usage.tsv`.
- A round: brief the agent that fits (the core first, as its own commit, then the UI);
  check fmt, clippy and the full tests yourself; look at the UI's renders
  (`tools/tern/cargo.sh run -q -p tern-home-ui --example shot -- <scene>`); journal;
  privacy grep on the staged diff; commit; build; before installing, save the Pi's
  journal and check it is idle. The reviewer for risky changes only.
- Writing the knowledge base: shell appends only, no read first, and the journal, topics,
  requests and logs are not read unless asked or needed to refer back
  ([CLAUDE.md](../CLAUDE.md), [README.md](README.md#writing-the-knowledge-base-cheaply)).
- How to reach the Pi: `docs/private.md`.

## A prompt for a new session

```
We're continuing work on Tern, my LibreELEC-based OS for the Raspberry Pi 5 with its own
Rust program tern-shell (this repo, branch main). CLAUDE.md is already loaded; read
docs/handoff.md, and open docs/README.md only when you need its rules on agents, checking or
writing the knowledge base. Follow every rule they set: the Pi is read-only except installing
an update with tools/tern/pi.sh update, never push, never print or commit my API keys or
any detail of my setup (those live only in the gitignored docs/private.md, docs/logs/ and
.libreelec/options), log requests in docs/requests.md and work in docs/journal.md, and
delegate to the project's subagents as docs/README.md describes, logging each run's
tokens in docs/logs/agent-usage.tsv.

Start with the two items under "Needs the user" in docs/handoff.md: tell me what you need
from me about the Pi, and ask me whether to rewrite the unpushed commits before I push.
Then summarise what is next from the handoff and ask me which to do.
```
