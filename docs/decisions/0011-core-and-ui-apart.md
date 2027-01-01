# ADR-0011: A core and a UI, apart

- **Status:** draft, 2026-12-13, for the user to accept. The two parts and their rules are
  the user's (requests, 2026-12-12); everything under "Decision" is Claude's proposal, from
  `docs/logs/2026-12-13-core-ui-split-survey.md`. Six points are open for the user ("Open
  for the user", below); each has a default the work proceeds on.
- **Builds on:** ADR-0008 (one program of Tern's own), ADR-0010 (settings).

## Context

The user wants Tern in two parts, a core and a UI:

- changing the UI needs no edit to the core;
- the core is fully functional by itself, with a plain text interface, as `tern-shell` is
  today;
- the UI is not "editable or customisable while the system is running": "everything will
  be baked in at build time";
- the repository shows the two parts;
- the core exposes as much as it can, and what a UI doesn't put in the user's hands, or
  use itself, is tied off on the UI's side.

Claude's assumption about the UI to come, not part of that request: it is drawn on the GPU
with the liquid-glass look the user asked for when Tern still ran on Kodi, at the display's
rate, and may blur or bend what is behind it, video included. For Tern's own program the
user has said only "a proper nice, smooth and performant ui".
The boundary is chosen so that such a UI is possible; nothing below commits to it.

Today the two are tangled (survey, section 1). The UI crate owns the settings' state and
decides when they are saved and applied; the wording and places of the settings page, and
Kodi's rows, sit in `tern-core`; the binary's main loop holds the UI's state and builds its
views, and the display thread paints the text; browsing shares lives in the UI crate; the
player's status carries overlay sentences, and nothing announces play, pause or stop.

Facts that bound the choice (survey, 3.1): one process holds the display and makes the one
atomic commit that carries video, subtitles and UI, so whoever plays video owns the commit;
a UI buffer the GPU hasn't finished delays that commit and the video frame in it; Mesa's
V3D driver can sample the decoder's frames; release builds abort on a panic.

## Decision

1. **One process, two parts, a boundary of messages.** The core stays a set of library
   crates. A new crate, `tern-api`, is the whole boundary: requests from the UI, events and
   snapshots from the core, the settings' schema, typed errors, and handles for the UI's
   plane. What crosses is owned plain data, never shared references; the only handles are
   file descriptors (UI buffers, the video tap) and the plane. In the process the transport
   is two bounded channels and a wake fd; a socket could replace them later without
   changing either side.
2. **The core owns** the main loop, the display and every plane, the one commit, the
   player, input devices and CEC, the settings (state, store, detection, when they apply),
   browsing, and the policies of a media box (what a TV standby does, what happens at a
   file's end). It has a default for every policy, so it is complete with no UI decision.
3. **A UI** is a crate that depends on `tern-api` and nothing else of Tern's. The core
   starts it on a thread of its own and gives it a `Core` handle and a plane to draw on:
   CPU buffers for the text UI, GPU buffers with fences for a GPU UI, and a tap on the
   video frame for glass. All wording, layout, focus and key meanings are the UI's.
4. **The text UI is the core's own front end** and the reference use of the API. It is
   built on `tern-api` only, like any UI, and lives with the core.
5. **Chosen at build time.** The binary names its front end by a build option (`TERN_UI`,
   default `text`; `home` since 2026-12-22, the user: `make image` builds Tern with its UI, the
   core's alone by an option); nothing is loaded or swapped at run time.
6. **Tied off on the UI's side.** The API lets a UI set every policy and setting the core
   has. A UI that doesn't offer one to the user either leaves the core's default or pins a
   value when it starts; neither needs a core edit.
7. **Kept apart mechanically.** A test reads the workspace's manifests and fails if a UI
   crate depends on a core crate other than `tern-api`, or a core crate on a UI crate; the
   reviewer flags UI wording added to the core, and Mesa linked by a core crate. (A commit
   may edit both sides: one commit a round, the user, 2026-12-30.)
8. **Layout.** One LibreELEC package, one Cargo workspace, one binary:

   ```
   packages/tern/tern-shell/sources/
     core/   tern-core, tern-display, tern-media, tern-input,
             tern-host (new: the runtime now in the binary),
             tern-api (new: the boundary), tern-text-ui (was tern-ui)
     ui/     the real UIs (later tern-glass-ui), on tern-api only
     tern-shell/   the binary: arguments, and the front end it names
   ```

9. **Order of work** (survey, section 5), each step reviewed, building and passing: the
   layering test; the mechanical move; `tern-host` out of the binary; browsing into the core
   with typed errors; `tern-api`'s types; settings owned by the core, the page's wording and
   Kodi's rows into the text UI; player sessions and events; structured status and track
   lists; the `Ui` trait and thread; then the tightening. (The last two changed places on
   2026-12-13, so the status has its API shape before a channel carries it; the journal's
   step numbers keep the first order: step 9 is the status, step 8 the thread.) The GPU
   prerequisites (GPU buffers with fences, flip times, the video tap, Mesa in the image, a
   minimal GLES front end measured on the Pi) are a step of their own, with their own
   decision.
10. **The team.** `shell-dev` keeps the core's runtime, input, the API and the text UI;
    `media-dev` the playback, display and plane parts of the API; a new `ui-dev` owns
    `ui/*` and never edits `core/`; `os-dev` the build option and Mesa. The binary crate,
    which names the front end, is `shell-dev`'s; `--play`'s code is `media-dev`'s.
    The agent files changed with the move (2026-12-13).

## Open for the user

Each has the default the work proceeds on; all can be reversed before the step that
depends on them.

1. **"Tied off":** default as in point 6 (the core keeps a default for every policy; a UI
   overrides or pins). The other reading: the core does nothing unless a UI tells it.
2. **Does a GPU-UI image keep the text UI?** Default: yes, as the fallback when the GPU UI
   can't start, and for diagnosis.
3. **Kodi's and LibreELEC's settings rows** (ADR-0010's exception): default: only on the
   text UI's page; the real UI shows Tern's own settings.
4. **One process or two:** default one (ADR-0008); a UI crash ends playback, and the
   program restarts after 2 s.
   Two would keep playback through a UI crash, at the cost of a protocol and a second
   service.
5. **Where the split shows:** default inside the package (`sources/core`, `sources/ui`).
   The other place is the repository's root, which needs more build machinery.
6. **Keyboard letter keys:** default: the core maps keys to named actions and a UI may
   replace the map through the API.

## Consequences

- A UI can be replaced, or a second one added, by writing a crate under `ui/` and naming
  it at build time; the core's tests and its text UI keep working throughout.
- The core gains about 4 000 lines of new or edited code and 5 000 moved, in ten commits,
  before any GPU work; no behaviour should change for the user until the real UI arrives.
- The API is designed with one consumer at first. The glass UI's needs (animation timing,
  images and fonts, the video tap, text entry) are listed in the survey so they are
  designed in, not found later.
- A GPU UI shares the video's commit: an unfinished UI frame would delay a video frame.
  The plane's contract (fences, a deadline before the commit) has to prevent it, and only
  the Pi can measure it.
- Mesa (about 17 MB unpacked) enters the image only with a GPU UI.
- A UI panic still ends playback (one process); the text UI as fallback limits the harm.
