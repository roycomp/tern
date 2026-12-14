# ADR-0012: What a GPU UI needs from the image and the core

- **Status:** accepted in its three open points by the user, 2026-12-14 ("Settled by the
  user", below). The rest under "Decision" is Claude's proposal, from sources read and
  nothing measured (`docs/logs/2026-12-14-gpu-prerequisites-reference.md`, local). A spike
  on the Pi comes first and may change it.
- **Builds on:** ADR-0011 (a core and a UI apart; this is its step 11), ADR-0008.

## Context

Tern's text UI is drawn in software into a buffer the core lends, on a plane above the
video, and goes out in one atomic commit with the video frame. The real UI is to be drawn
by the Pi 5's GPU (V3D) and wants a glass look: panels that blur and bend what is behind
them, the playing video included. Four things have to exist before such a UI can be
written, and each has a cost that only the Pi can measure:

1. the GPU's libraries in the image;
2. a way for the UI to draw into what the display shows;
3. a rule that keeps a slow UI frame from delaying a video frame;
4. a way for the UI to see the video, for glass.

## Decision

### 1. Mesa, only in a GPU-UI image

LibreELEC's own `mesa` recipe, unchanged, as a dependency of `tern-shell` only when the
build option names a GPU front end. It gives GLES 3.1 on V3D with the extensions needed,
without LLVM, X11 or Wayland, for about 3 MB more in the image. A text-UI image stays as
it is. The bindings to EGL and GLES are `unsafe` code in the UI's binding module; none of
it is in the core (the layering test).

### 2. The core lends the buffers; the UI renders into them

The core allocates the UI plane's buffers (1920x1080, with alpha, three of them), as it
does for the text UI, and lends them through the API. The UI wraps each once as a render
target and draws into it off screen. The core keeps the display and the commit; the UI
never opens the display.

- The UI is always drawn at 1080p; the display's scaler brings it to a 4K mode, as now.
- A rule for UI authors: never read back from these buffers (each read costs a full-frame
  copy). The UI keeps its own off-screen targets for blur.

### 3. Only finished UI frames are shown

The UI hands back a buffer with a fence that signals when the GPU has finished it. The
core looks at the fence without waiting: a finished buffer goes into the next commit, an
unfinished one waits and the previous UI frame stays. A video frame is never held for
the UI. The UI times its motion from the display's own flip timestamps, so it runs at the
display's rate (24 Hz under a film).

A UI that is late shows as a counter of late UI frames, never as a video fault.

### 4. The video tap, for glass

While a panel is over video, the core lends the UI the video frame about to be shown.
The UI draws it once, small, into a backdrop of its own (with the HDR mapping in that
draw), and blurs from the backdrop. The frame is held until that draw has finished.

- This is the expensive part: the GPU converts the whole frame before sampling it. At 4K
  24 Hz it should fit; 4K 60 Hz HDR is the tight case.
- The aim is glass that reacts to the video under it, refraction included, on every
  frame. If the Pi can't afford it, the step down is the user's: the effects off on the
  playback UI, which is then a transparent layer with a fixed specular and reflection
  that does not react to what is under it. Steps between the two (every second frame)
  are tried only if the numbers suggest them.
- Subtitles are on their own plane; glass does not see them.

### 5. Which front end, and what happens when it fails

- The build option `TERN_UI` names the front end (`text` by default); it decides the
  dependency on Mesa.
- The GPU UI is built not to fail: no panic on data, a late or lost GPU job gives a frame
  up, never the UI. The text UI is the net under it. A GPU-UI image keeps it (ADR-0011's
  open point 2, settled so); if the GPU front end fails to start, or fails repeatedly,
  the program starts the text UI instead and says so on screen, so the box is never left
  blank.
- The text UI's home list then has "Restart the UI": the program ends and is started
  again with the GPU front end, in about two seconds; nothing else on the box restarts.
  A reboot is the list's other entry, for when that fails too: it takes far longer and
  mends only what a restart of the program does not (the GPU driver's own state). Every
  boot tries the GPU front end first.

### 6. A spike first

Before the API grows any of this: a small test program, in an image of its own, installed
on the Pi as an update, that measures and logs:

- that EGL comes up and what the GPU reports;
- the time to draw a full 1080p frame into a lent buffer;
- a full-screen blur at 1080p, sustained at 60 Hz;
- the tap's cost at 4K 24 Hz and 4K 60 Hz, HDR and SDR, and what it does to the video's
  late and dropped frames;
- a deliberately late UI frame during playback: the video must stay on time;
- memory, and the first run's shader compile;
- the UI scaled to 4K above a scaled video, and UI gradients on HDR output.

The numbers decide the tap's default step, whether glass over 4K 60 Hz video is offered,
and whether the plan above stands.

## Risks

- The tap's conversion at 4K 60 Hz may cost too much memory traffic beside decoding.
- The GPU marks buffers it reads as written, so a tapped video frame's commit could wait
  on the GPU; the spike measures it, with a known way round it to try.
- The decoder reuses a frame as soon as it is handed back; a frame returned while the GPU
  still reads it would be overwritten. The hold in point 4 prevents it and must be right.

## Settled by the user (2026-12-14)

1. **Glass over playing video: yes,** reacting to the content, with refraction. The step
   down if needed: the effects off on the playback UI (a fixed specular and reflection
   on a transparent layer).
2. **The UI at 1080p, scaled to 4K,** for now; 4K perhaps later. A smooth 1080p at 60 Hz
   is preferred to 4K at 30 Hz: smoothness and responsiveness come first, with the
   effects kept.
3. **The text UI is the fallback,** with an entry on its home list to restart the GPU UI.
   The GPU UI should not fail in the first place.

## Consequences

- The API gains three things, each its own commit before the UI uses it: lent GPU
  buffers with fences, flip timestamps, the video tap.
- `os-dev` adds `TERN_UI` and Mesa; `media-dev` the fence-gated commit and the tap;
  `shell-dev` the API and the fallback; `ui-dev` the spike and then the UI.
- Nothing changes for a text-UI image.
