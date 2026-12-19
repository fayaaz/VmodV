# Scene transitions

This note documents the transition model shared by the native `modv` shell
(`crates/modv-app`) and the browser shell (`crates/modv-web`). It covers both
manual Scene changes and performance/Auto mode, including standalone
(full-screen) Scenes.

## Duration and easing

Every transition runs on the global `scenes.performance.transitionSeconds`
duration, normalised by `modv_engine::scene_timing::normalize_transition_duration`:
the default is **2.0 s**, and the minimum is **0.1 s** (anything non-finite
falls back to the default). Row fades and whole-scene fades share the same
`transitionSeconds` value and the same `smoothstep` easing.

## Transition selection

- **Auto / performance mode** always uses **Fade**. Row advances ignore the
  manual allowed-transition list and crossfade the outgoing row Group with the
  incoming one; a standalone Scene picked by Auto is applied whole-screen and
  fades in (`Fade`).
- **Manual changes** use the allowed-transition picker:
  - `Fade` — the crossfade described below.
  - `None` — an instant switch, **except** when the target Scene is marked
    `standalone: true`. Entering a standalone Scene never uses the instant
    `None` transition; a picked `None` falls back to `Fade`. Ordinary Scenes
    with `None` allowed still switch immediately.
  - one of the six native shader effects or a registered ISF transition
    shader — the compositor captures the outgoing frame and runs the shader
    over the captured outgoing and incoming frames. The outgoing Groups are
    hidden from normal rendering while the shader owns the frame.
  - an unavailable/unknown name, or a registered module that is not
    transition-shaped, degrades to `Fade` (the JS `fallbackToFade` behaviour),
    never to an instant cut.

## Whole-scene Fade = per-layer ghost + row-fade crossfade

A Fade of a whole Scene reuses the exact crossfade machinery a performance
row change uses:

1. The outgoing Scene-stamped Groups stay in the layer stack as visible
   `transitionGhost: true` Groups (`hidden = false`), inserted below their
   incoming replacements.
2. The incoming Groups start at alpha `0`.
3. One `RowTransition` is created per Layer (row), pairing that Layer's
   outgoing ghost Groups with its incoming Groups and recording the aligned
   `from_alphas` / `target_alphas`, `elapsed` and `duration`. The native store
   registers every Group from both Scenes: a Layer with only outgoing or only
   incoming Groups still gets a transition (the unpaired half fades through its
   own alpha), and a Group without a Scene row stamp gets a defensive synthetic
   row key. The browser shell's single-group `RowTransition` pairs the first
   outgoing and incoming Group of each Layer; any remaining or unpaired Groups
   are faded by the whole-transition alpha pass below.
4. The runtime advances the row transitions (eased incoming
   `target * smoothstep(progress)`, ghost `from * (1 - smoothstep(progress))`).
   These transitions are what `FrameInfo::row_fades` hands to the compositor,
   so `RowFadeState` pairs each Layer's ghost and incoming Group and makes
   inheriting rows sample the **blended crossfade texture** rather than the raw
   incoming target. This is what keeps an outgoing background visible through
   rows that inherit it mid-fade.
5. At completion all row transitions, the whole-scene transition marker and
   the ghost Groups/Modules are cleaned up; incoming Groups settle at their
   target alphas.

The `WholeSceneTransition` record remains the marker (`from`, `to`, `kind`,
resolved `effect`, `elapsed`, `duration`) used by callers/tests for progress
and shader capture requests. In the native store the Fade path leaves alphas to
its row fades when they cover the change, so no Group is animated twice; the
browser shell also runs the whole-transition `from`/`to` alpha pass, which
keeps its unpaired Groups fading correctly.

## Standalone Scenes are always whole-scene

A `standalone: true` Scene is only ever shown whole-screen:

- `scenes/applySceneRow` targeting a standalone Scene is redirected to a
  whole-scene apply (`scenes/applyScene`) in the native store, the browser
  shell and the control protocol. The UI Scene-grid cell click dispatches
  `scenes/applyScene` for standalone cells instead of `scenes/applySceneRow`.
  Ordinary cells keep their per-row apply.
- A manual whole-scene or redirected row apply of a standalone Scene preserves
  the Auto-mode standalone hold (`performance.standalone`) so Auto continues
  to treat it as the shared whole-screen dwell.
- Entering a standalone Scene from any source (row cell, manual header/column
  apply, Auto/performance advance) is always a whole-scene transition and
  never an instant `None` cut. Auto/performance entry uses a `Fade`
  crossfade; a manual entry uses the configured picker transition (`Fade`, or
  an allowed native/ISF shader transition). A picked `None` (or an
  unavailable/non-transition name) falls back to `Fade` for standalone entry.

## Auto entry defers behind in-flight row fades

When Auto mode picks a standalone Scene while any row crossfade is still
running, applying the standalone Scene is deferred (the pending pick/advance is
retried on the following tick) until `row_transitions` is empty. This prevents
the in-flight row fade from being snapped to completion before the
whole-screen fade begins. The same gate exists in the browser shell's
`tick_performance`.

## Shader fallback resumes smoothly

If a shader transition cannot capture the outgoing frame or cannot build its
pipeline, it falls back to Fade on the current frame:

- the outgoing Groups are revealed (`hidden = false`) and marked
  `transitionGhost: true`;
- incoming and outgoing alphas resume from the transition's **current eased
  progress** (`target * eased`, `from * (1 - eased)`) — no snap to 0 or 1;
- per-layer row fades are installed at the transition's current
  `elapsed`/`duration`, continuing seamlessly to the same end time.

## Cleanup and cancellation

`stopPerformance`, a direct whole-scene completion, restarting a transition,
re-applying a Scene, and the native `Store::restore` all finish in-flight row
transitions and whole-scene transitions: ghosts and their Modules are removed,
incoming alphas land on their targets, and no stale transition state remains.
(Web `restore_persisted_json` only runs at browser startup before any
transition can exist.) On the control socket's `state` command, live
`transitionGhost` Groups are included in the reported `groups` array for
real-binary transition diagnostics (preset saves still omit them).
