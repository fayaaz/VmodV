//! Performance-mode runtime for the engine store (WS-8, M5c).
//!
//! This module owns the per-frame state machine the legacy worker ran inside
//! `scenes/tick` (`store/modules/scenes.js:3756-4104`) plus the start/stop
//! actions (`scenes/startPerformance`, `scenes/stopPerformance`). It is
//! deliberately kept **outside** the Vuex-shaped [`ScenesState`]: the JS
//! module keeps `rowTransitions`, `rowRuntime` and the whole-scene `transition`
//! in module-level state precisely so the per-frame tick does not flood the
//! `commitQueue`. The engine keeps the same separation — [`ScenesState`]
//! holds only the persisted config/Scene list, and [`PerformanceRuntime`]
//! lives here, emitting mirror deltas only when something visible changes
//! (transition start/end, dwell-driven Scene change, throttled progress at
//! ~10 Hz while a fade runs).
//!
//! ## Behaviour ported from `scenes.js`
//!
//! * **Per-cell dwell** — each row picks its own `pickCellDwell` target when
//!   the cell becomes active and advances independently; dwell does not
//!   advance while that row is transitioning, nor while the whole-scene
//!   crossfade runs (`scenes.js:4786-4790` returns before the row loop).
//! * **Phrase-triggered advances** — `scenes/tick` accepts the frame's
//!   phrase-detector pulse. [`modv_engine::scene_rows::should_advance_row`]
//!   ports `shouldAdvanceRow`: the deadline always advances, and a phrase flip
//!   advances only when `random() < switchChance(dwell, min, max)` (0 before
//!   the minimum window, 1 at/after the maximum). Without a flip the seeded
//!   RNG is untouched, so the pre-phrase stream is preserved.
//! * **Always Fade under performance** — `pickTransitionName`
//!   (`scene-transition-pick.js`) returns `"Fade"` whenever performance mode
//!   is enabled; the allowed-transition list only matters for manual changes
//!   while performance is stopped.
//! * **Row crossfade** — the outgoing Group becomes a `transitionGhost` with
//!   the old Modules, the incoming Group is built with fresh ids (like
//!   `applySceneRowNow`, which reuses the old Group id in JS) and starts at
//!   alpha 0, both fade over `transitionSeconds`, and the ghost is removed
//!   when the fade completes.
//! * **Whole-scene transitions** — a manual `scenes/applyScene` during
//!   performance mode picks a crossfade style. `Fade` marks the outgoing
//!   Groups as visible `transitionGhost`s and installs one paired
//!   `RowTransition` per Layer, reusing the row-fade ghost + crossfade path so
//!   inheriting rows sample the blended texture. A shader effect (one of the
//!   six natives, or a registered ISF transition from
//!   [`crate::scene_transition`]) instead keeps the outgoing Groups at full
//!   alpha, marks them as hidden for the compositor and records a pending
//!   capture so the engine can freeze the outgoing frame; the shader then
//!   composites both Scenes itself and completion removes the outgoing Groups.
//!   `None` switches instantly for ordinary Scenes; entering a standalone
//!   Scene never uses `None` and falls back to `Fade`.
//! * **`stopPerformance` finalises** — in-flight row/whole-scene crossfades
//!   are completed (final alphas, ghosts removed) before the flag is turned
//!   off, so nothing stale survives.
//! * **Standalone Scenes** — a Scene marked `standalone` is never a row's
//!   cell in Auto mode, and a row apply targeting it is redirected to a
//!   whole-scene apply (keeping the Auto-mode hold). Per-row picks still
//!   include it, but a pick that lands on it applies the Scene whole-screen
//!   instead (so in serial order the first cell to reach it takes every row
//!   with it, and in random order a row's random pick may land on it), and
//!   the entry is deferred while any row fade is still in flight. While it is
//!   live the rows do not advance independently; its own timing dwell runs as
//!   one whole-screen dwell, and on expiry every row transitions in the same
//!   tick to its next ordinary cell (random, or the in-order successor after
//!   the standalone Scene). Opening picks and exit picks exclude standalone
//!   Scenes. See `docs/scene-transitions.md` for the full model.
//!
//! ## Determinism
//!
//! Random picks (dwell target, `order: "random"`, manual transition pick) go
//! through [`Rng`], a small xorshift64* PRNG. Tests seed it explicitly so a
//! simulated minute is reproducible; [`Store::with_state_path`] seeds it from
//! the wall clock. This keeps the module free of an extra dependency while
//! matching the JS `Math.random()` call sites (and only calling it where JS
//! does).
//!
//! ## Not implemented here
//!
//! * Phrase *detection* (`phrase-detector.js`) — `modv-media`'s analyser owns
//!   it; this module only consumes the one-frame `phrase_drop` pulse the loop
//!   forwards. The JS engine also runs the legacy whole-Scene autopilot for
//!   Groups with no Modules (`scenes.js:3940-3978`); the VmodV runtime's
//!   `tick_scenes` has no such branch, so there is no legacy phrase rule to
//!   mirror.
//! * Point10/ISF/MilkDrop pre-warming — the mid-dwell pick queues a warm
//!   request for the incoming Scene's heavy modules ([`Store::
//!   take_pending_scene_prewarms`]); the native render loops compile them
//!   during dwell so the crossfade's first frame does not. The `nextSceneId`
//!   field is still tracked so the selection is made once.
//! * Scene hover previews — M5d.

use std::collections::{BTreeMap, HashSet};

use serde_json::{Map, Value, json};

use modv_engine::engine_state::{GALLERY_GROUP_NAME, Group};
use modv_engine::scene_prewarm::{PrewarmKind, PrewarmTarget, ScenePrewarmRequest};
use modv_engine::scene_rows::{
    PickNextRowScene, ResolveRowAdvanceScene, ShouldAdvanceRow, get_layer_count, get_layer_groups,
    is_row_cell_empty, is_scene_cell_disabled, is_scene_enabled, is_scene_standalone,
    normalize_disabled_cells, normalize_row_names, pick_next_row_scene_excluding_standalone,
    pick_next_row_scene_with_disabled, resolve_row_advance_scene_with_disabled,
    serial_successor_excluding_standalone, should_advance_row,
};
use modv_engine::scene_timing::{
    normalize_transition_duration, pick_cell_dwell_numeric, resolve_scene_timing_at,
};
use modv_engine::scene_transition_pick::{
    FADE_TRANSITION, NATIVE_TRANSITION_NAMES, NONE_TRANSITION, pick_transition_name,
};
use modv_engine::scenes_playlist::normalize_transition_list;

use crate::module_registry::ModuleKind;
use crate::quality::{is_heavy, module_quality};
use crate::scene_ops::RowApplyOutcome;
use crate::store_ops::{Store, StoreError};

/// How long a cell plays before its next Scene is selected
/// (`ROW_PREWARM_AFTER_SECONDS`, `scenes.js:1084`). The Scene is selected once
/// at this point so the advance uses the mid-dwell choice
/// (`resolveRowAdvanceScene`), and the pick queues a pre-warm request for the
/// heavy modules the native renderer compiles during the rest of the dwell.
pub const ROW_PREWARM_AFTER_SECONDS: f64 = 0.5;

/// Minimum interval between mirror progress/alpha deltas while a crossfade
/// runs (`scenes.js:4795-4815`, `lastRowProgressCommit`).
pub const PROGRESS_EMIT_INTERVAL_SECONDS: f64 = 0.1;

/// Dwell/phrase time is clamped per frame (`scenes.js:3770-3775`); the
/// transition itself advances in real time.
pub const MAX_TICK_DT_SECONDS: f64 = 0.1;

/// Small deterministic PRNG (xorshift64*) for the pick sites that use
/// `Math.random()` in JS.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Rng {
    state: u64,
}

impl Rng {
    /// Seed the generator. Zero is remapped to a fixed non-zero state because
    /// xorshift cannot leave zero.
    pub fn seeded(seed: u64) -> Self {
        Self {
            state: if seed == 0 {
                0x9E37_79B9_7F4A_7C15
            } else {
                seed
            },
        }
    }

    /// Next `f64` in `[0, 1)` (`Math.random` shape).
    pub fn next_f64(&mut self) -> f64 {
        let mut x = self.state;
        x ^= x >> 12;
        x ^= x << 25;
        x ^= x >> 27;
        self.state = x;
        let value = x.wrapping_mul(0x2545_F491_4F6C_DD1D);
        // 53 significant bits keeps the value in [0, 1).
        (value >> 11) as f64 / (1u64 << 53) as f64
    }
}

impl Default for Rng {
    fn default() -> Self {
        Self::seeded(0x1234_5678_9ABC_DEF0)
    }
}

/// One row's dwell state (`rowRuntime`, `scenes.js:1240-1295`).
#[derive(Clone, Debug, PartialEq)]
pub struct RowRuntime {
    /// The Scene the row is playing.
    pub current_scene_id: Option<String>,
    /// The live Group that Scene occupies on this row.
    pub group_id: Option<String>,
    /// `pickCellDwell` target picks once when the cell becomes active.
    pub dwell_target: f64,
    /// Seconds the cell has been active (does not advance transitioning).
    pub dwell_elapsed: f64,
    /// Scene chosen mid-dwell for the next advance (`runtime.nextSceneId`).
    pub next_scene_id: Option<String>,
    /// Whether the mid-dwell pick already happened.
    pub pick_pending: bool,
}

impl RowRuntime {
    /// A freshly activated cell with the given dwell target.
    pub fn new(scene_id: Option<String>, group_id: Option<String>, dwell_target: f64) -> Self {
        Self {
            current_scene_id: scene_id,
            group_id,
            dwell_target,
            dwell_elapsed: 0.0,
            next_scene_id: None,
            pick_pending: false,
        }
    }
}

/// The whole-screen dwell while a standalone Scene is live.
///
/// A standalone Scene is only ever shown as a whole Scene: rows do not
/// advance independently underneath it. This holds the one dwell the whole
/// screen shares, picked from the standalone Scene's own timing (its override
/// when it has one, otherwise the global performance timing) exactly like a
/// cell dwell. It does not advance while a whole-scene transition runs.
#[derive(Clone, Debug, PartialEq)]
pub struct StandaloneRuntime {
    /// The standalone Scene currently filling the screen.
    pub scene_id: String,
    /// `pickCellDwell` target chosen when the Scene became live.
    pub dwell_target: f64,
    /// Seconds the Scene has been live (paused during transitions).
    pub dwell_elapsed: f64,
}

/// An in-flight row crossfade (`rowTransitions[row]`, `scenes.js:2502-2512`).
#[derive(Clone, Debug, PartialEq)]
pub struct RowTransition {
    /// Row (layer) index.
    pub row: usize,
    /// The incoming (and once-fading, surviving) Group ids in layer order.
    pub group_ids: Vec<String>,
    /// The outgoing Groups kept alive for the fade (`transitionGhost`).
    pub ghost_group_ids: Vec<String>,
    /// Each ghost's starting alpha, aligned with `ghost_group_ids`.
    pub from_alphas: Vec<f64>,
    /// Each incoming Group's target alpha, aligned with `group_ids`.
    pub target_alphas: Vec<f64>,
    /// Seconds elapsed.
    pub elapsed: f64,
    /// Total fade duration (`transitionSeconds`).
    pub duration: f64,
}

impl RowTransition {
    /// `min(1, elapsed / duration)`, guarding a non-positive duration.
    pub fn progress(&self) -> f64 {
        let duration = if self.duration.is_finite() && self.duration > 0.0 {
            self.duration
        } else {
            normalize_transition_duration(None)
        };
        (self.elapsed / duration).min(1.0)
    }

    /// The eased progress shared by every Group pair in the fade.
    fn eased(&self) -> f64 {
        smoothstep(self.progress())
    }

    /// Incoming Group `index`'s current alpha (`targetAlpha * eased`), with
    /// a missing entry treated as fully opaque.
    pub fn incoming_alpha_at(&self, index: usize) -> f64 {
        self.target_alphas.get(index).copied().unwrap_or(1.0) * self.eased()
    }

    /// Ghost Group `index`'s current alpha (`fromAlpha * (1 - eased)`).
    pub fn outgoing_alpha_at(&self, index: usize) -> f64 {
        self.from_alphas.get(index).copied().unwrap_or(1.0) * (1.0 - self.eased())
    }

    /// Incoming Group `index`'s target alpha (the alpha it settles at).
    pub fn target_alpha_at(&self, index: usize) -> f64 {
        self.target_alphas.get(index).copied().unwrap_or(1.0)
    }

    /// Ghost Group `index`'s starting alpha.
    pub fn from_alpha_at(&self, index: usize) -> f64 {
        self.from_alphas.get(index).copied().unwrap_or(1.0)
    }
}

/// An in-flight whole-scene transition (`transition`, `scenes.js:2765-2777`).
#[derive(Clone, Debug, PartialEq)]
pub struct WholeSceneTransition {
    /// Outgoing Groups with the alpha they started at.
    pub from: Vec<(String, f64)>,
    /// Incoming Groups with their target alpha.
    pub to: Vec<(String, f64)>,
    /// Transition name. [`FADE_TRANSITION`] runs the per-layer ghost +
    /// row-fade crossfade (shared with row transitions); any
    /// other name runs the [`WholeSceneTransition::effect`] resolved when the
    /// change started (a native effect or a registered ISF transition).
    pub kind: String,
    /// The resolved shader effect, when the name maps to one.
    ///
    /// Resolved once from the store's module registry so a running transition
    /// never re-scans the ISF corpus: `None` for Fade, for an unknown name and
    /// for a registered module that is not transition-shaped.
    pub effect: Option<crate::scene_transition::TransitionEffect>,
    /// Seconds elapsed.
    pub elapsed: f64,
    /// Total duration (`transitionSeconds`).
    pub duration: f64,
}

impl WholeSceneTransition {
    /// `min(1, elapsed / duration)`.
    pub fn progress(&self) -> f64 {
        let duration = if self.duration.is_finite() && self.duration > 0.0 {
            self.duration
        } else {
            normalize_transition_duration(None)
        };
        (self.elapsed / duration).min(1.0)
    }

    /// The shader effect this transition runs, if any.
    ///
    /// An unknown name (a custom ISF transition the engine cannot load) is not
    /// a shader here: it degrades to the Fade alpha path, which is the JS
    /// `fallbackToFade` behaviour.
    pub fn shader_effect(&self) -> Option<crate::scene_transition::TransitionEffect> {
        self.effect.clone()
    }
}

/// The whole performance-mode runtime.
#[derive(Clone, Debug)]
pub struct PerformanceRuntime {
    /// Whether performance mode is running (`state.performance.enabled`).
    pub enabled: bool,
    /// Row runtimes keyed by row index (`rowRuntime`).
    pub rows: BTreeMap<usize, RowRuntime>,
    /// In-flight row crossfades keyed by row index (`rowTransitions`).
    pub row_transitions: BTreeMap<usize, RowTransition>,
    /// In-flight whole-scene crossfade (`transition`).
    pub transition: Option<WholeSceneTransition>,
    /// Live standalone Scene, when Auto mode is showing one whole-screen.
    pub standalone: Option<StandaloneRuntime>,
    /// Deterministic RNG for dwell/order/transition picks.
    pub rng: Rng,
    /// Accumulated seconds since the last throttled progress delta.
    pub(crate) progress_emit_elapsed: f64,
}

impl Default for PerformanceRuntime {
    fn default() -> Self {
        Self {
            enabled: false,
            rows: BTreeMap::new(),
            row_transitions: BTreeMap::new(),
            transition: None,
            standalone: None,
            rng: Rng::default(),
            progress_emit_elapsed: 0.0,
        }
    }
}

impl PerformanceRuntime {
    /// `true` when a tick has work to do: performance mode is running or any
    /// crossfade is active. The window loop uses this to skip `scenes/tick`
    /// on idle frames.
    pub fn is_active(&self) -> bool {
        self.enabled || !self.row_transitions.is_empty() || self.transition.is_some()
    }
}

/// `renderRowFade`'s easing (`row-transition.js:39-62`): `smoothstep`.
pub(crate) fn smoothstep(progress: f64) -> f64 {
    let clamped = if progress.is_finite() {
        progress.clamp(0.0, 1.0)
    } else {
        0.0
    };
    clamped * clamped * (3.0 - 2.0 * clamped)
}

impl Store {
    /// The performance runtime (tests / diagnostics).
    pub fn performance_runtime(&self) -> &PerformanceRuntime {
        &self.performance
    }

    /// The runtime settings for one row, if the row is running.
    #[allow(dead_code)]
    pub fn row_runtime(&self, row: usize) -> Option<&RowRuntime> {
        self.performance.rows.get(&row)
    }

    /// The in-flight row crossfade, if any.
    #[allow(dead_code)]
    pub fn row_transition(&self, row: usize) -> Option<&RowTransition> {
        self.performance.row_transitions.get(&row)
    }

    /// The in-flight whole-scene crossfade, if any.
    #[allow(dead_code)]
    pub fn whole_scene_transition(&self) -> Option<&WholeSceneTransition> {
        self.performance.transition.as_ref()
    }

    /// The standalone Scene Auto mode is currently showing whole-screen, if any.
    #[allow(dead_code)]
    pub fn standalone_runtime(&self) -> Option<&StandaloneRuntime> {
        self.performance.standalone.as_ref()
    }

    /// Whether `scene_id` names a Scene marked standalone.
    pub(crate) fn scene_is_standalone(&self, scene_id: &str) -> bool {
        self.scenes
            .scenes
            .iter()
            .find(|scene| scene.get("id").and_then(Value::as_str) == Some(scene_id))
            .is_some_and(is_scene_standalone)
    }

    /// Sync the standalone dwell after a whole-Scene apply: a standalone
    /// Scene applied while performance mode runs becomes the live
    /// whole-screen dwell (picked from its own timing); any other whole
    /// apply clears it. A no-op while performance mode is off.
    pub(crate) fn update_standalone_runtime(&mut self, scene_id: &str, scene: &Value) {
        if !self.performance.enabled {
            self.performance.standalone = None;
            return;
        }
        if is_scene_standalone(scene) {
            let timing =
                resolve_scene_timing_at(Some(scene), Some(&self.scenes.performance), self.bpm());
            let roll = self.performance.rng.next_f64();
            let target = pick_cell_dwell_numeric(
                Some(timing.min_seconds),
                Some(timing.max_seconds),
                Some(roll),
            );
            self.performance.standalone = Some(StandaloneRuntime {
                scene_id: scene_id.to_string(),
                dwell_target: target,
                dwell_elapsed: 0.0,
            });
        } else {
            self.performance.standalone = None;
        }
    }

    /// `true` when `scenes/tick` has work to do (`loop.js:94-111` always
    /// dispatched it; the engine can skip it on idle frames).
    pub fn scenes_tick_due(&self) -> bool {
        self.performance.is_active()
    }

    /// Group ids of the outgoing Scene during a whole-scene crossfade.
    fn outgoing_group_ids(&self) -> HashSet<&str> {
        self.performance
            .transition
            .as_ref()
            .map(|transition| {
                transition
                    .from
                    .iter()
                    .map(|(group_id, _)| group_id.as_str())
                    .collect()
            })
            .unwrap_or_default()
    }

    /// Live performance row Groups without cloning the whole stack.
    fn live_row_group_refs<'a>(
        &'a self,
        outgoing: &'a HashSet<&'a str>,
    ) -> impl Iterator<Item = &'a Group> + 'a {
        self.state.groups.iter().filter(move |group| {
            group.name != GALLERY_GROUP_NAME
                && group.transition_ghost != Some(true)
                && !outgoing.contains(group.id.as_str())
        })
    }

    /// `findLiveRowGroup` (`scenes.js:1116-1128`): the Group stamped with the
    /// row, falling back to the row's position in the live stack.
    ///
    /// Walks the live Groups once and clones only the answer; the previous
    /// implementation cloned the whole stack for every row.
    pub(crate) fn find_live_row_group(&self, row: usize) -> Option<Group> {
        let outgoing = self.outgoing_group_ids();
        let mut fallback = None;
        for (position, group) in self.live_row_group_refs(&outgoing).enumerate() {
            if group.scene_row == Some(row) {
                return Some(group.clone());
            }
            if position == row && fallback.is_none() {
                fallback = Some(group.clone());
            }
        }
        fallback
    }

    /// The live row count (`getters["scenes/rowCount"]`).
    pub(crate) fn performance_row_count(&self) -> usize {
        self.row_count_for(&self.row_names())
    }

    /// [`Self::performance_row_count`] against already-normalised row names, so
    /// the per-frame tick does not re-normalise (and re-clone) them for every
    /// call.
    fn row_count_for(&self, _row_names: &[String]) -> usize {
        let outgoing = self.outgoing_group_ids();
        let live_layers: Vec<usize> = self
            .live_row_group_refs(&outgoing)
            .map(|group| group.scene_row.unwrap_or(0))
            .collect();
        get_layer_count(&self.scenes.scenes, &live_layers)
    }

    /// Row names from the performance config.
    pub(crate) fn row_names(&self) -> Vec<String> {
        normalize_row_names(self.scenes.performance.get("rowNames"))
    }

    /// Performance-disabled cells from the config (`performance.disabledCells`).
    pub(crate) fn disabled_cells(&self) -> BTreeMap<String, Vec<usize>> {
        normalize_disabled_cells(self.scenes.performance.get("disabledCells"))
    }

    /// `true` when `scene`'s cell at `row` is skipped by performance mode.
    fn scene_cell_disabled(
        disabled: &BTreeMap<String, Vec<usize>>,
        scene: &Value,
        row: usize,
    ) -> bool {
        scene
            .get("id")
            .and_then(Value::as_str)
            .is_some_and(|scene_id| is_scene_cell_disabled(disabled, scene_id, row))
    }

    /// The distinct heavy modules (Point10, ISF, MilkDrop) drawn by every
    /// Group in one Scene Layer.
    ///
    /// A Layer can hold several Groups and applying a cell loads them all,
    /// so the targets come from [`get_layer_groups`] — the same resolver the
    /// apply path uses — not from a single flattened Group. Shader and 2D
    /// modules compile cheaply on their first live draw, so they are skipped;
    /// only renderer families that build expensive pipelines or allocate
    /// simulation targets are pre-warmed. Each target also carries the
    /// resolved inputs of [`crate::quality::module_render_size`] so the
    /// compositor warms at the same size the first live draw will use.
    fn scene_row_prewarm_targets(
        &self,
        scene: &Value,
        row: usize,
        _row_names: &[String],
    ) -> Vec<PrewarmTarget> {
        let module_map = scene.get("modules");

        // Scene documents store group modules either as ids into `modules` or
        // inline snapshots. Resolve both shapes to the snapshot first.
        fn snapshot<'a>(item: &'a Value, module_map: Option<&'a Value>) -> Option<&'a Value> {
            match item {
                Value::String(id) => module_map.and_then(|map| map.get(id.as_str())),
                Value::Object(_) => Some(item),
                _ => None,
            }
        }
        let mut modules: Vec<&Value> = Vec::new();
        for group in get_layer_groups(scene, row) {
            match group.get("modules") {
                Some(Value::Array(items)) => {
                    modules.extend(items.iter().filter_map(|item| snapshot(item, module_map)));
                }
                Some(Value::Object(map)) => {
                    modules.extend(map.values().filter_map(|item| snapshot(item, module_map)));
                }
                _ => {}
            }
        }

        let mut targets: Vec<PrewarmTarget> = Vec::new();
        for module in modules {
            let Some(name) = module
                .get("$moduleName")
                .or_else(|| module.get("moduleName"))
                .and_then(Value::as_str)
            else {
                continue;
            };
            let kind = match self.registry.kind(name) {
                Some(ModuleKind::Point10) => PrewarmKind::Point10,
                Some(ModuleKind::Isf) => PrewarmKind::Isf,
                Some(ModuleKind::Milkdrop) => PrewarmKind::Milkdrop,
                _ => continue,
            };
            if targets
                .iter()
                .any(|target| target.kind == kind && target.name == name)
            {
                continue;
            }

            // Mirror `insert_module`: registry defaults first, then the Scene
            // snapshot's overrides. Missing registry data falls back to the
            // `global`/light defaults in `quality.rs`.
            let mut props = self
                .registry
                .default_props(name)
                .as_ref()
                .and_then(Value::as_object)
                .cloned()
                .unwrap_or_default();
            if let Some(overrides) = module.get("props").and_then(Value::as_object) {
                props.extend(
                    overrides
                        .iter()
                        .map(|(key, value)| (key.clone(), value.clone())),
                );
            }
            let quality = module_quality(&Value::Object(props)).to_string();

            let mut meta = self.registry.meta_fields(name).unwrap_or_default();
            if let Some(overrides) = module.get("meta").and_then(Value::as_object) {
                meta.extend(
                    overrides
                        .iter()
                        .map(|(key, value)| (key.clone(), value.clone())),
                );
            }
            let point10_heavy = (kind == PrewarmKind::Point10).then_some(true);
            let heavy = is_heavy(&meta, point10_heavy);

            targets.push(PrewarmTarget {
                kind,
                name: name.to_string(),
                quality,
                heavy,
            });
        }
        targets
    }

    /// Queue one mid-dwell pre-warm request for an already-picked Scene.
    ///
    /// Disabled and empty cells never warm: performance mode will not draw
    /// them, and a stale request would repeat on every dwell. A standalone
    /// Scene is reached whole-screen rather than as one row's cell, so the
    /// ordinary per-row pick passes `allow_standalone = false`; the tick
    /// queues a request for *every* row when the pick lands on one.
    fn enqueue_scene_prewarm(
        &mut self,
        scene_id: &str,
        row: usize,
        row_names: &[String],
        allow_standalone: bool,
    ) {
        let disabled = self.disabled_cells();
        let Some(scene) = self
            .scenes
            .scenes
            .iter()
            .find(|scene| scene.get("id").and_then(Value::as_str) == Some(scene_id))
        else {
            return;
        };
        if !is_scene_enabled(scene)
            || (!allow_standalone && is_scene_standalone(scene))
            || is_row_cell_empty(scene, row, row_names)
            || Self::scene_cell_disabled(&disabled, scene, row)
        {
            return;
        }
        let modules = self.scene_row_prewarm_targets(scene, row, row_names);
        if modules.is_empty() {
            return;
        }
        // Several rows can pick the same Scene in one tick (a standalone
        // pick warms every row from each row's pick): queue each
        // (Scene, row) warm once per epoch.
        if self.pending_scene_prewarms.iter().any(|queued| {
            queued.scene_id == scene_id
                && queued.row == row
                && queued.epoch == self.scene_prewarm_epoch
        }) {
            return;
        }
        self.pending_scene_prewarms.push(ScenePrewarmRequest {
            scene_id: scene_id.to_string(),
            row,
            epoch: self.scene_prewarm_epoch,
            modules,
        });
    }

    /// Pick the next Scene for one row (`pickNextRowScene`).
    ///
    /// `row_names` is passed in so a caller that already normalised them (the
    /// per-frame tick, which asks for every row) does not rebuild the list.
    fn pick_next_scene_for_row(
        &mut self,
        row: usize,
        current_scene_id: Option<&str>,
        row_names: &[String],
    ) -> Option<String> {
        let order = self
            .scenes
            .performance
            .get("order")
            .and_then(Value::as_str)
            .unwrap_or("in-order")
            .to_string();
        let disabled = self.disabled_cells();
        let scenes = &self.scenes.scenes;
        let picked = pick_next_row_scene_with_disabled(
            &PickNextRowScene {
                scenes,
                row_index: row,
                current_scene_id,
                order: &order,
                row_names,
            },
            &disabled,
            || self.performance.rng.next_f64(),
        );
        picked
            .and_then(|scene| scene.get("id").and_then(Value::as_str))
            .map(str::to_string)
    }

    /// [`Self::pick_next_scene_for_row`] with standalone Scenes excluded from
    /// the pool: a row's opening cell and its first cell after leaving a
    /// standalone Scene are always ordinary Scenes.
    fn pick_next_scene_for_row_excluding_standalone(
        &mut self,
        row: usize,
        current_scene_id: Option<&str>,
        row_names: &[String],
    ) -> Option<String> {
        let order = self
            .scenes
            .performance
            .get("order")
            .and_then(Value::as_str)
            .unwrap_or("in-order")
            .to_string();
        let disabled = self.disabled_cells();
        let scenes = &self.scenes.scenes;
        let picked = pick_next_row_scene_excluding_standalone(
            &PickNextRowScene {
                scenes,
                row_index: row,
                current_scene_id,
                order: &order,
                row_names,
            },
            &disabled,
            || self.performance.rng.next_f64(),
        );
        picked
            .and_then(|scene| scene.get("id").and_then(Value::as_str))
            .map(str::to_string)
    }

    /// `pickNextScene` for the legacy whole-Scene autopilot (`scenes.js:3256`).
    pub(crate) fn pick_next_whole_scene(&mut self) -> Option<String> {
        let order = self
            .scenes
            .performance
            .get("order")
            .and_then(Value::as_str)
            .unwrap_or("in-order")
            .to_string();
        let current = self
            .scenes
            .performance
            .get("currentSceneId")
            .and_then(Value::as_str)
            .map(str::to_string);
        let enabled: Vec<&Value> = self
            .scenes
            .scenes
            .iter()
            .filter(|scene| is_scene_enabled(scene))
            .collect();
        if enabled.is_empty() {
            return None;
        }
        let chosen = if order == "random" && enabled.len() > 1 {
            let pool: Vec<&Value> = enabled
                .iter()
                .copied()
                .filter(|scene| scene.get("id").and_then(Value::as_str) != current.as_deref())
                .collect();
            let choices = if pool.is_empty() { &enabled } else { &pool };
            let index = (self.performance.rng.next_f64() * choices.len() as f64).floor();
            let index = index.clamp(0.0, (choices.len() - 1) as f64) as usize;
            choices[index]
        } else {
            let index = current
                .as_deref()
                .and_then(|id| {
                    enabled
                        .iter()
                        .position(|scene| scene.get("id").and_then(Value::as_str) == Some(id))
                })
                .map(|index| (index + 1) % enabled.len())
                .unwrap_or(0);
            enabled[index]
        };
        chosen.get("id").and_then(Value::as_str).map(str::to_string)
    }

    /// `pickTransitionName` with the engine's available set.
    ///
    /// The engine executes `Fade` (the ghost + per-layer row-fade crossfade), the six native
    /// shader effects ([`crate::scene_transition`]) and every registered ISF
    /// transition-shaped module (the same list `Scenes.vue` shows in its
    /// transition picker); `None` is preserved so a manual change can still
    /// switch instantly. An allowed name that is not available (an
    /// unregistered/custom transition the engine cannot load) is filtered out
    /// by [`pick_transition_name`] and the change fades instead, which is the
    /// JS `fallbackToFade` path — the Scene change itself never fails.
    pub(crate) fn pick_scene_transition_name(&mut self) -> String {
        let enabled = self.performance.enabled;
        let allowed = normalize_transition_list(self.scenes.performance.get("allowedTransitions"));
        let mut available = vec![FADE_TRANSITION.to_string(), NONE_TRANSITION.to_string()];
        available.extend(NATIVE_TRANSITION_NAMES.iter().map(|name| name.to_string()));
        available.extend(
            self.registry
                .isf_definitions()
                .iter()
                .filter(|definition| definition.document.filter_type() == "transition")
                .map(|definition| definition.name.clone()),
        );
        pick_transition_name(enabled, &allowed, &available, || {
            self.performance.rng.next_f64()
        })
    }

    /// Create `RowRuntime` for a cell using the Scene's resolved timing.
    pub(crate) fn reset_row_runtime(
        &mut self,
        row: usize,
        scene_id: Option<String>,
        group_id: Option<String>,
    ) {
        let scene = scene_id.as_deref().and_then(|id| {
            self.scenes
                .scenes
                .iter()
                .find(|scene| scene.get("id").and_then(Value::as_str) == Some(id))
        });
        let scene_timing =
            resolve_scene_timing_at(scene, Some(&self.scenes.performance), self.bpm());
        let roll = self.performance.rng.next_f64();
        let target = pick_cell_dwell_numeric(
            Some(scene_timing.min_seconds),
            Some(scene_timing.max_seconds),
            Some(roll),
        );
        self.performance
            .rows
            .insert(row, RowRuntime::new(scene_id, group_id, target));
    }

    /// `scenes/startPerformance` (`scenes.js:3165-3250`).
    ///
    /// Enables performance mode, keeps every row that is already playing a
    /// valid cell, applies an initial Scene to the remaining rows, and starts
    /// all dwells. When no row has any candidate cell the legacy whole-Scene
    /// autopilot takes over (`nextScene`).
    pub fn start_performance(&mut self) -> Result<Value, StoreError> {
        self.complete_all_row_transitions();
        self.complete_whole_scene_transition();
        self.performance.rows.clear();
        self.performance.standalone = None;
        self.performance.enabled = true;
        self.set_performance_value("enabled", json!(true));

        let row_names = self.row_names();
        let disabled = self.disabled_cells();
        let row_count = self.row_count_for(&row_names);
        if row_count == 0 {
            return Ok(json!({ "enabled": true, "rows": 0 }));
        }

        let has_any_candidate = (0..row_count).any(|row| {
            self.scenes
                .scenes
                .iter()
                .any(|scene| is_scene_enabled(scene) && !is_row_cell_empty(scene, row, &row_names))
        });
        let has_row_candidates = (0..row_count).any(|row| {
            self.scenes.scenes.iter().any(|scene| {
                is_scene_enabled(scene)
                    && !is_row_cell_empty(scene, row, &row_names)
                    && !Self::scene_cell_disabled(&disabled, scene, row)
            })
        });

        // No renderable cell anywhere: keep the legacy whole-Scene autopilot.
        // If cells exist but every one is performance-disabled, leave the live
        // stack alone rather than applying a disabled cell through it.
        if !has_any_candidate {
            let current_valid = self
                .scenes
                .performance
                .get("currentSceneId")
                .and_then(Value::as_str)
                .and_then(|id| {
                    self.scenes
                        .scenes
                        .iter()
                        .find(|scene| scene.get("id").and_then(Value::as_str) == Some(id))
                })
                .is_some_and(is_scene_enabled);
            if !current_valid && let Some(scene_id) = self.pick_next_whole_scene() {
                self.apply_scene_action(&single_param("sceneId", &scene_id))?;
            }
            return Ok(json!({ "enabled": true, "rows": 0 }));
        }
        if !has_row_candidates {
            return Ok(json!({ "enabled": true, "rows": 0 }));
        }

        // Keep rows that already hold a valid cell; apply an initial Scene to
        // the rest (`scenes.js:3195-3240`).
        for row in 0..row_count {
            let live = self.find_live_row_group(row);
            let active_scene_id = live
                .as_ref()
                .and_then(|group| group.scene_id.as_deref())
                .map(str::to_string);
            let valid = match (&live, &active_scene_id) {
                (Some(_), Some(scene_id)) => self
                    .scenes
                    .scenes
                    .iter()
                    .find(|scene| scene.get("id").and_then(Value::as_str) == Some(scene_id))
                    .is_some_and(|scene| {
                        is_scene_enabled(scene)
                            && !is_row_cell_empty(scene, row, &row_names)
                            && !Self::scene_cell_disabled(&disabled, scene, row)
                    }),
                _ => false,
            };

            if !valid
                && let Some(scene_id) = self.pick_next_scene_for_row_excluding_standalone(
                    row,
                    active_scene_id.as_deref(),
                    &row_names,
                )
            {
                self.apply_scene_row_transition(&scene_id, row)?;
            }
        }

        for row in 0..row_count {
            let live = self.find_live_row_group(row);
            let scene_id = live
                .as_ref()
                .and_then(|group| group.scene_id.clone())
                .or_else(|| {
                    self.performance
                        .rows
                        .get(&row)
                        .and_then(|runtime| runtime.current_scene_id.clone())
                });
            let group_id = live.as_ref().map(|group| group.id.clone());
            self.reset_row_runtime(row, scene_id, group_id);
        }

        self.persist_best_effort();
        Ok(json!({ "enabled": true, "rows": row_count }))
    }

    /// `scenes/stopPerformance` (`scenes.js:3248-3254`).
    ///
    /// Completes every in-flight crossfade (final alphas, ghosts removed)
    /// before disabling, so no stale transition state or orphaned Group
    /// survives the stop.
    pub fn stop_performance(&mut self) -> Result<Value, StoreError> {
        self.complete_all_row_transitions();
        self.complete_whole_scene_transition();
        // No dwell can use a warm result after the stop, and a request queued
        // this frame must not warm a Scene performance mode no longer targets.
        self.invalidate_scene_prewarms();
        self.performance.rows.clear();
        self.performance.standalone = None;
        self.performance.progress_emit_elapsed = 0.0;
        self.performance.enabled = false;
        self.set_performance_value("enabled", json!(false));
        self.deltas
            .push("scenes/SET_ACTIVE_ROWS", self.live_scene_rows());
        self.persist_best_effort();
        Ok(json!({ "enabled": false }))
    }

    /// `scenes/tick` (`scenes.js:3756-4104`).
    ///
    /// `delta_ms` is the real frame delta in milliseconds (`loop.js:94-111`).
    /// Returns the number of rows that changed Scene this frame.
    pub fn tick_scenes(&mut self, delta_ms: f64) -> Result<Value, StoreError> {
        self.tick_scenes_with_phrase(delta_ms, false)
    }

    /// `scenes/tick` with the frame's phrase-detector pulse.
    ///
    /// `phrase_flipped` is [`crate::audio::AudioSnapshot::phrase_drop`] for
    /// this frame (a one-frame pulse). It is only consumed while performance
    /// mode is running, exactly like the JS `phraseUpdate.flipped`. Without a
    /// flip the seeded RNG is not touched, so the dwell stream is unchanged
    /// from the pre-phrase engine.
    pub fn tick_scenes_with_phrase(
        &mut self,
        delta_ms: f64,
        phrase_flipped: bool,
    ) -> Result<Value, StoreError> {
        let numeric = if delta_ms.is_finite() {
            delta_ms.max(0.0) / 1000.0
        } else {
            0.0
        };
        let dt = numeric.min(MAX_TICK_DT_SECONDS);

        self.performance.progress_emit_elapsed += numeric;
        let emit_progress =
            self.performance.progress_emit_elapsed >= PROGRESS_EMIT_INTERVAL_SECONDS;
        if emit_progress {
            self.performance.progress_emit_elapsed = 0.0;
        }

        // 1. Advance row crossfades in real time (`scenes.js:3778-3868`).
        let rows: Vec<usize> = self.performance.row_transitions.keys().copied().collect();
        for row in rows {
            let Some(transition) = self.performance.row_transitions.get(&row).cloned() else {
                continue;
            };
            let elapsed = transition.elapsed + numeric;
            let progress = if transition.duration > 0.0 {
                (elapsed / transition.duration).min(1.0)
            } else {
                1.0
            };
            let mut current = transition.clone();
            current.elapsed = elapsed;
            for (index, group_id) in current.group_ids.iter().enumerate() {
                let alpha = current.incoming_alpha_at(index);
                self.set_group_alpha(group_id, alpha, emit_progress);
            }
            for (index, ghost_id) in current.ghost_group_ids.iter().enumerate() {
                let alpha = current.outgoing_alpha_at(index);
                self.set_group_alpha(ghost_id, alpha, emit_progress);
            }

            if progress >= 1.0 {
                self.complete_row_transition(row);
            } else {
                self.performance.row_transitions.insert(row, current);
                if emit_progress {
                    self.deltas.push(
                        "scenes/SET_ROW_PROGRESS",
                        json!({ "rowIndex": row, "progress": progress }),
                    );
                }
            }
        }

        // 2. The whole-scene crossfade owns the frame; dwell waits
        //    (`scenes.js:4786-4790`).
        if self.performance.transition.is_some() {
            self.advance_whole_scene_transition(numeric, emit_progress);
            return Ok(json!({ "advanced": 0 }));
        }

        if !self.performance.enabled {
            return Ok(json!({ "advanced": 0 }));
        }

        // 2b. A standalone Scene owns the whole screen: rows do not advance
        // independently underneath it. Its single dwell (paused while its
        // entry transition runs, handled above) decides when every row
        // leaves together.
        if self.performance.standalone.is_some() {
            let advanced = self.tick_standalone(dt, phrase_flipped)?;
            return Ok(json!({ "advanced": advanced }));
        }

        // 3. Per-row dwell (`scenes.js:3900-4105`).
        let row_names = self.row_names();
        let disabled = self.disabled_cells();
        let row_count = self.row_count_for(&row_names);
        let order = self
            .scenes
            .performance
            .get("order")
            .and_then(Value::as_str)
            .unwrap_or("in-order")
            .to_string();
        let mut advanced = 0usize;

        for row in 0..row_count {
            if self.performance.row_transitions.contains_key(&row) {
                continue;
            }

            let active = self
                .performance
                .rows
                .get(&row)
                .cloned()
                .unwrap_or_else(|| RowRuntime::new(None, None, f64::INFINITY));
            let current_scene = active.current_scene_id.as_deref().and_then(|id| {
                self.scenes
                    .scenes
                    .iter()
                    .find(|scene| scene.get("id").and_then(Value::as_str) == Some(id))
            });
            let live = self.find_live_row_group(row);
            let valid = match (&live, current_scene) {
                (Some(group), Some(scene)) => {
                    is_scene_enabled(scene)
                        && !is_row_cell_empty(scene, row, &row_names)
                        && !Self::scene_cell_disabled(&disabled, scene, row)
                        && active
                            .group_id
                            .as_deref()
                            .map(|id| id == group.id)
                            .unwrap_or(true)
                }
                _ => false,
            };

            if !valid {
                if let Some(scene_id) = self.pick_next_scene_for_row(
                    row,
                    active.current_scene_id.as_deref(),
                    &row_names,
                ) {
                    if self.scene_is_standalone(&scene_id) {
                        // The pick landed on a standalone Scene: the whole
                        // screen follows, not just this row. Wait for any
                        // in-flight row fade so it is not snapped to
                        // completion before the whole-screen fade starts.
                        if !self.performance.row_transitions.is_empty() {
                            continue;
                        }
                        self.apply_scene_action(&single_param("sceneId", &scene_id))?;
                        return Ok(json!({ "advanced": advanced + 1 }));
                    }
                    self.apply_scene_row_transition(&scene_id, row)?;
                    advanced += 1;
                }
                continue;
            }

            // A single candidate cell never changes (`scenes.js:3970-3978`).
            let candidate_count = self
                .scenes
                .scenes
                .iter()
                .filter(|scene| {
                    is_scene_enabled(scene)
                        && !is_row_cell_empty(scene, row, &row_names)
                        && !Self::scene_cell_disabled(&disabled, scene, row)
                })
                .count();
            if candidate_count < 2 {
                continue;
            }

            let scene = current_scene.expect("validated above");
            let scene_id = scene.get("id").and_then(Value::as_str).map(str::to_string);
            // Resolve the window in seconds at the live tempo: a bar-based
            // Scene override is stored in bars and only converted here.
            let scene_timing =
                resolve_scene_timing_at(current_scene, Some(&self.scenes.performance), self.bpm());

            // Pick the next Scene once, mid-dwell, so the advance is stable
            // even if another Scene is added meanwhile (`scenes.js:4035-4064`).
            let mut runtime = self
                .performance
                .rows
                .remove(&row)
                .unwrap_or_else(|| RowRuntime::new(scene_id.clone(), None, f64::INFINITY));
            if runtime.current_scene_id.is_none() {
                runtime.current_scene_id = scene_id.clone();
            }
            if runtime.group_id.is_none() {
                runtime.group_id = live.as_ref().map(|group| group.id.clone());
            }
            if !runtime.pick_pending && runtime.dwell_elapsed >= ROW_PREWARM_AFTER_SECONDS {
                runtime.pick_pending = true;
                runtime.next_scene_id =
                    self.pick_next_scene_for_row(row, scene_id.as_deref(), &row_names);
                // The JS warm guard queues its request as soon as the Scene is
                // picked, so the heavy pipelines compile during dwell instead
                // of on the crossfade's first incoming frame.
                if let Some(next_scene_id) = runtime.next_scene_id.clone() {
                    if self.scene_is_standalone(&next_scene_id) {
                        // The pick takes the whole screen: warm every row's
                        // layer of the standalone Scene during this dwell.
                        for warm_row in 0..row_count {
                            self.enqueue_scene_prewarm(&next_scene_id, warm_row, &row_names, true);
                        }
                    } else {
                        self.enqueue_scene_prewarm(&next_scene_id, row, &row_names, false);
                    }
                }
            }

            runtime.dwell_elapsed += dt;

            // `shouldAdvanceRow`: the deadline forces the change, while a
            // phrase flip only changes Scene when its chance roll passes.
            // `should_advance_row` calls the RNG only on a phrase flip.
            let decision = should_advance_row(
                &ShouldAdvanceRow {
                    dwell: runtime.dwell_elapsed,
                    min_seconds: Some(scene_timing.min_seconds),
                    max_seconds: Some(scene_timing.max_seconds),
                    target_seconds: Some(runtime.dwell_target),
                    phrase_flipped,
                },
                || self.performance.rng.next_f64(),
            );
            if !decision.advance {
                self.performance.rows.insert(row, runtime);
                continue;
            }

            let pending_scene_id = runtime.next_scene_id.clone();
            self.performance.rows.insert(row, runtime);

            let next_scene = {
                let scenes = &self.scenes.scenes;
                resolve_row_advance_scene_with_disabled(
                    &ResolveRowAdvanceScene {
                        scenes,
                        row_index: row,
                        current_scene_id: scene_id.as_deref(),
                        pending_scene_id: pending_scene_id.as_deref(),
                        order: &order,
                        row_names: &row_names,
                    },
                    &disabled,
                    || self.performance.rng.next_f64(),
                )
                .and_then(|scene| scene.get("id").and_then(Value::as_str))
                .map(str::to_string)
            };

            if let Some(next_scene) = next_scene {
                if self.scene_is_standalone(&next_scene) {
                    // The first cell to reach a standalone Scene takes the
                    // whole screen with it; no further row advances this tick.
                    // Defer while any row fade is still in flight so the fade
                    // is not snapped to completion before the whole-screen
                    // fade starts; the pending advance retries next tick.
                    if !self.performance.row_transitions.is_empty() {
                        continue;
                    }
                    self.apply_scene_action(&single_param("sceneId", &next_scene))?;
                    return Ok(json!({ "advanced": advanced + 1 }));
                }
                self.apply_scene_row_transition(&next_scene, row)?;
                advanced += 1;
            }
        }

        Ok(json!({ "advanced": advanced }))
    }

    /// Advance the live standalone Scene's whole-screen dwell by one tick.
    ///
    /// The deadline is the dwell picked when the Scene went live; a phrase
    /// flip may advance it early under the same chance rule as a cell dwell.
    /// A Scene that was disabled, removed or un-marked standalone while live
    /// exits immediately. Returns the number of rows that changed Scene.
    fn tick_standalone(&mut self, dt: f64, phrase_flipped: bool) -> Result<usize, StoreError> {
        let Some(mut runtime) = self.performance.standalone.clone() else {
            return Ok(0);
        };
        let scene = self
            .scenes
            .scenes
            .iter()
            .find(|scene| {
                scene.get("id").and_then(Value::as_str) == Some(runtime.scene_id.as_str())
            })
            .cloned();
        let still_live = scene
            .as_ref()
            .is_some_and(|scene| is_scene_enabled(scene) && is_scene_standalone(scene));
        if !still_live {
            return self.exit_standalone_scene(&runtime.scene_id.clone());
        }
        runtime.dwell_elapsed += dt;
        let timing =
            resolve_scene_timing_at(scene.as_ref(), Some(&self.scenes.performance), self.bpm());
        let decision = should_advance_row(
            &ShouldAdvanceRow {
                dwell: runtime.dwell_elapsed,
                min_seconds: Some(timing.min_seconds),
                max_seconds: Some(timing.max_seconds),
                target_seconds: Some(runtime.dwell_target),
                phrase_flipped,
            },
            || self.performance.rng.next_f64(),
        );
        if !decision.advance {
            self.performance.standalone = Some(runtime);
            return Ok(0);
        }
        self.exit_standalone_scene(&runtime.scene_id.clone())
    }

    /// Leave the standalone Scene: every row transitions in the same tick to
    /// its next ordinary cell — a random one in random order, the next
    /// in-order Scene after the standalone Scene in serial order. Standalone
    /// Scenes are never an exit target. Returns the number of rows changed.
    fn exit_standalone_scene(&mut self, scene_id: &str) -> Result<usize, StoreError> {
        self.performance.standalone = None;
        let row_names = self.row_names();
        let disabled = self.disabled_cells();
        let row_count = self.row_count_for(&row_names);
        let order = self
            .scenes
            .performance
            .get("order")
            .and_then(Value::as_str)
            .unwrap_or("in-order")
            .to_string();
        let mut advanced = 0usize;
        for row in 0..row_count {
            let pick = if order == "random" {
                self.pick_next_scene_for_row_excluding_standalone(row, Some(scene_id), &row_names)
            } else {
                serial_successor_excluding_standalone(
                    &self.scenes.scenes,
                    row,
                    scene_id,
                    &row_names,
                    &disabled,
                )
                .and_then(|scene| scene.get("id").and_then(Value::as_str))
                .map(str::to_string)
            };
            if let Some(pick) = pick
                && self.apply_scene_row_transition(&pick, row)?.is_some()
            {
                advanced += 1;
            }
        }
        Ok(advanced)
    }

    /// Apply one Scene to one row and start its crossfade. Resets the row's
    /// dwell target (`applySceneRowNow`, `scenes.js:2250-2525`).
    pub(crate) fn apply_scene_row_transition(
        &mut self,
        scene_id: &str,
        row: usize,
    ) -> Result<Option<RowApplyOutcome>, StoreError> {
        // A standalone Scene is always applied whole-scene, from every source
        // (including a row cell). That also keeps the Auto-mode standalone
        // hold instead of breaking it.
        if self.scene_is_standalone(scene_id) {
            self.apply_scene_action(&single_param("sceneId", scene_id))?;
            return Ok(None);
        }
        // A per-row apply breaks a live standalone Scene's whole-screen hold:
        // the user (or the exit path) has chosen this row's cell directly.
        self.performance.standalone = None;
        let Some(outcome) = self.apply_scene_row_now(scene_id, row, true) else {
            return Ok(None);
        };
        self.reset_row_runtime(
            row,
            Some(scene_id.to_string()),
            outcome.group_ids.first().cloned(),
        );
        if !outcome.ghost_group_ids.is_empty() {
            self.performance.row_transitions.insert(
                row,
                RowTransition {
                    row,
                    group_ids: outcome.group_ids.clone(),
                    ghost_group_ids: outcome.ghost_group_ids.clone(),
                    from_alphas: outcome.from_alphas.clone(),
                    target_alphas: outcome.target_alphas.clone(),
                    elapsed: 0.0,
                    duration: outcome.duration,
                },
            );
            self.deltas.push(
                "scenes/SET_ROW_PROGRESS",
                json!({ "rowIndex": row, "progress": 0.0 }),
            );
        }
        if self.performance.enabled {
            self.persist_best_effort();
        }
        Ok(Some(outcome))
    }

    /// Finish one row crossfade: bake the target alpha, remove the ghost Group
    /// and its Modules, drop the transition state (`completeRowTransition`,
    /// `scenes.js:1150-1178`).
    pub(crate) fn complete_row_transition(&mut self, row: usize) {
        let Some(transition) = self.performance.row_transitions.remove(&row) else {
            return;
        };
        for (index, group_id) in transition.group_ids.iter().enumerate() {
            let alpha = transition.target_alpha_at(index);
            self.set_group_alpha(group_id, alpha, true);
        }
        for ghost_id in &transition.ghost_group_ids {
            self.remove_live_group(ghost_id);
        }
        self.deltas
            .push("scenes/CLEAR_ROW_PROGRESS", json!({ "rowIndex": row }));
        // The dwell target was chosen when the incoming Scene was applied and
        // did not advance during the fade, so restarting is a no-op except for
        // clearing the mid-dwell pick.
        if let Some(runtime) = self.performance.rows.get_mut(&row) {
            runtime.dwell_elapsed = 0.0;
            runtime.next_scene_id = None;
            runtime.pick_pending = false;
        }
    }

    /// Finish every in-flight row crossfade (`completeAllRowTransitions`).
    pub(crate) fn complete_all_row_transitions(&mut self) {
        let rows: Vec<usize> = self.performance.row_transitions.keys().copied().collect();
        for row in &rows {
            self.complete_row_transition(*row);
        }
        if !rows.is_empty() {
            self.deltas.push("scenes/CLEAR_ALL_ROW_PROGRESS", json!({}));
        }
    }

    /// `completeTransition` for the whole-scene transition (`scenes.js:1870-1890`):
    /// bake the incoming alphas, remove the outgoing Groups, clear the flag.
    pub(crate) fn complete_whole_scene_transition(&mut self) {
        self.pending_transition_capture = None;
        let Some(transition) = self.performance.transition.take() else {
            return;
        };
        if transition.shader_effect().is_none() {
            // A Fade owns per-layer row fades: finish any still-running ones
            // so direct callers cannot leave stale row transitions or ghosts.
            self.complete_all_row_transitions();
        }
        for (group_id, alpha) in &transition.to {
            self.set_group_alpha(group_id, *alpha, true);
        }
        for (group_id, _) in &transition.from {
            self.remove_live_group(group_id);
        }
        self.deltas.push("scenes/SET_TRANSITIONING", json!(false));
    }

    /// Record the whole-scene transition started by `applySceneNow`.
    ///
    /// `effect` is the already-resolved shader effect (native or ISF). A
    /// `Some` effect leaves a pending capture request for the window loop (see
    /// [`Store::take_pending_transition_capture`]); `Fade` and unknown kinds
    /// pass `None`, do not capture, and also install per-layer row fades (the
    /// shared ghost + row-fade crossfade path).
    pub(crate) fn begin_whole_scene_transition(
        &mut self,
        from: Vec<(String, f64)>,
        to: Vec<(String, f64)>,
        kind: String,
        effect: Option<crate::scene_transition::TransitionEffect>,
    ) {
        let duration =
            normalize_transition_duration(self.scenes.performance.get("transitionSeconds"));
        self.pending_transition_capture = effect.clone();
        let fade = effect.is_none() && kind == FADE_TRANSITION;
        if fade {
            self.install_whole_scene_row_transitions(&from, &to, 0.0, duration);
        }
        self.performance.transition = Some(WholeSceneTransition {
            from,
            to,
            kind,
            effect,
            elapsed: 0.0,
            duration,
        });
        self.performance.progress_emit_elapsed = 0.0;
        self.deltas.push("scenes/SET_TRANSITIONING", json!(true));
    }

    /// Install the per-layer `RowTransition`s a whole-scene Fade drives.
    ///
    /// Fade reuses the row-fade crossfade so every Layer pairs its outgoing
    /// ghost with its incoming Groups and inheriting rows sample the blended
    /// texture instead of the raw incoming one. Groups are grouped by
    /// `scene_row` (in `from`/`to` order); a Group without a layer stamp gets
    /// a synthetic unique row key so nothing is dropped.
    fn install_whole_scene_row_transitions(
        &mut self,
        from: &[(String, f64)],
        to: &[(String, f64)],
        elapsed: f64,
        duration: f64,
    ) {
        let max_real_row = self
            .state
            .groups
            .iter()
            .filter_map(|group| group.scene_row)
            .chain(self.performance.rows.keys().copied())
            .chain(self.performance.row_transitions.keys().copied())
            .max();
        let mut next_synthetic = max_real_row.map(|row| row + 1).unwrap_or(0);
        let mut rows: BTreeMap<usize, RowTransition> = BTreeMap::new();
        for (group_id, alpha) in from {
            let row = self.transition_row_for(group_id, &mut next_synthetic);
            let entry = rows.entry(row).or_insert_with(|| RowTransition {
                row,
                group_ids: Vec::new(),
                ghost_group_ids: Vec::new(),
                from_alphas: Vec::new(),
                target_alphas: Vec::new(),
                elapsed,
                duration,
            });
            entry.ghost_group_ids.push(group_id.clone());
            entry.from_alphas.push(*alpha);
        }
        for (group_id, alpha) in to {
            let row = self.transition_row_for(group_id, &mut next_synthetic);
            let entry = rows.entry(row).or_insert_with(|| RowTransition {
                row,
                group_ids: Vec::new(),
                ghost_group_ids: Vec::new(),
                from_alphas: Vec::new(),
                target_alphas: Vec::new(),
                elapsed,
                duration,
            });
            entry.group_ids.push(group_id.clone());
            entry.target_alphas.push(*alpha);
        }
        self.performance.row_transitions = rows;
    }

    /// The row a whole-scene transition's Group belongs to, allocating a
    /// synthetic unique row key for a Group with no layer stamp.
    fn transition_row_for(&self, group_id: &str, next_synthetic: &mut usize) -> usize {
        if let Some(row) = self
            .state
            .find_group(group_id)
            .and_then(|group| group.scene_row)
        {
            return row;
        }
        let row = *next_synthetic;
        *next_synthetic += 1;
        row
    }

    /// Take the capture request a just-started shader transition left behind.
    ///
    /// The window loop calls this before rendering the first frame of the
    /// incoming Scene: main still holds the outgoing Scene at that point, so
    /// the compositor can copy it once. The request is consumed either way.
    pub fn take_pending_transition_capture(
        &mut self,
    ) -> Option<crate::scene_transition::TransitionEffect> {
        self.pending_transition_capture.take()
    }

    /// Downgrade the active whole-scene transition to the Fade crossfade.
    ///
    /// Used when the outgoing frame could not be captured (no main texture yet,
    /// a resize invalidated it) or the effect could not compile. The change is
    /// never dropped: the incoming Groups are reset to alpha 0 and the outgoing
    /// ones to the alpha they recorded when the change started — exactly the
    /// Fade setup — so `scenes/tick` crossfades them as usual and the Scene
    /// change still completes. Returns `true` when a shader transition was
    /// downgraded.
    pub fn fall_back_scene_transition_to_fade(&mut self) -> bool {
        self.pending_transition_capture = None;
        let Some(transition) = self.performance.transition.as_ref() else {
            return false;
        };
        if transition.shader_effect().is_none() {
            return false;
        }
        let from = transition.from.clone();
        let to = transition.to.clone();
        let elapsed = transition.elapsed;
        let duration = transition.duration;
        // Resume the Fade from the transition's *current* eased progress; the
        // JS only clears the shader and lets the next tick lerp, so a fallback
        // at 90% must not snap the incoming Scene off (R-36).
        let eased = smoothstep(transition.progress());
        if let Some(transition) = self.performance.transition.as_mut() {
            transition.kind = FADE_TRANSITION.to_string();
            transition.effect = None;
        }
        for (group_id, alpha) in &to {
            self.set_group_alpha(group_id, alpha * eased, true);
        }
        for (group_id, alpha) in &from {
            if let Some(group) = self.state.find_group_mut(group_id) {
                group.hidden = false;
                group.transition_ghost = Some(true);
            }
            self.set_group_alpha(group_id, alpha * (1.0 - eased), true);
        }
        // Continue seamlessly as a Fade: install the layer row fades at the
        // transition's current timeline.
        self.install_whole_scene_row_transitions(&from, &to, elapsed, duration);
        true
    }

    /// Advance the whole-scene transition (`scenes.js:3860-3910`).
    ///
    /// A shader transition advances only its timeline: both Scenes render at
    /// their final opacity and the effect does the blending, exactly like the
    /// JS `if (!transition.shader)` guard around the alpha loop. The Fade path
    /// normally leaves the alphas to its per-layer row fades (so no Group is
    /// animated twice); only when no row fade covers it (direct/final tick)
    /// does it run the per-Group alpha loop.
    fn advance_whole_scene_transition(&mut self, delta: f64, emit_progress: bool) {
        let Some(mut transition) = self.performance.transition.clone() else {
            return;
        };
        transition.elapsed += delta;
        let progress = transition.progress();

        if transition.shader_effect().is_none() && self.performance.row_transitions.is_empty() {
            let eased = smoothstep(progress);
            for (group_id, alpha) in &transition.to {
                self.set_group_alpha(group_id, alpha * eased, emit_progress);
            }
            for (group_id, alpha) in &transition.from {
                self.set_group_alpha(group_id, alpha * (1.0 - eased), emit_progress);
            }
        }

        if progress >= 1.0 {
            self.performance.transition = Some(transition);
            self.complete_whole_scene_transition();
        } else {
            self.performance.transition = Some(transition);
        }
    }

    /// Set a Group's alpha and (optionally) mirror it.
    fn set_group_alpha(&mut self, group_id: &str, alpha: f64, emit: bool) {
        let alpha = if alpha.is_finite() {
            alpha.clamp(0.0, 1.0)
        } else {
            1.0
        };
        if let Some(group) = self.state.find_group_mut(group_id) {
            group.alpha = alpha;
        }
        if emit {
            self.deltas.push(
                "groups/UPDATE_GROUP",
                json!({ "groupId": group_id, "data": { "alpha": alpha } }),
            );
        }
    }
}

/// Build a one-key parameter map for calling an action helper directly.
fn single_param(key: &str, value: &str) -> Map<String, Value> {
    let mut params = Map::new();
    params.insert(key.to_string(), json!(value));
    params
}

#[cfg(test)]
mod tests {
    //! Deterministic runtime tests (no GPU). The compositor's row-fade blend
    //! is covered in `compositor.rs` (lavapipe).
    use super::*;
    use crate::store_ops::Store;
    use modv_engine::delta::Mutation;
    use serde_json::json;

    /// A unique temp directory for the `scenes.json` round-trip tests.
    fn temp_dir(prefix: &str) -> std::path::PathBuf {
        static COUNTER: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
        let dir = std::env::temp_dir().join(format!(
            "modv-{prefix}-{}-{}",
            std::process::id(),
            COUNTER.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("temp dir");
        dir
    }

    fn scene(id: &str, name: &str) -> Value {
        json!({
            "id": id,
            "name": name,
            "groups": [
                {
                    "id": format!("{id}-bg"),
                    "name": "Background",
                    "hidden": false,
                    "modules": [format!("{id}-bands")],
                    "enabled": 1,
                    "alpha": 1,
                    "inherit": false,
                    "inheritFrom": -1,
                    "pipeline": false,
                    "clearing": true,
                    "compositeOperation": "normal",
                },
                {
                    "id": format!("{id}-fx"),
                    "name": "Effects",
                    "hidden": false,
                    "modules": [format!("{id}-ball")],
                    "enabled": 1,
                    "alpha": 1,
                    "inherit": true,
                    "inheritFrom": format!("{id}-bg"),
                    "pipeline": false,
                    "clearing": true,
                    "compositeOperation": "normal",
                },
            ],
            "modules": {
                format!("{id}-bands"): {
                    "$id": format!("{id}-bands"),
                    "$moduleName": "Bands",
                    "meta": { "name": "Bands", "enabled": true },
                    "props": {},
                    "data": {},
                    "$props": {},
                },
                format!("{id}-ball"): {
                    "$id": format!("{id}-ball"),
                    "$moduleName": "Ball",
                    "meta": { "name": "Ball", "enabled": true },
                    "props": { "amount": 3 },
                    "data": {},
                    "$props": {},
                },
            },
        })
    }

    fn store_with_scenes() -> Store {
        let mut store = Store::new();
        for (id, name) in [
            ("scene-a", "Alpha"),
            ("scene-b", "Beta"),
            ("scene-c", "Gamma"),
        ] {
            store
                .dispatch(
                    "scenes/loadSceneFromJson",
                    json!({ "scene": scene(id, name), "apply": false, "persist": false }),
                )
                .expect("scene loads");
        }
        store.performance.rng = Rng::seeded(7);
        store
            .dispatch(
                "scenes/updatePerformance",
                json!({
                    "config": {
                        "minSeconds": 1,
                        "maxSeconds": 2,
                        "transitionSeconds": 1,
                        "order": "in-order",
                        "allowedTransitions": ["None"],
                    }
                }),
            )
            .expect("performance config");
        store.drain_deltas();
        store
    }

    fn delta_types(store: &mut Store) -> Vec<String> {
        store
            .drain_deltas()
            .into_iter()
            .map(|mutation| mutation.r#type)
            .collect()
    }

    fn tick(store: &mut Store, seconds: f64) {
        store
            .dispatch("scenes/tick", json!({ "delta": seconds * 1000.0 }))
            .expect("tick dispatches");
    }

    fn tick_with_phrase(store: &mut Store, seconds: f64, phrase_flipped: bool) {
        store
            .dispatch(
                "scenes/tick",
                json!({ "delta": seconds * 1000.0, "phraseFlipped": phrase_flipped }),
            )
            .expect("tick dispatches");
    }

    /// Simulate `seconds` at 60 fps (the tick clamps dwell time per frame, so
    /// a single large delta would not advance the dwell).
    fn advance(store: &mut Store, seconds: f64) {
        let steps = (seconds * 60.0).ceil() as usize;
        for _ in 0..steps {
            tick(store, 1.0 / 60.0);
        }
    }

    #[test]
    fn scene_prewarm_targets_merge_registry_defaults_and_dedupe_heavy_modules() {
        let store = Store::new();
        let scene = json!({
            "id": "prewarm",
            "groups": [{
                "name": "Background",
                "modules": [
                    {"$moduleName": "Plane9 Sun", "props": {"quality": "balanced"}},
                    {"$moduleName": "Plane9 Sun", "props": {"quality": "full"}},
                    {"$moduleName": "Bands", "props": {"quality": "full"}}
                ]
            }]
        });
        let targets = store.scene_row_prewarm_targets(&scene, 0, &["Background".to_string()]);
        assert_eq!(targets.len(), 1, "light and duplicate modules are skipped");
        let target = &targets[0];
        assert_eq!(target.kind, PrewarmKind::Point10);
        assert_eq!(target.name, "Plane9 Sun");
        assert_eq!(target.quality, "balanced", "the first Scene override wins");
        assert!(target.heavy);
    }

    /// A Layer can hold several Groups; the mid-dwell pre-warm for the next
    /// cell must cover the heavy modules of *every* Group in that Layer, not
    /// just the first flattened Group.
    #[test]
    fn scene_prewarm_targets_cover_every_group_in_the_layer() {
        let store = Store::new();
        let scene = json!({
            "id": "prewarm-multi",
            "layers": [
                {"groups": [
                    {
                        "id": "g0",
                        "name": "Background",
                        "modules": ["m0"],
                        "enabled": 1,
                        "alpha": 1,
                    },
                    {
                        "id": "g1",
                        "name": "Effects",
                        "modules": ["m1"],
                        "enabled": 1,
                        "alpha": 1,
                    }
                ]},
                {"groups": [{
                    "id": "g2",
                    "name": "Foreground",
                    "modules": ["m2"],
                    "enabled": 1,
                    "alpha": 1,
                }]},
            ],
            "modules": {
                "m0": {
                    "$id": "m0",
                    "$moduleName": "Plane9 Sun",
                    "meta": {"name": "Plane9 Sun", "enabled": true},
                    "props": {"quality": "full"},
                    "data": {},
                    "$props": {},
                },
                "m1": {
                    "$id": "m1",
                    "$moduleName": "Point10 Waveform",
                    "meta": {"name": "Point10 Waveform", "enabled": true},
                    "props": {"quality": "full"},
                    "data": {},
                    "$props": {},
                },
                "m2": {
                    "$id": "m2",
                    "$moduleName": "Point10 Particle Field",
                    "meta": {"name": "Point10 Particle Field", "enabled": true},
                    "props": {"quality": "full"},
                    "data": {},
                    "$props": {},
                },
            },
        });
        let row_names: Vec<String> = Vec::new();
        let layer0 = store.scene_row_prewarm_targets(&scene, 0, &row_names);
        let names: Vec<&str> = layer0.iter().map(|target| target.name.as_str()).collect();
        assert_eq!(
            names,
            vec!["Plane9 Sun", "Point10 Waveform"],
            "both Groups in Layer 0 contribute their heavy modules"
        );
        let layer1 = store.scene_row_prewarm_targets(&scene, 1, &row_names);
        let names: Vec<&str> = layer1.iter().map(|target| target.name.as_str()).collect();
        assert_eq!(
            names,
            vec!["Point10 Particle Field"],
            "Layer 1 warms its own Group, not Layer 0's second Group"
        );
    }

    /// A Layer with two Groups crossfades both Groups: each keeps its own
    /// alpha scaled by the eased progress instead of every Group jumping to
    /// the Layer's maximum alpha.
    #[test]
    fn multi_group_layer_fade_keeps_each_groups_own_alpha() {
        fn layered_scene(id: &str, alpha2: f64) -> Value {
            json!({
                "id": id,
                "name": id,
                "layers": [{"groups": [
                    {
                        "id": format!("{id}-g0"),
                        "name": "Background",
                        "hidden": false,
                        "modules": [format!("{id}-m0")],
                        "enabled": 1,
                        "alpha": 1,
                        "inherit": false,
                        "inheritFrom": -1,
                        "pipeline": false,
                        "clearing": true,
                        "compositeOperation": "normal",
                    },
                    {
                        "id": format!("{id}-g1"),
                        "name": "Effects",
                        "hidden": false,
                        "modules": [format!("{id}-m1")],
                        "enabled": 1,
                        "alpha": alpha2,
                        "inherit": false,
                        "inheritFrom": -1,
                        "pipeline": false,
                        "clearing": true,
                        "compositeOperation": "normal",
                    }
                ]}],
                "modules": {
                    format!("{id}-m0"): {
                        "$id": format!("{id}-m0"),
                        "$moduleName": "Bands",
                        "meta": {"name": "Bands", "enabled": true},
                        "props": {},
                        "data": {},
                        "$props": {},
                    },
                    format!("{id}-m1"): {
                        "$id": format!("{id}-m1"),
                        "$moduleName": "Ball",
                        "meta": {"name": "Ball", "enabled": true},
                        "props": {"amount": 3},
                        "data": {},
                        "$props": {},
                    },
                },
            })
        }

        let mut store = Store::new();
        for scene in [layered_scene("alpha", 0.5), layered_scene("beta", 0.5)] {
            store
                .dispatch(
                    "scenes/loadSceneFromJson",
                    json!({ "scene": scene, "apply": false, "persist": false }),
                )
                .expect("scene loads");
        }
        store
            .dispatch(
                "scenes/updatePerformance",
                json!({ "config": { "transitionSeconds": 2, "order": "in-order" } }),
            )
            .expect("performance config");
        store.drain_deltas();

        store
            .apply_scene_row_transition("alpha", 0)
            .expect("first apply")
            .expect("first apply produces Groups");
        let outcome = store
            .apply_scene_row_transition("beta", 0)
            .expect("second apply")
            .expect("second apply produces Groups");
        assert_eq!(outcome.group_ids.len(), 2, "both Layer Groups are incoming");
        assert_eq!(outcome.ghost_group_ids.len(), 2, "both Layer Groups ghost");

        // Half-way through a 2 s fade the eased progress is 0.5: the
        // full-alpha Group sits at 0.5 and the half-alpha Group at 0.25 on
        // both halves.
        tick(&mut store, 1.0);
        let alpha_of = |store: &Store, group_id: &str| {
            store
                .state()
                .groups
                .iter()
                .find(|group| group.id == group_id)
                .expect("group is live")
                .alpha
        };
        for (group_id, expected) in [
            (&outcome.ghost_group_ids[0], 0.5),
            (&outcome.ghost_group_ids[1], 0.25),
            (&outcome.group_ids[0], 0.5),
            (&outcome.group_ids[1], 0.25),
        ] {
            let alpha = alpha_of(&store, group_id);
            assert!(
                (alpha - expected).abs() < 1e-9,
                "{group_id} alpha {alpha} != {expected} mid-fade"
            );
        }
    }

    #[test]
    fn start_performance_applies_every_row_and_starts_dwells() {
        let mut store = store_with_scenes();
        store
            .dispatch("scenes/startPerformance", json!({}))
            .expect("startPerformance dispatches");

        assert!(store.performance_runtime().enabled);
        assert_eq!(store.performance_runtime().rows.len(), 2);
        let live: Vec<&Group> = store
            .state()
            .groups
            .iter()
            .filter(|group| group.name == "Background" || group.name == "Effects")
            .collect();
        assert_eq!(live.len(), 2, "both rows have a live Group");
        for row in 0..2 {
            let runtime = store.row_runtime(row).expect("row runtime");
            assert!(runtime.current_scene_id.is_some());
            assert!(
                runtime.dwell_target >= 1.0 && runtime.dwell_target <= 2.0,
                "per-cell target in [min, max]: {}",
                runtime.dwell_target
            );
        }
    }

    #[test]
    fn start_performance_leaves_empty_layers_empty() {
        // Empty layers are meaningful and preserved: Auto mode must not
        // positionally fill a hole between two populated layers.
        let mut store = Store::new();
        store
            .dispatch(
                "scenes/loadSceneFromJson",
                json!({
                    "scene": {
                        "id": "sparse",
                        "name": "Sparse",
                        "layers": [
                            {"groups": []},
                            {"groups": []},
                            {"groups": []},
                            {"groups": [{
                                "id": "sparse-cam",
                                "name": "WEBCAM",
                                "modules": ["sparse-cam-mod"],
                                "enabled": 1,
                                "alpha": 1,
                            }]},
                            {"groups": [{
                                "id": "sparse-bg",
                                "name": "Background",
                                "modules": ["sparse-bg-mod"],
                                "enabled": 1,
                                "alpha": 1,
                            }]},
                        ],
                        "modules": {
                            "sparse-cam-mod": {
                                "$id": "sparse-cam-mod",
                                "$moduleName": "Bands",
                                "meta": { "name": "Bands", "enabled": true },
                                "props": {},
                                "data": {},
                                "$props": {},
                            },
                            "sparse-bg-mod": {
                                "$id": "sparse-bg-mod",
                                "$moduleName": "Ball",
                                "meta": { "name": "Ball", "enabled": true },
                                "props": { "amount": 3 },
                                "data": {},
                                "$props": {},
                            },
                        },
                    },
                    "apply": false,
                    "persist": false,
                }),
            )
            .expect("scene loads");
        store
            .dispatch(
                "scenes/updatePerformance",
                json!({ "config": { "transitionSeconds": 0 } }),
            )
            .expect("performance config");
        store
            .dispatch("scenes/startPerformance", json!({}))
            .expect("startPerformance dispatches");

        assert_eq!(
            store
                .state()
                .groups
                .iter()
                .filter(|group| group.name == "Background")
                .count(),
            1
        );
        assert_eq!(
            store
                .state()
                .groups
                .iter()
                .filter(|group| group.name == "WEBCAM")
                .count(),
            1
        );
        assert!(
            store
                .state()
                .groups
                .iter()
                .all(|group| ![0, 1, 2].contains(&group.scene_row.unwrap_or(usize::MAX))),
            "the empty layers stay empty"
        );
    }

    #[test]
    fn a_row_with_every_cell_disabled_never_advances() {
        let mut store = store_with_scenes();
        for scene_id in ["scene-a", "scene-b", "scene-c"] {
            store
                .dispatch(
                    "scenes/setCellEnabled",
                    json!({ "sceneId": scene_id, "rowIndex": 0, "enabled": false }),
                )
                .expect("disable row 0 cell");
        }
        store
            .dispatch("scenes/startPerformance", json!({}))
            .expect("start");
        if let Some(row) = store.performance.rows.get_mut(&1) {
            row.dwell_target = 1.0;
        }
        store.drain_deltas();

        advance(&mut store, 2.0);

        assert!(
            store.row_transition(0).is_none(),
            "a fully disabled row must not start a crossfade"
        );
        assert!(
            !store
                .state()
                .groups
                .iter()
                .any(|group| group.scene_row == Some(0)),
            "no Scene was applied to the fully disabled row"
        );
    }

    #[test]
    fn dwell_advance_skips_a_disabled_cell() {
        let mut store = store_with_scenes();
        store
            .dispatch("scenes/startPerformance", json!({}))
            .expect("start");
        assert_eq!(
            store
                .row_runtime(0)
                .and_then(|row| row.current_scene_id.as_deref()),
            Some("scene-a")
        );
        store
            .dispatch(
                "scenes/setCellEnabled",
                json!({ "sceneId": "scene-b", "rowIndex": 0, "enabled": false }),
            )
            .expect("disable scene-b row 0");
        store.performance.rows.get_mut(&0).unwrap().dwell_target = 1.0;
        if let Some(row) = store.performance.rows.get_mut(&1) {
            row.dwell_target = 60.0;
        }
        store.drain_deltas();

        advance(&mut store, 1.05);

        let transition = store.row_transition(0).cloned().expect("row 0 advanced");
        let incoming = store
            .state()
            .find_group(&transition.group_ids[0])
            .expect("incoming group");
        assert_eq!(
            incoming.scene_id.as_deref(),
            Some("scene-c"),
            "the in-order advance skipped the disabled scene-b cell"
        );
    }

    #[test]
    fn random_scene_order_round_trips_and_drives_the_next_pick() {
        let dir = temp_dir("performance-order");
        let state_path = dir.join("engine-state.json");
        let mut store = Store::with_state_path(Some(&state_path));
        for (id, name) in [
            ("scene-a", "Alpha"),
            ("scene-b", "Beta"),
            ("scene-c", "Gamma"),
        ] {
            store
                .dispatch(
                    "scenes/loadSceneFromJson",
                    json!({ "scene": scene(id, name), "apply": false, "persist": false }),
                )
                .expect("scene loads");
        }

        // The VmodV UI's payload: no `config` wrapper, exactly what the
        // order select dispatches (`performance_bar`).
        store
            .dispatch("scenes/updatePerformance", json!({ "order": "random" }))
            .expect("set the order");
        assert_eq!(
            store.scenes_state().performance["order"],
            json!("random"),
            "the live config takes the new order"
        );
        let saved: Value =
            serde_json::from_slice(&std::fs::read(dir.join("scenes.json")).expect("scenes.json"))
                .expect("json");
        assert_eq!(
            saved["performance"]["order"],
            json!("random"),
            "the order is persisted for the next launch"
        );

        // Reload from the saved document, exactly like a VmodV restart.
        let mut reloaded = Store::with_state_path(Some(&state_path));
        reloaded
            .dispatch("scenes/hydrateScenes", json!({}))
            .expect("hydrate");
        assert_eq!(
            reloaded.scenes_state().performance["order"],
            json!("random"),
            "the order survives a restart"
        );

        // Seed 7's first roll is 0.82, so the random pool [Beta, Gamma]
        // picks the second entry; in-order would pick Beta.
        reloaded.performance.rng = Rng::seeded(7);
        let row_names = reloaded.row_names();
        assert_eq!(
            reloaded
                .pick_next_scene_for_row(0, Some("scene-a"), &row_names)
                .as_deref(),
            Some("scene-c"),
            "the runtime pick reads the reloaded random order"
        );

        // Switching the live order at the same dispatch path the select uses
        // applies to the next pick without a restart.
        reloaded
            .dispatch("scenes/updatePerformance", json!({ "order": "in-order" }))
            .expect("set in-order");
        reloaded.performance.rng = Rng::seeded(7);
        assert_eq!(
            reloaded
                .pick_next_scene_for_row(0, Some("scene-a"), &row_names)
                .as_deref(),
            Some("scene-b"),
            "in-order advances to the next candidate"
        );

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn start_performance_does_not_apply_a_fully_disabled_grid() {
        let mut store = store_with_scenes();
        for scene_id in ["scene-a", "scene-b", "scene-c"] {
            for row in [0, 1] {
                store
                    .dispatch(
                        "scenes/setCellEnabled",
                        json!({ "sceneId": scene_id, "rowIndex": row, "enabled": false }),
                    )
                    .expect("disable cell");
            }
        }
        store
            .dispatch("scenes/startPerformance", json!({}))
            .expect("start");

        assert!(
            store.performance_runtime().rows.is_empty(),
            "no row has an enabled cell"
        );
        assert!(
            store.state().groups.is_empty(),
            "performance mode must not apply a disabled cell through the whole-Scene fallback"
        );
    }

    #[test]
    fn rows_with_different_dwell_targets_advance_independently() {
        let mut store = store_with_scenes();
        store
            .dispatch("scenes/startPerformance", json!({}))
            .expect("start");
        // Make the two rows' deadlines unambiguous.
        store.performance.rows.get_mut(&0).unwrap().dwell_target = 1.5;
        store.performance.rows.get_mut(&1).unwrap().dwell_target = 5.0;
        store.drain_deltas();

        // Advance just past the first row's deadline.
        for _ in 0..100 {
            tick(&mut store, 1.0 / 60.0);
        }

        let first = store.row_transition(0).expect("row 0 started a crossfade");
        assert_eq!(first.from_alpha_at(0), 1.0);
        assert!(store.row_transition(1).is_none(), "row 1 is still dwelling");
        let second = store.row_runtime(1).expect("row 1 runtime");
        assert!(
            (second.dwell_elapsed - 100.0 / 60.0).abs() < 0.01,
            "row 1 kept dwelling: {}",
            second.dwell_elapsed
        );
    }

    #[test]
    fn phrase_flip_before_the_minimum_window_never_advances() {
        let mut store = store_with_scenes();
        store
            .dispatch(
                "scenes/updatePerformance",
                json!({ "config": { "minSeconds": 2, "maxSeconds": 10 } }),
            )
            .expect("timing");
        store
            .dispatch("scenes/startPerformance", json!({}))
            .expect("start");
        // A single long target so only the phrase chance can move the row.
        store.performance.rows.get_mut(&0).unwrap().dwell_target = 10.0;
        store.performance.rows.get_mut(&1).unwrap().dwell_target = 10.0;
        advance(&mut store, 1.0);

        store.performance.rng = Rng::seeded(16); // first roll 0.076
        tick_with_phrase(&mut store, 0.05, true);

        assert!(
            store.row_transition(0).is_none(),
            "a phrase before minSeconds has a 0% chance"
        );
        assert_eq!(
            store.row_runtime(0).unwrap().current_scene_id.as_deref(),
            Some("scene-a")
        );
    }

    #[test]
    fn phrase_flip_mid_window_advances_only_when_the_seeded_roll_passes() {
        fn run(seed: u64) -> bool {
            let mut store = store_with_scenes();
            store
                .dispatch(
                    "scenes/updatePerformance",
                    json!({ "config": { "minSeconds": 1, "maxSeconds": 10 } }),
                )
                .expect("timing");
            store
                .dispatch("scenes/startPerformance", json!({}))
                .expect("start");
            store.performance.rows.get_mut(&0).unwrap().dwell_target = 10.0;
            store.performance.rows.get_mut(&1).unwrap().dwell_target = 10.0;
            advance(&mut store, 5.0);

            store.performance.rng = Rng::seeded(seed);
            tick_with_phrase(&mut store, 0.0, true);
            store.row_transition(0).is_some()
        }

        // Midpoint chance is (5 - 1) / (10 - 1) ≈ 0.444.
        assert!(run(16), "roll 0.076 is below the midpoint chance");
        assert!(!run(19), "roll 0.918 is above the midpoint chance");
    }

    #[test]
    fn phrase_flip_at_or_after_the_maximum_window_always_advances() {
        let mut store = store_with_scenes();
        store
            .dispatch(
                "scenes/updatePerformance",
                json!({ "config": { "minSeconds": 1, "maxSeconds": 2 } }),
            )
            .expect("timing");
        store
            .dispatch("scenes/startPerformance", json!({}))
            .expect("start");
        store.performance.rows.get_mut(&0).unwrap().dwell_target = 2.0;
        store.performance.rows.get_mut(&1).unwrap().dwell_target = 60.0;
        advance(&mut store, 2.0);

        store.performance.rng = Rng::seeded(35); // first roll 0.994
        tick_with_phrase(&mut store, 0.05, true);

        assert!(
            store.row_transition(0).is_some(),
            "the deadline forces the row regardless of the roll"
        );
    }

    #[test]
    fn one_engine_audio_frame_drives_input_links_and_the_phrase_scene_tick() {
        let mut store = store_with_scenes();
        store
            .dispatch(
                "scenes/updatePerformance",
                json!({"config": {"minSeconds": 1, "maxSeconds": 2, "allowedTransitions": ["None"]}}),
            )
            .expect("timing");
        store
            .dispatch("scenes/startPerformance", json!({}))
            .expect("start");
        store.performance.rows.get_mut(&0).unwrap().dwell_target = 2.0;
        store.performance.rows.get_mut(&1).unwrap().dwell_target = 60.0;
        advance(&mut store, 2.0);

        let group = store
            .state()
            .groups
            .iter()
            .find(|group| {
                group.name == "Background"
                    && group.scene_id.as_deref() == Some("scene-a")
                    && group.transition_ghost != Some(true)
            })
            .expect("live background group");
        let module_id = group.modules[0].clone();
        let module = store.state().modules.get(&module_id).expect("live module");
        let prop = module
            .dollar_props
            .as_object()
            .expect("module props")
            .iter()
            .find(|(_, descriptor)| descriptor.get("id").is_some())
            .map(|(prop, _)| prop.clone())
            .expect("a controllable prop");
        let input_id = module.dollar_props[&prop]["id"]
            .as_str()
            .expect("input id")
            .to_string();
        store
            .dispatch(
                "inputs/createInputLink",
                json!({
                    "inputId": input_id,
                    "type": "getter",
                    "location": "meyda/getFeature",
                    "args": ["bass"],
                    "source": "meyda"
                }),
            )
            .expect("audio link");

        let mut snapshot = modv_media::audio::analyser::AudioAnalyser::new(48_000.0).frame(0.0);
        snapshot.bands = [0.8, 0.2, 0.1];
        snapshot.phrase_drop = true;
        store.set_engine_audio(&snapshot, false, std::time::Duration::ZERO);
        let frame = store.audio().clone();
        store.update_input_links(&frame, std::time::Duration::ZERO);
        store
            .dispatch(
                "scenes/tick",
                json!({"delta": 50, "phraseFlipped": snapshot.phrase_drop}),
            )
            .expect("phrase tick");

        let value = store.state().modules[&module_id].props[&prop]
            .as_f64()
            .expect("audio-driven numeric prop");
        assert!((value - 0.8).abs() < 1e-6);
        assert!(
            store.row_transition(0).is_some(),
            "the same frame's phrase pulse advances the row at its deadline"
        );
    }

    #[test]
    fn no_phrase_flip_keeps_the_current_dwell_and_does_not_touch_the_rng() {
        let mut store = store_with_scenes();
        store
            .dispatch(
                "scenes/updatePerformance",
                json!({ "config": { "minSeconds": 1, "maxSeconds": 10 } }),
            )
            .expect("timing");
        store
            .dispatch("scenes/startPerformance", json!({}))
            .expect("start");
        store.performance.rows.get_mut(&0).unwrap().dwell_target = 10.0;
        store.performance.rows.get_mut(&1).unwrap().dwell_target = 60.0;
        advance(&mut store, 2.0);
        let dwell = store.row_runtime(0).unwrap().dwell_elapsed;
        let rng = store.performance.rng.clone();

        tick_with_phrase(&mut store, 0.05, false);

        assert!(store.row_transition(0).is_none());
        let runtime = store.row_runtime(0).unwrap();
        assert!((runtime.dwell_elapsed - (dwell + 0.05)).abs() < 1e-9);
        assert_eq!(
            store.performance.rng, rng,
            "without a phrase flip the random stream is untouched"
        );
    }

    #[test]
    fn per_row_dwell_windows_use_the_bar_unit_at_the_live_tempo() {
        let mut store = store_with_scenes();
        store
            .dispatch("beats/SET_BPM", json!({ "bpm": 120 }))
            .expect("bpm");
        store
            .dispatch(
                "scenes/updatePerformance",
                json!({
                    "config": {
                        "timingUnit": "bars",
                        "minSeconds": 1,
                        "maxSeconds": 2,
                    }
                }),
            )
            .expect("bar timing");
        store
            .dispatch("scenes/startPerformance", json!({}))
            .expect("start");

        for row in 0..2 {
            let target = store.row_runtime(row).unwrap().dwell_target;
            assert!(
                (2.0..=4.0).contains(&target),
                "1-2 bars at 120 BPM is 2-4 s, got {target}"
            );
        }
    }

    #[test]
    fn dwell_does_not_advance_during_a_row_transition_and_restarts_after() {
        let mut store = store_with_scenes();
        store
            .dispatch("scenes/startPerformance", json!({}))
            .expect("start");
        store.performance.rows.get_mut(&0).unwrap().dwell_target = 1.0;
        store.drain_deltas();

        advance(&mut store, 1.05);
        let transition = store
            .row_transition(0)
            .cloned()
            .expect("transition started");
        assert_eq!(transition.duration, 1.0);
        assert_eq!(store.row_runtime(0).unwrap().dwell_elapsed, 0.0);

        // Still mid-transition: dwell must not move.
        tick(&mut store, 0.4);
        assert_eq!(store.row_runtime(0).unwrap().dwell_elapsed, 0.0);
        assert!(store.row_transition(0).is_some());

        // Finish the fade; the row's dwell starts again from zero (the same
        // tick then accrues at most its clamped dt).
        tick(&mut store, 0.65);
        assert!(store.row_transition(0).is_none());
        let restarted = store.row_runtime(0).unwrap().dwell_elapsed;
        assert!(
            restarted <= 0.1 + 1e-9,
            "dwell restarts after the fade: {restarted}"
        );

        tick(&mut store, 0.05);
        let runtime = store.row_runtime(0).unwrap();
        assert!((runtime.dwell_elapsed - (restarted + 0.05)).abs() < 1e-9);
    }

    #[test]
    fn row_crossfade_follows_the_smoothstep_and_removes_the_ghost() {
        let mut store = store_with_scenes();
        store
            .dispatch("scenes/startPerformance", json!({}))
            .expect("start");
        store.performance.rows.get_mut(&0).unwrap().dwell_target = 1.0;
        advance(&mut store, 1.05);

        let transition = store.row_transition(0).cloned().expect("transition");
        let ghost_id = transition.ghost_group_ids[0].clone();
        let incoming_id = transition.group_ids[0].clone();
        let ghost_modules = store
            .state()
            .find_group(&ghost_id)
            .expect("ghost group exists")
            .modules
            .clone();
        assert!(!ghost_modules.is_empty(), "ghost owns the old modules");
        assert!(
            store
                .state()
                .find_group(&ghost_id)
                .unwrap()
                .transition_ghost
                == Some(true)
        );
        for module_id in &ghost_modules {
            assert!(
                store.state().modules.contains_key(module_id),
                "ghost module {module_id} stays active during the fade"
            );
        }

        // Park the fade at a known progress before sampling the alphas.
        store
            .performance
            .row_transitions
            .get_mut(&0)
            .unwrap()
            .elapsed = 0.0;
        tick(&mut store, 0.5);
        let incoming_alpha = store.state().find_group(&incoming_id).unwrap().alpha;
        let ghost_alpha = store.state().find_group(&ghost_id).unwrap().alpha;
        // smoothstep(0.5) = 0.5.
        assert!((incoming_alpha - 0.5).abs() < 1e-6, "{incoming_alpha}");
        assert!((ghost_alpha - 0.5).abs() < 1e-6, "{ghost_alpha}");

        tick(&mut store, 0.55);
        assert!(store.row_transition(0).is_none(), "transition finalised");
        assert!(
            store.state().find_group(&ghost_id).is_none(),
            "the ghost is removed"
        );
        for module_id in &ghost_modules {
            assert!(
                !store.state().modules.contains_key(module_id),
                "ghost module {module_id} released"
            );
        }
        assert_eq!(store.state().find_group(&incoming_id).unwrap().alpha, 1.0);
    }

    #[test]
    fn stopping_mid_transition_finalises_without_ghosts_or_transitions() {
        let mut store = store_with_scenes();
        store
            .dispatch("scenes/startPerformance", json!({}))
            .expect("start");
        store.performance.rows.get_mut(&0).unwrap().dwell_target = 1.0;
        advance(&mut store, 1.05);
        let transition = store.row_transition(0).cloned().expect("transition");
        tick(&mut store, 0.3);

        store
            .dispatch("scenes/stopPerformance", json!({}))
            .expect("stop");
        assert!(!store.performance_runtime().enabled);
        assert!(store.performance_runtime().row_transitions.is_empty());
        assert!(store.performance_runtime().rows.is_empty());
        assert!(
            store
                .state()
                .find_group(&transition.ghost_group_ids[0])
                .is_none(),
            "no orphaned ghost Group"
        );
        assert!(
            !store
                .state()
                .groups
                .iter()
                .any(|group| group.transition_ghost == Some(true))
        );
        assert_eq!(
            store
                .state()
                .find_group(&transition.group_ids[0])
                .unwrap()
                .alpha,
            1.0
        );
        let types = delta_types(&mut store);
        assert!(
            types
                .iter()
                .any(|type_| type_ == "scenes/UPDATE_PERFORMANCE")
        );
    }

    #[test]
    fn stopping_mid_whole_scene_shader_transition_drops_the_capture_and_ghosts() {
        let mut store = store_with_scenes();
        store
            .dispatch(
                "scenes/updatePerformance",
                json!({
                    "config": {
                        "allowedTransitions": ["Three Crossfade"],
                        "transitionSeconds": 1,
                    }
                }),
            )
            .expect("config");
        store
            .dispatch("scenes/applyScene", json!({ "sceneId": "scene-b" }))
            .expect("apply b");
        store
            .dispatch("scenes/applyScene", json!({ "sceneId": "scene-c" }))
            .expect("apply c");

        let transition = store
            .whole_scene_transition()
            .cloned()
            .expect("a shader transition is running");
        assert_eq!(transition.kind, "Three Crossfade");
        assert!(
            store.take_pending_transition_capture().is_some(),
            "the shader transition asked for the outgoing frame"
        );
        tick(&mut store, 0.4);

        store
            .dispatch("scenes/stopPerformance", json!({}))
            .expect("stop");

        assert!(!store.performance_runtime().enabled);
        assert!(
            store.whole_scene_transition().is_none(),
            "the in-flight whole-scene transition is finished, not left behind"
        );
        assert!(
            store.take_pending_transition_capture().is_none(),
            "no capture request survives the stop"
        );
        for (group_id, _) in &transition.from {
            assert!(
                store.state().find_group(group_id).is_none(),
                "the outgoing Scene is removed"
            );
        }
        for (group_id, alpha) in &transition.to {
            assert_eq!(
                store.state().find_group(group_id).unwrap().alpha,
                *alpha,
                "the incoming Scene lands at its target alpha"
            );
        }
        assert!(
            !store
                .state()
                .groups
                .iter()
                .any(|group| group.transition_ghost == Some(true)),
            "no ghost Group survives the stop"
        );
    }

    /// A preset document with one plain Group and no Modules: restoring it
    /// removes every Scene Group the performance runtime was pointing at.
    fn restored_preset() -> Value {
        json!({
            "groups": [{
                "id": "restored-group",
                "name": "Restored",
                "hidden": false,
                "modules": [],
                "enabled": 1,
                "alpha": 1,
                "inherit": false,
                "inheritFrom": -1,
                "pipeline": false,
                "clearing": false,
                "compositeOperation": "normal",
            }],
            "modules": {},
        })
    }

    /// Every Group/Module id in the live state.
    fn live_ids(store: &Store) -> Vec<String> {
        store
            .state()
            .groups
            .iter()
            .flat_map(|group| {
                std::iter::once(group.id.clone()).chain(group.modules.iter().cloned())
            })
            .collect()
    }

    /// No post-restore delta may mention an object the restore deleted.
    fn assert_no_stale_ids(deltas: &[Mutation], stale: &[String]) {
        for mutation in deltas {
            let payload = mutation.payload.to_string();
            for id in stale {
                assert!(
                    !payload.contains(id.as_str()),
                    "stale id {id} in {}: {payload}",
                    mutation.r#type
                );
            }
        }
    }

    #[test]
    fn restore_clears_row_transitions_and_republishes_active_rows() {
        let mut store = store_with_scenes();
        // A Scene is applied (so `applied_scene_id` is stamped), performance
        // mode starts, and a row crossfade is left in flight: three pieces of
        // runtime bookkeeping that reference live Group ids.
        store
            .dispatch("scenes/applyScene", json!({ "sceneId": "scene-a" }))
            .expect("apply a");
        store
            .dispatch("scenes/startPerformance", json!({}))
            .expect("start");
        // The window's minimum is 1 s: park the target there and cross it.
        store.performance.rows.get_mut(&0).unwrap().dwell_target = 1.0;
        advance(&mut store, 1.05);
        assert!(
            store.row_transition(0).is_some(),
            "a row crossfade is in flight"
        );
        assert!(!store.performance_runtime().rows.is_empty());
        assert!(store.applied_scene_id.is_some());

        let stale = live_ids(&store);
        assert!(!stale.is_empty());
        store.drain_deltas();

        store.restore(&restored_preset()).expect("restore loads");

        // Nothing that referenced the deleted Groups survives (R-29).
        assert!(store.performance_runtime().rows.is_empty());
        assert!(store.performance_runtime().row_transitions.is_empty());
        assert!(store.whole_scene_transition().is_none());
        assert!(store.applied_scene_id.is_none());
        assert!(store.pending_transition_capture.is_none());

        let deltas = store.drain_deltas();
        let types: Vec<&str> = deltas.iter().map(|m| m.r#type.as_str()).collect();
        assert!(
            types.contains(&"scenes/CLEAR_ALL_ROW_PROGRESS"),
            "the mirror's row-progress meters are cleared: {types:?}"
        );
        let active_rows = deltas
            .iter()
            .find(|m| m.r#type == "scenes/SET_ACTIVE_ROWS")
            .expect("the active rows are re-emitted from the restored state");
        assert_eq!(
            active_rows.payload,
            json!({}),
            "the restored preset has no Scene-stamped Groups, so no row is active"
        );
        assert_no_stale_ids(&deltas, &stale);
    }

    #[test]
    fn restore_clears_a_whole_scene_transition_and_its_capture_request() {
        let mut store = store_with_scenes();
        store
            .dispatch(
                "scenes/updatePerformance",
                json!({
                    "config": {
                        "allowedTransitions": ["Three Crossfade"],
                        "transitionSeconds": 1,
                    }
                }),
            )
            .expect("config");
        store
            .dispatch("scenes/applyScene", json!({ "sceneId": "scene-a" }))
            .expect("apply a");
        store
            .dispatch("scenes/applyScene", json!({ "sceneId": "scene-b" }))
            .expect("apply b");

        let transition = store
            .whole_scene_transition()
            .cloned()
            .expect("a shader transition is running");
        assert!(
            store.pending_transition_capture.is_some(),
            "the shader transition asked for the outgoing frame"
        );
        assert_eq!(store.applied_scene_id.as_deref(), Some("scene-b"));

        let stale = live_ids(&store);
        store.drain_deltas();

        store.restore(&restored_preset()).expect("restore loads");

        assert!(
            store.whole_scene_transition().is_none(),
            "the in-flight whole-scene transition is dropped, not left on dead ids"
        );
        assert!(store.performance_runtime().row_transitions.is_empty());
        assert!(store.performance_runtime().rows.is_empty());
        assert!(
            store.pending_transition_capture.is_none(),
            "no capture request survives the restore"
        );
        assert!(store.applied_scene_id.is_none());

        let deltas = store.drain_deltas();
        assert!(
            deltas
                .iter()
                .any(|m| m.r#type == "scenes/SET_TRANSITIONING" && m.payload == json!(false)),
            "the mirror's transitioning flag is cleared"
        );
        assert!(
            deltas.iter().any(|m| m.r#type == "scenes/SET_ACTIVE_ROWS"),
            "the active rows are re-emitted"
        );
        assert_no_stale_ids(&deltas, &stale);
        for (group_id, _) in &transition.from {
            assert!(
                store.state().find_group(group_id).is_none(),
                "the outgoing Group is gone with the restored state"
            );
        }
    }

    #[test]
    fn whole_scene_fade_draws_the_incoming_scene_above_the_outgoing_one() {
        let mut store = store_with_scenes();
        store
            .dispatch(
                "scenes/updatePerformance",
                json!({ "config": { "allowedTransitions": ["Fade"], "transitionSeconds": 1 } }),
            )
            .expect("config");
        store
            .dispatch("scenes/applyScene", json!({ "sceneId": "scene-a" }))
            .expect("apply a");
        store
            .dispatch("scenes/applyScene", json!({ "sceneId": "scene-b" }))
            .expect("apply b");

        let transition = store
            .whole_scene_transition()
            .cloned()
            .expect("a Fade is running");
        assert_eq!(transition.kind, FADE_TRANSITION);
        assert_eq!(transition.from.len(), transition.to.len());

        let order = store.state().group_index_render_order();
        let position = |group_id: &str| {
            order
                .iter()
                .position(|&index| store.state().groups[index].id == group_id)
                .unwrap_or_else(|| panic!("{group_id} is in the layer stack"))
        };

        // Later entries draw on top, so the incoming Group of each row must come
        // after that row's outgoing Group (R-29: the outgoing Scene used to be
        // on top because the created Groups were inserted first).
        for ((outgoing, _), (incoming, _)) in transition.from.iter().zip(&transition.to) {
            assert!(
                position(incoming) > position(outgoing),
                "the incoming Group {incoming} draws above the outgoing one {outgoing}"
            );
            assert_eq!(
                store.state().find_group(outgoing).and_then(|g| g.scene_row),
                store.state().find_group(incoming).and_then(|g| g.scene_row),
                "the pair belongs to the same row"
            );
        }

        // Row lookups during the fade resolve to the incoming Groups: the
        // outgoing ones are only still in the layer stack for the crossfade.
        for (row, (incoming, _)) in transition.to.iter().enumerate() {
            let live = store.find_live_row_group(row).expect("a live row Group");
            assert_eq!(live.id, *incoming);
        }

        // `emit_group_order` always keeps the render order row-sorted, so rows
        // ascend and each row's incoming Group follows that row's outgoing one
        // (the `orderRowGroups` shape in `scenes.js:1300-1316`; the created
        // Group's `inheritFrom` is remapped to the new ids, so the rows stay
        // connected across the change).
        let rows: Vec<usize> = order
            .iter()
            .filter_map(|&index| store.state().groups[index].scene_row)
            .collect();
        assert!(
            rows.windows(2).all(|pair| pair[0] <= pair[1]),
            "render order is row-sorted: {rows:?}"
        );
    }

    #[test]
    fn row_crossfade_draws_the_incoming_group_above_its_ghost() {
        let mut store = store_with_scenes();
        store
            .dispatch("scenes/startPerformance", json!({}))
            .expect("start");
        store.performance.rows.get_mut(&0).unwrap().dwell_target = 1.0;
        advance(&mut store, 1.05);

        let transition = store.row_transition(0).cloned().expect("row crossfade");
        let order = store.state().group_index_render_order();
        let position = |group_id: &str| {
            order
                .iter()
                .position(|&index| store.state().groups[index].id == group_id)
                .unwrap_or_else(|| panic!("{group_id} is in the layer stack"))
        };

        assert!(
            position(&transition.group_ids[0]) > position(&transition.ghost_group_ids[0]),
            "the incoming Group draws above the outgoing ghost (`orderRowGroups`, scenes.js:1300)"
        );
    }

    #[test]
    fn performance_row_changes_always_fade_regardless_of_allowed_transitions() {
        let mut store = store_with_scenes();
        // The config already allows only "None".
        store
            .dispatch("scenes/startPerformance", json!({}))
            .expect("start");
        store.performance.rows.get_mut(&0).unwrap().dwell_target = 1.0;
        advance(&mut store, 1.05);
        let transition = store
            .row_transition(0)
            .expect("performance changes ignore the allowed list and crossfade");
        assert_eq!(transition.duration, 1.0, "the configured fade runs");
        assert_eq!(transition.target_alpha_at(0), 1.0);
        assert!(
            transition.elapsed < transition.duration,
            "the row fade is still in flight"
        );
        assert!(
            store
                .state()
                .find_group(&transition.ghost_group_ids[0])
                .is_some(),
            "the outgoing Group is kept as a fade ghost"
        );
    }

    #[test]
    fn manual_change_during_performance_uses_a_fade_transition() {
        let mut store = store_with_scenes();
        store
            .dispatch("scenes/startPerformance", json!({}))
            .expect("start");
        let before: Vec<String> = store
            .state()
            .groups
            .iter()
            .filter(|group| group.name != GALLERY_GROUP_NAME)
            .map(|group| group.id.clone())
            .collect();
        assert!(store.whole_scene_transition().is_none());

        store
            .dispatch("scenes/applyScene", json!({ "sceneId": "scene-c" }))
            .expect("manual apply");
        let transition = store
            .whole_scene_transition()
            .cloned()
            .expect("manual change crossfades");
        assert_eq!(transition.kind, FADE_TRANSITION);
        assert_eq!(transition.from.len(), before.len());
        assert!(transition.to.len() >= 2);
        for (group_id, _) in &transition.to {
            assert_eq!(store.state().find_group(group_id).unwrap().alpha, 0.0);
        }
        for (group_id, alpha) in &transition.from {
            assert_eq!(store.state().find_group(group_id).unwrap().alpha, *alpha);
        }

        tick(&mut store, transition.duration + 0.01);
        assert!(
            store.whole_scene_transition().is_none(),
            "the fade completes after transitionSeconds"
        );
        for (group_id, _) in &transition.from {
            assert!(store.state().find_group(group_id).is_none());
        }
        for (group_id, alpha) in &transition.to {
            assert_eq!(store.state().find_group(group_id).unwrap().alpha, *alpha);
        }
    }

    #[test]
    fn manual_change_with_a_shader_transition_records_the_effect_and_capture() {
        let mut store = store_with_scenes();
        store
            .dispatch(
                "scenes/updatePerformance",
                json!({
                    "config": {
                        "allowedTransitions": ["Three Crossfade"],
                        "transitionSeconds": 1,
                    }
                }),
            )
            .expect("config");
        store
            .dispatch("scenes/applyScene", json!({ "sceneId": "scene-b" }))
            .expect("apply b");
        store.drain_deltas();
        store
            .dispatch("scenes/applyScene", json!({ "sceneId": "scene-c" }))
            .expect("apply c");

        let transition = store
            .whole_scene_transition()
            .cloned()
            .expect("a transition is recorded");
        assert_eq!(transition.kind, "Three Crossfade");
        assert_eq!(
            transition.shader_effect(),
            Some(crate::scene_transition::TransitionEffect::Crossfade)
        );
        assert_eq!(
            store.take_pending_transition_capture(),
            Some(crate::scene_transition::TransitionEffect::Crossfade),
            "the window loop is asked to capture the outgoing frame"
        );
        assert!(
            store.take_pending_transition_capture().is_none(),
            "the capture request is one-shot"
        );

        // Both Scenes render at final opacity: the shader does the blending.
        for (group_id, _) in &transition.to {
            assert_eq!(store.state().find_group(group_id).unwrap().alpha, 1.0);
        }
        for (group_id, alpha) in &transition.from {
            assert_eq!(store.state().find_group(group_id).unwrap().alpha, *alpha);
        }

        // Half-way: the timeline advanced, the alphas did not.
        tick(&mut store, 0.5);
        let mid = store
            .whole_scene_transition()
            .cloned()
            .expect("still running");
        assert!((mid.progress() - 0.5).abs() < 0.02, "{}", mid.progress());
        for (group_id, _) in &transition.to {
            assert_eq!(store.state().find_group(group_id).unwrap().alpha, 1.0);
        }

        tick(&mut store, 0.6);
        assert!(store.whole_scene_transition().is_none(), "completes at 1.0");
        for (group_id, _) in &transition.from {
            assert!(
                store.state().find_group(group_id).is_none(),
                "the outgoing Scene is removed at completion"
            );
        }
        for (group_id, alpha) in &transition.to {
            assert_eq!(store.state().find_group(group_id).unwrap().alpha, *alpha);
        }
    }

    /// A temp ISF corpus with one transition-shaped shader and one filter.
    fn isf_registry_dir(label: &str) -> std::path::PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "modv-performance-{label}-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|elapsed| elapsed.as_nanos())
                .unwrap_or(0)
        ));
        std::fs::create_dir_all(&dir).expect("temp ISF directory");
        std::fs::write(
            dir.join("Transition Probe.fs"),
            r#"/*{
  "ISFVSN": "2",
  "INPUTS": [
    { "NAME": "startImage", "TYPE": "image" },
    { "NAME": "endImage", "TYPE": "image" },
    { "NAME": "progress", "TYPE": "float", "MIN": 0, "MAX": 1, "DEFAULT": 0 }
  ]
}*/
void main() {
  gl_FragColor = mix(
    IMG_NORM_PIXEL(startImage, isf_FragNormCoord),
    IMG_NORM_PIXEL(endImage, isf_FragNormCoord),
    progress
  );
}"#,
        )
        .expect("transition shader written");
        std::fs::write(
            dir.join("Filter Probe.fs"),
            r#"/*{
  "ISFVSN": "2",
  "INPUTS": [ { "NAME": "inputImage", "TYPE": "image" } ]
}*/
void main() {
  gl_FragColor = IMG_NORM_PIXEL(inputImage, isf_FragNormCoord);
}"#,
        )
        .expect("filter shader written");
        dir
    }

    /// [`store_with_scenes`] with an ISF corpus registered.
    fn store_with_scenes_and_isf(dir: &std::path::Path) -> Store {
        let mut store = Store::with_state_path_and_isf(None, Some(dir));
        for (id, name) in [
            ("scene-a", "Alpha"),
            ("scene-b", "Beta"),
            ("scene-c", "Gamma"),
        ] {
            store
                .dispatch(
                    "scenes/loadSceneFromJson",
                    json!({ "scene": scene(id, name), "apply": false, "persist": false }),
                )
                .expect("scene loads");
        }
        store.performance.rng = Rng::seeded(7);
        store
            .dispatch(
                "scenes/updatePerformance",
                json!({
                    "config": {
                        "minSeconds": 1,
                        "maxSeconds": 2,
                        "transitionSeconds": 1,
                        "order": "in-order",
                        "allowedTransitions": ["None"],
                    }
                }),
            )
            .expect("performance config");
        store.drain_deltas();
        store
    }

    #[test]
    fn manual_change_with_an_isf_transition_uses_the_shader_path() {
        let dir = isf_registry_dir("isf-transition");
        let mut store = store_with_scenes_and_isf(&dir);
        store
            .dispatch(
                "scenes/updatePerformance",
                json!({
                    "config": {
                        "allowedTransitions": ["Transition Probe"],
                        "transitionSeconds": 1,
                    }
                }),
            )
            .expect("config");
        store
            .dispatch("scenes/applyScene", json!({ "sceneId": "scene-b" }))
            .expect("apply b");
        store.drain_deltas();
        store
            .dispatch("scenes/applyScene", json!({ "sceneId": "scene-c" }))
            .expect("apply c");

        let transition = store
            .whole_scene_transition()
            .cloned()
            .expect("a transition is recorded");
        assert_eq!(transition.kind, "Transition Probe");
        match transition.shader_effect() {
            Some(crate::scene_transition::TransitionEffect::Isf { name, .. }) => {
                assert_eq!(name, "Transition Probe");
            }
            other => panic!("expected the ISF transition effect, got {other:?}"),
        }
        assert_eq!(
            store
                .take_pending_transition_capture()
                .map(|effect| effect.name().to_string()),
            Some("Transition Probe".to_string()),
            "the ISF transition asks for the outgoing frame too"
        );

        // Both Scenes stay at final opacity: the shader does the blending.
        for (group_id, _) in &transition.to {
            assert_eq!(store.state().find_group(group_id).unwrap().alpha, 1.0);
        }
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn a_non_transition_isf_name_falls_back_to_fade() {
        let dir = isf_registry_dir("isf-filter");
        let mut store = store_with_scenes_and_isf(&dir);
        store
            .dispatch(
                "scenes/updatePerformance",
                json!({
                    "config": {
                        // A registered module, but a filter: not a transition.
                        "allowedTransitions": ["Filter Probe"],
                        "transitionSeconds": 1,
                    }
                }),
            )
            .expect("config");
        store
            .dispatch("scenes/applyScene", json!({ "sceneId": "scene-b" }))
            .expect("apply b");
        store
            .dispatch("scenes/applyScene", json!({ "sceneId": "scene-c" }))
            .expect("apply c");

        let transition = store
            .whole_scene_transition()
            .cloned()
            .expect("a transition is recorded");
        assert_eq!(transition.kind, FADE_TRANSITION);
        assert_eq!(transition.shader_effect(), None);
        assert_eq!(
            store.take_pending_transition_capture(),
            None,
            "the Fade fallback captures nothing"
        );
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn unavailable_or_empty_allowed_lists_still_fade() {
        for allowed in [json!([]), json!(["E2E Missing Transition"])] {
            let mut store = store_with_scenes();
            store
                .dispatch(
                    "scenes/updatePerformance",
                    json!({ "config": { "allowedTransitions": allowed, "transitionSeconds": 1 } }),
                )
                .expect("config");
            store
                .dispatch("scenes/applyScene", json!({ "sceneId": "scene-b" }))
                .expect("apply b");
            store
                .dispatch("scenes/applyScene", json!({ "sceneId": "scene-c" }))
                .expect("apply c");
            let transition = store
                .whole_scene_transition()
                .cloned()
                .expect("a transition is recorded");
            assert_eq!(transition.kind, FADE_TRANSITION, "allowed: {allowed}");
            assert_eq!(transition.shader_effect(), None);
            assert_eq!(
                store.take_pending_transition_capture(),
                None,
                "Fade needs no capture"
            );
        }
    }

    #[test]
    fn fade_fallback_resumes_from_the_current_progress() {
        let mut store = store_with_scenes();
        store
            .dispatch(
                "scenes/updatePerformance",
                json!({
                    "config": {
                        "allowedTransitions": ["Three Wipe"],
                        "transitionSeconds": 1,
                    }
                }),
            )
            .expect("config");
        store
            .dispatch("scenes/applyScene", json!({ "sceneId": "scene-b" }))
            .expect("apply b");
        store
            .dispatch("scenes/applyScene", json!({ "sceneId": "scene-c" }))
            .expect("apply c");

        // Half-way through the shader transition, then lose the capture.
        tick(&mut store, 0.5);
        let shader = store.whole_scene_transition().cloned().expect("transition");
        assert!((shader.progress() - 0.5).abs() < 1e-6);
        assert!(store.fall_back_scene_transition_to_fade());
        let fade = store.whole_scene_transition().cloned().expect("fade");
        let eased = smoothstep(shader.progress());
        for (group_id, alpha) in &fade.to {
            let current = store.state().find_group(group_id).unwrap().alpha;
            assert!(
                (current - alpha * eased).abs() < 0.01,
                "incoming {current} != {}",
                alpha * eased
            );
        }
        for (group_id, alpha) in &fade.from {
            let current = store.state().find_group(group_id).unwrap().alpha;
            assert!(
                (current - alpha * (1.0 - eased)).abs() < 0.01,
                "outgoing {current} != {}",
                alpha * (1.0 - eased)
            );
        }
    }

    #[test]
    fn shader_transition_falls_back_to_fade_without_losing_the_change() {
        let mut store = store_with_scenes();
        store
            .dispatch(
                "scenes/updatePerformance",
                json!({
                    "config": {
                        "allowedTransitions": ["Three Wipe"],
                        "transitionSeconds": 1,
                    }
                }),
            )
            .expect("config");
        store
            .dispatch("scenes/applyScene", json!({ "sceneId": "scene-b" }))
            .expect("apply b");
        store
            .dispatch("scenes/applyScene", json!({ "sceneId": "scene-c" }))
            .expect("apply c");
        let shader = store
            .whole_scene_transition()
            .cloned()
            .expect("shader transition");
        assert_eq!(shader.kind, "Three Wipe");

        assert!(store.fall_back_scene_transition_to_fade());
        let fade = store
            .whole_scene_transition()
            .cloned()
            .expect("transition survives the fallback");
        assert_eq!(fade.kind, FADE_TRANSITION);
        assert_eq!(fade.duration, shader.duration);
        for (group_id, _) in &fade.to {
            assert_eq!(store.state().find_group(group_id).unwrap().alpha, 0.0);
        }
        for (group_id, alpha) in &fade.from {
            assert_eq!(store.state().find_group(group_id).unwrap().alpha, *alpha);
        }
        assert!(
            !store.fall_back_scene_transition_to_fade(),
            "a Fade transition is not downgraded again"
        );

        // Half-way the Fade path reaches smoothstep(0.5) = 0.5.
        tick(&mut store, 0.5);
        for (group_id, _) in &fade.to {
            let alpha = store.state().find_group(group_id).unwrap().alpha;
            assert!((alpha - 0.5).abs() < 0.01, "{alpha}");
        }

        tick(&mut store, 0.6);
        assert!(store.whole_scene_transition().is_none());
        for (group_id, _) in &fade.from {
            assert!(store.state().find_group(group_id).is_none());
        }
    }

    #[test]
    fn manual_change_with_performance_stopped_respects_none() {
        let mut store = store_with_scenes();
        store
            .dispatch(
                "scenes/updatePerformance",
                json!({ "config": { "allowedTransitions": ["None"] } }),
            )
            .expect("config");
        store
            .dispatch("scenes/applyScene", json!({ "sceneId": "scene-b" }))
            .expect("apply b");
        store.drain_deltas();
        store
            .dispatch("scenes/applyScene", json!({ "sceneId": "scene-c" }))
            .expect("apply c");
        assert!(
            store.whole_scene_transition().is_none(),
            "None switches instantly"
        );
        assert!(
            !store
                .state()
                .groups
                .iter()
                .any(|group| group.scene_id.as_deref() == Some("scene-b")),
            "the outgoing Scene's Groups are gone immediately"
        );
    }

    #[test]
    fn tick_deltas_are_event_driven_not_per_frame() {
        let mut store = store_with_scenes();
        store
            .dispatch(
                "scenes/updatePerformance",
                json!({ "config": { "minSeconds": 8, "maxSeconds": 12 } }),
            )
            .expect("slow the dwell down");
        store
            .dispatch("scenes/startPerformance", json!({}))
            .expect("start");
        store.performance.rng = Rng::seeded(11);
        store.drain_deltas();

        let mut quiet_ticks = 0usize;
        let mut progress_deltas = 0usize;
        let mut changes = 0usize;
        let mut max_per_tick = 0usize;
        for _ in 0..(60 * 60) {
            tick(&mut store, 1.0 / 60.0);
            let types = delta_types(&mut store);
            if types.is_empty() {
                quiet_ticks += 1;
            }
            max_per_tick = max_per_tick.max(types.len());
            progress_deltas += types
                .iter()
                .filter(|type_| type_.as_str() == "scenes/SET_ROW_PROGRESS")
                .count();
            changes += types
                .iter()
                .filter(|type_| type_.as_str() == "scenes/SET_ACTIVE_ROW")
                .count();
        }

        assert!(
            quiet_ticks > 3000,
            "the tick must stay quiet between events (quiet={quiet_ticks})"
        );
        assert!(
            progress_deltas <= 60 * 30,
            "row progress is throttled to ~10 Hz (got {progress_deltas} in a minute)"
        );
        assert!(
            max_per_tick < 120,
            "no single tick floods the delta stream: {max_per_tick}"
        );
        assert!(changes > 0, "a simulated minute changes some rows");
    }
    #[test]
    fn a_layer_advances_as_a_unit_with_every_group_crossfading() {
        fn two_group_scene(id: &str, first: &str, second: &str) -> Value {
            json!({
                "id": id,
                "name": id,
                "layers": [{"groups": [
                    {
                        "id": format!("{id}-a"),
                        "name": "Top",
                        "modules": [format!("{id}-{first}")],
                        "enabled": 1,
                        "alpha": 1,
                        "inherit": false,
                        "inheritFrom": -1,
                        "pipeline": false,
                        "clearing": true,
                        "compositeOperation": "normal",
                    },
                    {
                        "id": format!("{id}-b"),
                        "name": "Also top",
                        "modules": [format!("{id}-{second}")],
                        "enabled": 1,
                        "alpha": 1,
                        "inherit": true,
                        "inheritFrom": format!("{id}-a"),
                        "pipeline": false,
                        "clearing": true,
                        "compositeOperation": "normal",
                    },
                ]}],
                "modules": {
                    format!("{id}-{first}"): {
                        "$id": format!("{id}-{first}"),
                        "$moduleName": "Bands",
                        "meta": { "name": "Bands", "enabled": true },
                        "props": {},
                        "data": {},
                        "$props": {},
                    },
                    format!("{id}-{second}"): {
                        "$id": format!("{id}-{second}"),
                        "$moduleName": "Ball",
                        "meta": { "name": "Ball", "enabled": true },
                        "props": {},
                        "data": {},
                        "$props": {},
                    },
                },
            })
        }

        let mut store = Store::new();
        for scene in [
            two_group_scene("scene-a", "bands", "ball"),
            two_group_scene("scene-b", "bands", "ball"),
        ] {
            store
                .dispatch(
                    "scenes/loadSceneFromJson",
                    json!({ "scene": scene, "apply": false, "persist": false }),
                )
                .expect("scene loads");
        }
        store
            .dispatch(
                "scenes/updatePerformance",
                json!({
                    "config": {
                        "minSeconds": 1,
                        "maxSeconds": 2,
                        "transitionSeconds": 1,
                        "order": "in-order",
                        "allowedTransitions": ["Fade"],
                    }
                }),
            )
            .expect("performance config");
        store
            .dispatch("scenes/startPerformance", json!({}))
            .expect("start");

        let live: Vec<&Group> = store
            .state()
            .groups
            .iter()
            .filter(|group| group.scene_row == Some(0))
            .collect();
        assert_eq!(live.len(), 2, "the layer starts with both Groups");

        store.performance.rows.get_mut(&0).unwrap().dwell_target = 1.0;
        advance(&mut store, 1.05);

        let transition = store.row_transition(0).cloned().expect("layer advances");
        assert_eq!(
            transition.group_ids.len(),
            2,
            "both incoming Groups fade in"
        );
        assert_eq!(
            transition.ghost_group_ids.len(),
            2,
            "both outgoing Groups stay as ghosts"
        );
        for id in &transition.group_ids {
            assert_eq!(
                store.state().find_group(id).unwrap().scene_id.as_deref(),
                Some("scene-b")
            );
        }
        for id in &transition.ghost_group_ids {
            assert_eq!(
                store.state().find_group(id).unwrap().scene_id.as_deref(),
                Some("scene-a")
            );
        }

        tick(&mut store, 1.1);
        assert!(store.row_transition(0).is_none(), "the layer fade finishes");
        assert!(
            store
                .state()
                .groups
                .iter()
                .all(|group| group.transition_ghost != Some(true)),
            "no ghosts survive"
        );
        let live: Vec<&Group> = store
            .state()
            .groups
            .iter()
            .filter(|group| group.scene_row == Some(0))
            .collect();
        assert_eq!(live.len(), 2);
        assert!(
            live.iter()
                .all(|group| group.scene_id.as_deref() == Some("scene-b"))
        );
    }

    // ————————————————— Standalone Scenes —————————————————

    fn set_standalone(store: &mut Store, scene_id: &str, standalone: bool) {
        store
            .dispatch(
                "scenes/setSceneStandalone",
                json!({ "sceneId": scene_id, "standalone": standalone }),
            )
            .expect("setSceneStandalone dispatches");
    }

    /// Scene ids of the live (non-ghost) Groups stamped on `row`, in stack order.
    fn live_row_scene_ids(store: &Store, row: usize) -> Vec<Option<String>> {
        store
            .state()
            .groups
            .iter()
            .filter(|group| group.scene_row == Some(row) && group.transition_ghost != Some(true))
            .map(|group| group.scene_id.clone())
            .collect()
    }

    #[test]
    fn set_scene_standalone_writes_the_scene_document_flag() {
        let mut store = store_with_scenes();
        set_standalone(&mut store, "scene-b", true);
        let scene_b = store
            .scenes_state()
            .scenes
            .iter()
            .find(|scene| scene.get("id").and_then(Value::as_str) == Some("scene-b"))
            .expect("scene-b exists");
        assert_eq!(scene_b.get("standalone"), Some(&json!(true)));

        set_standalone(&mut store, "scene-b", false);
        let scene_b = store
            .scenes_state()
            .scenes
            .iter()
            .find(|scene| scene.get("id").and_then(Value::as_str) == Some("scene-b"))
            .expect("scene-b exists");
        assert_ne!(scene_b.get("standalone"), Some(&json!(true)));
    }

    /// When the mid-dwell pick lands on a standalone Scene, the whole screen
    /// follows it, so every row's layer of that Scene is pre-warmed during
    /// the dwell instead of compiling on the whole-scene transition.
    #[test]
    fn standalone_pick_prewarms_every_row_of_the_scene() {
        fn heavy_scene(id: &str, module_name: &str) -> Value {
            json!({
                "id": id,
                "name": id,
                "layers": [
                    {"groups": [{
                        "id": format!("{id}-g0"),
                        "name": "Background",
                        "hidden": false,
                        "modules": [format!("{id}-m0")],
                        "enabled": 1,
                        "alpha": 1,
                        "inherit": false,
                        "inheritFrom": -1,
                        "pipeline": false,
                        "clearing": true,
                        "compositeOperation": "normal",
                    }]},
                    {"groups": [{
                        "id": format!("{id}-g1"),
                        "name": "Effects",
                        "hidden": false,
                        "modules": [format!("{id}-m1")],
                        "enabled": 1,
                        "alpha": 1,
                        "inherit": false,
                        "inheritFrom": -1,
                        "pipeline": false,
                        "clearing": true,
                        "compositeOperation": "normal",
                    }]},
                ],
                "modules": {
                    format!("{id}-m0"): {
                        "$id": format!("{id}-m0"),
                        "$moduleName": module_name,
                        "meta": {"name": module_name, "enabled": true},
                        "props": {"quality": "full"},
                        "data": {},
                        "$props": {},
                    },
                    format!("{id}-m1"): {
                        "$id": format!("{id}-m1"),
                        "$moduleName": "Point10 Waveform",
                        "meta": {"name": "Point10 Waveform", "enabled": true},
                        "props": {"quality": "full"},
                        "data": {},
                        "$props": {},
                    },
                },
            })
        }

        let mut store = Store::new();
        for scene in [
            heavy_scene("scene-a", "Bands"),
            heavy_scene("scene-s", "Plane9 Sun"),
            heavy_scene("scene-c", "Bands"),
        ] {
            store
                .dispatch(
                    "scenes/loadSceneFromJson",
                    json!({ "scene": scene, "apply": false, "persist": false }),
                )
                .expect("scene loads");
        }
        set_standalone(&mut store, "scene-s", true);
        store.performance.rng = Rng::seeded(7);
        store
            .dispatch(
                "scenes/updatePerformance",
                json!({
                    "config": {
                        "minSeconds": 30,
                        "maxSeconds": 30,
                        "transitionSeconds": 1,
                        "order": "in-order",
                        "allowedTransitions": ["None"],
                    }
                }),
            )
            .expect("performance config");
        store
            .dispatch("scenes/startPerformance", json!({}))
            .expect("start");
        store.take_pending_scene_prewarms();

        // Cross the mid-dwell pick point on both rows.
        advance(&mut store, 0.6);

        let mut requests = store.take_pending_scene_prewarms();
        requests.sort_by_key(|request| request.row);
        assert_eq!(requests.len(), 2, "one warm request per row: {requests:?}");
        for (expected_row, request) in requests.iter().enumerate() {
            assert_eq!(request.row, expected_row);
            assert_eq!(request.scene_id, "scene-s");
            assert_eq!(
                request.modules.len(),
                1,
                "row {expected_row} warms its layer of the standalone Scene"
            );
        }
    }

    #[test]
    fn start_performance_does_not_open_with_a_standalone_scene() {
        let mut store = store_with_scenes();
        // Scene-a is the first in-order candidate for every row; marking it
        // standalone must keep it out of the initial per-row picks.
        set_standalone(&mut store, "scene-a", true);
        store
            .dispatch("scenes/startPerformance", json!({}))
            .expect("start");
        for row in 0..2 {
            assert_eq!(
                live_row_scene_ids(&store, row),
                vec![Some("scene-b".to_string())],
                "row {row} opens on the first non-standalone Scene"
            );
        }
    }

    #[test]
    fn serial_advance_into_a_standalone_scene_transitions_every_row() {
        let mut store = store_with_scenes();
        set_standalone(&mut store, "scene-b", true);
        store
            .dispatch("scenes/startPerformance", json!({}))
            .expect("start");
        // Both rows open on scene-a. Only row 0 is due to advance; its
        // in-order successor is the standalone scene-b, so the whole screen
        // must follow row 0 even though row 1's dwell is far from due.
        store.performance.rows.get_mut(&0).unwrap().dwell_target = 1.0;
        store.performance.rows.get_mut(&1).unwrap().dwell_target = 60.0;
        store.drain_deltas();

        advance(&mut store, 1.05);

        for row in 0..2 {
            assert!(
                live_row_scene_ids(&store, row)
                    .iter()
                    .any(|id| id.as_deref() == Some("scene-b")),
                "row {row} moved to the standalone Scene when the first cell did"
            );
        }

        // Finish the whole-scene fade, then let the standalone dwell expire:
        // both rows must leave together for the next in-order Scene.
        advance(&mut store, 1.1);
        let mut exited = false;
        for _ in 0..600 {
            tick(&mut store, 1.0 / 60.0);
            if store.row_transition(0).is_some() {
                assert!(
                    store.row_transition(1).is_some(),
                    "row 1 leaves the standalone Scene in the same tick as row 0"
                );
                exited = true;
                break;
            }
        }
        assert!(exited, "the standalone dwell eventually expires");
        for row in 0..2 {
            let transition = store.row_transition(row).expect("both rows exit");
            for group_id in &transition.group_ids {
                assert_eq!(
                    store
                        .state()
                        .find_group(group_id)
                        .unwrap()
                        .scene_id
                        .as_deref(),
                    Some("scene-c"),
                    "row {row} exits to the next in-order non-standalone Scene"
                );
            }
        }
    }

    #[test]
    fn random_advance_into_a_standalone_scene_transitions_every_row_and_exits_together() {
        let mut store = store_with_scenes();
        set_standalone(&mut store, "scene-b", true);
        store
            .dispatch(
                "scenes/updatePerformance",
                json!({ "config": { "order": "random" } }),
            )
            .expect("random order");
        store
            .dispatch("scenes/startPerformance", json!({}))
            .expect("start");
        // Deterministic: seed 7's first roll is 0.82. Row 0 opens on
        // scene-c (seed 7's opening pick from `store_with_scenes`), so its
        // mid-dwell random pool is [scene-a, scene-b] and 0.82 lands on the
        // standalone scene-b.
        store.performance.rng = Rng::seeded(7);
        let current = store
            .row_runtime(0)
            .and_then(|row| row.current_scene_id.clone())
            .expect("row 0 is playing");
        assert_ne!(
            current, "scene-b",
            "row 0 did not open on the standalone Scene"
        );
        store.performance.rows.get_mut(&0).unwrap().dwell_target = 1.0;
        store.performance.rows.get_mut(&1).unwrap().dwell_target = 60.0;
        store.drain_deltas();

        advance(&mut store, 1.05);

        for row in 0..2 {
            assert!(
                live_row_scene_ids(&store, row)
                    .iter()
                    .any(|id| id.as_deref() == Some("scene-b")),
                "row {row} shows only the standalone Scene after the random pick lands on it"
            );
        }

        // Finish the fade, then the standalone dwell expires and every row
        // transitions at once to a random non-standalone cell.
        advance(&mut store, 1.1);
        let mut exited = false;
        for _ in 0..600 {
            tick(&mut store, 1.0 / 60.0);
            if store.row_transition(0).is_some() {
                assert!(
                    store.row_transition(1).is_some(),
                    "row 1 leaves the standalone Scene in the same tick as row 0"
                );
                exited = true;
                break;
            }
        }
        assert!(exited, "the standalone dwell eventually expires");
        for row in 0..2 {
            let transition = store.row_transition(row).expect("both rows exit");
            for group_id in &transition.group_ids {
                let scene_id = store.state().find_group(group_id).unwrap().scene_id.clone();
                assert_ne!(
                    scene_id.as_deref(),
                    Some("scene-b"),
                    "row {row} must not exit onto a standalone cell"
                );
                assert!(
                    matches!(scene_id.as_deref(), Some("scene-a") | Some("scene-c")),
                    "row {row} exits to a random non-standalone Scene, got {scene_id:?}"
                );
            }
        }
    }

    #[test]
    fn entering_a_standalone_scene_from_a_row_cell_applies_the_whole_scene() {
        let mut store = store_with_scenes();
        set_standalone(&mut store, "scene-b", true);
        store
            .dispatch("scenes/applyScene", json!({ "sceneId": "scene-a" }))
            .expect("apply a");
        store
            .dispatch(
                "scenes/applySceneRow",
                json!({ "sceneId": "scene-b", "rowIndex": 0 }),
            )
            .expect("apply row");

        let live: Vec<&Group> = store
            .state()
            .groups
            .iter()
            .filter(|group| group.transition_ghost != Some(true))
            .collect();
        assert!(!live.is_empty(), "the Scene is live");
        for group in live {
            assert_eq!(
                group.scene_id.as_deref(),
                Some("scene-b"),
                "a standalone cell click applies the whole Scene across every row"
            );
            assert!(group.scene_row.is_some());
        }
        let transition = store
            .whole_scene_transition()
            .cloned()
            .expect("a whole-scene transition is recorded");
        assert_eq!(transition.kind, FADE_TRANSITION);
        assert_eq!(
            transition.duration, 1.0,
            "entering standalone falls back to the configured Fade duration even when None is allowed"
        );
    }

    #[test]
    fn manual_row_apply_of_a_standalone_scene_keeps_the_standalone_hold_in_auto_mode() {
        let mut store = store_with_scenes();
        set_standalone(&mut store, "scene-c", true);
        store
            .dispatch("scenes/startPerformance", json!({}))
            .expect("start");
        store.drain_deltas();
        store
            .dispatch(
                "scenes/applySceneRow",
                json!({ "sceneId": "scene-c", "rowIndex": 1 }),
            )
            .expect("apply row");

        assert_eq!(
            store
                .standalone_runtime()
                .map(|runtime| runtime.scene_id.as_str()),
            Some("scene-c"),
            "a manual standalone apply preserves the Auto-mode hold"
        );
        let live: Vec<&Group> = store
            .state()
            .groups
            .iter()
            .filter(|group| group.transition_ghost != Some(true))
            .collect();
        assert!(!live.is_empty(), "the Scene is live");
        assert!(
            live.iter()
                .all(|group| group.scene_id.as_deref() == Some("scene-c")),
            "the standalone Scene applies across every row: {:?}",
            live.iter()
                .map(|group| group.scene_id.as_deref())
                .collect::<Vec<_>>()
        );
        let transition = store
            .whole_scene_transition()
            .cloned()
            .expect("a whole-scene Fade runs");
        assert_eq!(transition.kind, FADE_TRANSITION);
    }

    #[test]
    fn whole_scene_fade_drives_paired_row_transitions_with_ghosts() {
        let mut store = store_with_scenes();
        store
            .dispatch(
                "scenes/updatePerformance",
                json!({ "config": { "allowedTransitions": ["Fade"], "transitionSeconds": 1 } }),
            )
            .expect("config");
        store
            .dispatch("scenes/applyScene", json!({ "sceneId": "scene-b" }))
            .expect("apply b");
        store
            .dispatch("scenes/applyScene", json!({ "sceneId": "scene-c" }))
            .expect("apply c");

        let transition = store
            .whole_scene_transition()
            .cloned()
            .expect("a whole-scene Fade is running");
        assert_eq!(transition.kind, FADE_TRANSITION);
        assert_eq!(transition.duration, 1.0);

        for row in 0..2 {
            let row_transition = store
                .row_transition(row)
                .cloned()
                .unwrap_or_else(|| panic!("row {row} has a paired RowTransition"));
            assert_eq!(row_transition.duration, 1.0);
            assert!(
                !row_transition.ghost_group_ids.is_empty(),
                "row {row} keeps the outgoing Groups as ghosts"
            );
            assert!(
                !row_transition.group_ids.is_empty(),
                "row {row} fades in the incoming Groups"
            );
            for id in &row_transition.ghost_group_ids {
                let group = store
                    .state()
                    .find_group(id)
                    .unwrap_or_else(|| panic!("ghost {id} is in state"));
                assert_eq!(
                    group.scene_id.as_deref(),
                    Some("scene-b"),
                    "row {row} ghost {id} comes from the outgoing Scene"
                );
                assert_eq!(group.scene_row, Some(row));
                assert!(
                    transition.from.iter().any(|(from_id, _)| from_id == id),
                    "row {row} ghost {id} is recorded in the whole-scene from list"
                );
            }
            for id in &row_transition.group_ids {
                let group = store
                    .state()
                    .find_group(id)
                    .unwrap_or_else(|| panic!("incoming {id} is in state"));
                assert_eq!(
                    group.scene_id.as_deref(),
                    Some("scene-c"),
                    "row {row} incoming {id} comes from the target Scene"
                );
                assert_eq!(group.scene_row, Some(row));
                assert!(
                    transition.to.iter().any(|(to_id, _)| to_id == id),
                    "row {row} incoming {id} is recorded in the whole-scene to list"
                );
            }
        }
        for (group_id, _) in &transition.from {
            let group = store
                .state()
                .find_group(group_id)
                .unwrap_or_else(|| panic!("outgoing {group_id} survives"));
            assert_eq!(group.transition_ghost, Some(true));
            assert!(!group.hidden, "a Fade ghost is visible, not hidden");
        }
        for (group_id, _) in &transition.to {
            let group = store
                .state()
                .find_group(group_id)
                .unwrap_or_else(|| panic!("incoming {group_id} exists"));
            assert_eq!(group.alpha, 0.0);
            assert_ne!(group.transition_ghost, Some(true));
        }

        tick(&mut store, 0.5);
        for row in 0..2 {
            let row_transition = store
                .row_transition(row)
                .cloned()
                .unwrap_or_else(|| panic!("row {row} fade still runs"));
            assert!(
                (row_transition.progress() - 0.5).abs() < 1e-6,
                "row {row} progress {}",
                row_transition.progress()
            );
        }
        for (group_id, _) in &transition.from {
            let alpha = store
                .state()
                .find_group(group_id)
                .expect("ghost is still live")
                .alpha;
            assert!(
                (alpha - 0.5).abs() < 1e-6,
                "ghost {group_id} alpha {alpha} mid-fade"
            );
        }
        for (group_id, _) in &transition.to {
            let alpha = store
                .state()
                .find_group(group_id)
                .expect("incoming group is live")
                .alpha;
            assert!(
                (alpha - 0.5).abs() < 1e-6,
                "incoming {group_id} alpha {alpha} mid-fade"
            );
        }

        tick(&mut store, 0.6);
        assert!(store.row_transition(0).is_none());
        assert!(store.row_transition(1).is_none());
        assert!(store.whole_scene_transition().is_none());
        for (group_id, _) in &transition.from {
            assert!(
                store.state().find_group(group_id).is_none(),
                "outgoing {group_id} is removed at completion"
            );
        }
        for (group_id, _) in &transition.to {
            assert_eq!(
                store.state().find_group(group_id).expect("incoming").alpha,
                1.0
            );
        }
    }

    #[test]
    fn fade_fallback_from_a_shader_exposes_paired_row_fades() {
        let mut store = store_with_scenes();
        store
            .dispatch(
                "scenes/updatePerformance",
                json!({ "config": { "allowedTransitions": ["Three Wipe"], "transitionSeconds": 1 } }),
            )
            .expect("config");
        store
            .dispatch("scenes/applyScene", json!({ "sceneId": "scene-b" }))
            .expect("apply b");
        store
            .dispatch("scenes/applyScene", json!({ "sceneId": "scene-c" }))
            .expect("apply c");
        tick(&mut store, 0.5);
        let shader = store
            .whole_scene_transition()
            .cloned()
            .expect("a shader transition is running");
        assert_eq!(shader.kind, "Three Wipe");

        assert!(store.fall_back_scene_transition_to_fade());
        let fade = store
            .whole_scene_transition()
            .cloned()
            .expect("the transition survives the fallback");
        assert_eq!(fade.kind, FADE_TRANSITION);
        for row in 0..2 {
            let row_transition = store
                .row_transition(row)
                .cloned()
                .unwrap_or_else(|| panic!("row {row} fade exists after fallback"));
            assert_eq!(row_transition.duration, 1.0);
            assert!(
                (row_transition.progress() - 0.5).abs() < 1e-6,
                "row {row} resumes from the current progress: {}",
                row_transition.progress()
            );
        }
        for (group_id, _) in &fade.from {
            let group = store
                .state()
                .find_group(group_id)
                .expect("outgoing group survives");
            assert!(
                !group.hidden,
                "the fade fallback reveals the outgoing ghost"
            );
            assert_eq!(group.transition_ghost, Some(true));
            assert!(
                (group.alpha - 0.5).abs() < 1e-6,
                "outgoing {group_id} alpha {} after fallback",
                group.alpha
            );
        }
        for (group_id, _) in &fade.to {
            let group = store
                .state()
                .find_group(group_id)
                .expect("incoming group exists");
            assert!(
                (group.alpha - 0.5).abs() < 1e-6,
                "incoming {group_id} alpha {} after fallback",
                group.alpha
            );
        }
    }

    #[test]
    fn auto_standalone_entry_waits_for_in_flight_row_fades() {
        let mut store = store_with_scenes();
        store
            .dispatch(
                "scenes/updatePerformance",
                json!({
                    "config": {
                        "allowedTransitions": ["Fade"],
                        "transitionSeconds": 1,
                        "order": "in-order",
                    }
                }),
            )
            .expect("config");
        set_standalone(&mut store, "scene-b", true);
        store
            .dispatch("scenes/startPerformance", json!({}))
            .expect("start");

        let _ = store
            .apply_scene_row_transition("scene-c", 1)
            .expect("row fade");
        assert!(
            store.row_transition(1).is_some(),
            "row 1 has an in-flight crossfade"
        );

        let row = store.performance.rows.get_mut(&0).expect("row 0 runtime");
        row.dwell_target = 1.0;
        row.dwell_elapsed = 1.0;
        row.next_scene_id = None;
        row.pick_pending = false;

        tick(&mut store, 0.05);
        assert!(
            store.whole_scene_transition().is_none(),
            "standalone entry waits while a row fade is still in flight"
        );
        assert!(
            store.row_transition(1).is_some(),
            "the in-flight row fade is not snapped to completion"
        );
        assert!(
            store
                .state()
                .groups
                .iter()
                .filter(|group| group.transition_ghost != Some(true))
                .all(|group| group.scene_id.as_deref() != Some("scene-b")),
            "no row shows the standalone Scene before the fade finishes"
        );

        tick(&mut store, 1.0);
        let transition = store
            .whole_scene_transition()
            .cloned()
            .expect("the deferred standalone entry now starts");
        assert_eq!(transition.kind, FADE_TRANSITION);
        let live: Vec<&Group> = store
            .state()
            .groups
            .iter()
            .filter(|group| group.transition_ghost != Some(true))
            .collect();
        assert!(!live.is_empty(), "the standalone Scene is live");
        assert!(
            live.iter()
                .all(|group| group.scene_id.as_deref() == Some("scene-b")),
            "every live row shows the standalone Scene"
        );
    }
}
