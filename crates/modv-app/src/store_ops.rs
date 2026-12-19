//! Store semantics — the mutable engine state (WS-1 slice, M2/M3).
//!
//! [`Store`] wraps an [`EngineState`], a [`DeltaStream`], the current
//! [`AudioFrame`] and the combined [`ModuleRegistry`]. Mutations arrive over
//! the control socket as Vuex action names (`groups/createGroup`,
//! `modules/updateProp`, ...), are applied to the typed state, and emit the
//! exact `{ type, payload }` records the renderer's mirror store already
//! replays (`worker/index.worker.js:136-144`).
//!
//! ## Ported behaviour and its JS anchors
//!
//! * `groups/createGroup` — `store/modules/groups.js:131-202`. JS defaults are
//!   reproduced: name `"New Group"`, `clearing: false`, `hidden: false`,
//!   `modules: []`, `inherit: true`, `inheritFrom: -1`, `alpha: 1`,
//!   `pipeline: false`, `compositeOperation: "normal"`. Unknown payload keys
//!   are kept on the Group (the JS action shallow-spreads `groupArgs`).
//!   `writeToSwap`/`readFromSwap` are action arguments and are dropped
//!   (`groups.js:130-138`).
//! * `groups/UPDATE_GROUP_BY_KEY` — `groups.js:559-566`.
//! * `groups/ADD_MODULE_TO_GROUP` / `REMOVE_MODULE_FROM_GROUP` —
//!   `groups.js:511-542`.
//! * `groups/REPLACE_GROUPS` — `groups.js:474-500`, including the Gallery
//!   preservation rule (a layout without a Gallery group keeps the old one).
//! * `modules/makeActiveModule` — `modules.js:226-479`. Known modules get the
//!   registry `meta` and the registry prop defaults; unknown modules get the
//!   `$status: [{type: "error", ...}]` entry that makes the render loop skip
//!   them (`modules.js:253-268`). Shader (`meta.type: "shader"`), 2D
//!   (`meta.type: "2d"`) and Point10 (also `meta.type: "2d"`, the JS wrapper
//!   meta) modules are registered (M3/M4, see [`crate::module_registry`]);
//!   the compositor picks the render path from the registry kind.
//! * `modules/updateProp` — `modules.js:481-562`, with the coercion pipeline in
//!   [`modv_engine::props::coerce_prop_value`] fed by the same registry for
//!   every module kind. Point10 props come from the scene's
//!   [`modv_renderers::point10::SceneProp`] schema, whose numeric bounds are
//!   strict (the scene binder clamps on read, so clamping on write is the same
//!   stored value).
//! * `modules/updateMeta` / `modules/updateActiveModule` /
//!   `modules/removeActiveModule` — `modules.js:564-587`, `:858-888`, `:715`.
//!   The UI's controls *commit* the mutation forms
//!   (`modules/UPDATE_ACTIVE_MODULE_META` in `ActiveModule.vue`,
//!   `modules/UPDATE_ACTIVE_MODULE` for renderer-owned fields, and
//!   `inputs/UPDATE_INPUT_LINK` in `InputConfig.vue`), so those names alias
//!   the same handlers and emit the mirror's mutation delta.
//! * `meyda/SET_BANDS` — the renderer's audio pump commits the AGC bands
//!   (`meyda.js:88-96`); the engine stores them in [`Store::audio`] for the
//!   compositor. When the engine owns capture (`--audio-source
//!   system|input`, WS-9) the renderer's frames are ignored instead —
//!   [`Store::set_engine_audio`] is then the authoritative writer.
//!
//! ## Known gaps (documented, not silent)
//!
//! * **`data` starts empty.** JS initialises the module's `data` object from
//!   the definition's `data` export (`modules.js:330-338`), but the ported 2D
//!   modules keep that state inside the [`TwoDModule`] instance instead
//!   (`modv-renderers::two_d`), so the store's `data` stays `{}` and nothing
//!   is lost: the compositor owns the instance and its state.
//! * **Inputs are not created.** JS creates one input per Group control and
//!   per module prop/meta field (`groups.js:174-197`, `modules.js:291-318`)
//!   and stores their ids on the object (`alphaInputId`, `$props[x].id`).
//!   The input subsystem is WS-1b; M2 leaves those fields absent (`$props`
//!   stays `{}`), so preset round trips simply omit them.
//! * **No `getNextName` suffixing.** JS renames a second `Bands` instance to
//!   `Bands (1)` (`modules.js:340-342`, `utils/get-next-name.js`). M2 keeps
//!   `meta.name` equal to the registry name; instances are still unique by
//!   `$id`, which is what the state and the render loop key on.
//! * **No `set` hook / renderer side effects.** `updateProp`'s optional
//!   `props[x].set` call and the renderer `updateModule` hooks are renderer
//!   concerns that land with their porting milestones.
//! * **Unknown actions are accepted.** The renderer fires boot-time and
//!   UI actions the engine does not implement yet; those log once and return
//!   `Ok(null)`, exactly like the M1 supervisor did. The Scene actions live in
//!   [`crate::scene_ops`] (WS-8 / M5b) and the performance runtime in
//!   [`crate::performance`] (M5c); Scene hover previews remain M5d.

use std::collections::{HashMap, HashSet};
use std::fs;
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use serde_json::{Map, Value, json};

use modv_engine::delta::{DeltaStream, Mutation};
use modv_engine::engine_state::{
    EngineState, GALLERY_GROUP_NAME, GROUP_DISABLED, Group, InheritFrom, ModuleInstance,
};
use modv_engine::inputs::{Input, InputLink, source_uses_tween_descriptor};
use modv_engine::preset::{
    ExpressionAssignment, PresetError, create_preset_from_state_with_tweens, load_preset_into_state,
};
use modv_engine::props::{PropSchema, coerce_prop_value};
use modv_media::audio::analyser::AudioSnapshot;
use modv_media::midi::device_key;
use modv_media::osc::{
    DEFAULT_MAX_VALUE_BYTES, OscServer, OscValue, apply_osc_message, fit_osc_arguments,
};
use modv_renderers::two_d::AudioFrame;
use modv_ui::model::{DEFAULT_BPM_MAX, DEFAULT_BPM_MIN, valid_bpm_range};

use crate::expressions::{ExpressionCache, ExpressionFailure, resolve_input_value};
use crate::input_links::{
    BeatsState, LINK_DELTA_EPSILON, LINK_DELTA_INTERVAL, LinkTarget, LinkWrite,
};
use crate::module_registry::ModuleRegistry;
use crate::ndi_runtime::NdiRuntime;
use crate::windows::{NewWindow, WindowCommand, WindowRegistry, WindowSpec};

/// Version stamped into the on-disk snapshot document.
pub const SNAPSHOT_VERSION: i64 = 1;

/// Key of the engine sidecar inside the snapshot (`framesPresented`, ...).
///
/// The preset loader treats unknown top-level keys as Scene metadata and
/// ignores them (`preset-serializer.js` / [`load_preset_into_state`]), so the
/// sidecar never leaks into the six-key preset.
pub const ENGINE_SIDECAR_KEY: &str = "_engine";

/// Errors produced by [`Store::dispatch`] and [`Store::restore`].
#[derive(Debug)]
pub enum StoreError {
    /// A payload field was missing or had the wrong JSON type.
    InvalidPayload {
        /// The action being applied.
        action: String,
        /// What was wrong, e.g. `missing "groupId"`.
        detail: String,
    },
    /// A preset document could not be decoded.
    Preset(PresetError),
}

impl std::fmt::Display for StoreError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::InvalidPayload { action, detail } => write!(f, "{action}: {detail}"),
            Self::Preset(error) => write!(f, "{error}"),
        }
    }
}

impl std::error::Error for StoreError {}

impl From<PresetError> for StoreError {
    fn from(error: PresetError) -> Self {
        Self::Preset(error)
    }
}

/// The authoritative engine store.
pub struct Store {
    pub(crate) state: EngineState,
    pub(crate) deltas: DeltaStream,
    /// The module registry, shared with the compositor (which needs the same
    /// ISF definitions to compile a shader on first draw).
    pub(crate) registry: Arc<ModuleRegistry>,
    /// The Scene list, performance config and seeding metadata (WS-8 / M5b).
    pub(crate) scenes: crate::scene_ops::ScenesState,
    /// `<state parent>/scenes.json`, resolved from `--state` on construction.
    pub(crate) scenes_path: Option<std::path::PathBuf>,
    /// Global module tag overrides loaded from `<state parent>/vmodv-module-tags.json`.
    ///
    /// Tags are app-wide rather than per project: an entry replaces the
    /// registry's tags for that module until the user edits them again.
    pub(crate) module_tag_overrides: crate::module_tags::ModuleTagOverrides,
    /// `<state parent>/vmodv-module-tags.json`, resolved on construction.
    pub(crate) module_tags_path: Option<std::path::PathBuf>,
    /// The Scene this store last applied (`applySceneNow`'s active Scene).
    pub(crate) applied_scene_id: Option<String>,
    /// Monotonic counter bumped by every mutation of the Scene list or its row
    /// mapping. Scene hover-preview caches compare it so an edited Scene never
    /// shows a stale frame.
    scene_list_revision: u64,
    /// Performance-mode runtime: per-row dwells, row crossfades and the
    /// whole-scene fade (`scenes.js` module-level `rowRuntime`,
    /// `rowTransitions` and `transition`).
    pub(crate) performance: crate::performance::PerformanceRuntime,
    /// The shader effect a just-started whole-scene transition needs the
    /// window loop to capture (`scenes/applyScene` → `Compositor::
    /// capture_transition_source`). Cleared on capture, completion, fallback,
    /// reset or a later change.
    pub(crate) pending_transition_capture: Option<crate::scene_transition::TransitionEffect>,
    /// Predictive heavy-module warm requests waiting for the native render loop.
    pub(crate) pending_scene_prewarms: Vec<modv_engine::scene_prewarm::ScenePrewarmRequest>,
    /// Invalidates queued/in-flight Scene warm results when the Scene graph changes.
    pub(crate) scene_prewarm_epoch: u64,
    /// Tween runtime (WS-12): descriptors from `state.tweens` pre-rendered at
    /// [`Store::fps`] and the current BPM. Input Links read and advance them.
    pub(crate) tweens: modv_engine::tweens::TweenSet,
    /// Tween frame rate (`fps/SET_FPS`; the JS `store.state.fps.fps`).
    pub(crate) fps: f64,
    /// Virtual shader clock rate (`fps/SET_SHADER_FPS`). Shaders see time/frame
    /// advances at this rate even when the render FPS limit differs.
    pub(crate) shader_fps: f64,
    /// NDI send/receive (WS-11): configuration, sender thread and the receiver
    /// registry. The window loop submits presented frames to it and drains its
    /// receiver status changes into the mirror
    /// ([`crate::ndi_runtime`]).
    pub(crate) ndi: NdiRuntime,
    /// The current audio frame handed to modules and shader uniforms.
    ///
    /// Filled by `meyda/SET_BANDS` from the renderer's audio pump (see
    /// [`Store::set_bands`]), or by [`Store::set_engine_audio`] when the engine
    /// owns capture (WS-9). Either way the engine stores the full payload —
    /// bands, damping lanes, the 16-cell grid, wave, FFT magnitudes, sample
    /// rate and the Meyda scalars.
    audio: AudioFrame,
    /// Whether the engine owns audio capture/analysis (WS-9).
    ///
    /// While set, the renderer's `meyda/SET_BANDS`, `beats/SET_BPM` and
    /// `beats/SET_KICK` writes are ignored (logged once) so the engine's
    /// analyser stays authoritative and the mirror is not churned with
    /// conflicting tempo/meter writes. Cleared by
    /// [`Store::disable_engine_audio`] when a capture feed fails and the
    /// renderer takes over again.
    engine_audio_active: bool,
    /// Throttled mirror publish for engine-owned audio (≤ 10 Hz).
    engine_meter: EngineMeter,
    /// The tempo/kick state the Input Link evaluator reads (`beats.bpm`,
    /// `beats.kick`).
    beats: BeatsState,
    /// Which tempo source may write BPM (`beats.bpmSource`): the tap tempo,
    /// MIDI clock and typed/manual tempo are ignored unless selected.
    bpm_source: String,
    /// Timestamp (`Store::set_engine_audio`'s `now`) of the last confident
    /// detector tempo. Bounds how long a stale tempo is held
    /// ([`BPM_HOLD_TIMEOUT`]).
    last_detected_bpm_at: Option<Duration>,
    /// The tempo detector's supported BPM range (`beats/SET_BPM_RANGE`).
    bpm_min: f64,
    bpm_max: f64,
    /// The renderer's local font list (`fonts.localFonts`) forwarded for the
    /// Text module and the mirror.
    local_fonts: Value,
    /// The project media root (`media/setMediaDirectoryPath`). The compositor
    /// resolves ISF texture props and library image paths against it.
    media_path: Option<PathBuf>,
    /// OSC listeners created through `osc/createServer`, keyed by their id.
    ///
    /// Dropping a `Store` drops the servers, which joins their reader threads.
    osc_servers: HashMap<String, OscServer>,
    /// Sender clones handed to the OSC reader threads.
    osc_tx: Option<std::sync::mpsc::SyncSender<OscDatagram>>,
    /// One coalesced message per datagram, drained into `state.osc.data` at
    /// the start of every frame. Bounded at [`OSC_QUEUE_CAPACITY`]: the reader
    /// threads drop overload instead of blocking or growing without bound.
    osc_rx: Option<std::sync::mpsc::Receiver<OscDatagram>>,
    /// Per-smoothing-id state for `meyda/getFeature` smoothing links
    /// (`audio-features.js` `smoothedFeatures`), keyed by `args[1]`.
    link_smoothing: HashMap<String, f64>,
    /// Delta-throttle state for Input Link writes, keyed by input id.
    link_deltas: HashMap<String, LinkDeltaState>,
    /// Controls whose Inputs a Scene apply replaced, keyed by the retired live
    /// input id. A link editor opened before the apply still names that id;
    /// [`Self::create_input_link`] resolves it to the rebuilt control instead
    /// of dropping a link the Scene just re-created.
    retired_inputs: HashMap<String, crate::input_links::InputIdentity>,
    /// Compiled JS expressions (WS-12), one per input, rebuilt when the
    /// preset/Scene or the `expressions/*` actions change the assignments.
    expression_cache: ExpressionCache,
    /// Engine-owned Output Windows (`windows/createWindow` /
    /// `windows/removeWindow`, see [`crate::windows`]). The registry is the
    /// mirror-visible list plus the native-window operations the event loop
    /// drains.
    pub(crate) windows: WindowRegistry,
    pub(crate) warned: HashSet<String>,
    /// Preset-graph snapshots recorded before each successful, state-changing
    /// edit (undo/redo). Oldest first; bounded to [`HISTORY_LIMIT`] entries.
    undo_stack: Vec<Value>,
    /// Snapshots popped by undo, ready to be reapplied by redo. Cleared by a
    /// new recorded edit (the standard linear-history behaviour).
    redo_stack: Vec<Value>,
    /// The control the most recent recorded edit touched, and when. A slider
    /// drag emits an update every frame; consecutive edits to the same control
    /// inside [`HISTORY_COALESCE_WINDOW`] share the pre-drag snapshot.
    last_history_edit: Option<(String, Instant)>,
    /// Background writer for the periodic crash-resilience snapshot save.
    ///
    /// Lazily created on the first [`Store::save_snapshot`] so the hundreds of
    /// short-lived [`Store`]s in tests spawn no threads until they save.
    snapshot_writer: std::sync::Mutex<Option<SnapshotWriter>>,
}

/// How many preset-graph snapshots the undo and redo stacks each keep.
const HISTORY_LIMIT: usize = 100;

/// Consecutive edits to the same control inside this window are one undo step.
///
/// One user gesture (a drag, typed text, a smoothing slider) emits many
/// updates; without coalescing each frame's full-graph snapshot would both
/// flood the 100-entry history and cost a serialisation per frame.
const HISTORY_COALESCE_WINDOW: Duration = Duration::from_millis(750);

/// Action namespaces whose successful, state-changing edits enter the history.
const HISTORY_NAMESPACES: [&str; 5] = ["groups/", "modules/", "inputs/", "expressions/", "tweens/"];

/// OSC messages applied to `state.osc.data` per [`Store::drain_osc`] call.
///
/// A datagram flood must not stall the frame: the rest stays queued for the
/// next frame (the queue itself is bounded by [`OSC_QUEUE_CAPACITY`]).
pub const MAX_OSC_MESSAGES_PER_FRAME: usize = 256;

/// Capacity of the OSC listener queue shared with the reader threads.
///
/// When full, the reader's `try_send` drops the datagram rather than blocking
/// the socket thread or growing the queue without bound.
pub const OSC_QUEUE_CAPACITY: usize = 1024;

/// One coalesced datagram queued by an OSC reader: (server id, address, args).
type OscDatagram = (String, String, Vec<OscValue>);

/// Queues one datagram from a reader thread without ever blocking on a full
/// queue: overload is dropped rather than stalling the UDP socket or growing
/// the channel past [`OSC_QUEUE_CAPACITY`].
fn try_enqueue_osc(
    tx: &std::sync::mpsc::SyncSender<OscDatagram>,
    server_id: &str,
    address: &str,
    values: &[OscValue],
) {
    let _ = tx.try_send((server_id.to_string(), address.to_string(), values.to_vec()));
}

/// The newest value an Input Link wrote and when its delta was last sent.
#[derive(Clone, Debug)]
struct LinkDeltaState {
    /// Timestamp (`Store::update_input_links`'s `now`) of the last delta.
    last_emit: Option<Duration>,
    /// The value carried by that delta.
    last_value: f64,
    /// The newest un-emitted delta payload (with its mutation type, flushed on
    /// quit).
    pending: Option<(&'static str, Value)>,
}

/// Mirror-meter publish state for engine-owned audio (WS-9).
///
/// The renderer's UI meter reads `meyda/SET_BANDS` + `beats/*` from its mirror
/// store. When the engine owns capture it must publish those back, but not at
/// 60 Hz — one `meyda/SET_BANDS` per [`LINK_DELTA_INTERVAL`] keeps the meters
/// live at ~10 Hz, with the newest payload flushed on quit.
#[derive(Clone, Debug, Default)]
struct EngineMeter {
    /// Timestamp (`Store::set_engine_audio`'s `now`) of the last publish.
    last_emit: Option<Duration>,
    /// The newest un-emitted meter payload (flushed on quit).
    pending: Option<Value>,
}

/// How long a detector-sourced tempo survives a run of unconfident frames
/// before [`Store::set_engine_audio`] clears it. A stale tempo must not stick
/// forever when the detector stops reporting one.
const BPM_HOLD_TIMEOUT: Duration = Duration::from_secs(5);

impl Default for Store {
    fn default() -> Self {
        Self::new()
    }
}

impl Store {
    /// An empty store with the built-in module registry and no Scene storage.
    pub fn new() -> Self {
        Self::with_state_path(None)
    }

    /// A store whose Scene list lives beside the engine's `--state` file
    /// (`<state parent>/scenes.json`, WS-13).
    ///
    /// The path is only resolved here; the renderer's boot dispatch
    /// (`scenes/hydrateScenes` + `scenes/ensureDefaultScenes`) loads or seeds
    /// it. A store without a state path keeps Scenes in memory only.
    pub fn with_state_path(state_path: Option<&std::path::Path>) -> Self {
        Self::with_state_path_and_isf(state_path, None)
    }

    /// [`Self::with_state_path`] plus the ISF corpus directory.
    ///
    /// [`ModuleRegistry::build`] scans `isf_dir` once; unreadable or
    /// unparsable shaders are skipped and logged. `None` registers no ISF
    /// module, matching [`Store::with_state_path`].
    pub fn with_state_path_and_isf(
        state_path: Option<&std::path::Path>,
        isf_dir: Option<&std::path::Path>,
    ) -> Self {
        Self::with_state_path_and_isf_dirs(state_path, isf_dir, &[])
    }

    /// [`Self::with_state_path_and_isf`] plus user ISF directories.
    pub fn with_state_path_and_isf_dirs(
        state_path: Option<&std::path::Path>,
        isf_dir: Option<&std::path::Path>,
        extra_isf_dirs: &[std::path::PathBuf],
    ) -> Self {
        Self::with_state_path_and_dirs(state_path, isf_dir, extra_isf_dirs, &[])
    }

    /// [`Self::with_state_path_and_isf_dirs`] plus user MilkDrop directories.
    ///
    /// The MilkDrop folders are handed to [`ModuleRegistry::build_with_milkdrop`]
    /// so `.mlk` presets are registered alongside the ISF corpus on startup.
    pub fn with_state_path_and_dirs(
        state_path: Option<&std::path::Path>,
        isf_dir: Option<&std::path::Path>,
        extra_isf_dirs: &[std::path::PathBuf],
        milkdrop_dirs: &[std::path::PathBuf],
    ) -> Self {
        let scenes_path = state_path
            .and_then(std::path::Path::parent)
            .map(|parent| parent.join(crate::scene_ops::SCENES_STORAGE_FILENAME));
        let module_tags_path = state_path
            .and_then(std::path::Path::parent)
            .map(|parent| parent.join(crate::module_tags::MODULE_TAGS_STORAGE_FILENAME));
        let module_tag_overrides = module_tags_path
            .as_deref()
            .map(crate::module_tags::load)
            .unwrap_or_default();
        // Seed the performance picks from the wall clock, matching the JS
        // `Math.random()` call sites. Tests replace this with a fixed seed.
        let seed = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|duration| duration.as_nanos() as u64)
            .unwrap_or(0);
        let mut performance = crate::performance::PerformanceRuntime::default();
        performance.rng = crate::performance::Rng::seeded(seed);
        Self {
            state: EngineState::new(),
            deltas: DeltaStream::new(),
            registry: Arc::new(ModuleRegistry::build_with_milkdrop(
                isf_dir,
                extra_isf_dirs,
                milkdrop_dirs,
            )),
            scenes: crate::scene_ops::ScenesState::default(),
            scenes_path,
            module_tag_overrides,
            module_tags_path,
            applied_scene_id: None,
            scene_list_revision: 0,
            performance,
            pending_transition_capture: None,
            pending_scene_prewarms: Vec::new(),
            scene_prewarm_epoch: 0,
            tweens: modv_engine::tweens::TweenSet::new(),
            fps: 60.0,
            shader_fps: 60.0,
            ndi: NdiRuntime::new(),
            audio: AudioFrame::default(),
            engine_audio_active: false,
            engine_meter: EngineMeter::default(),
            beats: BeatsState::default(),
            bpm_source: "beatdetektor".to_string(),
            last_detected_bpm_at: None,
            bpm_min: DEFAULT_BPM_MIN,
            bpm_max: DEFAULT_BPM_MAX,
            local_fonts: json!([]),
            media_path: None,
            osc_servers: HashMap::new(),
            osc_tx: None,
            osc_rx: None,
            link_smoothing: HashMap::new(),
            link_deltas: HashMap::new(),
            retired_inputs: HashMap::new(),
            expression_cache: ExpressionCache::new(),
            windows: WindowRegistry::default(),
            warned: HashSet::new(),
            undo_stack: Vec::new(),
            redo_stack: Vec::new(),
            last_history_edit: None,
            snapshot_writer: std::sync::Mutex::new(None),
        }
    }

    /// Rebuild the registry from the corpus plus user ISF directories.
    ///
    /// Existing module instances keep their names; the new definitions are
    /// available for the Gallery, `makeActiveModule` and the compositor.
    pub fn reload_modules(
        &mut self,
        isf_dir: Option<&std::path::Path>,
        extra_isf_dirs: &[std::path::PathBuf],
    ) -> Arc<ModuleRegistry> {
        self.reload_modules_with_milkdrop(isf_dir, extra_isf_dirs, &[])
    }

    /// [`Self::reload_modules`] plus user MilkDrop directories, so a `.mlk`
    /// save picked up by the media watcher re-registers the preset module.
    pub fn reload_modules_with_milkdrop(
        &mut self,
        isf_dir: Option<&std::path::Path>,
        extra_isf_dirs: &[std::path::PathBuf],
        milkdrop_dirs: &[std::path::PathBuf],
    ) -> Arc<ModuleRegistry> {
        self.registry = Arc::new(ModuleRegistry::build_with_milkdrop(
            isf_dir,
            extra_isf_dirs,
            milkdrop_dirs,
        ));
        Arc::clone(&self.registry)
    }

    /// [`Self::reload_modules_with_milkdrop`] plus user-authored WGSL + JSON
    /// modules, so a `.json`/`.wgsl` pair under a user module folder survives a
    /// registry rebuild (startup and watcher/Rescan-triggered rescans).
    pub fn reload_modules_with_user_modules(
        &mut self,
        isf_dir: Option<&std::path::Path>,
        extra_isf_dirs: &[std::path::PathBuf],
        milkdrop_dirs: &[std::path::PathBuf],
        user_module_dirs: &[std::path::PathBuf],
    ) -> Arc<ModuleRegistry> {
        self.registry = crate::vmodv::build_module_registry_with_user_modules(
            isf_dir,
            extra_isf_dirs,
            milkdrop_dirs,
            user_module_dirs,
        );
        Arc::clone(&self.registry)
    }

    /// Replace the registry with one built off the frame thread.
    ///
    /// User-ISF/MilkDrop rescans parse the whole corpus; building that on the
    /// window thread stalls the output. The background builder hands back an
    /// `Arc` that is swapped in here.
    pub fn set_registry(&mut self, registry: Arc<ModuleRegistry>) {
        self.registry = registry;
    }

    /// A shared handle to the registry, for the compositor to build against the
    /// same module definitions (including the scanned ISF corpus).
    pub fn registry_arc(&self) -> Arc<ModuleRegistry> {
        Arc::clone(&self.registry)
    }

    /// The project media root sent by the renderer, if any.
    pub fn media_root(&self) -> Option<&Path> {
        self.media_path.as_deref()
    }

    /// `media/setMediaDirectoryPath` (`media.js:SET_MEDIA_DIRECTORY_PATH`):
    /// store the media root the renderer's media manager watches.
    fn set_media_directory_path(
        &mut self,
        params: &Map<String, Value>,
    ) -> Result<Value, StoreError> {
        let action = "media/setMediaDirectoryPath";
        let Some(path) = params
            .get("path")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|path| !path.is_empty())
        else {
            return Err(invalid(action, "missing string \"path\""));
        };
        self.media_path = Some(PathBuf::from(path));
        self.deltas
            .push("media/SET_MEDIA_DIRECTORY_PATH", json!({ "path": path }));
        Ok(Value::Null)
    }

    /// The current state (read-only; the compositor renders from this).
    pub fn state(&self) -> &EngineState {
        &self.state
    }

    /// The configured render frame rate (`fps/SET_FPS`, default 60).
    ///
    /// The VmodV shell paces its redraw loop to this value, mirroring the
    /// worker's `requestAnimationFrame` interval, so per-frame animation work
    /// (tween frames, smoothing, feedback) runs at the same wall-clock speed
    /// regardless of GPU throughput.
    pub fn target_fps(&self) -> f64 {
        self.fps
    }

    /// The virtual shader clock rate (`fps/SET_SHADER_FPS`, default 60).
    ///
    /// Shader timing (TIME/FRAMEINDEX/TIMEDELTA and equivalent uniforms) advances
    /// at this rate. It is independent of the render FPS limit so shaders can be
    /// virtualized to a stable rate.
    pub fn shader_fps(&self) -> f64 {
        self.shader_fps
    }

    /// The current audio frame (read-only; the compositor clones it into
    /// [`crate::compositor::FrameInfo`]).
    pub fn audio(&self) -> &AudioFrame {
        &self.audio
    }

    /// The NDI runtime (read-only; the window loop's compositor uploads a
    /// receiver's latest frame from it each frame).
    pub fn ndi(&self) -> &NdiRuntime {
        &self.ndi
    }

    /// The NDI runtime (mutable; the window loop submits presented frames).
    pub(crate) fn ndi_mut(&mut self) -> &mut NdiRuntime {
        &mut self.ndi
    }

    /// Drain completed NDI discovery runs and receiver status changes into the
    /// mirror deltas. Called once per frame by the window loop.
    pub fn poll_ndi(&mut self) {
        if let Some(result) = self.ndi.take_discovery() {
            match result {
                Ok(sources) => {
                    let sources: Vec<Value> = sources.iter().map(|s| s.to_json()).collect();
                    self.deltas.push("ndi/SET_SOURCES", json!(sources));
                }
                Err(error) => {
                    self.warn_once(
                        "ndi:discovery".to_string(),
                        &format!("engine: WARN NDI discovery failed: {error}"),
                    );
                    self.deltas.push("ndi/SET_SOURCES", json!([]));
                }
            }
            self.deltas.push("ndi/SET_DISCOVERING", json!(false));
        }

        for info in self.ndi.take_updates() {
            self.deltas
                .push("ndi/UPDATE_RECIEVER", info.to_mirror_json());
        }
    }

    /// Stop every NDI thread (window shutdown).
    pub(crate) fn shutdown_ndi(&mut self) {
        self.ndi.shutdown();
    }

    /// Revision of the Scene list and its row mapping.
    ///
    /// Bumped by every Scene mutation (hydrate, seed, import, remove, load,
    /// capture, row rename). [`crate::scene_preview`] stores it with each
    /// cached hover preview so an edited Scene rebuilds instead of serving a
    /// stale frame.
    pub fn scene_list_revision(&self) -> u64 {
        self.scene_list_revision
    }

    /// Drain predictive Scene pre-warm requests exactly once.
    pub fn take_pending_scene_prewarms(
        &mut self,
    ) -> Vec<modv_engine::scene_prewarm::ScenePrewarmRequest> {
        std::mem::take(&mut self.pending_scene_prewarms)
    }

    /// Epoch carried by Scene pre-warm requests and completed warm results.
    pub fn scene_prewarm_epoch(&self) -> u64 {
        self.scene_prewarm_epoch
    }

    /// Clear queued requests and invalidate warm results still in flight.
    pub(crate) fn invalidate_scene_prewarms(&mut self) {
        self.pending_scene_prewarms.clear();
        self.scene_prewarm_epoch = self.scene_prewarm_epoch.wrapping_add(1);
    }

    /// Push one delta to the UI mirror (status metrics, resize events).
    pub(crate) fn push_delta(&mut self, type_: &str, payload: Value) {
        self.deltas.push(type_, payload);
    }

    /// Take the native-window operations queued by `windows/createWindow` /
    /// `windows/removeWindow`, in issue order.
    ///
    /// The window loop applies them between frames (it owns the winit windows
    /// and surfaces); the store only records the request.
    pub(crate) fn take_window_commands(&mut self) -> Vec<WindowCommand> {
        self.windows.take_commands()
    }

    /// Forget an Output Window that no longer exists natively.
    ///
    /// Used when a window closes through the window manager (not through
    /// `windows/removeWindow`) or when the loop could not create its surface:
    /// the spec is already gone from the registry, so no Close command is
    /// queued, and the mirror gets the `REMOVE_WINDOW` delta it would have
    /// received from the action. Returns whether a spec was removed.
    pub(crate) fn window_closed_natively(&mut self, id: &str) -> bool {
        if self.windows.forget(id).is_none() {
            return false;
        }
        self.deltas.push("windows/REMOVE_WINDOW", json!(id));
        true
    }

    /// The Output Windows the engine has open (tests / diagnostics).
    #[cfg(test)]
    pub fn window_registry(&self) -> &WindowRegistry {
        &self.windows
    }

    /// Mark the Scene list (or the row-name mapping that selects its rows) as
    /// changed.
    ///
    /// Queued/in-flight predictive warm results refer to the old Scene graph,
    /// so they are invalidated with the same revision bump.
    pub(crate) fn touch_scene_list(&mut self) {
        self.scene_list_revision = self.scene_list_revision.wrapping_add(1);
        self.invalidate_scene_prewarms();
    }

    /// Remove and return the pending `{ type, payload }` records, in issue
    /// order. The supervisor drains this after every request and broadcasts
    /// each record as a `state/delta` event.
    pub fn drain_deltas(&mut self) -> Vec<Mutation> {
        self.deltas.drain()
    }

    /// Number of queued delta records (tests / diagnostics).
    #[cfg(test)]
    pub fn pending_delta_count(&self) -> usize {
        self.deltas.len()
    }

    /// Register `meyda/getSmoothingId` ids in the smoothing registry.
    ///
    /// The JS `getSmoothingId` action calls `addSmoothingId`, which starts the
    /// id's smoothed value at `0` (`audio-features.js`); the engine mints ids
    /// while it builds a default Scene document, so the store seeds them here.
    pub(crate) fn register_link_smoothing(&mut self, ids: &[String]) {
        for id in ids {
            self.link_smoothing.entry(id.clone()).or_insert(0.0);
        }
    }

    /// The current value of a `meyda/getFeature` smoothing id, when the engine
    /// has one registered (tests / diagnostics).
    #[cfg(test)]
    pub fn link_smoothing_value(&self, id: &str) -> Option<f64> {
        self.link_smoothing.get(id).copied()
    }

    /// Apply one Vuex-style action/mutation and emit its mirror delta.
    ///
    /// [`Store::dispatch`] is used for both `state/dispatch` and
    /// `state/commit`: the renderer sends both kinds over the same channels
    /// and M2 has no separate "action" layer, so a commit is simply a
    /// dispatch whose return value the caller ignores. This is documented in
    /// the M2 report as a deliberate simplification; the split matters only
    /// once inputs/expressions (WS-1b, WS-12) subscribe to specific mutation
    /// types.
    ///
    /// Unknown actions log once and return `Ok(null)` — the renderer
    /// legitimately fires boot actions the engine does not implement yet.
    pub fn dispatch(&mut self, action: &str, payload: Value) -> Result<Value, StoreError> {
        match action {
            // ————————————————— Undo / redo —————————————————
            //
            // Snapshots cover the preset graph only (Groups, Modules, Inputs,
            // expressions and tweens), which is what `snapshot`/`restore`
            // round-trip; Scenes have their own persistence and are not part of
            // the history.
            "history/undo" | "history/redo" => {
                self.last_history_edit = None;
                self.apply_history_step(action == "history/undo")
            }
            _ => {
                if !Self::records_history(action) {
                    return self.dispatch_unrecorded(action, payload);
                }
                // One gesture can dispatch many edits (a slider emits every
                // frame). Coalesce consecutive changes to the same control so
                // the history records the pre-gesture graph once instead of
                // serialising the whole preset twice per frame.
                let now = Instant::now();
                let key = Self::history_edit_key(action, &payload);
                let coalesce = key.as_ref().is_some_and(|key| {
                    self.last_history_edit.as_ref().is_some_and(|(last, at)| {
                        last == key && now.duration_since(*at) <= HISTORY_COALESCE_WINDOW
                    })
                });
                // Record the prior graph, then keep the entry only when the
                // dispatch succeeded *and* actually changed it (e.g.
                // `groups/createGroup` on an existing id is a no-op).
                let before = (!coalesce).then(|| self.snapshot());
                let result = self.dispatch_unrecorded(action, payload);
                match &result {
                    Ok(_) => {
                        if let Some(before) = before {
                            if self.snapshot() != before {
                                push_history(&mut self.undo_stack, before);
                                self.redo_stack.clear();
                                self.last_history_edit = key.map(|key| (key, now));
                            } else {
                                // A no-op must not arm coalescing: the next
                                // real edit still needs its own snapshot.
                                self.last_history_edit = None;
                            }
                        } else {
                            // Coalesced: the existing entry already holds the
                            // pre-gesture state. Refresh the window so a long
                            // drag stays one step.
                            self.last_history_edit = key.map(|key| (key, now));
                        }
                    }
                    Err(_) => self.last_history_edit = None,
                }
                result
            }
        }
    }

    /// Apply one step of undo (`undo == true`) or redo: restore the snapshot
    /// popped from the source stack and push the displaced graph onto the
    /// opposite one. An empty stack is a harmless no-op; a failed restore
    /// returns the popped snapshot to its stack rather than dropping it.
    fn apply_history_step(&mut self, undo: bool) -> Result<Value, StoreError> {
        let previous = if undo {
            self.undo_stack.pop()
        } else {
            self.redo_stack.pop()
        };
        let Some(previous) = previous else {
            return Ok(Value::Null);
        };
        let current = self.snapshot();
        match self.restore(&previous) {
            Ok(()) => {
                if undo {
                    push_history(&mut self.redo_stack, current);
                } else {
                    push_history(&mut self.undo_stack, current);
                }
                Ok(Value::Null)
            }
            Err(error) => {
                if undo {
                    self.undo_stack.push(previous);
                } else {
                    self.redo_stack.push(previous);
                }
                Err(error)
            }
        }
    }

    /// Whether `action` is a user edit the preset-graph history covers.
    fn records_history(action: &str) -> bool {
        // Tags are global app metadata, not part of the preset graph the
        // undo/redo snapshots round-trip.
        if action == "modules/setTags" {
            return false;
        }
        HISTORY_NAMESPACES
            .iter()
            .any(|prefix| action.starts_with(prefix))
    }

    /// Identify the control a history edit targets.
    ///
    /// Only continuous controls need a key: they emit one update per frame
    /// while the user drags or types, so the key lets [`Self::dispatch`]
    /// coalesce them into one undo step. Structural actions (create, remove,
    /// reorder) return `None` and always record their own snapshot.
    fn history_edit_key(action: &str, payload: &Value) -> Option<String> {
        let params = payload.as_object()?;
        let text = |key: &str| params.get(key).and_then(Value::as_str);
        match action {
            "modules/updateProp" | "modules/UPDATE_ACTIVE_MODULE_PROP" => {
                let module = text("moduleId").or_else(|| text("id"))?;
                let prop = text("prop")?;
                let path = params
                    .get("data")
                    .and_then(Value::as_object)
                    .and_then(|data| data.get("path"))
                    .and_then(Value::as_str)
                    .unwrap_or_default();
                Some(format!("module-prop:{module}:{prop}:{path}"))
            }
            "modules/updateMeta" | "modules/UPDATE_ACTIVE_MODULE_META" => {
                let module = text("id").or_else(|| text("moduleId"))?;
                let meta_key = text("metaKey")?;
                Some(format!("module-meta:{module}:{meta_key}"))
            }
            "groups/UPDATE_GROUP_BY_KEY" => {
                let group = text("groupId")?;
                let key = text("key")?;
                Some(format!("group:{group}:{key}"))
            }
            "groups/updateGroupName" => Some(format!("group-name:{}", text("groupId")?)),
            "inputs/updateInputLink" | "inputs/UPDATE_INPUT_LINK" => {
                let input = text("inputId").or_else(|| text("id"))?;
                let key = text("key")?;
                Some(format!("input-link:{input}:{key}"))
            }
            "expressions/update" | "expressions/updateEvaluation" => {
                Some(format!("expression:{}", text("id")?))
            }
            _ => None,
        }
    }

    /// Forget the recorded undo/redo history.
    ///
    /// Startup seeding (the default Group and Scenes) must not be undoable, so
    /// the shell clears the stacks once that boot flow has finished.
    pub fn clear_history(&mut self) {
        self.undo_stack.clear();
        self.redo_stack.clear();
        self.last_history_edit = None;
    }

    /// [`Store::dispatch`] without the undo/redo bookkeeping.
    fn dispatch_unrecorded(&mut self, action: &str, payload: Value) -> Result<Value, StoreError> {
        // `meyda/removeSmoothingId` is dispatched with the id itself (the JS
        // action takes a string), so it cannot go through the object-only
        // `params` view.
        if action == "meyda/removeSmoothingId" {
            if let Some(id) = payload.as_str() {
                self.link_smoothing.remove(id);
            }
            return Ok(Value::Null);
        }

        // `fonts/SET_LOCAL_FONTS` is committed with the font array itself, not
        // an object payload (`application/index.js` after
        // `queryLocalFonts`), so it cannot go through the `params` view.
        if action == "fonts/SET_LOCAL_FONTS" {
            self.local_fonts = payload.clone();
            self.deltas.push("fonts/SET_LOCAL_FONTS", payload);
            return Ok(Value::Null);
        }

        // ————————————————— NDI (WS-11) —————————————————
        //
        // The JS `ndi` module's settings mutations take their value directly
        // (`store.commit("ndi/SET_OUTPUT_ENABLED", true)`), not an object, so
        // they are handled before the object-only `params` view below. Every
        // arm records the same mirror delta the JS mutation produces.
        if let Some(result) = self.dispatch_ndi_settings(action, &payload) {
            return result;
        }

        let empty = Map::new();
        let params = payload.as_object().unwrap_or(&empty);

        match action {
            "groups/createGroup" => self.create_group(params),
            "groups/removeGroup" => self.remove_group_action(params),
            "groups/updateGroupName" => self.update_group_name(params),
            "groups/UPDATE_GROUP" => self.update_group(params),
            "groups/UPDATE_GROUP_BY_KEY" => self.update_group_by_key(params),
            "groups/REMOVE_GROUP" => self.remove_group_mutation(params),
            "groups/REPLACE_GROUP_MODULES" => self.replace_group_modules(params),
            "groups/MOVE_MODULE" | "groups/moveModule" => self.move_module(params),
            "groups/disableGalleryItemModules" => self.disable_gallery_item_modules(params),
            "groups/duplicateModule" => self.duplicate_module(params),
            "groups/focusGalleryItem" => self.focus_gallery_item(params),
            "groups/orderByIds" => self.order_groups_by_ids(params),
            "groups/ADD_MODULE_TO_GROUP" => self.add_module_to_group(params),
            "groups/REMOVE_MODULE_FROM_GROUP" => self.remove_module_from_group(params),
            "groups/REPLACE_GROUPS" => self.replace_groups(params),
            "modules/makeActiveModule" => self.make_active_module(params),
            "modules/updateProp" => self.update_prop(params),
            "modules/updateMeta" => self.update_meta(params),
            "modules/setTags" => self.set_module_tags(params),
            // The UI's Module Inspector writes through the MUTATION names
            // (`ActiveModule.vue` commits `modules/UPDATE_ACTIVE_MODULE_META`),
            // while the render loop uses the actions; both reach the same
            // state and emit the mirror's mutation delta. Aliasing to the
            // action keeps expression evaluation and prop coercion in one
            // place, so an inspector write lands on the same clamped value the
            // next authoritative write would produce.
            "modules/UPDATE_ACTIVE_MODULE_META" => self.update_meta(params),
            "modules/updateActiveModule" => self.update_active_module(params),
            "modules/UPDATE_ACTIVE_MODULE" => self.update_active_module(params),
            // Renderer-owned module fields (2D module data, plugin commits)
            // use the mutation name too; the payload is the action's shape.
            "modules/UPDATE_ACTIVE_MODULE_PROP" => self.update_prop(params),
            "modules/removeActiveModule" => self.remove_active_module(params),
            "meyda/SET_BANDS" => self.set_bands(params),
            // The Input Config smoothing slider mints an id through the engine
            // and stores it in the link's args. Without this arm the dispatch
            // wildcard returned Null, the UI dropped the smoothing arguments,
            // and the smoothing slider did nothing.
            "meyda/getSmoothingId" => Ok(Value::String(crate::ids::uuid_v4())),
            // ————————————————— Beats (WS-9) —————————————————
            "beats/SET_BPM" => self.set_bpm(params),
            "beats/setBpm" => self.set_bpm_action(params),
            "beats/SET_KICK" => self.set_kick(params),
            "beats/SET_BPM_SOURCE" => self.set_bpm_source(params),
            "beats/SET_BPM_RANGE" => self.set_bpm_range(params),
            "midi/ADD_DEVICE" => self.midi_add_device(params),
            "midi/UPDATE_DEVICE" => self.midi_update_device(params),
            "midi/WRITE_DATA" => self.midi_write_data(params),
            // `midi/SET_STATE` takes the state object itself, not a params
            // view, so a non-object payload is refused instead of silently
            // becoming an empty map. `loadPresetData` is the JS alias the
            // Scene/preset restore path dispatches.
            "midi/SET_STATE" | "midi/loadPresetData" => self.midi_set_state(&payload),
            "osc/createServer" => self.osc_create_server(params),
            "osc/removeServer" => self.osc_remove_server(params),
            // ————————————————— NDI (WS-11) —————————————————
            "ndi/discoverSources" => self.ndi_discover_sources(),
            "ndi/setDiscoveryOptions" => self.ndi_set_discovery_options(params),
            "ndi/createReceiver" => self.ndi_create_receiver(params),
            "ndi/enableReceiver" => self.ndi_enable_receiver(params),
            "ndi/disableReceiver" => self.ndi_disable_receiver(params),
            "ndi/removeReceiver" => self.ndi_remove_receiver(params),
            // Engine-only reads (the legacy panel drives `grandiose` itself).
            "ndi/getAvailability" => Ok(json!({
                "available": self.ndi.available(),
                "libraryPath": self.ndi.library_path(),
            })),
            "ndi/getState" => Ok(self.ndi_state_json()),
            // ————————————————— Output Windows —————————————————
            // The engine owns the native windows now, so the legacy action is
            // the entry point in engine mode too (`window-handler.js` no
            // longer calls `window.open`). `windows/ADD_WINDOW` is aliased: the
            // delta carries the same fields, so a replayed mirror payload
            // registers the same window.
            "windows/createWindow" => self.create_window(params),
            "windows/ADD_WINDOW" => self.create_window(params),
            "windows/removeWindow" => self.remove_window(params),
            // ————————————————— FPS / tweens (WS-12) —————————————————
            "fps/SET_FPS" => self.set_fps(params),
            "fps/SET_SHADER_FPS" => self.set_shader_fps(params),
            "tweens/ADD_TWEEN" => self.add_tween(params),
            "tweens/REMOVE_TWEEN" => self.remove_tween_action(params),
            "tweens/createTween" => self.create_tween(params),
            "dataTypes/createType" => self.create_data_type(params),
            // A/B debug swap (`ABSwap.vue`): the engine preset loader replaces
            // state directly and keeps no swap buffer, so the legacy worker
            // swapper has nothing to swap here.
            "groups/SWAP" | "modules/SWAP" => Ok(Value::Null),
            // ————————————————— Expressions (WS-12) —————————————————
            "expressions/create" => self.create_expression(params),
            "expressions/update" => self.update_expression(params),
            "expressions/updateEvaluation" => self.update_expression_evaluation(params),
            "expressions/remove" => self.remove_expression(params),
            // ————————————————— Inputs (WS-1b) —————————————————
            "inputs/addInput" => self.add_input(params),
            "inputs/removeInput" => self.remove_input_action(params),
            "inputs/createInputLink" => self.create_input_link(params),
            "inputs/updateInputLink" => self.update_input_link(params),
            // The Input Config min/max fields commit the mutation name
            // (`InputConfig.vue`).
            "inputs/UPDATE_INPUT_LINK" => self.update_input_link(params),
            "inputs/removeInputLink" => self.remove_input_link(params),
            "inputs/setFocusedInput" => self.set_focused_input(params),
            "inputs/clearFocusedInput" => self.clear_focused_input(),
            // ————————————————— Scenes (WS-8 / M5b) —————————————————
            // The media library is UI-plane (`application/media-mirror.js`
            // replays it into the mirror in engine mode); the engine only
            // needs the media root for image/texture path resolution.
            "media/setState" | "media/addMedia" => Ok(Value::Null),
            "media/setMediaDirectoryPath" => self.set_media_directory_path(params),
            "scenes/hydrateScenes" => self.hydrate_scenes(),
            "scenes/ensureDefaultScenes" => self.ensure_default_scenes(),
            "scenes/loadScenesFromDisk" => self.load_scenes_from_disk(),
            "scenes/loadSceneFromJson" => self.load_scene_from_json(params),
            "scenes/listPlaylists" => self.list_playlists(),
            "scenes/createPlaylist" => self.create_playlist(params),
            "scenes/selectPlaylist" => self.select_playlist(params),
            "scenes/copySceneToPlaylist" => self.copy_scene_to_playlist(params),
            "scenes/importPlaylist" => self.import_playlist_action(params),
            "scenes/exportPlaylist" => Ok(self.export_playlist_action()),
            "scenes/removeScene" => self.remove_scene_action(params),
            "scenes/setRowNames" => self.set_row_names(params),
            "scenes/setSceneCellGroups" => self.set_scene_cell_groups(params),
            "scenes/addGroupsToAppliedLayer" => self.add_groups_to_applied_layer(params),
            "groups/moveGroupsToLayer" => self.move_groups_to_layer(params),
            "scenes/addLayer" => self.add_layer(),
            "scenes/removeLayer" => self.remove_layer(params),
            "scenes/moveLayer" => self.move_layer(params),
            "scenes/applyGroupKeyToRow" => self.apply_group_key_to_row(params),
            "scenes/setCellEnabled" => self.set_cell_enabled(params),
            "scenes/updatePerformance" => self.update_performance_action(params),
            "scenes/setTimingUnit" => self.set_timing_unit(params),
            "scenes/setPerformanceEnabled" => self.set_performance_enabled(params),
            "scenes/applyScene" => self.apply_scene_action(params),
            "scenes/captureLiveStateToScene" => self.capture_live_state_to_scene(params),
            "scenes/saveCurrentAsScene" => self.save_current_as_scene(params),
            "scenes/addEmptyScene" => self.add_empty_scene(params),
            "scenes/moveScene" => self.move_scene(params),
            "scenes/setSceneEnabled" => self.set_scene_enabled(params),
            "scenes/setSceneStandalone" => self.set_scene_standalone(params),
            "scenes/updateSceneName" => self.update_scene_name(params),
            "scenes/updateSceneTiming" => self.update_scene_timing(params),
            "scenes/resetSceneTiming" => self.reset_scene_timing(params),
            "scenes/clearSceneCell" => self.clear_scene_cell(params),
            "scenes/captureSceneRowToScene" => self.capture_scene_row_to_scene(params),
            "scenes/setSceneCellGroup" => self.set_scene_cell_group(params),
            "scenes/createSceneCellGroup" => self.create_scene_cell_group(params),
            "scenes/addModuleToCell" => self.add_module_to_cell(params),
            "scenes/copySceneCellToScene" => self.copy_scene_cell_to_scene(params),
            // ————————————————— Performance runtime (WS-8 / M5c) ————————
            "scenes/startPerformance" => self.start_performance(),
            "scenes/stopPerformance" => self.stop_performance(),
            "scenes/tick" => {
                let delta = params.get("delta").and_then(Value::as_f64).unwrap_or(0.0);
                let phrase_flipped = params
                    .get("phraseFlipped")
                    .and_then(Value::as_bool)
                    .unwrap_or(false);
                self.tick_scenes_with_phrase(delta, phrase_flipped)
            }
            "scenes/applySceneRow" => {
                let Some(scene_id) = params.get("sceneId").and_then(Value::as_str) else {
                    return Ok(Value::Null);
                };
                // A standalone Scene is always applied whole-scene, from every
                // source: route a row-cell apply through `applyScene` so the
                // whole layer stack crossfades and the Auto hold is preserved.
                if self.scene_is_standalone(scene_id) {
                    let mut apply_params = Map::new();
                    apply_params.insert("sceneId".to_string(), json!(scene_id));
                    return self.apply_scene_action(&apply_params);
                }
                let Some(row) = params
                    .get("rowIndex")
                    .or_else(|| params.get("row"))
                    .and_then(Value::as_u64)
                else {
                    return Ok(Value::Null);
                };
                let outcome = self.apply_scene_row_transition(scene_id, row as usize)?;
                Ok(outcome
                    .map(|outcome| {
                        json!({
                            "sceneId": scene_id,
                            "rowIndex": row,
                            "groupId": outcome.group_ids.first(),
                            "groupIds": outcome.group_ids,
                            "ghostGroupId": outcome.ghost_group_ids.first(),
                            "ghostGroupIds": outcome.ghost_group_ids,
                        })
                    })
                    .unwrap_or(Value::Null))
            }
            "scenes/nextScene" => {
                let scene_id = self.pick_next_whole_scene();
                match scene_id {
                    Some(scene_id) => {
                        let mut params = Map::new();
                        params.insert("sceneId".to_string(), json!(scene_id));
                        self.apply_scene_action(&params)
                    }
                    None => Ok(Value::Null),
                }
            }
            "scenes/persistScenes" => {
                if let Err(error) = self.persist_scenes() {
                    eprintln!("engine: WARN could not save the Scene list: {error}");
                }
                Ok(Value::Null)
            }
            other => {
                if self.warned.insert(format!("action:{other}")) {
                    eprintln!("engine: WARN dispatch {other} not implemented yet (M2+)");
                }
                Ok(Value::Null)
            }
        }
    }

    // ————————————————— Groups —————————————————

    /// `groups/createGroup` (`groups.js:131-202`).
    pub(crate) fn create_group(
        &mut self,
        params: &Map<String, Value>,
    ) -> Result<Value, StoreError> {
        // `groups.js:143-149`: creating a Group with an id that already exists
        // returns the existing record instead of duplicating it.
        if let Some(id) = params.get("id").and_then(Value::as_str)
            && let Some(existing) = self.state.find_group(id)
        {
            return Ok(json_value(existing));
        }

        let id = params
            .get("id")
            .and_then(Value::as_str)
            .map(str::to_string)
            .unwrap_or_else(crate::ids::uuid_v4);
        let name = params
            .get("name")
            .and_then(Value::as_str)
            .unwrap_or("New Group")
            .to_string();

        // `groups.js:174-197`: every Group control owns an input bound to
        // `groups/UPDATE_GROUP_BY_KEY` and carries its id as `<name>InputId`.
        // A pre-supplied id (preset/Scene reload paths) is trusted verbatim —
        // JS only mints when the argument is `undefined` — and a fresh Group
        // gets all six minted before `ADD_GROUP`, so the Inspector's control
        // rows (Alpha/Blend/...) exist immediately.
        let mut alpha_input_id = optional_string(params, "alphaInputId");
        let mut enabled_input_id = optional_string(params, "enabledInputId");
        let mut clearing_input_id = optional_string(params, "clearingInputId");
        let mut inherit_input_id = optional_string(params, "inheritInputId");
        let mut composite_operation_input_id = optional_string(params, "compositeOperationInputId");
        let mut pipeline_input_id = optional_string(params, "pipelineInputId");
        for (control, key) in crate::scene_ops::GROUP_CONTROL_INPUTS {
            if params.contains_key(*key) {
                continue;
            }
            let input_id = crate::ids::uuid_v4();
            let input = Input {
                id: input_id.clone(),
                type_: "commit".to_string(),
                data: json!({ "groupId": id, "key": control }),
                get_location: None,
                location: Some("groups/UPDATE_GROUP_BY_KEY".to_string()),
            };
            self.insert_module_input(input);
            match *key {
                "alphaInputId" => alpha_input_id = Some(input_id),
                "enabledInputId" => enabled_input_id = Some(input_id),
                "clearingInputId" => clearing_input_id = Some(input_id),
                "inheritInputId" => inherit_input_id = Some(input_id),
                "compositeOperationInputId" => composite_operation_input_id = Some(input_id),
                "pipelineInputId" => pipeline_input_id = Some(input_id),
                _ => {}
            }
        }

        let group = Group {
            id: id.clone(),
            name,
            hidden: bool_field(params, "hidden").unwrap_or(false),
            modules: string_array_field(params, "modules").unwrap_or_default(),
            // JS writes `Number(args.enabled) ?? GROUP_DISABLED`; the `??`
            // never fires for the `NaN` produced by `Number(undefined)`, but
            // the intent is the disabled constant and that is what the engine
            // persists (documented deviation, see the module docs).
            enabled: int_field(params, "enabled").unwrap_or(GROUP_DISABLED),
            alpha: number_field(params, "alpha").unwrap_or(1.0),
            inherit: bool_field(params, "inherit").unwrap_or(true),
            inherit_from: InheritFrom::from_wire(params.get("inheritFrom")),
            pipeline: bool_field(params, "pipeline").unwrap_or(false),
            clearing: bool_field(params, "clearing").unwrap_or(false),
            composite_operation: params
                .get("compositeOperation")
                .and_then(Value::as_str)
                .unwrap_or("normal")
                .to_string(),
            scene_id: optional_string(params, "sceneId"),
            scene_row: optional_usize(params, "sceneRow"),
            transition_ghost: optional_bool(params, "transitionGhost"),
            draw_to_canvas_id: optional_string(params, "drawToCanvasId"),
            alpha_input_id,
            enabled_input_id,
            clearing_input_id,
            inherit_input_id,
            composite_operation_input_id,
            pipeline_input_id,
            extra: unknown_keys(params, CREATE_GROUP_KEYS),
        };

        self.state.groups.push(group);
        // Stamp hand-built groups into the canonical visual stack so a
        // freshly created Group lands deterministically at the end of its
        // effective Layer instead of relying on Vec-position fallback.
        self.state.canonicalize_group_order();
        let stored = self
            .state
            .find_group(&id)
            .expect("just-created group is stored");
        let value = json_value(stored);
        self.deltas
            .push("groups/ADD_GROUP", json!({ "group": value.clone() }));
        Ok(value)
    }

    /// `groups/UPDATE_GROUP_BY_KEY` (`groups.js:559-566`).
    fn update_group_by_key(&mut self, params: &Map<String, Value>) -> Result<Value, StoreError> {
        let action = "groups/UPDATE_GROUP_BY_KEY";
        let group_id = required_str(params, action, "groupId")?.to_string();
        let key = required_str(params, action, "key")?.to_string();
        // The JS action passes `data`; the task-level dispatch shape uses
        // `value`. Accept both so either caller works.
        let value = params
            .get("value")
            .or_else(|| params.get("data"))
            .cloned()
            .unwrap_or(Value::Null);

        let Some(group) = self.state.find_group_mut(&group_id) else {
            self.warn_once(
                format!("missing-group:{group_id}"),
                &format!("engine: WARN {action}: no such group {group_id}"),
            );
            return Ok(Value::Null);
        };

        match key.as_str() {
            "name" => group.name = string_value(&value, &group.name),
            "hidden" => group.hidden = bool_value(&value, group.hidden),
            "enabled" => group.enabled = int_value(&value, group.enabled),
            "alpha" => group.alpha = number_value(&value, group.alpha),
            "inherit" => group.inherit = bool_value(&value, group.inherit),
            "inheritFrom" => group.inherit_from = InheritFrom::from_wire(Some(&value)),
            "pipeline" => group.pipeline = bool_value(&value, group.pipeline),
            "clearing" => group.clearing = bool_value(&value, group.clearing),
            "compositeOperation" => {
                group.composite_operation = string_value(&value, &group.composite_operation)
            }
            "modules" => group.modules = string_array_value(&value).unwrap_or_default(),
            "sceneId" => group.scene_id = value.as_str().map(str::to_string),
            "sceneRow" => group.scene_row = value.as_u64().map(|row| row as usize),
            "transitionGhost" => group.transition_ghost = value.as_bool(),
            "drawToCanvasId" => group.draw_to_canvas_id = value.as_str().map(str::to_string),
            "alphaInputId" => group.alpha_input_id = value.as_str().map(str::to_string),
            "enabledInputId" => group.enabled_input_id = value.as_str().map(str::to_string),
            "clearingInputId" => group.clearing_input_id = value.as_str().map(str::to_string),
            "inheritInputId" => group.inherit_input_id = value.as_str().map(str::to_string),
            "compositeOperationInputId" => {
                group.composite_operation_input_id = value.as_str().map(str::to_string)
            }
            "pipelineInputId" => group.pipeline_input_id = value.as_str().map(str::to_string),
            // JS writes any key (`writeTo.groups[index][key] = data`); for the
            // typed model anything not modelled above is preserved verbatim in
            // `extra` so a round trip loses nothing.
            other => {
                group.extra.insert(other.to_string(), value.clone());
            }
        }

        self.deltas.push(
            action,
            json!({ "groupId": group_id, "key": key, "data": value }),
        );
        Ok(Value::Null)
    }

    /// `groups/ADD_MODULE_TO_GROUP` (`groups.js:511-526`).
    fn add_module_to_group(&mut self, params: &Map<String, Value>) -> Result<Value, StoreError> {
        let action = "groups/ADD_MODULE_TO_GROUP";
        let group_id = required_str(params, action, "groupId")?.to_string();
        let module_id = required_str(params, action, "moduleId")?.to_string();
        let position = params
            .get("position")
            .and_then(Value::as_u64)
            .map(|pos| pos as usize);

        let Some(group) = self.state.find_group_mut(&group_id) else {
            self.warn_once(
                format!("missing-group:{group_id}"),
                &format!("engine: WARN {action}: no such group {group_id}"),
            );
            return Ok(Value::Null);
        };

        let index = position
            .unwrap_or(group.modules.len())
            .min(group.modules.len());
        group.modules.insert(index, module_id.clone());

        self.deltas.push(
            action,
            json!({ "moduleId": module_id, "groupId": group_id, "position": index }),
        );
        Ok(Value::Null)
    }

    /// `groups/disableGalleryItemModules` (`groups.js:338-360`).
    ///
    /// Turns off every enabled Module in the Gallery group; the Gallery clears
    /// its focus when a Scene is applied or the user leaves the Gallery.
    fn disable_gallery_item_modules(
        &mut self,
        _params: &Map<String, Value>,
    ) -> Result<Value, StoreError> {
        self.set_gallery_item_focus(None)
    }

    /// `groups/focusGalleryItem` (`groups.js:297-336`).
    ///
    /// Keeps the focused Gallery Module enabled and turns the rest off. The
    /// JS action also resizes its auxiliary canvas; in the engine the Gallery
    /// preview target is sized by the preview request, so only the focus
    /// part applies.
    fn focus_gallery_item(&mut self, params: &Map<String, Value>) -> Result<Value, StoreError> {
        let focused = params.get("moduleId").and_then(Value::as_str);
        self.set_gallery_item_focus(focused)
    }

    /// Disable every enabled Gallery Module except `keep` (all of them when
    /// `keep` is `None`), matching `getOtherEnabledGalleryModuleIds`.
    fn set_gallery_item_focus(&mut self, keep: Option<&str>) -> Result<Value, StoreError> {
        let Some(gallery) = self
            .state
            .groups
            .iter()
            .find(|group| group.name == modv_engine::engine_state::GALLERY_GROUP_NAME)
        else {
            return Ok(Value::Null);
        };
        let module_ids = gallery.modules.clone();

        for module_id in module_ids {
            if keep == Some(module_id.as_str()) {
                continue;
            }
            let enabled = self
                .state
                .modules
                .get(&module_id)
                .and_then(|module| module.meta.get("enabled"))
                .is_some_and(|value| match value {
                    Value::Bool(flag) => *flag,
                    Value::Number(number) => number.as_f64().is_some_and(|number| number != 0.0),
                    _ => false,
                });
            if !enabled {
                continue;
            }
            let params = json!({
                "id": module_id,
                "metaKey": "enabled",
                "data": false,
            });
            self.update_meta(params.as_object().expect("meta params are an object"))?;
        }

        Ok(Value::Null)
    }

    /// `groups/orderByIds` (`groups.js:248-254`): reorder the live Groups.
    fn order_groups_by_ids(&mut self, params: &Map<String, Value>) -> Result<Value, StoreError> {
        let Some(ids) = params.get("ids").and_then(Value::as_array) else {
            return Ok(Value::Null);
        };
        let mut reordered = Vec::with_capacity(ids.len());
        for id in ids {
            let Some(id) = id.as_str() else {
                continue;
            };
            if let Some(group) = self.state.groups.iter().find(|group| group.id == id) {
                reordered.push(group.clone());
            }
        }

        self.state.groups = reordered;
        // The ids list is the new visual order; stamp/reorder to it so the
        // Vec, Layers, and Previous inheritance cannot desync again.
        self.state.canonicalize_group_order();
        let value = Value::Array(self.state.groups.iter().map(json_value).collect());
        self.deltas
            .push("groups/REPLACE_GROUPS", json!({ "groups": value }));
        Ok(Value::Null)
    }

    /// `groups/duplicateModule` (`groups.js:403-458`).
    ///
    /// Duplicates an active Module in place (immediately after the source),
    /// copies its live prop values, then re-creates the input links and
    /// expression assignments on the new inputs.
    fn duplicate_module(&mut self, params: &Map<String, Value>) -> Result<Value, StoreError> {
        let action = "groups/duplicateModule";
        let group_id = required_str(params, action, "groupId")?.to_string();
        let module_id = required_str(params, action, "moduleId")?.to_string();

        let Some((position, module_name, existing, pairs)) = (|| {
            let group = self
                .state
                .groups
                .iter()
                .find(|group| group.id == group_id)?;
            let position = group.modules.iter().position(|id| id == &module_id)?;
            let existing = self.state.modules.get(&module_id)?;
            let existing_value = json_value(existing);

            let mut pairs: Vec<(String, String)> = Vec::new();
            for key in [
                "alphaInputId",
                "enabledInputId",
                "compositeOperationInputId",
            ] {
                if let Some(input_id) = existing.meta.get(key).and_then(Value::as_str) {
                    pairs.push((key.to_string(), input_id.to_string()));
                }
            }
            if let Some(props) = existing_value.get("$props").and_then(Value::as_object) {
                for (prop, descriptor) in props {
                    if let Some(input_id) = descriptor.get("id").and_then(Value::as_str) {
                        pairs.push((format!("prop:{prop}"), input_id.to_string()));
                        let type_name = descriptor
                            .get("type")
                            .and_then(Value::as_str)
                            .unwrap_or_default();
                        for key in modv_engine::inputs::data_type_input_keys(type_name) {
                            pairs.push((
                                format!("component:{prop}:{key}"),
                                format!("{input_id}-{key}"),
                            ));
                        }
                    }
                }
            }

            Some((
                position,
                existing.module_name.clone(),
                existing_value,
                pairs,
            ))
        })() else {
            return Ok(Value::Null);
        };

        let mut make = Map::new();
        make.insert("moduleName".to_string(), json!(module_name));
        make.insert("existingModule".to_string(), existing);
        make.insert("generateNewIds".to_string(), json!(true));
        let duplicate = self.make_active_module(&make)?;
        let duplicate_id = duplicate
            .get("$id")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_string();
        if duplicate_id.is_empty() {
            return Ok(Value::Null);
        }

        if let Some(group) = self.state.find_group_mut(&group_id) {
            let at = (position + 1).min(group.modules.len());
            group.modules.insert(at, duplicate_id.clone());
        }
        self.deltas.push(
            "groups/ADD_MODULE_TO_GROUP",
            json!({ "moduleId": duplicate_id, "groupId": group_id }),
        );

        for (key, old_input) in pairs {
            let new_input = if let Some(component) = key.strip_prefix("component:") {
                let Some((prop, component)) = component.split_once(':') else {
                    continue;
                };
                duplicate
                    .get("$props")
                    .and_then(|props| props.get(prop))
                    .and_then(|descriptor| descriptor.get("id"))
                    .and_then(Value::as_str)
                    .map(|parent| format!("{parent}-{component}"))
            } else if let Some(prop) = key.strip_prefix("prop:") {
                duplicate
                    .get("$props")
                    .and_then(|props| props.get(prop))
                    .and_then(|descriptor| descriptor.get("id"))
                    .and_then(Value::as_str)
                    .map(str::to_string)
            } else {
                duplicate
                    .get("meta")
                    .and_then(|meta| meta.get(&key))
                    .and_then(Value::as_str)
                    .map(str::to_string)
            };
            let Some(new_input) = new_input else {
                continue;
            };

            let owned_descriptor = self
                .state
                .input_links
                .get(&old_input)
                .filter(|link| source_uses_tween_descriptor(link.source.as_deref()))
                .and_then(|_| {
                    tween_state_entries(&self.state.tweens)
                        .into_iter()
                        .find(|(id, descriptor)| {
                            id.as_deref() == Some(old_input.as_str())
                                || descriptor.get("id").and_then(Value::as_str)
                                    == Some(old_input.as_str())
                        })
                        .map(|(_, descriptor)| descriptor)
                });
            if let Some(link) = self.state.input_links.get(&old_input) {
                let mut value = serde_json::to_value(link).unwrap_or(Value::Null);
                if let Value::Object(map) = &mut value {
                    map.insert("inputId".to_string(), json!(new_input));
                    if link.source.as_deref() == Some("tween") {
                        map.insert(
                            "location".to_string(),
                            json!(format!("tweens.tweens['{new_input}'].value[0]")),
                        );
                    }
                }
                if let Some(map) = value.as_object() {
                    self.create_input_link(map)?;
                }
            }
            if let Some(mut descriptor) = owned_descriptor
                && let Some(map) = descriptor.as_object_mut()
            {
                map.insert("id".to_string(), json!(new_input));
                self.create_tween(map)?;
            }

            let expression = self
                .state
                .expressions
                .values()
                .find(|assignment| assignment.input_id == old_input)
                .cloned();
            if let Some(assignment) = expression {
                let mut value = serde_json::to_value(&assignment).unwrap_or(Value::Null);
                if let Value::Object(map) = &mut value {
                    map.remove("id");
                    map.insert("inputId".to_string(), json!(new_input));
                    map.insert("expression".to_string(), json!(assignment.expression));
                }
                if let Some(map) = value.as_object() {
                    self.create_expression(map)?;
                }
            }
        }

        Ok(duplicate)
    }

    // ————————————————— MIDI / OSC transport (WS-11) —————————————————

    /// Ensure `state.midi` is a `{ devices: { ... } }` object and return the
    /// device map. The engine keeps the raw JSON shape so the mirror and
    /// Input Links see exactly what the JS store stores.
    fn midi_devices_mut(&mut self) -> &mut Map<String, Value> {
        if !self.state.midi.is_object() {
            self.state.midi = json!({ "devices": {} });
        }
        let root = self
            .state
            .midi
            .as_object_mut()
            .expect("midi state is an object");
        if !root.get("devices").is_some_and(Value::is_object) {
            root.insert("devices".to_string(), json!({}));
        }
        root.get_mut("devices")
            .and_then(Value::as_object_mut)
            .expect("devices is an object")
    }

    /// One device record with the store defaults (`midi.js:31-42`).
    fn midi_device_record(id: &str, name: &str, manufacturer: &str) -> Value {
        json!({
            "id": id,
            "name": name,
            "manufacturer": manufacturer,
            "channelData": {},
            "listenForInput": true,
            "listenForClock": false,
            "ccLatch": false,
            "noteOnLatch": false,
        })
    }

    /// `midi/ADD_DEVICE` (`midi.js:31-42`).
    fn midi_add_device(&mut self, params: &Map<String, Value>) -> Result<Value, StoreError> {
        let action = "midi/ADD_DEVICE";
        let id = required_str(params, action, "id")?.to_string();
        let name = params
            .get("name")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_string();
        let manufacturer = params
            .get("manufacturer")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_string();
        let key = device_key(&id, &name, &manufacturer);

        self.midi_devices_mut()
            .insert(key, Self::midi_device_record(&id, &name, &manufacturer));
        self.deltas.push(
            action,
            json!({ "id": id, "name": name, "manufacturer": manufacturer }),
        );
        Ok(Value::Null)
    }

    /// `midi/UPDATE_DEVICE` (`midi.js:44-46`).
    fn midi_update_device(&mut self, params: &Map<String, Value>) -> Result<Value, StoreError> {
        let action = "midi/UPDATE_DEVICE";
        let id = required_str(params, action, "id")?.to_string();
        let key = required_str(params, action, "key")?.to_string();
        let value = params.get("value").cloned().unwrap_or(Value::Null);

        let devices = self.midi_devices_mut();
        let device = devices
            .entry(id.clone())
            .or_insert_with(|| Self::midi_device_record(&id, "", ""));
        if let Some(object) = device.as_object_mut() {
            object.insert(key.clone(), value.clone());
        }

        self.deltas
            .push(action, json!({ "id": id, "key": key, "value": value }));
        Ok(Value::Null)
    }

    /// `midi/SET_STATE` (`midi.js:60-69`) and its `midi/loadPresetData` alias.
    ///
    /// The JS mutation loops over `Object.keys(newState)` and assigns every
    /// top-level key, so a payload without `learning` keeps the live value and
    /// an unknown key survives. The engine keeps `state.midi` as raw JSON and
    /// emits the same mutation so the mirror/UI sees the restored devices.
    pub(crate) fn midi_set_state(&mut self, payload: &Value) -> Result<Value, StoreError> {
        let action = "midi/SET_STATE";
        let Some(state) = payload.as_object() else {
            return Err(invalid(action, "expected a MIDI state object"));
        };

        if !self.state.midi.is_object() {
            self.state.midi = json!({ "devices": {} });
        }
        let root = self
            .state
            .midi
            .as_object_mut()
            .expect("midi state is an object");
        for (key, value) in state {
            root.insert(key.clone(), value.clone());
        }

        self.deltas.push(action, payload.clone());
        Ok(Value::Null)
    }

    /// `midi/WRITE_DATA` (`midi.js:48-54`). This is the mutation Input Links
    /// subscribe to; the mirror replays the same payload.
    fn midi_write_data(&mut self, params: &Map<String, Value>) -> Result<Value, StoreError> {
        let action = "midi/WRITE_DATA";
        let id = required_str(params, action, "id")?.to_string();
        let channel = params.get("channel").and_then(Value::as_i64).unwrap_or(0);
        let type_ = params.get("type").and_then(Value::as_i64).unwrap_or(0);
        let data = params.get("data").cloned().unwrap_or(Value::Null);

        let devices = self.midi_devices_mut();
        let device = devices
            .entry(id.clone())
            .or_insert_with(|| Self::midi_device_record(&id, "", ""));
        let Some(object) = device.as_object_mut() else {
            return Ok(Value::Null);
        };
        if !object.get("channelData").is_some_and(Value::is_object) {
            object.insert("channelData".to_string(), json!({}));
        }
        let Some(channel_data) = object.get_mut("channelData").and_then(Value::as_object_mut)
        else {
            return Ok(Value::Null);
        };
        let channel_key = channel.to_string();
        let channel_entry = channel_data.entry(channel_key).or_insert_with(|| json!({}));
        if let Some(types) = channel_entry.as_object_mut() {
            types.insert(type_.to_string(), data.clone());
        }

        self.deltas.push(
            action,
            json!({ "id": id, "channel": channel, "type": type_, "data": data }),
        );
        Ok(Value::Null)
    }

    /// `osc/createServer` (`osc.js:26-48`): bind a real UDP listener.
    ///
    /// A missing `host` uses [`modv_media::osc::DEFAULT_OSC_HOST`] (loopback),
    /// so the unauthenticated listener is not exposed to the network unless the
    /// caller explicitly asks for a wider bind.
    fn osc_create_server(&mut self, params: &Map<String, Value>) -> Result<Value, StoreError> {
        let action = "osc/createServer";
        let host = params
            .get("host")
            .and_then(Value::as_str)
            .unwrap_or(modv_media::osc::DEFAULT_OSC_HOST)
            .to_string();
        let port = params
            .get("port")
            .and_then(Value::as_u64)
            .unwrap_or(u64::from(modv_media::osc::DEFAULT_OSC_PORT))
            .min(u64::from(u16::MAX)) as u16;

        if self.osc_tx.is_none() {
            let (tx, rx) = std::sync::mpsc::sync_channel(OSC_QUEUE_CAPACITY);
            self.osc_tx = Some(tx);
            self.osc_rx = Some(rx);
        }
        let tx = self.osc_tx.clone().expect("osc channel exists");
        let id = crate::ids::uuid_v4();
        let thread_id = id.clone();

        let server = OscServer::start_messages(&host, port, move |address, values| {
            try_enqueue_osc(&tx, &thread_id, address, values);
        })
        .map_err(|error| invalid(action, error.to_string()))?;
        let local = server.local_addr();
        let name = params
            .get("name")
            .and_then(Value::as_str)
            .map(str::to_string)
            .unwrap_or_else(|| format!("{host}:{port}"));

        self.osc_servers.insert(id.clone(), server);
        let payload = json!({
            "id": id,
            "name": name,
            "host": local.ip().to_string(),
            "port": local.port(),
        });
        self.deltas.push("osc/ADD_SERVER", payload.clone());
        Ok(payload)
    }

    /// `osc/removeServer` (`osc.js:50-58`).
    fn osc_remove_server(&mut self, params: &Map<String, Value>) -> Result<Value, StoreError> {
        let Some(id) = params.get("id").and_then(Value::as_str) else {
            return Ok(Value::Null);
        };
        if self.osc_servers.remove(id).is_some() {
            self.deltas.push("osc/DELETE_SERVER", json!({ "id": id }));
        }
        Ok(Value::Null)
    }

    // ————————————————— NDI (WS-11) —————————————————

    /// Applies the `ndi/SET_*` settings mutations.
    ///
    /// Returns `None` for every other action so [`Store::dispatch`] continues
    /// to the object-payload match. The values are committed directly by the
    /// JS store (`ndi.js:215-238`), so they arrive as raw JSON scalars; the
    /// emitted delta carries exactly what the JS mutation would have written.
    fn dispatch_ndi_settings(
        &mut self,
        action: &str,
        payload: &Value,
    ) -> Option<Result<Value, StoreError>> {
        match action {
            "ndi/SET_OUTPUT_ENABLED" => {
                let enabled = payload.as_bool().unwrap_or(false);
                self.ndi.set_output_enabled(enabled);
                self.deltas.push("ndi/SET_OUTPUT_ENABLED", json!(enabled));
            }
            "ndi/SET_OUTPUT_NAME" => {
                let name = payload.as_str().unwrap_or_default().trim();
                let name = if name.is_empty() {
                    crate::ndi_runtime::DEFAULT_OUTPUT_NAME
                } else {
                    name
                };
                self.ndi.set_output_name(name);
                self.deltas.push("ndi/SET_OUTPUT_NAME", json!(name));
            }
            "ndi/SET_OUTPUT_SIZE" => {
                let Some(params) = payload.as_object() else {
                    return Some(Ok(Value::Null));
                };
                let width = params
                    .get("width")
                    .and_then(Value::as_u64)
                    .and_then(|width| u32::try_from(width).ok());
                let height = params
                    .get("height")
                    .and_then(Value::as_u64)
                    .and_then(|height| u32::try_from(height).ok());
                self.ndi.set_output_size(width, height);

                // The JS mutation accepts a partial update (`?? state.x`), so
                // mirror exactly the keys the caller supplied.
                let mut delta = Map::new();
                if let Some(width) = width {
                    delta.insert("width".to_string(), json!(width));
                }
                if let Some(height) = height {
                    delta.insert("height".to_string(), json!(height));
                }
                self.deltas
                    .push("ndi/SET_OUTPUT_SIZE", Value::Object(delta));
            }
            "ndi/SET_FOLLOW_MODV_OUTPUT_SIZE" => {
                let follow = payload.as_bool().unwrap_or(false);
                self.ndi.set_follow_output_size(follow);
                self.deltas
                    .push("ndi/SET_FOLLOW_MODV_OUTPUT_SIZE", json!(follow));
            }
            "ndi/SET_FOLLOW_MODV_FPS" => {
                let follow = payload.as_bool().unwrap_or(false);
                self.ndi.set_follow_fps(follow);
                self.deltas.push("ndi/SET_FOLLOW_MODV_FPS", json!(follow));
            }
            "ndi/SET_OUTPUT_TARGET_FPS" => {
                let Some(fps) = payload.as_f64().filter(|fps| fps.is_finite() && *fps > 0.0) else {
                    return Some(Ok(Value::Null));
                };
                self.ndi.set_target_fps(fps);
                self.deltas.push("ndi/SET_OUTPUT_TARGET_FPS", json!(fps));
            }
            _ => return None,
        }

        Some(Ok(Value::Null))
    }

    /// `ndi/discoverSources` (`store/modules/ndi.js:90-110`).
    ///
    /// The finder runs on a helper thread, so this action returns immediately;
    /// [`Store::poll_ndi`] emits `ndi/SET_SOURCES` + `ndi/SET_DISCOVERING`
    /// when the run finishes. When libndi is missing the source list is
    /// cleared and the UI is told NDI is unavailable (no thread, no stall).
    fn ndi_discover_sources(&mut self) -> Result<Value, StoreError> {
        if !self.ndi.available() {
            self.deltas.push("ndi/SET_SOURCES", json!([]));
            self.deltas.push("ndi/SET_DISCOVERING", json!(false));
            return Ok(json!({ "available": false, "sources": [] }));
        }

        let started = self.ndi.start_discovery();
        if started {
            self.deltas.push("ndi/SET_DISCOVERING", json!(true));
        }

        // The reply carries the last completed list; a new run fills it in via
        // `ndi/SET_SOURCES` once the finder returns.
        let sources: Vec<Value> = self.ndi.sources().iter().map(|s| s.to_json()).collect();
        Ok(json!({
            "available": true,
            "discovering": started,
            "sources": sources,
        }))
    }

    /// `ndi/setDiscoveryOptions` (`store/modules/ndi.js:112-114`).
    fn ndi_set_discovery_options(
        &mut self,
        params: &Map<String, Value>,
    ) -> Result<Value, StoreError> {
        if let Some(show_local) = params.get("showLocalSources").and_then(Value::as_bool) {
            self.ndi.set_show_local_sources(show_local);
        }
        let options = json!({ "showLocalSources": self.ndi.show_local_sources() });
        self.deltas
            .push("ndi/SET_DISCOVERY_OPTIONS", options.clone());
        Ok(options)
    }

    /// `ndi/createReceiver` (`store/modules/ndi.js:116-142`).
    ///
    /// The legacy action also allocates an auxiliary canvas for the receiver;
    /// engine mode has no canvases, so the receiver's frame is exposed as the
    /// `ndi:<receiverId>` texture source instead. The mirror still receives an
    /// `outputs/ADD_AUXILLARY` record (group `NDI`) so the texture picker can
    /// offer it, and `ndi/ADD_RECIEVER` carries the engine's status fields.
    fn ndi_create_receiver(&mut self, params: &Map<String, Value>) -> Result<Value, StoreError> {
        let action = "ndi/createReceiver";
        let source = params.get("source").and_then(Value::as_object);
        let Some(name) = source
            .and_then(|source| source.get("name"))
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|name| !name.is_empty())
        else {
            return Err(invalid(action, "missing string \"source.name\""));
        };
        let url_address = source
            .and_then(|source| source.get("urlAddress"))
            .and_then(Value::as_str)
            .unwrap_or("");

        let id = crate::ids::uuid_v4();
        let info = self.ndi.create_receiver(&id, name, url_address);
        let payload = info.to_mirror_json();

        self.deltas.push(
            "outputs/ADD_AUXILLARY",
            json!({
                "id": info.texture_id(),
                "name": info.source_name,
                "group": "NDI",
                "reactToResize": false,
            }),
        );
        self.deltas.push("ndi/ADD_RECIEVER", payload.clone());

        Ok(payload)
    }

    /// `ndi/enableReceiver` (`store/modules/ndi.js:144-156`).
    fn ndi_enable_receiver(&mut self, params: &Map<String, Value>) -> Result<Value, StoreError> {
        let action = "ndi/enableReceiver";
        let receiver_id = required_str(params, action, "receiverId")?.to_string();

        let Some(info) = self.ndi.enable_receiver(&receiver_id) else {
            self.warn_once(
                format!("ndi:missing:{receiver_id}"),
                &format!("engine: WARN {action}: no receiver with id {receiver_id}"),
            );
            return Ok(Value::Null);
        };
        let payload = info.to_mirror_json();
        self.deltas.push("ndi/UPDATE_RECIEVER", payload.clone());
        Ok(payload)
    }

    /// `ndi/disableReceiver` (`store/modules/ndi.js:158-168`).
    fn ndi_disable_receiver(&mut self, params: &Map<String, Value>) -> Result<Value, StoreError> {
        let action = "ndi/disableReceiver";
        let receiver_id = required_str(params, action, "receiverId")?.to_string();

        let Some(info) = self.ndi.disable_receiver(&receiver_id) else {
            self.warn_once(
                format!("ndi:missing:{receiver_id}"),
                &format!("engine: WARN {action}: no receiver with id {receiver_id}"),
            );
            return Ok(Value::Null);
        };
        let payload = info.to_mirror_json();
        self.deltas.push("ndi/UPDATE_RECIEVER", payload.clone());
        Ok(payload)
    }

    /// `ndi/removeReceiver` (`store/modules/ndi.js:170-187`).
    ///
    /// Mirrors the legacy sequence: disable (`UPDATE_RECIEVER`), drop the
    /// auxiliary output, then `DELETE_RECIEVER`.
    fn ndi_remove_receiver(&mut self, params: &Map<String, Value>) -> Result<Value, StoreError> {
        let action = "ndi/removeReceiver";
        let receiver_id = required_str(params, action, "receiverId")?.to_string();

        let Some(info) = self.ndi.remove_receiver(&receiver_id) else {
            self.warn_once(
                format!("ndi:missing:{receiver_id}"),
                &format!("engine: WARN {action}: no receiver with id {receiver_id}"),
            );
            return Ok(Value::Null);
        };
        let payload = info.to_mirror_json();

        self.deltas.push("ndi/UPDATE_RECIEVER", payload.clone());
        self.deltas
            .push("outputs/REMOVE_AUXILLARY", json!(info.texture_id()));
        self.deltas.push("ndi/DELETE_RECIEVER", payload.clone());

        Ok(payload)
    }

    /// `ndi/getState`: availability, sender status, config and receivers.
    ///
    /// Engine-only introspection for the NDI panel (the legacy path reads the
    /// mirror's `ndi` state directly). It is a read, so it emits no delta.
    fn ndi_state_json(&self) -> Value {
        let config = self.ndi.config();
        let sender = self.ndi.sender_status();

        json!({
            "available": self.ndi.available(),
            "libraryPath": self.ndi.library_path(),
            "config": {
                "outputEnabled": config.output_enabled,
                "outputName": config.output_name,
                "outputWidth": config.output_width,
                "outputHeight": config.output_height,
                "followModVOutputSize": config.follow_modv_output_size,
                "followModVFps": config.follow_modv_fps,
                "outputTargetFps": config.output_target_fps,
            },
            "sender": {
                "running": sender.running,
                "unavailable": sender.unavailable,
                "error": sender.error,
                "framesSent": sender.frames_sent,
            },
            "discovering": self.ndi.discovering(),
            "sources": self
                .ndi
                .sources()
                .iter()
                .map(modv_media::ndi::NdiSourceInfo::to_json)
                .collect::<Vec<_>>(),
            "receivers": self
                .ndi
                .receivers()
                .iter()
                .map(crate::ndi_runtime::ReceiverInfo::to_mirror_json)
                .collect::<Vec<_>>(),
        })
    }

    /// Drain up to [`MAX_OSC_MESSAGES_PER_FRAME`] queued OSC datagrams into
    /// `state.osc.data` and the mirror; the remainder stays queued for the next
    /// frame so a flood cannot stall a frame.
    ///
    /// The window loop calls this once per frame before Input Links, so a
    /// value that arrived since the last frame is visible to the renderer.
    pub fn drain_osc(&mut self) {
        let mut messages = Vec::new();
        if let Some(receiver) = &self.osc_rx {
            while messages.len() < MAX_OSC_MESSAGES_PER_FRAME {
                match receiver.try_recv() {
                    Ok(message) => messages.push(message),
                    Err(_) => break,
                }
            }
        }
        for (server_id, address, values) in messages {
            self.apply_osc_datagram(&server_id, &address, &values);
        }
    }

    fn apply_osc_datagram(&mut self, server_id: &str, address: &str, values: &[OscValue]) {
        // Bound the argument list before touching `state.osc`: a value over
        // the store's budget is refused outright and emits no mirror write.
        let values = fit_osc_arguments(values, DEFAULT_MAX_VALUE_BYTES);
        if values.is_empty() {
            return;
        }

        if !self.state.osc.is_object() {
            self.state.osc = json!({ "data": {} });
        }
        let root = self
            .state
            .osc
            .as_object_mut()
            .expect("osc state is an object");
        if !root.get("data").is_some_and(Value::is_object) {
            root.insert("data".to_string(), json!({}));
        }
        let Some(data) = root.get_mut("data") else {
            return;
        };
        if !apply_osc_message(data, address, values) {
            return;
        }

        let mut msg = Vec::with_capacity(values.len() + 1);
        msg.push(json!(address));
        msg.extend(values.iter().map(OscValue::to_json));
        self.deltas.push(
            "osc/WRITE_DATA",
            json!({ "id": server_id, "msg": Value::Array(msg) }),
        );
    }

    // ————————————————— Output Windows —————————————————

    /// `windows/createWindow` (`windows.js:6-23`).
    ///
    /// The JS action mints the id, commits `ADD_WINDOW` and returns the id; the
    /// engine does the same and queues the native window for the event loop.
    /// An optional `id` lets a replayed `windows/ADD_WINDOW` payload (which
    /// carries one) register the same window instead of a new one.
    pub(crate) fn create_window(
        &mut self,
        params: &Map<String, Value>,
    ) -> Result<Value, StoreError> {
        let action = "windows/createWindow";
        let id = params
            .get("id")
            .and_then(Value::as_str)
            .map(str::to_string)
            .unwrap_or_else(crate::ids::uuid_v4);
        let spec = WindowSpec::from_request(id.clone(), NewWindow::from_params(params));

        self.windows
            .create(spec.clone())
            .map_err(|error| invalid(action, error.to_string()))?;
        self.deltas
            .push("windows/ADD_WINDOW", spec.to_mirror_json());
        Ok(Value::String(id))
    }

    /// `windows/removeWindow` — the mirror's `REMOVE_WINDOW` mutation plus a
    /// native Close. Unknown ids are a no-op (a stale UI list must not fail).
    pub(crate) fn remove_window(
        &mut self,
        params: &Map<String, Value>,
    ) -> Result<Value, StoreError> {
        let id = required_str(params, "windows/removeWindow", "id")?;
        if self.windows.remove(id) {
            self.deltas.push("windows/REMOVE_WINDOW", json!(id));
        }
        Ok(Value::Null)
    }

    /// `groups/REMOVE_MODULE_FROM_GROUP` (`groups.js:528-542`).
    fn remove_module_from_group(
        &mut self,
        params: &Map<String, Value>,
    ) -> Result<Value, StoreError> {
        let action = "groups/REMOVE_MODULE_FROM_GROUP";
        let group_id = required_str(params, action, "groupId")?.to_string();
        let module_id = required_str(params, action, "moduleId")?.to_string();

        let Some(group) = self.state.find_group_mut(&group_id) else {
            self.warn_once(
                format!("missing-group:{group_id}"),
                &format!("engine: WARN {action}: no such group {group_id}"),
            );
            return Ok(Value::Null);
        };
        let Some(index) = group.modules.iter().position(|id| id == &module_id) else {
            return Ok(Value::Null);
        };
        group.modules.remove(index);

        self.deltas.push(
            action,
            json!({ "moduleId": module_id, "groupId": group_id }),
        );
        Ok(Value::Null)
    }

    /// `groups/UPDATE_GROUP` (`groups.js:544-557`).
    ///
    /// The UI commits this mutation for every Group control (alpha, enabled,
    /// name, hidden, inherit, clearing, composite operation, …). The merge is
    /// key-generic exactly like the JS: serialize the Group, overwrite the
    /// supplied keys, deserialize back through the typed schema (unknown keys
    /// land in `extra`).
    fn update_group(&mut self, params: &Map<String, Value>) -> Result<Value, StoreError> {
        let action = "groups/UPDATE_GROUP";
        let group_id = required_str(params, action, "groupId")?.to_string();
        let Some(data) = params.get("data").and_then(Value::as_object) else {
            return Err(invalid(action, "missing \"data\" object"));
        };

        let Some(index) = self
            .state
            .groups
            .iter()
            .position(|group| group.id == group_id)
        else {
            self.warn_once(
                format!("missing-group:{group_id}"),
                &format!("engine: WARN {action}: no such group {group_id}"),
            );
            return Ok(Value::Null);
        };

        // The Group checkboxes emit `1`/`0` (`inputs/Checkbox.vue`); the
        // legacy store accepted that, the typed Group needs real booleans.
        // Coerce the known flag keys (and echo the coerced value so the mirror
        // matches the engine) before the schema round-trip.
        let bool_keys = [
            "clearing",
            "pipeline",
            "inherit",
            "hidden",
            "transitionGhost",
        ];
        let mut coerced: Map<String, Value> = data.clone();
        for key in bool_keys {
            if let Some(item) = coerced.get(key)
                && !item.is_boolean()
            {
                let truthy = modv_engine::engine_state::js_truthy(item);
                coerced.insert(key.to_string(), Value::Bool(truthy));
            }
        }

        let mut value = serde_json::to_value(&self.state.groups[index])
            .map_err(|error| invalid(action, format!("group did not serialise: {error}")))?;
        let Some(object) = value.as_object_mut() else {
            return Err(invalid(action, "group did not serialise to an object"));
        };
        for (key, item) in &coerced {
            object.insert(key.clone(), item.clone());
        }
        let group: Group = serde_json::from_value(value)
            .map_err(|error| invalid(action, format!("group did not decode: {error}")))?;
        self.state.groups[index] = group;

        self.deltas
            .push(action, json!({ "groupId": group_id, "data": coerced }));
        Ok(Value::Null)
    }

    /// `groups/updateGroupName` (`groups.js:272-285`).
    fn update_group_name(&mut self, params: &Map<String, Value>) -> Result<Value, StoreError> {
        let action = "groups/updateGroupName";
        let group_id = required_str(params, action, "groupId")?.to_string();
        let Some(name) = params.get("name").and_then(Value::as_str) else {
            return Err(invalid(action, "missing \"name\" string"));
        };
        let Some(group) = self.state.find_group_mut(&group_id) else {
            self.warn_once(
                format!("missing-group:{group_id}"),
                &format!("engine: WARN {action}: no such group {group_id}"),
            );
            return Ok(Value::Null);
        };
        group.name = name.to_string();

        self.deltas.push(
            "groups/UPDATE_GROUP",
            json!({ "groupId": group_id, "data": { "name": name } }),
        );
        Ok(Value::Null)
    }

    /// `groups/REPLACE_GROUP_MODULES` (`groups.js:502-509`): replace the
    /// Group's module id list (Gallery/Group reordering).
    fn replace_group_modules(&mut self, params: &Map<String, Value>) -> Result<Value, StoreError> {
        let action = "groups/REPLACE_GROUP_MODULES";
        let group_id = required_str(params, action, "groupId")?.to_string();
        let Some(modules) = params.get("modules").and_then(Value::as_array) else {
            return Err(invalid(action, "missing \"modules\" array"));
        };
        let modules: Vec<String> = modules
            .iter()
            .filter_map(Value::as_str)
            .map(str::to_string)
            .collect();

        let Some(group) = self.state.find_group_mut(&group_id) else {
            self.warn_once(
                format!("missing-group:{group_id}"),
                &format!("engine: WARN {action}: no such group {group_id}"),
            );
            return Ok(Value::Null);
        };
        group.modules = modules.clone();

        self.deltas
            .push(action, json!({ "groupId": group_id, "modules": modules }));
        Ok(Value::Null)
    }

    /// `groups/MOVE_MODULE`: move a Module to `toIndex` in another Group (or
    /// within its own), keeping every other Module's order.
    ///
    /// The VmodV Groups pane owns this action; `toIndex` is the final index in
    /// the destination Group *after* the Module is removed from its source, so
    /// the same-group math is unambiguous. Both Groups receive the existing
    /// `groups/REPLACE_GROUP_MODULES` mirror delta (source first, then target)
    /// and a Module already at the destination position emits nothing.
    fn move_module(&mut self, params: &Map<String, Value>) -> Result<Value, StoreError> {
        let action = "groups/MOVE_MODULE";
        let module_id = required_str(params, action, "moduleId")?.to_string();
        let from_group_id = required_str(params, action, "fromGroupId")?.to_string();
        let to_group_id = required_str(params, action, "toGroupId")?.to_string();
        let Some(to_index) = params.get("toIndex").and_then(Value::as_u64) else {
            return Err(invalid(action, "missing \"toIndex\" index"));
        };
        let to_index = to_index as usize;

        for group_id in [&from_group_id, &to_group_id] {
            if self.state.find_group(group_id).is_none() {
                self.warn_once(
                    format!("missing-group:{group_id}"),
                    &format!("engine: WARN {action}: no such group {group_id}"),
                );
                return Ok(Value::Null);
            }
        }

        let source_modules = self
            .state
            .find_group(&from_group_id)
            .map(|group| group.modules.clone())
            .unwrap_or_default();
        if !source_modules.iter().any(|id| id == &module_id) {
            self.warn_once(
                format!("missing-module:{module_id}"),
                &format!("engine: WARN {action}: {module_id} is not in group {from_group_id}"),
            );
            return Ok(Value::Null);
        }

        if from_group_id == to_group_id {
            let mut modules: Vec<String> = source_modules
                .iter()
                .filter(|id| *id != &module_id)
                .cloned()
                .collect();
            let index = to_index.min(modules.len());
            modules.insert(index, module_id.clone());
            if modules == source_modules {
                return Ok(Value::Null);
            }
            if let Some(group) = self.state.find_group_mut(&to_group_id) {
                group.modules = modules.clone();
            }
            self.deltas.push(
                "groups/REPLACE_GROUP_MODULES",
                json!({ "groupId": to_group_id, "modules": modules }),
            );
            return Ok(Value::Null);
        }

        let mut target_modules = self
            .state
            .find_group(&to_group_id)
            .map(|group| group.modules.clone())
            .unwrap_or_default();
        // A mirror-restored Group can hold the id already; moving it must not
        // leave a second copy behind.
        target_modules.retain(|id| id != &module_id);
        let index = to_index.min(target_modules.len());
        target_modules.insert(index, module_id.clone());

        let source_modules: Vec<String> = source_modules
            .iter()
            .filter(|id| *id != &module_id)
            .cloned()
            .collect();
        if let Some(group) = self.state.find_group_mut(&from_group_id) {
            group.modules = source_modules.clone();
        }
        if let Some(group) = self.state.find_group_mut(&to_group_id) {
            group.modules = target_modules.clone();
        }

        self.deltas.push(
            "groups/REPLACE_GROUP_MODULES",
            json!({ "groupId": from_group_id, "modules": source_modules }),
        );
        self.deltas.push(
            "groups/REPLACE_GROUP_MODULES",
            json!({ "groupId": to_group_id, "modules": target_modules }),
        );
        Ok(Value::Null)
    }

    /// `groups/removeGroup` (`groups.js:204-208`) + `cleanUpGroupResources`
    /// (`groups.js:221-247`): clean the Group-owned inputs, drop every Module
    /// it owns, then remove the Group.
    fn remove_group_action(&mut self, params: &Map<String, Value>) -> Result<Value, StoreError> {
        let group_id = required_str(params, "groups/removeGroup", "groupId")?.to_string();
        let Some(group) = self.state.groups.iter().find(|group| group.id == group_id) else {
            return Ok(Value::Null);
        };
        let input_ids = [
            group.alpha_input_id.clone(),
            group.enabled_input_id.clone(),
            group.clearing_input_id.clone(),
            group.inherit_input_id.clone(),
            group.composite_operation_input_id.clone(),
            group.pipeline_input_id.clone(),
        ];
        // `inputs/removeInputLink` also drops a tween/draw descriptor owned by
        // the link (`inputs.js:182-198`). The shared `release_group` teardown
        // below only removes the input records, so keep that cleanup here.
        for input_id in input_ids.into_iter().flatten() {
            if self
                .state
                .input_links
                .get(&input_id)
                .is_some_and(|link| source_uses_tween_descriptor(link.source.as_deref()))
            {
                self.remove_tween(&input_id);
                self.deltas
                    .push("tweens/REMOVE_TWEEN", json!({ "id": input_id }));
            }
        }

        // Share the Scene/performance teardown: it removes the Group, its
        // control inputs, and every Module no surviving Group references (with
        // `REMOVE_ACTIVE_MODULE` deltas), so a removed Group's Module instances
        // cannot leak into `state.modules` or a later preset.
        self.remove_live_group(&group_id);
        Ok(Value::Null)
    }

    /// `groups/REMOVE_GROUP` (`groups.js:465-472`).
    fn remove_group_mutation(&mut self, params: &Map<String, Value>) -> Result<Value, StoreError> {
        let Some(id) = params.get("id").and_then(Value::as_str) else {
            return Ok(Value::Null);
        };
        let Some(index) = self.state.groups.iter().position(|group| group.id == id) else {
            return Ok(Value::Null);
        };
        self.state.groups.remove(index);

        self.deltas.push("groups/REMOVE_GROUP", json!({ "id": id }));
        Ok(Value::Null)
    }

    /// `groups/REPLACE_GROUPS` (`groups.js:474-500`).
    fn replace_groups(&mut self, params: &Map<String, Value>) -> Result<Value, StoreError> {
        let action = "groups/REPLACE_GROUPS";
        let Some(entries) = params.get("groups").and_then(Value::as_array) else {
            return Err(invalid(action, "missing \"groups\" array"));
        };

        let mut groups = Vec::with_capacity(entries.len());
        for entry in entries {
            let group: Group = serde_json::from_value(entry.clone())
                .map_err(|error| invalid(action, format!("group did not decode: {error}")))?;
            groups.push(group);
        }

        // `groups.js:480-499`: preserve the Gallery group when the incoming
        // list has none. A Gallery-less layout genuinely has none to preserve.
        if !groups.iter().any(|group| group.name == GALLERY_GROUP_NAME)
            && let Some(gallery) = self
                .state
                .groups
                .iter()
                .find(|group| group.name == GALLERY_GROUP_NAME)
        {
            groups.push(gallery.clone());
        }

        let value = Value::Array(groups.iter().map(json_value).collect());
        self.state.groups = groups;
        // The mirror applies the same preservation rule to whatever list it is
        // given; sending the final list means it sees the Gallery group and
        // does not append a second copy.
        self.deltas.push(action, json!({ "groups": value }));
        Ok(Value::Null)
    }

    // ————————————————— Modules —————————————————

    /// `modules/makeActiveModule` (`modules.js:226-479`).
    ///
    /// Both registry kinds are accepted; `meta.type` comes from the registry
    /// (`"shader"` / `"2d"`). `data` starts empty: the ported 2D modules keep
    /// their mutable state inside the module instance the compositor owns, so
    /// unlike JS there is no module `data` export to copy
    /// (`modules.js:330-338`).
    /// Insert a Module- or Group-owned Input and emit the mirror delta
    /// (`inputs/ADD_INPUT`), the shape of the JS `inputs/addInput` action.
    fn insert_module_input(&mut self, input: Input) {
        let value = serde_json::to_value(&input).unwrap_or(Value::Null);
        self.state.inputs.insert(input.id.clone(), input);
        self.deltas
            .push("inputs/ADD_INPUT", json!({ "input": value }));
    }

    fn make_active_module(&mut self, params: &Map<String, Value>) -> Result<Value, StoreError> {
        let action = "modules/makeActiveModule";
        let module_name = required_str(params, action, "moduleName")?.to_string();
        let module_meta = params
            .get("moduleMeta")
            .and_then(Value::as_object)
            .cloned()
            .unwrap_or_default();
        let is_gallery = module_meta
            .get("isGallery")
            .and_then(Value::as_bool)
            .unwrap_or(false);
        let id = crate::ids::uuid_v4();

        let (mut meta, mut props, status, registered) = match self
            .registry
            .meta_fields(&module_name)
        {
            Some(registry_meta) => {
                let props = self
                    .registry
                    .default_props(&module_name)
                    .unwrap_or_else(|| json!({}));
                (
                    known_module_meta(registry_meta, &module_meta, is_gallery),
                    props,
                    Vec::new(),
                    true,
                )
            }
            None => {
                // `modules.js:253-268`: an unregistered module still becomes an
                // active record, marked with an error status the render loop
                // (and the UI) can see.
                eprintln!(
                    "engine: ERROR Could not find registered module with name {module_name}."
                );
                let mut meta = Map::new();
                meta.insert("name".to_string(), Value::String(module_name.clone()));
                meta.insert("alpha".to_string(), json!(1));
                meta.insert("enabled".to_string(), json!(false));
                meta.insert("compositeOperation".to_string(), json!("normal"));
                // JS re-applies `moduleMeta` after its defaults, so caller meta
                // wins (`modules.js:350-359`).
                for (key, value) in module_meta {
                    meta.insert(key.clone(), value.clone());
                }
                meta.insert("isGallery".to_string(), json!(is_gallery));
                let status = vec![json!({
                    "type": "error",
                    "message": format!(
                        "Module \"{module_name}\" is not registered. VmodV will skip this while rendering"
                    ),
                })];
                (Value::Object(meta), json!({}), status, false)
            }
        };

        // `modules.js:24-27`: a duplication passes the source module so the
        // copy starts from its live props/meta; the new `$props` ids are
        // generated below and the caller remaps the links/expressions.
        if let Some(existing) = params
            .get("existingModule")
            .filter(|value| value.is_object())
        {
            if let (Value::Object(meta_map), Some(existing_meta)) =
                (&mut meta, existing.get("meta").and_then(Value::as_object))
            {
                for (key, value) in existing_meta {
                    meta_map.insert(key.clone(), value.clone());
                }
            }
            if let Some(existing_props) = existing.get("props").and_then(Value::as_object) {
                let mut merged = props.as_object().cloned().unwrap_or_default();
                for (key, value) in existing_props {
                    merged.insert(key.clone(), value.clone());
                }
                props = Value::Object(merged);
            }
        }

        // `modules.js:284-318` + `initialiseModuleProperties`: a real active
        // Module owns one Input per prop and three meta Inputs (alpha/enabled/
        // compositeOperation), with the ids recorded in `$props`/`meta`. The
        // UI builds the Inspector controls from those ids, so without them a
        // Gallery drop created a Module with no controls ("shows empty").
        let mut dollar_props = Map::new();
        if let Some(prop_defaults) = props.as_object() {
            for (prop, default_value) in prop_defaults {
                let schema = self.registry.prop_schema(&module_name, prop);
                let mut descriptor = Map::new();
                if let Some(schema) = &schema {
                    descriptor.insert("type".to_string(), json!(schema.type_));
                    if let Some(min) = schema.min {
                        descriptor.insert("min".to_string(), json!(min));
                    }
                    if let Some(max) = schema.max {
                        descriptor.insert("max".to_string(), json!(max));
                    }
                }
                descriptor.insert("default".to_string(), default_value.clone());

                // Gallery modules are renderer-only tiles in the legacy
                // worker; JS skips their Inputs (`isGallery` in
                // `initialiseModuleProperties`). A real Scene Module gets one.
                if registered && !is_gallery {
                    let input_id = crate::ids::uuid_v4();
                    let input = Input {
                        id: input_id.clone(),
                        type_: "action".to_string(),
                        data: json!({ "moduleId": id, "prop": prop }),
                        get_location: Some(format!("modules.active[\"{id}\"].props[\"{prop}\"]")),
                        location: Some("modules/updateProp".to_string()),
                    };
                    self.insert_module_input(input);
                    descriptor.insert("id".to_string(), json!(input_id));

                    // `initialiseModuleProperties` (`modules.js:91-113`): a
                    // prop whose data type exposes component inputs owns one
                    // sub-input per component, named `${parent id}-${key}`
                    // and writing the parent prop at `[key]` — the JS UI
                    // binds each Vec/Color slider to its own input.
                    if let Some(schema) = &schema {
                        for key in modv_engine::inputs::data_type_input_keys(&schema.type_) {
                            let input = Input {
                                id: format!("{input_id}-{key}"),
                                type_: "action".to_string(),
                                data: json!({
                                    "moduleId": id,
                                    "prop": prop,
                                    "path": format!("[{key}]"),
                                }),
                                get_location: Some(format!(
                                    "modules.active[\"{id}\"].props[\"{prop}\"][\"{key}\"]"
                                )),
                                location: Some("modules/updateProp".to_string()),
                            };
                            self.insert_module_input(input);
                        }
                    }
                }
                dollar_props.insert(prop.clone(), Value::Object(descriptor));
            }
        }

        if registered && !is_gallery {
            for key in crate::scene_ops::MODULE_META_INPUTS {
                let input_id = crate::ids::uuid_v4();
                let input = Input {
                    id: input_id.clone(),
                    type_: "action".to_string(),
                    data: json!({ "id": id, "metaKey": key }),
                    get_location: Some(format!("modules.active[\"{id}\"].meta.{key}")),
                    location: Some("modules/updateMeta".to_string()),
                };
                self.insert_module_input(input);
                if let Some(meta) = meta.as_object_mut() {
                    meta.insert(format!("{key}InputId"), json!(input_id));
                }
            }
        }

        let module = ModuleInstance {
            id: id.clone(),
            module_name,
            meta,
            props,
            data: json!({}),
            dollar_props: Value::Object(dollar_props),
            status,
            extra: Map::new(),
        };

        let value = module_json(&module);
        self.state.modules.insert(id, module);
        self.deltas
            .push("modules/ADD_ACTIVE_MODULE", json!({ "module": value }));
        Ok(value)
    }

    /// `modules/updateProp` (`modules.js:481-562`).
    fn update_prop(&mut self, params: &Map<String, Value>) -> Result<Value, StoreError> {
        let action = "modules/updateProp";
        let module_id = required_str(params, action, "moduleId")?.to_string();
        let prop = required_str(params, action, "prop")?.to_string();

        // `data` is `{ value, type, path }` (`modules.js:528-536`). A bare
        // value is accepted too — the coercion pipeline still runs.
        let data = params.get("data").cloned().unwrap_or(Value::Null);
        let (value, path, type_hint) = match &data {
            Value::Object(map) => (
                map.get("value").cloned().unwrap_or(Value::Null),
                map.get("path").and_then(Value::as_str).map(str::to_string),
                map.get("type").and_then(Value::as_str).map(str::to_string),
            ),
            other => (other.clone(), None, None),
        };
        let path = path.filter(|path| !path.is_empty());

        // WS-12: `applyExpression` runs before the coercion/clamp block in
        // `modules.js:510-526`, keyed by the prop's input id.
        let input_id = self.module_prop_input_id(&module_id, &prop);
        let value = match input_id {
            Some(input_id) => self.apply_expression(&input_id, value),
            None => value,
        };

        let Some(module) = self.state.modules.get_mut(&module_id) else {
            self.warn_once(
                format!("missing-module:{module_id}"),
                &format!(
                    "engine: WARN {action}: no module with id {module_id} (updateProp ignored)"
                ),
            );
            return Ok(Value::Null);
        };

        let module_name = module.module_name.clone();
        // Unknown props fall back to a schema that carries only the caller's
        // type hint and coerces nothing — JS would throw on a missing
        // `state.registered[name].props[prop]`; logging and storing the value is
        // the resilient equivalent.
        let schema = self
            .registry
            .prop_schema(&module_name, &prop)
            .or_else(|| {
                type_hint.as_ref().map(|type_| PropSchema {
                    type_: type_.clone(),
                    ..PropSchema::default()
                })
            })
            .unwrap_or_default();

        let coerced = coerce_prop_value(&schema, &value);
        set_prop_value(&mut module.props, &prop, path.as_deref(), coerced.clone());

        self.deltas.push(
            "modules/UPDATE_ACTIVE_MODULE_PROP",
            json!({
                "moduleId": module_id,
                "prop": prop,
                "data": {
                    "value": coerced,
                    "type": schema.type_,
                    "path": path.unwrap_or_default(),
                },
            }),
        );
        Ok(Value::Null)
    }

    /// The global module tag overrides (module name → chips).
    pub fn module_tag_overrides(&self) -> &crate::module_tags::ModuleTagOverrides {
        &self.module_tag_overrides
    }

    /// `modules/setTags`: replace a module's global tag overrides.
    ///
    /// Tags are trimmed, empty entries are dropped and case-insensitive
    /// duplicates collapse to the first spelling. An empty list deletes the
    /// override so the registry's own tags come back. The map is persisted
    /// immediately; a write failure is logged but does not fail the edit.
    fn set_module_tags(&mut self, params: &Map<String, Value>) -> Result<Value, StoreError> {
        let action = "modules/setTags";
        let module_name = params
            .get("moduleName")
            .or_else(|| params.get("name"))
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|name| !name.is_empty())
            .ok_or_else(|| invalid(action, "missing string \"moduleName\""))?
            .to_string();
        let tags: Vec<String> = params
            .get("tags")
            .and_then(Value::as_array)
            .map(|tags| {
                tags.iter()
                    .filter_map(Value::as_str)
                    .map(str::to_string)
                    .collect()
            })
            .unwrap_or_default();
        let tags = modv_renderers::module_tags::normalise_tags(tags);
        if tags.is_empty() {
            self.module_tag_overrides.remove(&module_name);
        } else {
            self.module_tag_overrides
                .insert(module_name.clone(), tags.clone());
        }
        if let Some(path) = self.module_tags_path.as_deref()
            && let Err(error) = crate::module_tags::save(path, &self.module_tag_overrides)
        {
            eprintln!(
                "ui: WARN could not save module tags {}: {error}",
                path.display()
            );
        }
        Ok(Value::Null)
    }

    /// `modules/updateMeta` (`modules.js:564-587`).
    fn update_meta(&mut self, params: &Map<String, Value>) -> Result<Value, StoreError> {
        let action = "modules/updateMeta";
        let id = params
            .get("id")
            .or_else(|| params.get("moduleId"))
            .and_then(Value::as_str)
            .map(str::to_string)
            .ok_or_else(|| invalid(action, "missing \"id\""))?;
        let meta_key = required_str(params, action, "metaKey")?.to_string();
        let data = params
            .get("value")
            .or_else(|| params.get("data"))
            .cloned()
            .unwrap_or(Value::Null);

        // WS-12: `modules/updateMeta` calls `applyExpression` with the meta
        // field's input id (`modules.js:577-579`).
        let input_id = self.module_meta_input_id(&id, &meta_key);
        let mut data = match input_id {
            Some(input_id) => self.apply_expression(&input_id, data),
            None => data,
        };
        // The Inspector's Checkbox emits `1`/`0` unless `emitBoolean` is set
        // (`inputs/Checkbox.vue`). The JS render loop used truthiness, but the
        // engine compositor/Input Links require a JSON `true`; coerce here so
        // ticking Enable actually draws the Module.
        if meta_key == "enabled" && !data.is_boolean() {
            data = json!(modv_engine::engine_state::js_truthy(&data));
        }

        let Some(module) = self.state.modules.get_mut(&id) else {
            self.warn_once(
                format!("missing-module:{id}"),
                &format!("engine: WARN {action}: no module with id {id} (updateMeta ignored)"),
            );
            return Ok(Value::Null);
        };

        if !module.meta.is_object() {
            module.meta = Value::Object(Map::new());
        }
        if let Value::Object(meta) = &mut module.meta {
            meta.insert(meta_key.clone(), data.clone());
        }

        self.deltas.push(
            "modules/UPDATE_ACTIVE_MODULE_META",
            json!({ "id": id, "metaKey": meta_key, "data": data }),
        );
        Ok(Value::Null)
    }

    /// `modules/updateActiveModule` (`modules.js:858-862`).
    fn update_active_module(&mut self, params: &Map<String, Value>) -> Result<Value, StoreError> {
        let action = "modules/updateActiveModule";
        // The mirror replays MUTATIONS, so the delta uses the mutation name.
        let mutation_type = "modules/UPDATE_ACTIVE_MODULE";
        let id = params
            .get("id")
            .or_else(|| params.get("moduleId"))
            .and_then(Value::as_str)
            .map(str::to_string)
            .ok_or_else(|| invalid(action, "missing \"id\""))?;
        let key = required_str(params, action, "key")?.to_string();
        let value = params
            .get("value")
            .or_else(|| params.get("data"))
            .cloned()
            .unwrap_or(Value::Null);

        let Some(module) = self.state.modules.get_mut(&id) else {
            self.warn_once(
                format!("missing-module:{id}"),
                &format!(
                    "engine: WARN {action}: no module with id {id} (updateActiveModule ignored)"
                ),
            );
            return Ok(Value::Null);
        };

        match key.as_str() {
            "$id" => {
                if let Some(new_id) = value.as_str() {
                    module.id = new_id.to_string();
                }
            }
            "$moduleName" => {
                if let Some(name) = value.as_str() {
                    module.module_name = name.to_string();
                }
            }
            "meta" => module.meta = value.clone(),
            "props" => module.props = value.clone(),
            "data" => module.data = value.clone(),
            "$props" => module.dollar_props = value.clone(),
            "$status" => {
                if let Ok(status) = serde_json::from_value::<Vec<Value>>(value.clone()) {
                    module.status = status;
                }
            }
            other => {
                module.extra.insert(other.to_string(), value.clone());
            }
        }

        self.deltas.push(
            mutation_type,
            json!({ "id": id, "key": key, "value": value }),
        );
        Ok(Value::Null)
    }

    /// `modules/removeActiveModule` (`modules.js:715-...`).
    fn remove_active_module(&mut self, params: &Map<String, Value>) -> Result<Value, StoreError> {
        let action = "modules/removeActiveModule";
        let id = params
            .get("moduleId")
            .or_else(|| params.get("id"))
            .and_then(Value::as_str)
            .map(str::to_string)
            .ok_or_else(|| invalid(action, "missing \"moduleId\""))?;

        // Removing an already-gone module is a no-op rather than a fatal error
        // (`modules.js:720-724`).
        if self.state.modules.shift_remove(&id).is_none() {
            return Ok(Value::Null);
        }

        self.deltas
            .push("modules/REMOVE_ACTIVE_MODULE", json!({ "moduleId": id }));
        Ok(Value::Null)
    }

    // ————————————————— Audio —————————————————

    /// `meyda/SET_BANDS` (WS-9): the renderer's audio pump commits the full
    /// analyser payload over the control socket.
    ///
    /// Accepted keys (camelCase wire names; unknown keys are ignored):
    ///
    /// | key | shape |
    /// |-----|-------|
    /// | `bass`/`mid`/`treble` | finite number |
    /// | `beat` | finite number |
    /// | `lanes`/`rawLanes` | exactly 12 finite numbers |
    /// | `cells`/`rawCells` | exactly 16 finite numbers |
    /// | `wave` | up to 1024 finite numbers (-1..1) |
    /// | `freqMag` | up to 1024 finite numbers |
    /// | `byteFrequencyData` | up to 1024 numbers, clamped 0..255 |
    /// | `byteTimeDomainData` | up to 1024 numbers; derives `wave` when no wave is sent |
    /// | `sampleRate` | finite positive number, fallback 44 100 |
    /// | Meyda scalars | `rms`, `zcr`, `energy`, `spectralCentroid`, `spectralFlatness`, `spectralSlope`, `spectralRolloff`, `spectralSpread`, `spectralSkewness`, `spectralKurtosis`, `perceptualSpread`, `perceptualSharpness` |
    ///
    /// A present-but-invalid number (`NaN`/`±∞`) becomes `0`; a wrong-length
    /// `lanes`/`cells` array is ignored entirely so a malformed frame cannot
    /// corrupt the live grid. Arrays shorter than their target are padded with
    /// zeros; longer ones are truncated. No delta is emitted — the renderer's
    /// mirror computed these values itself.
    ///
    /// While [`Store::engine_audio_active`] is set (the engine owns capture,
    /// WS-9) the frame is ignored: the engine's analyser is authoritative, and
    /// letting the renderer's (usually silent or absent) graph overwrite it
    /// would stall every audio-reactive module. The first ignored frame logs
    /// once so a misconfigured deployment is visible in the engine log.
    fn set_bands(&mut self, params: &Map<String, Value>) -> Result<Value, StoreError> {
        if self.reject_renderer_audio_write("meyda/SET_BANDS") {
            return Ok(Value::Null);
        }

        // The renderer sends the bands object as the payload; accept a
        // `{ bands: {...} }` wrapper too.
        let bands = params
            .get("bands")
            .and_then(Value::as_object)
            .unwrap_or(params);

        if let Some(bass) = finite_f32(bands.get("bass")) {
            self.audio.bass = bass;
        }
        if let Some(mid) = finite_f32(bands.get("mid")) {
            self.audio.mid = mid;
        }
        if let Some(treble) = finite_f32(bands.get("treble")) {
            self.audio.treble = treble;
        }
        if let Some(beat) = scalar_field(bands.get("beat")) {
            self.audio.beat = beat;
        }

        if let Some(lanes) = fixed_f32_array::<12>(bands.get("lanes")) {
            self.audio.lanes = lanes;
        }
        if let Some(cells) = fixed_f32_array::<16>(bands.get("cells")) {
            self.audio.cells = cells;
        }
        // The `raw` twin has no separate analyser frame in the wire payload
        // today; the pump forwards `features.p10.raw.lanes/cells` explicitly.
        if let Some(raw_lanes) = fixed_f32_array::<12>(bands.get("rawLanes")) {
            self.audio.raw_lanes = raw_lanes;
        } else if let Some(lanes) = fixed_f32_array::<12>(bands.get("lanes")) {
            self.audio.raw_lanes = lanes;
        }
        if let Some(raw_cells) = fixed_f32_array::<16>(bands.get("rawCells")) {
            self.audio.raw_cells = raw_cells;
        } else if let Some(cells) = fixed_f32_array::<16>(bands.get("cells")) {
            self.audio.raw_cells = cells;
        }

        let wave_changed = if let Some(wave) = padded_f32_array::<1024>(bands.get("wave")) {
            self.audio.wave = wave;
            true
        } else if let Some(byte_wave) = padded_u8_array::<1024>(bands.get("byteTimeDomainData")) {
            // The analyser's time-domain byte stream maps 0..255 to -1..1,
            // exactly like `audio-bands.js` `_fillWave`.
            for (sample, byte) in self.audio.wave.iter_mut().zip(byte_wave) {
                *sample = (f32::from(byte) / 255.0) * 2.0 - 1.0;
            }
            true
        } else {
            false
        };
        if wave_changed {
            self.audio.features.buffer = self.audio.wave.to_vec();
        }

        if let Some(freq_mag) = padded_f32_array::<1024>(bands.get("freqMag")) {
            self.audio.freq_mag = freq_mag;
        }
        if let Some(frequency) = padded_u8_array::<1024>(bands.get("byteFrequencyData")) {
            self.audio.byte_frequency_data = frequency;
        }

        if let Some(sample_rate) = scalar_field(bands.get("sampleRate"))
            && sample_rate > 0.0
        {
            self.audio.sample_rate = sample_rate;
        }

        let features = &mut self.audio.features;
        if let Some(value) = scalar_field(bands.get("rms")) {
            features.rms = value;
        }
        if let Some(value) = scalar_field(bands.get("zcr")) {
            features.zcr = value;
        }
        if let Some(value) = scalar_field(bands.get("energy")) {
            features.energy = value;
        }
        if let Some(value) = scalar_field(bands.get("spectralCentroid")) {
            features.spectral_centroid = value;
        }
        if let Some(value) = scalar_field(bands.get("spectralFlatness")) {
            features.spectral_flatness = value;
        }
        if let Some(value) = scalar_field(bands.get("spectralSlope")) {
            features.spectral_slope = value;
        }
        if let Some(value) = scalar_field(bands.get("spectralRolloff")) {
            features.spectral_rolloff = value;
        }
        if let Some(value) = scalar_field(bands.get("spectralSpread")) {
            features.spectral_spread = value;
        }
        if let Some(value) = scalar_field(bands.get("spectralSkewness")) {
            features.spectral_skewness = value;
        }
        if let Some(value) = scalar_field(bands.get("spectralKurtosis")) {
            features.spectral_kurtosis = value;
        }
        if let Some(value) = scalar_field(bands.get("perceptualSpread")) {
            features.perceptual_spread = value;
        }
        if let Some(value) = scalar_field(bands.get("perceptualSharpness")) {
            features.perceptual_sharpness = value;
        }

        Ok(Value::Null)
    }

    /// `beats/SET_BPM`: store the reported tempo (echoed to the mirror).
    ///
    /// Ignored while the engine owns capture ([`Store::set_engine_audio`] is
    /// then the tempo source), preferring a silent no-op over an ever-changing
    /// tempo that would rebuild every BPM tween each frame.
    ///
    /// A non-positive tempo is a no-op like any other invalid parameter: a BPM
    /// tween's duration is `(3600 / bpm) * division`, so `0` would be `Inf`
    /// and corrupt every descriptor in `state.tweens` (R-5). The tween clock
    /// keeps its 120 BPM fallback instead (`effective_duration`).
    fn set_bpm(&mut self, params: &Map<String, Value>) -> Result<Value, StoreError> {
        if self.reject_renderer_audio_write("beats/SET_BPM") {
            return Ok(Value::Null);
        }
        self.store_bpm_param(params);
        Ok(Value::Null)
    }

    /// `beats/setBpm` (`beats.js:9-19`): only the active source may set BPM.
    ///
    /// Unlike the renderer's [`Self::set_bpm`], this is a user/MIDI/tap/manual
    /// action, so it applies even while the engine owns audio capture; once the
    /// source matches, its parameters are still validated like any other tempo.
    /// A detector-sourced action stays a no-op in that mode because
    /// [`Self::set_engine_audio`] already publishes the analyser's tempo.
    fn set_bpm_action(&mut self, params: &Map<String, Value>) -> Result<Value, StoreError> {
        let source = params.get("source").and_then(Value::as_str);
        if source != Some(self.bpm_source.as_str()) {
            return Ok(Value::Null);
        }
        if self.engine_audio_active && source == Some("beatdetektor") {
            return Ok(Value::Null);
        }
        self.store_bpm_param(params);
        Ok(Value::Null)
    }

    /// Read a BPM parameter for either tempo action and store it when valid.
    ///
    /// Shared by the renderer's `beats/SET_BPM` and the source-checked
    /// `beats/setBpm`; both reject non-finite/non-positive values the same way.
    fn store_bpm_param(&mut self, params: &Map<String, Value>) {
        if let Some(bpm) = params
            .get("bpm")
            .and_then(Value::as_f64)
            .filter(|bpm| bpm.is_finite() && *bpm > 0.0)
        {
            self.store_bpm(bpm);
        }
    }

    /// `beats/SET_BPM_SOURCE` (`beats.js:35-44`): select the tempo source.
    ///
    /// Unknown sources are ignored with a warning, exactly like the JS
    /// mutation. The default is `beatdetektor`; tap/manual/MIDI BPM only
    /// applies once that source is selected (the UI selects it as you tap or
    /// type a BPM).
    fn set_bpm_source(&mut self, params: &Map<String, Value>) -> Result<Value, StoreError> {
        const SOURCES: [&str; 4] = ["beatdetektor", "midi", "tap", "manual"];
        let Some(source) = params.get("source").and_then(Value::as_str) else {
            return Ok(Value::Null);
        };
        if !SOURCES.contains(&source) {
            self.warn_once(
                format!("bpm-source:{source}"),
                &format!(
                    "engine: WARN beats/SET_BPM_SOURCE: \"{source}\" is not a valid bpm source"
                ),
            );
            return Ok(Value::Null);
        }
        if self.bpm_source != source {
            self.last_detected_bpm_at = None;
            if source == "beatdetektor" {
                // The detector owns the tempo again; a stale manual tempo would
                // otherwise stick until its next confident frame.
                self.beats.bpm = 0.0;
                self.update_tween_bpm(0.0);
            }
        }
        self.bpm_source = source.to_string();
        self.deltas
            .push("beats/SET_BPM_SOURCE", json!({ "source": source }));
        Ok(Value::Null)
    }

    /// `beats/SET_BPM_RANGE`: set the tempo detector's supported BPM range.
    ///
    /// Accepts only finite bounds inside `30..=300` with `min < max`; anything
    /// else is a silent no-op (no delta), like the other parameter validators.
    fn set_bpm_range(&mut self, params: &Map<String, Value>) -> Result<Value, StoreError> {
        let (Some(min), Some(max)) = (
            params.get("min").and_then(Value::as_f64),
            params.get("max").and_then(Value::as_f64),
        ) else {
            return Ok(Value::Null);
        };
        if !valid_bpm_range(min, max) {
            return Ok(Value::Null);
        }
        self.bpm_min = min;
        self.bpm_max = max;
        self.deltas
            .push("beats/SET_BPM_RANGE", json!({ "min": min, "max": max }));
        Ok(Value::Null)
    }

    /// `beats/SET_KICK`: store the kick flag (echoed to the mirror).
    ///
    /// Ignored while the engine owns capture, like [`Self::set_bpm`].
    fn set_kick(&mut self, params: &Map<String, Value>) -> Result<Value, StoreError> {
        if self.reject_renderer_audio_write("beats/SET_KICK") {
            return Ok(Value::Null);
        }

        let Some(kick) = params.get("kick").map(|value| bool_value(value, false)) else {
            return Ok(Value::Null);
        };
        self.store_kick(kick);
        Ok(Value::Null)
    }

    /// Store a tempo, rebuilding BPM tween durations and echoing one delta
    /// (only when it actually moved). Returns whether the tempo changed.
    ///
    /// Non-finite/non-positive values are rejected, so an analyser without a
    /// confident estimate can pass `None`/garbage (or the BeatDetektor's `0`)
    /// without corrupting the tween clock: `3600 / 0` is `Inf`, which no
    /// descriptor can serialise (R-5).
    fn store_bpm(&mut self, bpm: f64) -> bool {
        // Quantise to 0.05 BPM: an analyser wobbling at the third decimal used
        // to rebuild every BPM-linked tween (and re-serialise `state.tweens`)
        // on each frame. 0.05 is far below audible/visual resolution, so this
        // changes nothing a user can see while collapsing the rebuild storm.
        let bpm = (bpm * 20.0).round() / 20.0;
        if !bpm.is_finite() || bpm <= 0.0 || (self.beats.bpm - bpm).abs() <= f64::EPSILON {
            return false;
        }

        self.beats.bpm = bpm;
        self.update_tween_bpm(bpm);
        self.deltas.push("beats/SET_BPM", json!({ "bpm": bpm }));
        true
    }

    /// Store the kick flag, echoing one delta when it flips. Returns whether
    /// the flag changed.
    fn store_kick(&mut self, kick: bool) -> bool {
        if self.beats.kick == kick {
            return false;
        }

        self.beats.kick = kick;
        self.deltas.push("beats/SET_KICK", json!({ "kick": kick }));
        true
    }

    /// Whether a renderer audio write must be dropped because the engine owns
    /// capture. Logs the first ignored write per mutation type (no allocation
    /// once the warning has fired, so a 60 Hz renderer pump stays cheap).
    fn reject_renderer_audio_write(&mut self, action: &'static str) -> bool {
        if !self.engine_audio_active {
            return false;
        }

        if !self.warned.contains(action) {
            self.warned.insert(action.to_string());
            eprintln!(
                "engine: WARN ignoring the renderer's {action} while engine audio capture owns the analysis"
            );
        }

        true
    }

    /// Apply one engine-owned analysis frame (WS-9 capture end state).
    ///
    /// This is the authoritative write when `--audio-source` is not
    /// `renderer`: the window loop pumps the [`crate::audio::open_feed`] feed
    /// each frame and calls this before Input Links are evaluated, so the
    /// compositor, props and links see the engine's analysis in the same
    /// frame. The call:
    ///
    /// 1. maps the [`AudioSnapshot`] onto [`Store::audio`]
    ///    ([`crate::audio::snapshot_to_frame`]) and marks the engine as the
    ///    audio owner (renderer writes are dropped from then on);
    /// 2. publishes the analyser's confident tempo through
    ///    [`Self::store_bpm`] while the `beatdetektor` source is selected
    ///    (deltas only on change, so tween durations are rebuilt once per
    ///    tempo change rather than per frame); a tap/manual/MIDI tempo is kept;
    /// 3. publishes the kick flag through [`Self::store_kick`] (delta only on
    ///    a flip);
    /// 4. throttles `meyda/SET_BANDS` to the mirror so the UI meters keep
    ///    moving without one control-socket write per frame.
    ///
    /// `kick` is the BeatDetektor flag from
    /// [`modv_media::audio::analyser::AudioAnalyser::kick`] — not derived from
    /// the beat envelope — and `now` is the loop's monotonic clock for the
    /// meter throttle.
    pub fn set_engine_audio(&mut self, snapshot: &AudioSnapshot, kick: bool, now: Duration) {
        self.engine_audio_active = true;
        self.audio = crate::audio::snapshot_to_frame(snapshot);

        // Only the detector source publishes the analyser's tempo. A selected
        // tap/manual/MIDI tempo stays put while the detector keeps running; the
        // kick flag still updates every frame either way. The confident tempo
        // is timestamped so a run of unconfident frames holds it only for
        // [`BPM_HOLD_TIMEOUT`], after which a stale value is cleared.
        if self.bpm_source == "beatdetektor" {
            if let Some(bpm) = snapshot.bpm {
                self.store_bpm(f64::from(bpm));
                self.last_detected_bpm_at = Some(now);
            } else if self.beats.bpm > 0.0
                && self
                    .last_detected_bpm_at
                    .is_some_and(|last| now.saturating_sub(last) >= BPM_HOLD_TIMEOUT)
            {
                // Clear directly rather than through `store_bpm`: zero is not
                // a valid tempo to rebuild tween durations with, and the UI
                // reads `bpm()` from the store, so no delta is needed.
                self.beats.bpm = 0.0;
                self.update_tween_bpm(0.0);
                self.last_detected_bpm_at = None;
            }
        }
        self.store_kick(kick);
        self.publish_engine_meter(now);
    }

    /// Hand audio ownership back to the renderer's pump.
    ///
    /// The window loop calls this when a capture feed errors out. The last
    /// engine frame is dropped so stale bands/kick cannot linger in the meters
    /// or Input Links until the renderer's next `meyda/SET_BANDS` replaces it.
    pub fn disable_engine_audio(&mut self) {
        if !self.engine_audio_active {
            return;
        }

        self.engine_audio_active = false;
        // A detected tempo must not outlive the capture that produced it; a
        // manually typed/tapped tempo is the user's and stays.
        if self.bpm_source == "beatdetektor" {
            self.beats.bpm = 0.0;
            self.update_tween_bpm(0.0);
        }
        self.beats.kick = false;
        self.last_detected_bpm_at = None;
        self.audio = AudioFrame::default();
        self.engine_meter.pending = None;
        eprintln!("engine: INFO audio ownership returned to the renderer's pump");
    }

    /// Whether the engine owns audio capture/analysis (WS-9).
    pub fn engine_audio_active(&self) -> bool {
        self.engine_audio_active
    }

    /// Publish the current bands to the UI mirror at ≤ 10 Hz (WS-9).
    ///
    /// The payload is exactly what the mirror's `SET_BANDS` mutation reads
    /// (`{ bass, mid, treble, cells }`), matching the renderer pump's own
    /// commit, so the meters read the same shape from either source.
    fn publish_engine_meter(&mut self, now: Duration) {
        let payload = json!({
            "bass": self.audio.bass,
            "mid": self.audio.mid,
            "treble": self.audio.treble,
            "cells": self.audio.cells.to_vec(),
        });

        let due = self
            .engine_meter
            .last_emit
            .is_none_or(|last| now.saturating_sub(last) >= LINK_DELTA_INTERVAL);
        if due {
            self.engine_meter.last_emit = Some(now);
            self.engine_meter.pending = None;
            self.deltas.push("meyda/SET_BANDS", payload);
        } else {
            self.engine_meter.pending = Some(payload);
        }
    }

    /// Current tempo in BPM (0 until the beat detector reports one).
    pub fn bpm(&self) -> f64 {
        self.beats.bpm
    }

    /// The tempo detector's supported BPM range `(min, max)`.
    pub fn bpm_range(&self) -> (f64, f64) {
        (self.bpm_min, self.bpm_max)
    }

    /// The Input Link view of the kick: the explicit `beats/SET_KICK` flag, or
    /// the analyser's kick envelope when no explicit flag has arrived yet.
    pub fn kick(&self) -> bool {
        self.beats.kick || self.audio.beat >= 0.5
    }

    /// The beat state an evaluator reads.
    pub fn beats(&self) -> BeatsState {
        BeatsState {
            bpm: self.bpm(),
            kick: self.kick(),
        }
    }

    // ————————————————— Inputs (WS-1b) —————————————————

    /// `inputs/addInput` (`inputs.js:106-113`) / the `inputs/ADD_INPUT`
    /// mutation.
    ///
    /// Accepts either the action payload (`{ type, getLocation, location,
    /// data }`) or a mutation-shaped `{ input: {...} }`. The UI omits `id`
    /// (the Vuex action generates one with `uuidv4`), so the engine does the
    /// same and returns the stored record.
    fn add_input(&mut self, params: &Map<String, Value>) -> Result<Value, StoreError> {
        const ACTION: &str = "inputs/addInput";
        let payload = params
            .get("input")
            .and_then(Value::as_object)
            .unwrap_or(params);
        let mut input = payload.clone();
        input
            .entry("id".to_string())
            .or_insert_with(|| json!(crate::ids::uuid_v4()));
        input
            .entry("type".to_string())
            .or_insert_with(|| json!("action"));
        input
            .entry("data".to_string())
            .or_insert_with(|| Value::Null);

        let record: Input = serde_json::from_value(Value::Object(input))
            .map_err(|error| invalid(ACTION, format!("invalid input record: {error}")))?;
        let value = serde_json::to_value(&record)
            .map_err(|error| invalid(ACTION, format!("input record: {error}")))?;
        let id = record.id.clone();
        self.state.inputs.insert(id, record);
        self.deltas
            .push("inputs/ADD_INPUT", json!({ "input": value }));
        Ok(value)
    }

    /// `inputs/removeInput` (`inputs.js:116-134`).
    fn remove_input_action(&mut self, params: &Map<String, Value>) -> Result<Value, StoreError> {
        let Some(input_id) = params.get("inputId").and_then(Value::as_str) else {
            return Ok(json!(false));
        };
        if self.state.inputs.shift_remove(input_id).is_none() {
            if !bool_field(params, "silent").unwrap_or(false) {
                self.warn_once(
                    format!("input:{input_id}"),
                    &format!(
                        "engine: WARN inputs/removeInput: no input with id {input_id} (ignored)"
                    ),
                );
            }
            return Ok(json!(false));
        }
        self.deltas
            .push("inputs/REMOVE_INPUT", json!({ "inputId": input_id }));
        Ok(json!(true))
    }

    /// Snapshot every live Input's control identity before a Scene apply.
    ///
    /// Scene applies rebuild Groups, Modules and Inputs with fresh ids, but an
    /// editor opened before the apply still names the old input. The snapshot
    /// is handed back to [`Self::retire_replaced_inputs`] once the apply is
    /// done so the old id can be resolved to the rebuilt control.
    pub(crate) fn capture_input_identities(
        &self,
    ) -> Vec<(String, crate::input_links::InputIdentity)> {
        self.state
            .inputs
            .keys()
            .filter_map(|input_id| {
                crate::input_links::input_identity(&self.state, input_id)
                    .map(|identity| (input_id.clone(), identity))
            })
            .collect()
    }

    /// Record the controls whose live Inputs disappeared during an apply.
    ///
    /// Only ids that are actually gone are kept; an Input the apply kept (for
    /// example an untouched performance row) keeps its id and needs no
    /// mapping. The map is a best-effort UI convenience, so a very long
    /// session with thousands of applies clears it rather than growing without
    /// bound.
    pub(crate) fn retire_replaced_inputs(
        &mut self,
        captured: Vec<(String, crate::input_links::InputIdentity)>,
    ) {
        for (input_id, identity) in captured {
            if self.state.inputs.contains_key(&input_id) {
                continue;
            }
            self.retired_inputs.insert(input_id, identity);
        }
        if self.retired_inputs.len() > 4096 {
            self.retired_inputs.clear();
        }
    }

    /// Resolve a link action's input id onto the control a Scene apply rebuilt.
    fn retarget_input(&self, input_id: &str) -> Option<String> {
        let identity = self.retired_inputs.get(input_id)?;
        crate::input_links::find_input_by_identity(&self.state, identity)
    }

    /// `inputs/createInputLink` (`inputs.js:136-176`).
    ///
    /// JS defaults `min`/`max` to `0`/`1` in the action's destructuring, so an
    /// absent bound is written as `0`/`1`; an explicit `null` (OSC links)
    /// stays `null` and disables the range mapping.
    fn create_input_link(&mut self, params: &Map<String, Value>) -> Result<Value, StoreError> {
        const ACTION: &str = "inputs/createInputLink";
        let Some(requested_id) = params.get("inputId").and_then(Value::as_str) else {
            return Ok(json!(false));
        };
        let Some(source) = params.get("source").and_then(Value::as_str) else {
            self.warn_once(
                format!("input-link-source:{requested_id}"),
                &format!(
                    "engine: WARN {ACTION}: no source for input {requested_id} (link ignored)"
                ),
            );
            return Ok(json!(false));
        };
        // A Scene apply replaces every live Input id, so an editor that was
        // open across the apply still names the id it was opened with. Resolve
        // that id onto the control the Scene rebuilt rather than dropping a
        // link that still has a valid target; a genuinely removed control is
        // ignored once at INFO (the JS store also refuses it, but with a
        // console warning on every save).
        let input_id = if self.state.inputs.contains_key(requested_id) {
            requested_id.to_string()
        } else if let Some(retargeted) = self.retarget_input(requested_id) {
            self.warn_once(
                format!("input-link-retarget:{requested_id}"),
                &format!(
                    "engine: INFO {ACTION}: retargeted replaced input {requested_id} -> {retargeted}"
                ),
            );
            retargeted
        } else {
            self.warn_once(
                format!("input-link-target:{requested_id}"),
                &format!(
                    "engine: INFO {ACTION}: ignored link for replaced or removed input {requested_id}"
                ),
            );
            return Ok(json!(false));
        };
        let retargeted = input_id != requested_id;

        let mut link = Map::new();
        link.insert("id".to_string(), json!(input_id));
        link.insert(
            "type".to_string(),
            params
                .get("type")
                .cloned()
                .unwrap_or_else(|| json!("state")),
        );
        if let Some(location) = params.get("location").filter(|value| !value.is_null()) {
            link.insert("location".to_string(), location.clone());
        }
        // Tween links point at the tween by the input id; a retargeted save
        // must follow the rebuilt input (legacy `restoreSceneInputs` does the
        // same rewrite when it restores a Scene's tween links).
        if retargeted
            && source_uses_tween_descriptor(Some(source))
            && let Some(object) = link.get_mut("location")
            && object.is_string()
        {
            *object = json!(format!("tweens.tweens['{input_id}'].value[0]"));
        }
        if let Some(args) = params.get("args").filter(|value| !value.is_null()) {
            link.insert("args".to_string(), args.clone());
        }
        link.insert("source".to_string(), json!(source));
        link.insert(
            "min".to_string(),
            params.get("min").cloned().unwrap_or_else(|| json!(0)),
        );
        link.insert(
            "max".to_string(),
            params.get("max").cloned().unwrap_or_else(|| json!(1)),
        );
        if let Some(matcher) = params.get("match").filter(|value| !value.is_null()) {
            link.insert("match".to_string(), matcher.clone());
        }

        let record: InputLink = serde_json::from_value(Value::Object(link))
            .map_err(|error| invalid(ACTION, format!("invalid link record: {error}")))?;
        let value = serde_json::to_value(&record)
            .map_err(|error| invalid(ACTION, format!("link record: {error}")))?;
        let previous_source = self
            .state
            .input_links
            .get(&input_id)
            .and_then(|link| link.source.as_deref());
        if source_uses_tween_descriptor(previous_source)
            && !source_uses_tween_descriptor(record.source.as_deref())
        {
            self.remove_owned_tween(&input_id);
        }
        self.state.input_links.insert(input_id.clone(), record);
        self.deltas
            .push("inputs/ADD_INPUT_LINK", json!({ "inputLink": value }));
        Ok(json!(true))
    }

    /// `inputs/updateInputLink` (`inputs.js:178-180`).
    fn update_input_link(&mut self, params: &Map<String, Value>) -> Result<Value, StoreError> {
        const ACTION: &str = "inputs/updateInputLink";
        let Some(input_id) = params.get("inputId").and_then(Value::as_str) else {
            return Ok(Value::Null);
        };
        let Some(key) = params.get("key").and_then(Value::as_str) else {
            return Ok(Value::Null);
        };
        let value = params.get("value").cloned().unwrap_or(Value::Null);
        let Some(link) = self.state.input_links.get(input_id).cloned() else {
            return Ok(Value::Null);
        };

        let mut raw = serde_json::to_value(&link)
            .map_err(|error| invalid(ACTION, format!("link record: {error}")))?;
        let Some(map) = raw.as_object_mut() else {
            return Ok(Value::Null);
        };
        map.insert(key.to_string(), value.clone());
        let updated: InputLink = serde_json::from_value(raw)
            .map_err(|error| invalid(ACTION, format!("invalid link update: {error}")))?;
        if source_uses_tween_descriptor(link.source.as_deref())
            && !source_uses_tween_descriptor(updated.source.as_deref())
        {
            self.remove_owned_tween(input_id);
        }
        self.state.input_links.insert(input_id.to_string(), updated);
        self.deltas.push(
            "inputs/UPDATE_INPUT_LINK",
            json!({ "inputId": input_id, "key": key, "value": value }),
        );
        Ok(Value::Null)
    }

    /// `inputs/removeInputLink` (`inputs.js:182-198`): removing a `tween`
    /// source also drops its descriptor from the tween list.
    fn remove_input_link(&mut self, params: &Map<String, Value>) -> Result<Value, StoreError> {
        let Some(input_id) = params.get("inputId").and_then(Value::as_str) else {
            return Ok(json!(false));
        };
        if !self.state.inputs.contains_key(input_id) {
            return Ok(json!(false));
        }
        let link = self.state.input_links.shift_remove(input_id);
        self.deltas
            .push("inputs/REMOVE_INPUT_LINK", json!({ "inputId": input_id }));

        if source_uses_tween_descriptor(link.as_ref().and_then(|link| link.source.as_deref())) {
            self.remove_owned_tween(input_id);
        }
        Ok(json!(true))
    }

    /// Remove a tween/draw descriptor from both persisted state and runtime.
    pub(crate) fn remove_owned_tween(&mut self, id: &str) {
        self.remove_tween(id);
        self.tweens.remove(id);
        self.deltas.push("tweens/REMOVE_TWEEN", json!({ "id": id }));
    }

    /// Remove a tween descriptor by id from the opaque `tweens` slot.
    fn remove_tween(&mut self, id: &str) {
        match &mut self.state.tweens {
            Value::Array(entries) => {
                entries.retain(|entry| entry.get("id").and_then(Value::as_str) != Some(id));
            }
            Value::Object(map) => {
                if let Some(Value::Array(entries)) = map.get_mut("tweens") {
                    entries.retain(|entry| entry.get("id").and_then(Value::as_str) != Some(id));
                } else {
                    map.remove(id);
                }
            }
            _ => {}
        }
    }

    /// `inputs/setFocusedInput` (`inputs.js:98-104`).
    fn set_focused_input(&mut self, params: &Map<String, Value>) -> Result<Value, StoreError> {
        let id = params.get("id").cloned().unwrap_or(Value::Null);
        let title = params.get("title").cloned().unwrap_or(Value::Null);
        self.set_focused_input_values(id, title);
        Ok(Value::Null)
    }

    /// The value form of `inputs/SET_FOCUSED_INPUT`, shared with the Scene
    /// restore path (`restoreSceneInputs`, `scenes.js:503-537`).
    pub(crate) fn set_focused_input_values(&mut self, id: Value, title: Value) {
        let value = json!({ "id": id, "title": title });
        self.state.focused_input = value.clone();
        self.deltas.push("inputs/SET_FOCUSED_INPUT", value);
    }

    /// `inputs/clearFocusedInput` (`inputs.js:102-104`).
    fn clear_focused_input(&mut self) -> Result<Value, StoreError> {
        self.clear_focused_input_values();
        Ok(Value::Null)
    }

    /// The value form of `inputs/clearFocusedInput` (`{id: null, title: null}`).
    pub(crate) fn clear_focused_input_values(&mut self) {
        self.set_focused_input_values(Value::Null, Value::Null);
    }

    // ————————————————— FPS / tweens (WS-12) —————————————————

    /// `fps/SET_FPS`: the tween frame rate (`store.state.fps.fps`).
    ///
    /// Rebuilds every tween so the recorded frame count matches the new rate,
    /// preserving each tween's position fraction (`buildFrames`' `seek`). The
    /// current BPM is passed through unchanged: `effective_duration` applies
    /// the JS `store.state.beats.bpm || 120` fallback when no tempo is known,
    /// so a `max(1.0)` here would rebuild a division-32 tween to ~57 s (R-6).
    fn set_fps(&mut self, params: &Map<String, Value>) -> Result<Value, StoreError> {
        let Some(fps) = params
            .get("fps")
            .and_then(Value::as_f64)
            .filter(|fps| fps.is_finite() && *fps > 0.0)
        else {
            return Ok(Value::Null);
        };
        if (self.fps - fps).abs() <= f64::EPSILON {
            return Ok(Value::Null);
        }
        self.fps = fps;
        // The NDI sender advertises/follows the engine's frame rate; keep it
        // in step with the renderer's FPS setting until a measurement arrives.
        self.ndi.set_engine_fps(fps);
        let bpm = self.bpm();
        for (_, tween) in self.tweens.iter_mut() {
            tween.rebuild(fps, bpm);
        }
        Ok(Value::Null)
    }

    /// `fps/SET_SHADER_FPS`: virtual shader clock rate (default 60).
    ///
    /// This does not affect the render pacer or tween frame counts; it controls
    /// the timing values (TIME/FRAMEINDEX/TIMEDELTA) fed to shaders so they can
    /// be virtualized independently of the render FPS limit.
    fn set_shader_fps(&mut self, params: &Map<String, Value>) -> Result<Value, StoreError> {
        let Some(fps) = params
            .get("fps")
            .and_then(Value::as_f64)
            .filter(|fps| fps.is_finite() && *fps > 0.0)
        else {
            return Ok(Value::Null);
        };
        let fps = fps.clamp(crate::pacing::MIN_FPS, crate::pacing::MAX_FPS);
        if (self.shader_fps - fps).abs() <= f64::EPSILON {
            return Ok(Value::Null);
        }
        self.shader_fps = fps;
        self.deltas
            .push("fps/SET_SHADER_FPS", json!({ "fps": fps }));
        Ok(Value::Null)
    }

    /// `tweens/addTween`/`tweens/ADD_TWEEN`: store a descriptor and pre-render
    /// it. The payload is either the descriptor itself or `{ tween }`.
    fn add_tween(&mut self, params: &Map<String, Value>) -> Result<Value, StoreError> {
        let payload = params
            .get("tween")
            .and_then(Value::as_object)
            .unwrap_or(params);
        let value = Value::Object(payload.clone());
        if value.get("id").and_then(Value::as_str).is_none() {
            return Ok(Value::Null);
        }
        push_tween_json(&mut self.state.tweens, value.clone());
        match self.tweens.upsert_json(&value, self.fps, self.bpm()) {
            Ok(_) => {}
            Err(error) => {
                self.warn_once(
                    "tween:add".to_string(),
                    &format!("engine: WARN tweens/ADD_TWEEN ignored: {error}"),
                );
            }
        }
        Ok(value)
    }

    /// `tweens/REMOVE_TWEEN`.
    fn remove_tween_action(&mut self, params: &Map<String, Value>) -> Result<Value, StoreError> {
        let Some(id) = params.get("id").and_then(Value::as_str) else {
            return Ok(Value::Null);
        };
        self.remove_tween(id);
        self.tweens.remove(id);
        Ok(Value::Null)
    }

    /// `tweens/createTween` (`tweens.js:135-177`): the action the UI dispatches
    /// when a link switches to a tween source. Builds the same descriptor the
    /// JS stores (minus the pre-recorded `frames`, which stay in the runtime)
    /// and returns it.
    /// `dataTypes/createType` (`dataTypes.js:139-141`).
    ///
    /// The Input Link editors call this to mint a `tween`; the engine's tween
    /// store is authoritative, so a `{ type: "tween", args }` call forwards to
    /// [`Self::create_tween`] and returns the descriptor the editor links to.
    /// Other types are UI-only and unknown ones return `null`.
    fn create_data_type(&mut self, params: &Map<String, Value>) -> Result<Value, StoreError> {
        let action = "dataTypes/createType";
        let type_ = required_str(params, action, "type")?;
        if type_ != "tween" {
            return Ok(Value::Null);
        }

        let args = params
            .get("args")
            .and_then(Value::as_object)
            .cloned()
            .unwrap_or_default();
        self.create_tween(&args)
    }

    fn create_tween(&mut self, params: &Map<String, Value>) -> Result<Value, StoreError> {
        let id = params
            .get("id")
            .and_then(Value::as_str)
            .map(str::to_string)
            .unwrap_or_else(crate::ids::uuid_v4);
        let data = params
            .get("data")
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_else(|| vec![json!([0.0]), json!([1.0])]);
        let mut descriptor = modv_engine::tweens::TweenDescriptor::new(&id, value_to_rows(&data));
        if let Some(duration) = params.get("duration").and_then(Value::as_f64) {
            descriptor.duration = duration;
        }
        if let Some(direction) = params.get("direction").and_then(Value::as_str) {
            descriptor.direction = direction.to_string();
        }
        if let Some(easing) = params.get("easing").and_then(Value::as_str) {
            descriptor.easing = easing.to_string();
        }
        if let Some(looping) = params.get("loop").and_then(Value::as_bool) {
            descriptor.looping = looping;
        }
        if let Some(loop_mode) = params.get("loopMode").and_then(Value::as_str) {
            descriptor.loop_mode = Some(loop_mode.to_string());
        }
        if let Some(use_bpm) = params.get("useBpm").and_then(Value::as_bool) {
            descriptor.use_bpm = use_bpm;
        }
        if let Some(division) = params.get("bpmDivision").and_then(Value::as_f64) {
            descriptor.bpm_division = division;
        }
        if let Some(total) = params.get("durationAsTotalTime").and_then(Value::as_bool) {
            descriptor.duration_as_total_time = total;
        }
        if let Some(steps) = params.get("steps").and_then(Value::as_f64) {
            descriptor.steps = steps;
        }
        if let Some(times) = params.get("keyframeTimes") {
            descriptor.keyframe_times = serde_json::from_value(times.clone()).ok();
        }
        if let Some(is_gallery) = params.get("isGallery").and_then(Value::as_bool) {
            descriptor.is_gallery = Some(is_gallery);
        }

        let value = descriptor.to_json();
        push_tween_json(&mut self.state.tweens, value.clone());
        self.tweens
            .insert_descriptor(descriptor, self.fps, self.bpm());
        self.deltas.push("tweens/ADD_TWEEN", value.clone());
        Ok(value)
    }

    /// Register one tween descriptor in the runtime (Scene restore).
    pub(crate) fn register_tween(&mut self, value: &Value) {
        if let Err(error) = self.tweens.upsert_json(value, self.fps, self.bpm()) {
            self.warn_once(
                "tween:register".to_string(),
                &format!("engine: WARN tween ignored: {error}"),
            );
        }
    }

    /// Reload the runtime from `state.tweens` (preset/scene replacement).
    ///
    /// Decoded **per entry**: the tween crate's `replace_from_json` fails
    /// wholesale on one bad descriptor, which used to empty the entire runtime
    /// while the offender stayed in `state.tweens` (R-9). A descriptor that
    /// does not decode keeps its previous runtime, if it had one, so the other
    /// tweens (and the bad one's playhead) survive; the failure is warned once.
    pub(crate) fn reload_tweens(&mut self) {
        let entries = tween_state_entries(&self.state.tweens);
        let previous = std::mem::take(&mut self.tweens);
        let mut tweens = modv_engine::tweens::TweenSet::new();

        for (key, entry) in entries {
            let id = entry
                .get("id")
                .and_then(Value::as_str)
                .map(str::to_string)
                .or(key);
            match tweens.upsert_json(&entry, self.fps, self.bpm()) {
                Ok(_) => {}
                Err(error) => {
                    if let Some(runtime) = id.as_deref().and_then(|id| previous.get(id)).cloned() {
                        tweens.upsert(runtime);
                    }
                    self.warn_once(
                        "tween:load".to_string(),
                        &format!("engine: WARN skipping an undecodable tween: {error}"),
                    );
                }
            }
        }

        self.tweens = tweens;
    }

    /// Drop runtime tweens `state.tweens` no longer lists (Scene apply).
    ///
    /// The per-entry [`Store::register_tween`] already upserts every tween a
    /// Scene document carries, so a binding rebuild after a Scene apply would
    /// only reset the playheads of the tweens that did not change — the JS
    /// keeps those running (`scenes.js` never rebuilds them). Ids that left the
    /// authoritative list are removed here instead (R-8).
    pub(crate) fn prune_tweens(&mut self) {
        let live = tween_state_ids(&self.state.tweens);
        let stale: Vec<String> = self
            .tweens
            .ids()
            .filter(|id| !live.contains(*id))
            .map(str::to_string)
            .collect();
        for id in stale {
            self.tweens.remove(&id);
        }
    }

    /// `tweens/updateBpm` (`tweens.js:183-216`): BPM tweens recompute their
    /// recorded duration/frames; wall-clock tweens are untouched.
    fn update_tween_bpm(&mut self, bpm: f64) {
        let mut changed = false;
        for (_, tween) in self.tweens.iter_mut() {
            if tween.descriptor().use_bpm {
                tween.update_bpm(bpm);
                changed = true;
            }
        }
        if changed {
            self.write_tween_state();
        }
    }

    /// Serialise the runtime's descriptors back into `state.tweens`.
    ///
    /// Per entry: a descriptor with a non-finite number (a duration computed
    /// from a corrupt tempo) is skipped with one warning instead of being
    /// written as `null` — `serde_json` turns a non-finite `f64` into `null`,
    /// and that entry then fails to decode on the next reload, wiping the
    /// whole runtime (R-5/R-9). The runtime keeps the descriptor, so the tween
    /// still drives its linked props for this session.
    fn write_tween_state(&mut self) {
        let mut entries = Vec::with_capacity(self.tweens.len());
        let mut failure: Option<(String, String)> = None;
        for (id, tween) in self.tweens.iter() {
            let descriptor = tween.descriptor();
            let finite = descriptor.duration.is_finite()
                && descriptor.bpm_division.is_finite()
                && descriptor.steps.is_finite();
            let serialized = if finite {
                serde_json::to_value(descriptor).map_err(|error| error.to_string())
            } else {
                Err("a descriptor number is not finite".to_string())
            };
            match serialized {
                Ok(value) => entries.push(value),
                Err(error) => {
                    if failure.is_none() {
                        failure = Some((
                            format!("tween:serialize:{id}"),
                            format!("engine: WARN skipping tween '{id}': {error}"),
                        ));
                    }
                }
            }
        }
        if let Some((key, message)) = failure {
            self.warn_once(key, &message);
        }
        self.state.tweens = Value::Array(entries);
    }

    // ————————————————— Expressions (WS-12) —————————————————

    /// Input id bound to a Module prop (`$props[prop].id`).
    fn module_prop_input_id(&self, module_id: &str, prop: &str) -> Option<String> {
        self.state
            .modules
            .get(module_id)?
            .dollar_props
            .get(prop)?
            .get("id")?
            .as_str()
            .map(str::to_string)
    }

    /// Input id bound to a Module meta field (`meta.<key>InputId`).
    fn module_meta_input_id(&self, module_id: &str, meta_key: &str) -> Option<String> {
        self.state
            .modules
            .get(module_id)?
            .meta
            .get(format!("{meta_key}InputId"))?
            .as_str()
            .map(str::to_string)
    }

    /// The `inputValue` for an expression: the current value at the input's
    /// `getLocation` (`utils/apply-expression.js:16`).
    fn expression_input_value(&self, input_id: &str) -> Value {
        let Some(input) = self.state.inputs.get(input_id) else {
            return Value::Null;
        };
        match &input.get_location {
            Some(path) => resolve_input_value(&self.state, &self.beats, path),
            None => Value::Null,
        }
    }

    /// Run the expression assigned to `input_id`, if any.
    ///
    /// Returns the incoming `value` unchanged when the input has no
    /// expression, when the expression throws (the previous value is kept),
    /// or when the result cannot be represented (the evaluator maps
    /// `undefined` to null, which the caller may still write — matching JS
    /// enough for prop coercion).
    fn apply_expression(&mut self, input_id: &str, value: Value) -> Value {
        if !self.expression_cache.has(input_id) {
            return value;
        }

        let input_value = self.expression_input_value(input_id);
        let osc = json!({});
        let time_ms = wall_clock_ms();

        match self
            .expression_cache
            .apply(input_id, &value, &input_value, &osc, time_ms)
        {
            Ok(Some(result)) => result,
            Ok(None) => value,
            Err(failure) => {
                self.warn_expression_failure(&failure, "runtime");
                value
            }
        }
    }

    /// Recompile the expression cache from `state.expressions`, warning once
    /// per failing assignment. Returns the failures so action handlers can
    /// reject an invalid create/update.
    pub(crate) fn rebuild_expressions(&mut self) -> Vec<ExpressionFailure> {
        let failures = self.expression_cache.rebuild(&self.state);
        for failure in &failures {
            self.warn_expression_failure(failure, "compile");
        }
        failures
    }

    pub(crate) fn remove_expression_cache_entry(&mut self, input_id: &str) {
        self.expression_cache.remove(input_id);
    }

    fn warn_expression_failure(&mut self, failure: &ExpressionFailure, kind: &str) {
        self.warn_once(
            format!("expression:{kind}:{}", failure.assignment_id),
            &format!(
                "engine: WARN expression {} {kind} failed: {}",
                failure.assignment_id, failure.message
            ),
        );
    }

    /// Push the mirror mutation `expressions/ADD_EXPRESSION` for `id`.
    fn push_expression_delta(&mut self, id: &str) {
        let Some(assignment) = self.state.expressions.get(id) else {
            return;
        };
        let value = serde_json::to_value(assignment).unwrap_or(Value::Null);
        self.deltas.push(
            "expressions/ADD_EXPRESSION",
            json!({ "assignment": value, "writeToSwap": false }),
        );
    }

    /// `expressions/create` (`expressions.js:49-89`).
    ///
    /// An expression of exactly `value` is the identity JS stores as "no
    /// assignment" (`create` returns `null`), and an invalid source is
    /// rejected the way the JS action's `throw new Error("Unable to compile
    /// Expression")` prevents the assignment from reaching the state.
    ///
    /// `writeToSwap` is accepted and ignored: the engine has no separate swap
    /// buffer for expressions, because preset loading goes through
    /// [`Store::restore`] rather than the six `loadPresetData` + `SWAP` steps.
    fn create_expression(&mut self, params: &Map<String, Value>) -> Result<Value, StoreError> {
        let action = "expressions/create";
        let input_id = required_str(params, action, "inputId")?.to_string();
        let expression = params
            .get("expression")
            .and_then(Value::as_str)
            .unwrap_or("value")
            .to_string();
        if expression.trim() == "value" {
            return Ok(Value::Null);
        }

        let id = params
            .get("id")
            .and_then(Value::as_str)
            .map(str::to_string)
            .unwrap_or_else(crate::ids::uuid_v4);

        let assignment = ExpressionAssignment {
            id: id.clone(),
            input_id,
            expression,
            evaluate_every_frame: params
                .get("evaluateEveryFrame")
                .and_then(Value::as_bool)
                .unwrap_or(false),
            extra: Map::new(),
        };
        let previous = self.state.expressions.get(&id).cloned();
        self.state.expressions.insert(id.clone(), assignment);

        let failures = self.rebuild_expressions();
        if failures.iter().any(|failure| failure.assignment_id == id) {
            // Reject like the JS action's `throw` would: leave any assignment
            // that already used this id untouched.
            match previous {
                Some(previous) => {
                    self.state.expressions.insert(id.clone(), previous);
                }
                None => {
                    self.state.expressions.shift_remove(&id);
                }
            }
            self.rebuild_expressions();
            return Ok(Value::Null);
        }

        self.push_expression_delta(&id);
        Ok(json!(id))
    }

    /// `expressions/update` (`expressions.js:91-123`).
    fn update_expression(&mut self, params: &Map<String, Value>) -> Result<Value, StoreError> {
        let action = "expressions/update";
        let id = required_str(params, action, "id")?.to_string();
        let Some(existing) = self.state.expressions.get(&id).cloned() else {
            return Err(invalid(
                action,
                format!("no expression with id {id} (update ignored)"),
            ));
        };

        let expression = params
            .get("expression")
            .and_then(Value::as_str)
            .unwrap_or("value")
            .to_string();

        if expression.trim() == "value" {
            self.state.expressions.shift_remove(&id);
            self.rebuild_expressions();
            self.deltas
                .push("expressions/REMOVE_EXPRESSION", json!({ "id": id }));
            return Ok(Value::Null);
        }

        let mut updated = existing.clone();
        updated.expression = expression;
        self.state.expressions.insert(id.clone(), updated);

        let failures = self.rebuild_expressions();
        if failures.iter().any(|failure| failure.assignment_id == id) {
            // Keep the previous expression, like the JS action throwing before
            // it mutates `existingExpression`.
            self.state.expressions.insert(id.clone(), existing);
            self.rebuild_expressions();
            return Ok(Value::Null);
        }

        self.push_expression_delta(&id);
        Ok(json!(id))
    }

    /// `expressions/updateEvaluation` (`expressions.js:125-136`).
    fn update_expression_evaluation(
        &mut self,
        params: &Map<String, Value>,
    ) -> Result<Value, StoreError> {
        let action = "expressions/updateEvaluation";
        let id = required_str(params, action, "id")?.to_string();
        let Some(mut assignment) = self.state.expressions.get(&id).cloned() else {
            return Err(invalid(
                action,
                format!("no expression with id {id} (update ignored)"),
            ));
        };

        assignment.evaluate_every_frame = params
            .get("evaluateEveryFrame")
            .and_then(Value::as_bool)
            .unwrap_or(false);
        self.state.expressions.insert(id.clone(), assignment);
        self.rebuild_expressions();
        self.push_expression_delta(&id);
        Ok(json!(id))
    }

    /// `expressions/remove` (`expressions.js:138-140`).
    fn remove_expression(&mut self, params: &Map<String, Value>) -> Result<Value, StoreError> {
        let action = "expressions/remove";
        let id = required_str(params, action, "id")?.to_string();
        self.state.expressions.shift_remove(&id);
        self.rebuild_expressions();
        self.deltas
            .push("expressions/REMOVE_EXPRESSION", json!({ "id": id }));
        Ok(Value::Null)
    }

    /// Evaluate every `evaluateEveryFrame` assignment once, after the Input
    /// Links and before the frame renders.
    ///
    /// The JS worker stores the flag but never uses it; the engine implements
    /// the documented intent. Writes go straight to the target state (never
    /// back through `updateProp`/`updateMeta`), so one input is evaluated at
    /// most once per frame and cannot recurse into itself.
    fn apply_every_frame_expressions(&mut self, now: Duration) {
        // Document order, first assignment per input wins (JS object order),
        // rather than the cache's HashMap order.
        let mut seen = std::collections::HashSet::new();
        let inputs: Vec<String> = self
            .state
            .expressions
            .values()
            .filter(|assignment| assignment.evaluate_every_frame)
            .filter(|assignment| seen.insert(assignment.input_id.clone()))
            .map(|assignment| assignment.input_id.clone())
            .collect();
        for input_id in inputs {
            let Some(input) = self.state.inputs.get(&input_id) else {
                continue;
            };
            let Some(target) = crate::input_links::link_target(&self.state, input) else {
                continue;
            };

            let current = self.expression_target_value(&target);
            let value = self.apply_expression(&input_id, current);
            // `undefined`/no value: keep the previous state. A null write would
            // wipe a prop instead of leaving it where the expression found it.
            if value.is_null() {
                continue;
            }
            self.write_expression_target(&input_id, &target, value, now);
        }
    }

    /// The current value of an expression's write target.
    fn expression_target_value(&self, target: &LinkTarget) -> Value {
        match target {
            LinkTarget::Module {
                module_id,
                prop,
                path,
            } => self
                .state
                .modules
                .get(module_id)
                .and_then(|module| prop_value(&module.props, prop, path.as_deref()).cloned())
                .unwrap_or(Value::Null),
            LinkTarget::ModuleMeta {
                module_id,
                meta_key,
            } => self
                .state
                .modules
                .get(module_id)
                .and_then(|module| module.meta.get(meta_key).cloned())
                .unwrap_or(Value::Null),
            LinkTarget::Group { group_id, key } => {
                let Some(group) = self.state.find_group(group_id) else {
                    return Value::Null;
                };
                match key.as_str() {
                    "alpha" => json!(group.alpha),
                    "hidden" => json!(group.hidden),
                    "enabled" => json!(group.enabled),
                    "clearing" => json!(group.clearing),
                    "inherit" => json!(group.inherit),
                    "pipeline" => json!(group.pipeline),
                    "compositeOperation" => json!(group.composite_operation),
                    _ => Value::Null,
                }
            }
        }
    }

    /// Write an every-frame expression result to its target and emit the
    /// corresponding mirror mutation (throttled like an Input Link write).
    fn write_expression_target(
        &mut self,
        input_id: &str,
        target: &LinkTarget,
        value: Value,
        now: Duration,
    ) {
        match target {
            LinkTarget::Module {
                module_id,
                prop,
                path,
            } => {
                let Some(module) = self.state.modules.get(module_id) else {
                    return;
                };
                let module_name = module.module_name.clone();
                let schema = self
                    .registry
                    .prop_schema(&module_name, prop)
                    .unwrap_or_default();
                let coerced = coerce_prop_value(&schema, &value);
                let unchanged = match prop_value(&module.props, prop, path.as_deref()) {
                    Some(current) => match (current.as_f64(), coerced.as_f64()) {
                        (Some(current), Some(next)) => (current - next).abs() <= LINK_DELTA_EPSILON,
                        _ => *current == coerced,
                    },
                    None => false,
                };
                if unchanged {
                    return;
                }

                let Some(module) = self.state.modules.get_mut(module_id) else {
                    return;
                };
                set_prop_value(&mut module.props, prop, path.as_deref(), coerced.clone());
                let payload = json!({
                    "moduleId": module_id,
                    "prop": prop,
                    "data": {
                        "value": coerced,
                        "type": schema.type_,
                        "path": path.clone().unwrap_or_default(),
                    },
                });
                self.record_link_delta(
                    input_id,
                    coerced.as_f64().unwrap_or(0.0),
                    "modules/UPDATE_ACTIVE_MODULE_PROP",
                    payload,
                    now,
                );
            }
            LinkTarget::ModuleMeta {
                module_id,
                meta_key,
            } => {
                let Some(module) = self.state.modules.get(module_id) else {
                    return;
                };
                if module.meta.get(meta_key) == Some(&value) {
                    return;
                }
                let value = match meta_key.as_str() {
                    "enabled" => json!(
                        value
                            .as_bool()
                            .unwrap_or_else(|| value.as_f64().is_some_and(|value| value != 0.0))
                    ),
                    _ => value,
                };
                let Some(module) = self.state.modules.get_mut(module_id) else {
                    return;
                };
                let Some(meta) = module.meta.as_object_mut() else {
                    return;
                };
                meta.insert(meta_key.clone(), value.clone());
                self.record_link_delta(
                    input_id,
                    value.as_f64().unwrap_or(0.0),
                    "modules/UPDATE_ACTIVE_MODULE_META",
                    json!({ "id": module_id, "metaKey": meta_key, "data": value }),
                    now,
                );
            }
            LinkTarget::Group { group_id, key } => {
                let Some(number) = value.as_f64() else {
                    return;
                };
                let Some(group) = self.state.find_group_mut(group_id) else {
                    return;
                };
                let applied = match key.as_str() {
                    "alpha" => {
                        group.alpha = number;
                        true
                    }
                    "hidden" => {
                        group.hidden = number != 0.0;
                        true
                    }
                    "enabled" => {
                        group.enabled = number as i64;
                        true
                    }
                    _ => false,
                };
                if !applied {
                    return;
                }
                self.record_link_delta(
                    input_id,
                    number,
                    "groups/UPDATE_GROUP_BY_KEY",
                    json!({ "groupId": group_id, "key": key, "data": value }),
                    now,
                );
            }
        }
    }

    /// Evaluate every Input Link against the current audio frame and apply the
    /// resulting writes (WS-9).
    ///
    /// `now` is a monotonic timestamp (the window loop passes its frame clock);
    /// it drives the 10 Hz delta throttle. The compositor renders from the
    /// store immediately, so props react at the full frame rate; only the UI
    /// mirror updates are throttled.
    pub fn update_input_links(&mut self, audio: &AudioFrame, now: Duration) {
        let beats = self.beats();
        let mut writes = Vec::new();
        crate::input_links::evaluate_input_links(
            &self.state,
            audio,
            &beats,
            &mut self.tweens,
            &mut self.link_smoothing,
            &mut writes,
        );
        self.apply_link_writes(writes, now);
        self.apply_every_frame_expressions(now);
    }

    /// Apply resolved writes: coerce, skip unchanged values, and emit at most
    /// one delta per input every [`LINK_DELTA_INTERVAL`].
    fn apply_link_writes(&mut self, writes: Vec<LinkWrite>, now: Duration) {
        for write in writes {
            match &write.target {
                LinkTarget::Module {
                    module_id,
                    prop,
                    path,
                } => self.apply_module_link_write(&write, module_id, prop, path.as_deref(), now),
                LinkTarget::ModuleMeta {
                    module_id,
                    meta_key,
                } => self.apply_meta_link_write(&write, module_id, meta_key, now),
                LinkTarget::Group { group_id, key } => {
                    self.apply_group_link_write(&write, group_id, key, now)
                }
            }
        }
    }

    fn apply_module_link_write(
        &mut self,
        write: &LinkWrite,
        module_id: &str,
        prop: &str,
        path: Option<&str>,
        now: Duration,
    ) {
        let Some(module) = self.state.modules.get(module_id) else {
            return;
        };
        // `modules.js:499-503`: the raw incoming value is compared with the
        // stored prop *before* `applyExpression`.
        let current = prop_value(&module.props, prop, path).cloned();
        let module_name = module.module_name.clone();
        let unchanged = current
            .as_ref()
            .and_then(Value::as_f64)
            .is_some_and(|current| (current - write.value).abs() <= LINK_DELTA_EPSILON);
        if unchanged {
            // The prop already carries the value, but the mirror may still be
            // behind: the 10 Hz throttle holds the newest delta in `pending`,
            // and a value that settles inside one interval would otherwise be
            // dropped by `clear_link_pending` — the UI slider then sticks at
            // an intermediate reading while the engine renders the final one.
            self.flush_link_mirror_current(
                &write.input_id,
                module_id,
                &module_name,
                prop,
                path,
                current,
                now,
            );
            return;
        }

        // WS-12: JS delivers link writes through `modules/updateProp`, which
        // runs `applyExpression` for the prop's input before coercion.
        let value = self.apply_expression(&write.input_id, json!(write.value));

        let Some(module) = self.state.modules.get(module_id) else {
            return;
        };
        let module_name = module.module_name.clone();
        let schema = self
            .registry
            .prop_schema(&module_name, prop)
            .unwrap_or_default();

        let coerced = coerce_prop_value(&schema, &value);

        // Skip a write the prop already carries after the expression (f32
        // tolerance): the audio frames repeat values constantly and writing
        // the same value burns no GPU time but does churn the mirror.
        let unchanged = match (
            prop_value(&module.props, prop, path),
            coerced.as_f64().filter(|_| !coerced.is_array()),
        ) {
            (Some(current), Some(next)) => current
                .as_f64()
                .is_some_and(|current| (current - next).abs() <= LINK_DELTA_EPSILON),
            (Some(current), None) => *current == coerced,
            _ => false,
        };
        if unchanged {
            self.clear_link_pending(&write.input_id);
            return;
        }

        let Some(module) = self.state.modules.get_mut(module_id) else {
            return;
        };
        set_prop_value(&mut module.props, prop, path, coerced.clone());

        let payload = json!({
            "moduleId": module_id,
            "prop": prop,
            "data": {
                "value": coerced,
                "type": schema.type_,
                "path": path.unwrap_or_default(),
            },
        });
        self.record_link_delta(
            &write.input_id,
            coerced.as_f64().unwrap_or(write.value),
            "modules/UPDATE_ACTIVE_MODULE_PROP",
            payload,
            now,
        );
    }

    /// Apply a link that targets a Module meta value (`alpha`, `enabled`, ...).
    ///
    /// `modules.js:564-590` (`updateMeta`) applies the expression and writes
    /// the value through unchanged, so no clamping happens here beyond the
    /// `enabled` boolean conversion.
    fn apply_meta_link_write(
        &mut self,
        write: &LinkWrite,
        module_id: &str,
        meta_key: &str,
        now: Duration,
    ) {
        // `modules.js:568-571`: the raw link value is compared with the stored
        // meta *before* `applyExpression` (numbers only; `enabled` is a bool in
        // state and never equal to the incoming f64).
        let Some(module) = self.state.modules.get(module_id) else {
            return;
        };
        if module
            .meta
            .get(meta_key)
            .and_then(Value::as_f64)
            .is_some_and(|current| (current - write.value).abs() <= LINK_DELTA_EPSILON)
        {
            self.clear_link_pending(&write.input_id);
            return;
        }

        // WS-12: meta links dispatch `modules/updateMeta`, which is another
        // `applyExpression` call site.
        let value = self.apply_expression(&write.input_id, json!(write.value));

        let Some(module) = self.state.modules.get(module_id) else {
            return;
        };
        let current_meta = module.meta.get(meta_key).cloned();
        let unchanged = match current_meta.as_ref() {
            Some(current) => match (current.as_f64(), value.as_f64()) {
                (Some(current), Some(next)) => (current - next).abs() <= LINK_DELTA_EPSILON,
                _ => *current == value,
            },
            None => false,
        };
        if unchanged {
            if let Some(current) = current_meta
                && let Some(number) = current.as_f64()
            {
                let payload = json!({
                    "id": module_id,
                    "metaKey": meta_key,
                    "data": current,
                });
                self.flush_link_mirror(
                    &write.input_id,
                    number,
                    "modules/UPDATE_ACTIVE_MODULE_META",
                    payload,
                    now,
                );
                return;
            }
            self.clear_link_pending(&write.input_id);
            return;
        }

        let value = match meta_key {
            "enabled" => json!(
                value
                    .as_bool()
                    .unwrap_or_else(|| value.as_f64().is_some_and(|value| value != 0.0))
            ),
            _ => value,
        };
        let Some(module) = self.state.modules.get_mut(module_id) else {
            return;
        };
        let Some(meta) = module.meta.as_object_mut() else {
            return;
        };
        meta.insert(meta_key.to_string(), value.clone());

        self.record_link_delta(
            &write.input_id,
            value.as_f64().unwrap_or(write.value),
            "modules/UPDATE_ACTIVE_MODULE_META",
            json!({ "id": module_id, "metaKey": meta_key, "data": value }),
            now,
        );
    }

    fn apply_group_link_write(
        &mut self,
        write: &LinkWrite,
        group_id: &str,
        key: &str,
        now: Duration,
    ) {
        // WS-12: group control links get the same expression treatment as the
        // `groups/updateGroupInput` action, keyed by the control's input id.
        let value = self.apply_expression(&write.input_id, json!(write.value));
        let Some(number) = value.as_f64() else {
            return;
        };

        let unchanged = key == "alpha"
            && self
                .state
                .find_group(group_id)
                .is_some_and(|group| (group.alpha - number).abs() <= LINK_DELTA_EPSILON);
        if unchanged {
            if let Some(current) = self.state.find_group(group_id).map(|group| group.alpha) {
                let payload = json!({ "groupId": group_id, "key": key, "data": current });
                self.flush_link_mirror(
                    &write.input_id,
                    current,
                    "groups/UPDATE_GROUP_BY_KEY",
                    payload,
                    now,
                );
                return;
            }
            self.clear_link_pending(&write.input_id);
            return;
        }

        let Some(group) = self.state.find_group_mut(group_id) else {
            return;
        };

        let measured = number;
        let applied = match key {
            "alpha" => {
                group.alpha = number;
                true
            }
            "hidden" => {
                group.hidden = number != 0.0;
                true
            }
            "enabled" => {
                group.enabled = number as i64;
                true
            }
            _ => false,
        };
        if !applied {
            return;
        }

        let payload = json!({ "groupId": group_id, "key": key, "data": value });
        self.record_link_delta(
            &write.input_id,
            measured,
            "groups/UPDATE_GROUP_BY_KEY",
            payload,
            now,
        );
    }

    /// Store the newest delta and push it when the throttle allows.
    fn record_link_delta(
        &mut self,
        input_id: &str,
        value: f64,
        delta_type: &'static str,
        payload: Value,
        now: Duration,
    ) {
        let entry = self
            .link_deltas
            .entry(input_id.to_string())
            .or_insert_with(|| LinkDeltaState {
                last_emit: None,
                last_value: value,
                pending: None,
            });

        let due = match entry.last_emit {
            None => true,
            Some(last) => {
                now.saturating_sub(last) >= LINK_DELTA_INTERVAL
                    && (entry.last_value - value).abs() > LINK_DELTA_EPSILON
            }
        };

        if due {
            entry.last_emit = Some(now);
            entry.last_value = value;
            entry.pending = None;
            self.deltas.push(delta_type, payload);
        } else {
            entry.pending = Some((delta_type, payload));
        }
    }

    /// Emit the current (final) value when an unchanged write hid it.
    ///
    /// Compared with the last delta the mirror actually received, so a settled
    /// value is sent at most once.
    fn flush_link_mirror(
        &mut self,
        input_id: &str,
        value: f64,
        delta_type: &'static str,
        payload: Value,
        now: Duration,
    ) {
        let Some(entry) = self.link_deltas.get_mut(input_id) else {
            return;
        };
        if (entry.last_value - value).abs() <= LINK_DELTA_EPSILON {
            entry.pending = None;
            return;
        }
        entry.last_emit = Some(now);
        entry.last_value = value;
        entry.pending = None;
        self.deltas.push(delta_type, payload);
    }

    /// [`Self::flush_link_mirror`] for a module prop: rebuilds the delta
    /// payload from the value the prop already carries.
    #[allow(clippy::too_many_arguments)]
    fn flush_link_mirror_current(
        &mut self,
        input_id: &str,
        module_id: &str,
        module_name: &str,
        prop: &str,
        path: Option<&str>,
        current: Option<Value>,
        now: Duration,
    ) {
        let Some(current) = current else {
            self.clear_link_pending(input_id);
            return;
        };
        let Some(number) = current.as_f64() else {
            self.clear_link_pending(input_id);
            return;
        };
        let schema = self
            .registry
            .prop_schema(module_name, prop)
            .unwrap_or_default();
        let payload = json!({
            "moduleId": module_id,
            "prop": prop,
            "data": {
                "value": current,
                "type": schema.type_,
                "path": path.unwrap_or_default(),
            },
        });
        self.flush_link_mirror(
            input_id,
            number,
            "modules/UPDATE_ACTIVE_MODULE_PROP",
            payload,
            now,
        );
    }

    /// Drop a throttled delta whose value the store already carries again.
    fn clear_link_pending(&mut self, input_id: &str) {
        if let Some(entry) = self.link_deltas.get_mut(input_id) {
            entry.pending = None;
        }
    }

    /// Emit any deltas the throttle held back. Called when the engine is about
    /// to snapshot/save, so the renderer mirror sees the final link values
    /// (and the final engine-owned meter bands, WS-9).
    pub fn flush_link_deltas(&mut self) {
        for entry in self.link_deltas.values_mut() {
            let Some((delta_type, payload)) = entry.pending.take() else {
                continue;
            };
            self.deltas.push(delta_type, payload);
        }

        if let Some(payload) = self.engine_meter.pending.take() {
            self.deltas.push("meyda/SET_BANDS", payload);
        }
    }

    // ————————————————— Snapshot / restore —————————————————

    /// The six-key preset document plus `version` and the render order.
    ///
    /// `renderOrder` is the `groupIndexRenderOrder` getter's output
    /// (`groups.js:111-123`) — indices into `groups` with the Gallery group
    /// moved last. It is metadata for the UI/debugging, not part of the preset
    /// format; [`Store::restore`] ignores it.
    pub fn snapshot(&self) -> Value {
        self.preset_document(self.state.tweens.clone(), None)
    }

    /// Assemble the snapshot document from a caller-supplied `tweens` slot.
    ///
    /// The periodic save passes a copy prepared by
    /// [`clone_snapshot_slot`] so a large tween array does not force a second
    /// serial copy on the output frame thread.
    fn preset_document(&self, tweens: Value, frames_presented: Option<u64>) -> Value {
        let mut preset = create_preset_from_state_with_tweens(&self.state, tweens);
        if let Value::Object(map) = &mut preset {
            map.insert("version".to_string(), json!(SNAPSHOT_VERSION));
            map.insert(
                "renderOrder".to_string(),
                json!(self.state.group_index_render_order()),
            );
            if let Some(frames) = frames_presented {
                // `framesPresented` lives in `_engine` rather than in the
                // preset so a Scene saved from this document never carries
                // engine bookkeeping.
                map.insert(
                    ENGINE_SIDECAR_KEY.to_string(),
                    json!({ "framesPresented": frames }),
                );
            }
        }
        preset
    }

    /// The full mirror-relevant state for a late-joining UI: the preset
    /// document plus the Scene list, performance config and seeding metadata.
    ///
    /// Sent as `state/sync` to each newly connected client: the engine seeds
    /// default Scenes (and can mutate state) before the renderer's socket
    /// client exists, so deltas alone would leave the UI mirror stale.
    pub fn sync_state(&self) -> Value {
        let mut snapshot = self.snapshot();
        if let Value::Object(map) = &mut snapshot {
            // The legacy worker registered module definitions locally; in
            // engine mode nothing does, so the Gallery (and any surface that
            // reads `state.modules.registered[name].meta`) is empty without
            // this map. Sent once per connection, not per delta.
            map.insert("registered".into(), self.registry.registered_modules());
            map.insert("scenes".into(), json!(self.scenes.scenes));
            map.insert("performance".into(), self.scenes.performance.clone());
            map.insert("defaultsSeeded".into(), json!(self.scenes.defaults_seeded));
            map.insert(
                "defaultsVersion".into(),
                json!(self.scenes.defaults_version),
            );
            map.insert(
                "seededDefaultScenes".into(),
                json!(self.scenes.seeded_default_scenes),
            );
            map.insert("appliedSceneId".into(), json!(self.applied_scene_id));
            // Engine-owned Output Windows are runtime state, like the Scene
            // list: a late joiner sees the windows that are actually open.
            map.insert("windows".into(), self.windows.specs_json());
        }
        snapshot
    }

    /// The on-disk snapshot: [`Store::snapshot`] plus the engine sidecar.
    ///
    /// `framesPresented` lives in `_engine` rather than in the preset so a
    /// Scene saved from this document never carries engine bookkeeping.
    pub fn snapshot_with_engine(&self, frames_presented: u64) -> Value {
        self.preset_document(
            clone_snapshot_slot(&self.state.tweens),
            Some(frames_presented),
        )
    }

    /// Queue the snapshot for a background document build, serialise and
    /// atomic write.
    ///
    /// The output frame thread's periodic crash-resilience save must not spend
    /// a large-state `serde_json` document build, serialisation or the file
    /// write in its frame. Only a typed state clone and the channel send happen
    /// here; the writer turns that into the preset document and writes it.
    /// Returns an error only when the request cannot be queued (the writer
    /// thread could not start or has stopped); the worker logs the first
    /// write failure it hits. Use [`Self::save_snapshot_blocking`] when the
    /// caller needs the file on return (explicit Save, quit, headless/tests).
    pub fn save_snapshot(&self, path: &Path, frames_presented: u64) -> io::Result<()> {
        let payload = SnapshotPayload::Deferred {
            state: Box::new(self.state.clone_for_snapshot()),
            tweens: clone_snapshot_slot(&self.state.tweens),
            frames_presented: Some(frames_presented),
        };
        self.with_snapshot_writer(|writer| writer.submit(path.to_path_buf(), payload))
    }

    /// Write the snapshot through the same background writer and wait for the
    /// worker's completion ack, so older queued periodic work has already run
    /// (or been superseded) and the file is on disk on return.
    pub fn save_snapshot_blocking(&self, path: &Path, frames_presented: u64) -> io::Result<()> {
        let snapshot = self.snapshot_with_engine(frames_presented);
        self.with_snapshot_writer(|writer| {
            writer.submit_blocking(path.to_path_buf(), SnapshotPayload::Ready(snapshot))
        })
    }

    /// Lazily start the writer, then run `submit` while its lock is held.
    fn with_snapshot_writer<T>(
        &self,
        submit: impl FnOnce(&SnapshotWriter) -> io::Result<T>,
    ) -> io::Result<T> {
        let mut writer = self
            .snapshot_writer
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        if writer.is_none() {
            *writer = Some(SnapshotWriter::new()?);
        }
        submit(writer.as_ref().expect("snapshot writer is initialized"))
    }

    /// Replace the state from a preset/snapshot document
    /// (`load_preset_into_state`).
    ///
    /// Pending deltas are discarded: replaying pre-restore mutations into the
    /// mirror after its state has been replaced would resurrect stale objects.
    /// There is no "replace everything" delta in the M2 protocol; the UI
    /// re-reads `state/snapshot` after a restore (documented gap).
    ///
    /// The performance runtime is reset with the Groups it pointed at: a
    /// restore drops the live Groups/Modules a Scene or crossfade was using, so
    /// row runtimes, row transitions, the whole-scene transition and the
    /// applied-Scene stamp would all reference dead ids. They are cleared
    /// outright (a crossfade cannot be completed — its Groups are already gone)
    /// and the rows implied by the restored Groups are re-published, so the
    /// mirror does not keep drawing fades for objects that no longer exist.
    /// Forward-compatibility for restored snapshots.
    ///
    /// Registries grow synthetic props (the `quality` enum on ISF and
    /// Point10 modules, so the UI/presets can keep a Control row for value).
    /// A saved `engine-state.json`/`*.movd` written before such a prop
    /// existed has no `quality` in the module's `props`, and the Inspector
    /// renders no Quality row for the module. This walks every restored
    /// module and merges the registry defaults in (additive only — no saved
    /// value is replaced), minting the missing Inputs and `$props`
    /// descriptors exactly like `modules/makeActiveModule`.
    fn merge_restored_default_props(&mut self) {
        let ids: Vec<String> = self.state.modules.keys().cloned().collect();
        for module_id in ids {
            let Some(module) = self.state.modules.get(&module_id) else {
                continue;
            };
            let is_gallery = module
                .meta
                .get("isGallery")
                .and_then(Value::as_bool)
                .unwrap_or(false);
            if is_gallery {
                // JS skips Inputs for gallery tiles; restoring them would
                // mint inputs nothing reads.
                continue;
            }
            let module_name = module.module_name.clone();
            let Some(defaults) = self.registry.default_props(&module_name) else {
                continue;
            };
            let Some(defaults_obj) = defaults.as_object() else {
                continue;
            };
            let missing: Vec<(String, Value)> = defaults_obj
                .iter()
                .filter(|(key, _)| {
                    !module
                        .props
                        .as_object()
                        .is_some_and(|p| p.contains_key(*key))
                })
                .map(|(key, value)| (key.clone(), value.clone()))
                .collect();

            for (prop, default_value) in missing {
                let schema = self.registry.prop_schema(&module_name, &prop);
                let input_id = crate::ids::uuid_v4();
                let input = Input {
                    id: input_id.clone(),
                    type_: "action".to_string(),
                    data: json!({ "moduleId": module_id, "prop": prop }),
                    get_location: Some(format!(
                        "modules.active[\"{module_id}\"].props[\"{prop}\"]"
                    )),
                    location: Some("modules/updateProp".to_string()),
                };
                self.insert_module_input(input);

                if let Some(schema) = &schema {
                    for key in modv_engine::inputs::data_type_input_keys(&schema.type_) {
                        let input = Input {
                            id: format!("{input_id}-{key}"),
                            type_: "action".to_string(),
                            data: json!({
                                "moduleId": module_id,
                                "prop": prop,
                                "path": format!("[{key}]"),
                            }),
                            get_location: Some(format!(
                                "modules.active[\"{module_id}\"].props[\"{prop}\"][\"{key}\"]"
                            )),
                            location: Some("modules/updateProp".to_string()),
                        };
                        self.insert_module_input(input);
                    }
                }

                if let Some(module) = self.state.modules.get_mut(&module_id) {
                    if let Some(props) = module.props.as_object_mut() {
                        props.insert(prop.clone(), default_value.clone());
                    }
                    if let Some(dollar) = module.dollar_props.as_object_mut() {
                        let mut descriptor = Map::new();
                        if let Some(schema) = &schema {
                            descriptor.insert("type".to_string(), json!(schema.type_));
                            if let Some(min) = schema.min {
                                descriptor.insert("min".to_string(), json!(min));
                            }
                            if let Some(max) = schema.max {
                                descriptor.insert("max".to_string(), json!(max));
                            }
                        }
                        descriptor.insert("default".to_string(), default_value);
                        descriptor.insert("id".to_string(), json!(input_id));
                        dollar.insert(prop, Value::Object(descriptor));
                    }
                }
            }
        }
    }

    pub fn restore(&mut self, preset: &Value) -> Result<(), StoreError> {
        // Migrate historical `Point10 <Name>` references to their canonical
        // `Plane9 <Name>` names before loading, so the re-save writes the new
        // name. The alias table lives in `modv-renderers::point10`; the walk is
        // idempotent and touches only alias strings.
        let mut preset = preset.clone();
        modv_renderers::point10::rename_legacy_scene_names(&mut preset);
        // One-time Colour Key compatibility: a legacy document cannot express
        // the app-side `defaultCompositeOperation`, so its `normal` (or absent)
        // blend would hide the key's removed pixels. Migrate before loading.
        crate::module_registry::migrate_legacy_colour_key_document(&mut preset);
        load_preset_into_state(&mut self.state, &preset)?;
        // Persisted stacks may predate stamps or carry a Vec order that
        // desynced from the displayed Layers (Vec-swapping ^/v). Stamp and
        // reorder once on load so the flattened visual order is canonical
        // for render, inheritance, and the next save alike.
        self.state.canonicalize_group_order();
        // A saved snapshot carries whatever props existed when it was saved,
        // so registry-injected props (e.g. the synthetic `quality` enum on
        // ISF/Point10 modules) are missing from it. Merge them in — additive
        // only, seeded with the registry default — and mint the Inputs the
        // Inspector needs, mirroring `modules/makeActiveModule`.
        self.merge_restored_default_props();
        self.deltas.drain();
        // Link smoothing/throttle state belongs to the replaced inputs.
        self.link_smoothing.clear();
        self.link_deltas.clear();
        // Retargeting belongs to the Scene apply history this preset replaces.
        self.retired_inputs.clear();
        // A capture request belongs to Groups the restore just replaced.
        self.pending_transition_capture = None;

        // Performance bookkeeping (R-29): drop the runtimes/crossfades rather
        // than finalise them, and tell the mirror so it clears its row-progress
        // meters and its transitioning flag.
        let had_row_progress = !self.performance.row_transitions.is_empty();
        let had_transition = self.performance.transition.is_some();
        self.performance.rows.clear();
        self.performance.row_transitions.clear();
        self.performance.transition = None;
        self.performance.progress_emit_elapsed = 0.0;
        self.applied_scene_id = None;
        if had_row_progress {
            self.deltas.push("scenes/CLEAR_ALL_ROW_PROGRESS", json!({}));
        }
        if had_transition {
            self.deltas.push("scenes/SET_TRANSITIONING", json!(false));
        }

        // Re-emit the active rows from the post-restore Groups: the preset may
        // still carry `sceneId`/`sceneRow` stamps, and whatever it does not
        // carry must not leave the mirror pointing at the deleted ids.
        self.deltas
            .push("scenes/SET_ACTIVE_ROWS", self.live_scene_rows());

        self.reload_tweens();
        // WS-12: preset/Scene documents carry expression source text; compile
        // it after the inputs/modules it targets are in state.
        self.rebuild_expressions();
        Ok(())
    }

    /// Load a snapshot file into the state (startup path).
    ///
    /// Returns `Ok(false)` when the file is absent; a malformed document is an
    /// error so a corrupt snapshot is reported instead of silently starting
    /// empty.
    pub fn restore_from_file(&mut self, path: &Path) -> io::Result<bool> {
        let bytes = match fs::read(path) {
            Ok(bytes) => bytes,
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(false),
            Err(error) => return Err(error),
        };
        let value: Value = serde_json::from_slice(&bytes).map_err(io::Error::other)?;
        self.restore(&value).map_err(io::Error::other)?;
        Ok(true)
    }

    /// Log `message` at most once per `key`.
    pub(crate) fn warn_once(&mut self, key: String, message: &str) {
        if self.warned.insert(key) {
            eprintln!("{message}");
        }
    }
}

/// One queued snapshot write for the background snapshot worker.
enum SnapshotJob {
    Write {
        path: PathBuf,
        payload: SnapshotPayload,
        /// `Some` for an explicit save that waits for the worker to report the
        /// actual write result; `None` for a periodic save.
        ack: Option<std::sync::mpsc::Sender<io::Result<()>>>,
    },
    Shutdown,
}

/// Snapshot data handed to the writer.
///
/// Periodic saves hand over a cloned [`EngineState`] and let the worker build
/// the preset document; explicit saves build it synchronously because the
/// caller is already waiting for the file.
enum SnapshotPayload {
    Ready(Value),
    Deferred {
        state: Box<EngineState>,
        tweens: Value,
        frames_presented: Option<u64>,
    },
}

impl SnapshotPayload {
    /// Build the preset document (on the worker for [`Self::Deferred`]).
    fn build(self) -> Value {
        match self {
            Self::Ready(snapshot) => snapshot,
            Self::Deferred {
                state,
                tweens,
                frames_presented,
            } => {
                let mut preset = create_preset_from_state_with_tweens(&state, tweens);
                if let Value::Object(map) = &mut preset {
                    map.insert("version".to_string(), json!(SNAPSHOT_VERSION));
                    map.insert(
                        "renderOrder".to_string(),
                        json!(state.group_index_render_order()),
                    );
                    if let Some(frames) = frames_presented {
                        map.insert(
                            ENGINE_SIDECAR_KEY.to_string(),
                            json!({ "framesPresented": frames }),
                        );
                    }
                }
                preset
            }
        }
    }
}

/// Test-only per-writer hook type: pause or observe a periodic job immediately
/// before its real write without installing any process-global hook.
#[cfg(test)]
type BeforeWrite = Arc<dyn Fn(&Path, &Value) + Send + Sync>;

/// The output frame thread's handle to the snapshot writer thread.
///
/// The periodic crash-resilience save must not build the preset document,
/// pretty-serialise it or write it on the frame thread; the caller hands over a
/// typed state clone (plus the large tween slot) and queues it here.
struct SnapshotWriter {
    jobs: std::sync::mpsc::Sender<SnapshotJob>,
    thread: Option<std::thread::JoinHandle<()>>,
}

impl SnapshotWriter {
    fn new() -> io::Result<Self> {
        let (jobs, rx) = std::sync::mpsc::channel();
        let thread = std::thread::Builder::new()
            .name("modv-snapshot".to_string())
            .spawn(move || {
                #[cfg(test)]
                run_snapshot_writer(&rx, Arc::new(|_path: &Path, _snapshot: &Value| {}));
                #[cfg(not(test))]
                run_snapshot_writer(&rx);
            })?;
        Ok(Self {
            jobs,
            thread: Some(thread),
        })
    }

    /// Test-only per-writer seam: pause or observe a job immediately before
    /// its real write without installing any process-global hook.
    #[cfg(test)]
    fn with_before_write(before_write: BeforeWrite) -> io::Result<Self> {
        let (jobs, rx) = std::sync::mpsc::channel();
        let thread = std::thread::Builder::new()
            .name("modv-snapshot".to_string())
            .spawn(move || run_snapshot_writer(&rx, before_write))?;
        Ok(Self {
            jobs,
            thread: Some(thread),
        })
    }

    /// A non-owning test handle connected to this writer's queue. It lets a
    /// thread-local `Store` exercise the real blocking API without requiring
    /// the Boa-backed `Store` itself to be `Send` or `Sync`.
    #[cfg(test)]
    fn connected_test_handle(&self) -> Self {
        Self {
            jobs: self.jobs.clone(),
            thread: None,
        }
    }

    fn submit(&self, path: PathBuf, payload: SnapshotPayload) -> io::Result<()> {
        self.jobs
            .send(SnapshotJob::Write {
                path,
                payload,
                ack: None,
            })
            .map_err(io::Error::other)
    }

    /// Queue an explicit save and block until the writer reports the actual
    /// result. The job goes through the same FIFO queue as the periodic saves,
    /// so no older queued write can land after it.
    fn submit_blocking(&self, path: PathBuf, payload: SnapshotPayload) -> io::Result<()> {
        let (ack, result) = std::sync::mpsc::channel();
        self.jobs
            .send(SnapshotJob::Write {
                path,
                payload,
                ack: Some(ack),
            })
            .map_err(io::Error::other)?;
        result.recv().map_err(|_| {
            io::Error::new(
                io::ErrorKind::BrokenPipe,
                "snapshot writer stopped before acknowledging the save",
            )
        })?
    }
}

impl Drop for SnapshotWriter {
    /// Shut the worker down and join it. The channel is FIFO, so every write
    /// queued before the shutdown marker is still written before the join
    /// returns and the store is dropped.
    fn drop(&mut self) {
        #[cfg(test)]
        if self.thread.is_some() {
            // A test-only connected handle shares the job sender but does not
            // own the worker, so dropping it must not shut that worker down.
            let _ = self.jobs.send(SnapshotJob::Shutdown);
        }
        #[cfg(not(test))]
        let _ = self.jobs.send(SnapshotJob::Shutdown);
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

/// Build, serialise and atomically write queued snapshots until told to stop.
///
/// Coalescing: each drained batch keeps only the newest periodic snapshot. A
/// blocking save is never dropped, and any periodic snapshot older than it is
/// superseded (writing an older frame after the explicit save would regress the
/// file). On shutdown, still-pending blocking saves are acked with an error so
/// their callers cannot hang, and the newest coalesced periodic snapshot is
/// still flushed before the worker exits.
fn run_snapshot_writer(
    jobs: &std::sync::mpsc::Receiver<SnapshotJob>,
    #[cfg(test)] before_write: BeforeWrite,
) {
    let mut warned = false;
    loop {
        let Ok(first) = jobs.recv() else {
            break;
        };
        let mut batch = vec![first];
        batch.extend(jobs.try_iter());

        let mut to_run: Vec<SnapshotJob> = Vec::new();
        let mut pending_periodic: Option<SnapshotJob> = None;
        let mut shutdown = false;
        for job in batch {
            match job {
                SnapshotJob::Shutdown => shutdown = true,
                SnapshotJob::Write { ack: Some(_), .. } => {
                    if shutdown {
                        ack_snapshot_error(job);
                    } else {
                        // The explicit save supersedes every older periodic
                        // snapshot still waiting in this batch.
                        pending_periodic = None;
                        to_run.push(job);
                    }
                }
                SnapshotJob::Write { ack: None, .. } => {
                    if !shutdown {
                        pending_periodic = Some(job);
                    }
                }
            }
        }

        if shutdown {
            for job in to_run.drain(..) {
                ack_snapshot_error(job);
            }
            for job in jobs.try_iter() {
                ack_snapshot_error(job);
            }
            // Do not break yet: the newest periodic write coalesced before
            // the shutdown marker still has to reach disk before the join
            // returns.
        }
        if let Some(job) = pending_periodic {
            to_run.push(job);
        }

        for job in to_run {
            let SnapshotJob::Write { path, payload, ack } = job else {
                continue;
            };
            // The periodic path hands over typed state; this is where the
            // (potentially large) preset document is built, off the frame
            // thread.
            let snapshot = payload.build();
            // The test seam pauses/observes the periodic writer; explicit
            // saves are logged by their own caller and must not be paused.
            #[cfg(test)]
            if ack.is_none() {
                before_write(&path, &snapshot);
            }
            let result = write_snapshot_atomically(&path, &snapshot);
            if let Err(error) = &result
                && ack.is_none()
                && !warned
            {
                // The frame thread already moved on; report the first failure
                // once so a read-only userData directory is still diagnosable.
                warned = true;
                eprintln!(
                    "engine: WARN could not save snapshot {}: {error}",
                    path.display()
                );
            }
            if let Some(ack) = ack {
                let _ = ack.send(result);
            }
        }

        if shutdown {
            break;
        }
    }
}

/// Report a shutdown error to a queued blocking save (periodic jobs are
/// dropped silently).
fn ack_snapshot_error(job: SnapshotJob) {
    if let SnapshotJob::Write { ack: Some(ack), .. } = job {
        let _ = ack.send(Err(io::Error::new(
            io::ErrorKind::BrokenPipe,
            "snapshot writer shut down before the save completed",
        )));
    }
}

/// Serialise `snapshot` and write it atomically (unique tmp file + rename),
/// the behaviour shared by the blocking path and the background worker.
///
/// The temporary name is unique per process and call (`create_new`), so
/// concurrent writers to the same destination never share a scratch file. A
/// failed write or rename removes the temporary file instead of leaving it
/// behind.
fn write_snapshot_atomically(path: &Path, snapshot: &Value) -> io::Result<()> {
    static TEMP_SEQUENCE: AtomicU64 = AtomicU64::new(0);

    let payload = serde_json::to_vec_pretty(snapshot).map_err(io::Error::other)?;
    let file_name = path.file_name().map_or_else(
        || "snapshot".to_string(),
        |name| name.to_string_lossy().into_owned(),
    );
    let sequence = TEMP_SEQUENCE.fetch_add(1, Ordering::Relaxed);
    let tmp = path.with_file_name(format!(
        ".{file_name}.{}.{sequence}.tmp",
        std::process::id()
    ));

    let result = (|| {
        let mut file = fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&tmp)?;
        file.write_all(&payload)?;
        drop(file);
        fs::rename(&tmp, path)
    })();
    if result.is_err() {
        let _ = fs::remove_file(&tmp);
    }
    result
}

/// Copy a snapshot slot for hand-off to the background writer.
///
/// A large `tweens` array is a deep `serde_json::Value` tree; cloning it
/// serially on the output frame thread costs longer than a frame. Splitting the
/// array's entries across scoped clone threads keeps the periodic save's
/// hand-off short while producing exactly the same document. Small values (and
/// non-array slots, which are bounded in practice) take the plain clone.
/// Measured on a synthetic 40 000-entry debug fixture: a plain clone costs
/// ~60 ms (over the former 50 ms test budget), the scoped split ~25 ms.
fn clone_snapshot_slot(value: &Value) -> Value {
    const MIN_PARALLEL_ENTRIES: usize = 1024;
    const MAX_CLONE_THREADS: usize = 16;

    let Some(entries) = value.as_array() else {
        return value.clone();
    };
    let workers = std::thread::available_parallelism()
        .map_or(1, std::num::NonZeroUsize::get)
        .min(MAX_CLONE_THREADS);
    if workers < 2 || entries.len() < MIN_PARALLEL_ENTRIES {
        return value.clone();
    }

    let mut parts: Vec<Vec<Value>> = Vec::with_capacity(workers);
    std::thread::scope(|scope| {
        let handles: Vec<_> = entries
            .chunks(entries.len().div_ceil(workers))
            .map(|chunk| scope.spawn(move || chunk.to_vec()))
            .collect();
        for handle in handles {
            parts.push(handle.join().expect("snapshot clone thread panicked"));
        }
    });
    Value::Array(parts.into_iter().flatten().collect())
}

/// Push `entry` onto a bounded history stack, dropping its oldest entry.
fn push_history(stack: &mut Vec<Value>, entry: Value) {
    if stack.len() >= HISTORY_LIMIT {
        stack.remove(0);
    }
    stack.push(entry);
}

/// Append or replace a tween descriptor in the opaque `tweens` slot.
fn push_tween_json(tweens: &mut Value, tween: Value) {
    let id = tween.get("id").and_then(Value::as_str).map(str::to_string);
    match tweens {
        Value::Array(entries) => {
            if let Some(id) = &id
                && let Some(existing) = entries
                    .iter_mut()
                    .find(|entry| entry.get("id").and_then(Value::as_str) == Some(id.as_str()))
            {
                *existing = tween;
                return;
            }
            entries.push(tween);
        }
        Value::Object(map) => {
            if let Some(entries) = map.get_mut("tweens") {
                push_tween_json(entries, tween);
            } else if let Some(id) = id {
                map.insert(id, tween);
            }
        }
        _ => {
            *tweens = Value::Array(vec![tween]);
        }
    }
}

/// Split `state.tweens` into `(fallback id, descriptor)` pairs.
///
/// Accepts the same shapes the tween crate does (an array of descriptors, the
/// live id-keyed map, or the `{ tweens: ... }` worker root); the fallback id is
/// the map key, used when an entry carries no `id` of its own.
fn tween_state_entries(value: &Value) -> Vec<(Option<String>, Value)> {
    match value {
        Value::Array(entries) => entries.iter().map(|entry| (None, entry.clone())).collect(),
        Value::Object(map) => match map.get("tweens") {
            Some(inner) => tween_state_entries(inner),
            None => map
                .iter()
                .map(|(key, entry)| (Some(key.clone()), entry.clone()))
                .collect(),
        },
        _ => Vec::new(),
    }
}

/// Every tween id `state.tweens` lists, in any of its accepted shapes.
fn tween_state_ids(value: &Value) -> HashSet<String> {
    tween_state_entries(value)
        .into_iter()
        .filter_map(|(key, entry)| {
            entry
                .get("id")
                .and_then(Value::as_str)
                .map(str::to_string)
                .or(key)
        })
        .collect()
}

/// `data: [[...]]` JSON → the descriptor's rows.
fn value_to_rows(data: &[Value]) -> Vec<Vec<f64>> {
    data.iter()
        .map(|row| {
            row.as_array()
                .map(|values| {
                    values
                        .iter()
                        .filter_map(Value::as_f64)
                        .collect::<Vec<f64>>()
                })
                .unwrap_or_default()
        })
        .collect()
}

/// `framesPresented` from a snapshot document's `_engine` sidecar.
pub fn frames_presented_in(snapshot: &Value) -> Option<u64> {
    snapshot
        .get(ENGINE_SIDECAR_KEY)
        .and_then(|engine| engine.get("framesPresented"))
        .and_then(Value::as_u64)
}

// ————————————————— Helpers —————————————————

/// Payload keys consumed by [`Store::create_group`]; everything else is kept on
/// the Group as an unknown key, mirroring the JS shallow spread.
const CREATE_GROUP_KEYS: &[&str] = &[
    "id",
    "name",
    "hidden",
    "modules",
    "enabled",
    "alpha",
    "inherit",
    "inheritFrom",
    "pipeline",
    "clearing",
    "compositeOperation",
    "sceneId",
    "sceneRow",
    "transitionGhost",
    "drawToCanvasId",
    "alphaInputId",
    "enabledInputId",
    "clearingInputId",
    "inheritInputId",
    "compositeOperationInputId",
    "pipelineInputId",
    // Action arguments, never Group properties (`groups.js:130-138`).
    "writeToSwap",
    "readFromSwap",
    // Passed to `outputs/getAuxillaryOutput`, not stored on the Group.
    "reactToResize",
    "context",
];

/// The metadata of a known module, matching the JS construction order in
/// `modules.js:247-359`: registry meta, then the JS defaults for
/// name/alpha/enabled, then the caller's `moduleMeta`. `compositeOperation`
/// defaults to the registry's `defaultCompositeOperation` (an app-side field
/// that lets Colour Key replace the canvas with `copy`) and falls back to the
/// JS `normal`.
fn known_module_meta(
    registry_meta: Map<String, Value>,
    module_meta: &Map<String, Value>,
    is_gallery: bool,
) -> Value {
    // A registry may declare a module-specific default blend (Colour Key
    // replaces the canvas with `copy`); the JS default `normal` applies when it
    // does not.
    let default_composite_operation = registry_meta
        .get("defaultCompositeOperation")
        .cloned()
        .unwrap_or_else(|| json!("normal"));
    let mut meta = registry_meta;

    meta.insert("alpha".to_string(), json!(1));
    meta.insert("enabled".to_string(), json!(false));
    meta.insert(
        "compositeOperation".to_string(),
        default_composite_operation,
    );

    // Caller-supplied meta wins (`modules.js:350-359`).
    for (key, value) in module_meta {
        meta.insert(key.clone(), value.clone());
    }
    meta.insert("isGallery".to_string(), json!(is_gallery));

    Value::Object(meta)
}

fn invalid(action: &str, detail: impl Into<String>) -> StoreError {
    StoreError::InvalidPayload {
        action: action.to_string(),
        detail: detail.into(),
    }
}

fn required_str<'a>(
    params: &'a Map<String, Value>,
    action: &str,
    key: &str,
) -> Result<&'a str, StoreError> {
    params
        .get(key)
        .and_then(Value::as_str)
        .ok_or_else(|| invalid(action, format!("missing string \"{key}\"")))
}

fn unknown_keys(params: &Map<String, Value>, known: &[&str]) -> Map<String, Value> {
    params
        .iter()
        .filter(|(key, _)| !known.contains(&key.as_str()))
        .map(|(key, value)| (key.clone(), value.clone()))
        .collect()
}

/// Interpret a JSON value as a boolean with a fallback for the shapes the UI
/// sends (`true`, `1`, `"true"`).
fn bool_value(value: &Value, fallback: bool) -> bool {
    value
        .as_bool()
        .or_else(|| value.as_f64().map(|number| number != 0.0))
        .or_else(|| value.as_str().map(|text| text == "true" || text == "1"))
        .unwrap_or(fallback)
}

fn bool_field(params: &Map<String, Value>, key: &str) -> Option<bool> {
    params.get(key).map(|value| bool_value(value, false))
}

fn optional_bool(params: &Map<String, Value>, key: &str) -> Option<bool> {
    params.get(key).map(|value| bool_value(value, false))
}

fn number_value(value: &Value, fallback: f64) -> f64 {
    value.as_f64().unwrap_or(fallback)
}

fn number_field(params: &Map<String, Value>, key: &str) -> Option<f64> {
    params.get(key).and_then(Value::as_f64)
}

/// A finite `f32` from a JSON value (`None` for absent/NaN/±∞).
fn finite_f32(value: Option<&Value>) -> Option<f32> {
    value.and_then(Value::as_f64).and_then(|number| {
        let converted = number as f32;
        converted.is_finite().then_some(converted)
    })
}

/// A scalar audio feature: absent → `None`; present but invalid → `Some(0)`.
fn scalar_field(value: Option<&Value>) -> Option<f32> {
    value.map(|value| finite_f32(Some(value)).unwrap_or(0.0))
}

/// A fixed-length `f32` array; a different length is ignored entirely.
fn fixed_f32_array<const N: usize>(value: Option<&Value>) -> Option<[f32; N]> {
    let entries = value?.as_array()?;
    if entries.len() != N {
        return None;
    }
    let mut out = [0.0; N];
    for (slot, entry) in out.iter_mut().zip(entries) {
        *slot = finite_f32(Some(entry)).unwrap_or(0.0);
    }
    Some(out)
}

/// A `f32` array of up to `N` entries, padded/truncated to `N`.
fn padded_f32_array<const N: usize>(value: Option<&Value>) -> Option<[f32; N]> {
    let entries = value?.as_array()?;
    let mut out = [0.0; N];
    for (slot, entry) in out.iter_mut().zip(entries) {
        *slot = finite_f32(Some(entry)).unwrap_or(0.0);
    }
    Some(out)
}

/// A `u8` array of up to `N` entries, clamped to `0..=255` and padded.
fn padded_u8_array<const N: usize>(value: Option<&Value>) -> Option<[u8; N]> {
    let entries = value?.as_array()?;
    let mut out = [0u8; N];
    for (slot, entry) in out.iter_mut().zip(entries) {
        let number = entry
            .as_f64()
            .filter(|number| number.is_finite())
            .unwrap_or(0.0);
        *slot = number.clamp(0.0, 255.0) as u8;
    }
    Some(out)
}

/// Read `props[prop]` or the value at `path` inside `props[prop]`.
/// Wall-clock milliseconds, the value JS passes as `time` (`Date.now()`).
fn wall_clock_ms() -> f64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_secs_f64() * 1000.0)
        .unwrap_or(0.0)
}

fn prop_value<'a>(props: &'a Value, prop: &str, path: Option<&str>) -> Option<&'a Value> {
    let mut current = props.get(prop)?;
    let Some(path) = path else {
        return Some(current);
    };
    for segment in parse_path(path) {
        current = match segment {
            PathSegment::Key(key) => current.get(key)?,
            PathSegment::Index(index) => current.get(index)?,
        };
    }
    Some(current)
}

fn int_value(value: &Value, fallback: i64) -> i64 {
    value
        .as_i64()
        .or_else(|| value.as_f64().map(|number| number as i64))
        .or_else(|| value.as_bool().map(i64::from))
        .unwrap_or(fallback)
}

fn int_field(params: &Map<String, Value>, key: &str) -> Option<i64> {
    params
        .get(key)
        .map(|value| int_value(value, GROUP_DISABLED))
}

fn string_value(value: &Value, fallback: &str) -> String {
    value
        .as_str()
        .map(str::to_string)
        .unwrap_or_else(|| fallback.to_string())
}

fn optional_string(params: &Map<String, Value>, key: &str) -> Option<String> {
    params.get(key).and_then(Value::as_str).map(str::to_string)
}

fn optional_usize(params: &Map<String, Value>, key: &str) -> Option<usize> {
    params
        .get(key)
        .and_then(Value::as_u64)
        .map(|value| value as usize)
}

fn string_array_value(value: &Value) -> Option<Vec<String>> {
    value.as_array().map(|entries| {
        entries
            .iter()
            .filter_map(Value::as_str)
            .map(str::to_string)
            .collect()
    })
}

fn string_array_field(params: &Map<String, Value>, key: &str) -> Option<Vec<String>> {
    params.get(key).and_then(string_array_value)
}

/// Serialise a value, falling back to `null` for the impossible failure.
pub(crate) fn json_value(value: &impl serde::Serialize) -> Value {
    serde_json::to_value(value).unwrap_or(Value::Null)
}

/// Serialise a live module for the renderer/mirror.
///
/// [`ModuleInstance::status`] is skipped when empty (the preset shape), but a
/// live JS module always carries `$status: []` (`modules.js:251-258`) and the
/// mirror's `ADD_ACTIVE_MODULE` payload must match the object the UI expects.
pub(crate) fn module_json(module: &ModuleInstance) -> Value {
    let mut value = json_value(module);
    if let Value::Object(map) = &mut value {
        map.entry("$status".to_string())
            .or_insert_with(|| json!([]));
    }
    value
}

/// Set `props[prop]` (optionally at a nested `path`) inside a prop bag.
///
/// The JS mutation writes `props[prop] = value`, or `lodash.set(props[prop],
/// path, value)` when a path is present (`modules.js:865-877`). Paths are
/// produced by `dataTypes.js` inputs as `[key]` / `[index]` selectors.
pub(crate) fn set_prop_value(props: &mut Value, prop: &str, path: Option<&str>, value: Value) {
    if !props.is_object() {
        *props = Value::Object(Map::new());
    }
    let Some(object) = props.as_object_mut() else {
        return;
    };

    match path {
        Some(path) => {
            let entry = object
                .entry(prop.to_string())
                .or_insert_with(|| Value::Object(Map::new()));
            set_json_path(entry, path, value);
        }
        None => {
            object.insert(prop.to_string(), value);
        }
    }
}

/// One segment of a lodash-style property path.
#[derive(Clone, Debug, PartialEq, Eq)]
enum PathSegment {
    /// Object key.
    Key(String),
    /// Array index.
    Index(usize),
}

/// Parse `"a.b"`, `"[0]"`, `"[0].x"`, `"[1][2]"` into segments.
fn parse_path(path: &str) -> Vec<PathSegment> {
    let mut segments = Vec::new();
    let mut key = String::new();
    let mut chars = path.chars().peekable();

    while let Some(character) = chars.next() {
        match character {
            '.' => {
                if !key.is_empty() {
                    segments.push(PathSegment::Key(std::mem::take(&mut key)));
                }
            }
            '[' => {
                if !key.is_empty() {
                    segments.push(PathSegment::Key(std::mem::take(&mut key)));
                }
                let mut inside = String::new();
                for next in chars.by_ref() {
                    if next == ']' {
                        break;
                    }
                    inside.push(next);
                }
                // `[0]` is an array index; `[key]` is the object-key form the
                // texture data types use (`dataTypes.js` inputs are `[${key}]`).
                if let Ok(index) = inside.parse::<usize>() {
                    segments.push(PathSegment::Index(index));
                } else if !inside.is_empty() {
                    segments.push(PathSegment::Key(inside));
                }
            }
            other => key.push(other),
        }
    }
    if !key.is_empty() {
        segments.push(PathSegment::Key(key));
    }
    segments
}

/// Apply `value` at `path` inside `root`, creating containers as needed.
fn set_json_path(root: &mut Value, path: &str, value: Value) {
    set_segments(root, &parse_path(path), value);
}

fn set_segments(root: &mut Value, segments: &[PathSegment], value: Value) {
    let Some((first, rest)) = segments.split_first() else {
        *root = value;
        return;
    };

    match first {
        PathSegment::Key(key) => {
            if !root.is_object() {
                *root = Value::Object(Map::new());
            }
            if let Value::Object(map) = root {
                let entry = map.entry(key.clone()).or_insert(Value::Null);
                set_segments(entry, rest, value);
            }
        }
        PathSegment::Index(index) => {
            if !root.is_array() {
                *root = Value::Array(Vec::new());
            }
            if let Value::Array(entries) = root {
                while entries.len() <= *index {
                    entries.push(Value::Null);
                }
                set_segments(&mut entries[*index], rest, value);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use modv_engine::preset::create_preset_from_state;
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::{Barrier, mpsc};

    const MAX_OSC_MESSAGES_PER_FRAME: usize = 256;
    const OSC_QUEUE_CAPACITY: usize = 1024;

    struct SnapshotTestDirCleanup(PathBuf);

    impl Drop for SnapshotTestDirCleanup {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    fn snapshot_test_dir(label: &str) -> PathBuf {
        let nonce = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .expect("clock is after the epoch")
            .as_nanos();
        let dir = std::env::temp_dir().join(format!("modv-{label}-{}-{nonce}", std::process::id()));
        fs::create_dir_all(&dir).expect("snapshot test directory");
        dir
    }

    fn store_with_group(name: &str) -> (Store, String) {
        let mut store = Store::new();
        let group = store
            .dispatch("groups/createGroup", json!({ "name": name }))
            .expect("createGroup dispatches");
        let id = group["id"].as_str().expect("id").to_string();
        (store, id)
    }

    fn loopback_osc_server(store: &mut Store) -> Option<String> {
        match store.dispatch("osc/createServer", json!({ "port": 0 })) {
            Ok(created) => created["id"].as_str().map(str::to_string),
            Err(err) => {
                eprintln!("skipping OSC store test: {err}");
                None
            }
        }
    }

    fn gallery_group() -> Value {
        json!({
            "id": "gallery-id",
            "name": GALLERY_GROUP_NAME,
            "hidden": false,
            "modules": ["gallery-module"],
            "enabled": 1,
            "alpha": 1,
            "inherit": true,
            "inheritFrom": -1,
            "pipeline": false,
            "clearing": false,
            "compositeOperation": "normal",
        })
    }

    fn plain_group(id: &str, name: &str) -> Value {
        json!({
            "id": id,
            "name": name,
            "hidden": false,
            "modules": [],
            "enabled": 1,
            "alpha": 1,
            "inherit": true,
            "inheritFrom": -1,
            "pipeline": false,
            "clearing": false,
            "compositeOperation": "normal",
        })
    }

    #[test]
    fn create_group_defaults_and_insertion() {
        let mut store = Store::new();
        let group = store
            .dispatch("groups/createGroup", json!({}))
            .expect("createGroup dispatches");

        assert_eq!(group["name"], json!("New Group"));
        assert_eq!(group["modules"], json!([]));
        assert_eq!(group["enabled"], json!(GROUP_DISABLED));
        assert_eq!(group["alpha"], json!(1));
        assert_eq!(group["hidden"], json!(false));
        assert_eq!(group["inherit"], json!(true));
        assert_eq!(group["inheritFrom"], json!(-1));
        assert_eq!(group["pipeline"], json!(false));
        assert_eq!(group["clearing"], json!(false));
        assert_eq!(group["compositeOperation"], json!("normal"));
        let id = group["id"].as_str().expect("id is a string");
        assert_eq!(id.len(), 36, "UUID v4 length");
        assert_eq!(store.state().groups.len(), 1);
        assert_eq!(store.state().groups[0].id, id);
    }

    #[test]
    fn create_group_accepts_arguments_and_keeps_unknown_keys() {
        let mut store = Store::new();
        let group = store
            .dispatch(
                "groups/createGroup",
                json!({
                    "id": "fixed-id",
                    "name": "Effects",
                    "enabled": 1,
                    "alpha": 0.5,
                    "inherit": false,
                    "inheritFrom": "other-group",
                    "pipeline": true,
                    "clearing": true,
                    "compositeOperation": "multiply",
                    "modules": ["m1"],
                    "reactToResize": false,
                    "writeToSwap": true,
                    "futureKey": {"nested": [1, 2]},
                }),
            )
            .expect("createGroup dispatches");

        assert_eq!(group["id"], json!("fixed-id"));
        assert_eq!(group["enabled"], json!(1));
        assert_eq!(group["alpha"], json!(0.5));
        assert_eq!(group["inherit"], json!(false));
        assert_eq!(group["inheritFrom"], json!("other-group"));
        assert_eq!(group["pipeline"], json!(true));
        assert_eq!(group["clearing"], json!(true));
        assert_eq!(group["compositeOperation"], json!("multiply"));
        assert_eq!(group["modules"], json!(["m1"]));
        // Action arguments are not Group properties; unknown keys survive.
        assert!(group.get("reactToResize").is_none());
        assert!(group.get("writeToSwap").is_none());
        assert_eq!(group["futureKey"], json!({"nested": [1, 2]}));
    }

    #[test]
    fn create_group_with_existing_id_returns_existing_group() {
        let mut store = Store::new();
        let first = store
            .dispatch("groups/createGroup", json!({"id": "g1", "name": "A"}))
            .expect("createGroup dispatches");
        let second = store
            .dispatch("groups/createGroup", json!({"id": "g1", "name": "B"}))
            .expect("createGroup dispatches");

        assert_eq!(first, second);
        assert_eq!(store.state().groups.len(), 1);
        assert_eq!(store.state().groups[0].name, "A");
    }

    /// `groups.js:174-197`: each Group control owns an input bound to
    /// `groups/UPDATE_GROUP_BY_KEY`, stamped on the Group as `<name>InputId`.
    const GROUP_CONTROL_KEYS: [(&str, &str); 6] = [
        ("alpha", "alphaInputId"),
        ("enabled", "enabledInputId"),
        ("clearing", "clearingInputId"),
        ("inherit", "inheritInputId"),
        ("compositeOperation", "compositeOperationInputId"),
        ("pipeline", "pipelineInputId"),
    ];

    #[test]
    fn create_group_mints_the_six_control_inputs() {
        let mut store = Store::new();
        store.drain_deltas();
        let group = store
            .dispatch("groups/createGroup", json!({ "name": "Effects" }))
            .expect("createGroup dispatches");
        let group_id = group["id"].as_str().expect("id").to_string();

        let mut minted: Vec<String> = Vec::new();
        for (control, key) in GROUP_CONTROL_KEYS {
            let input_id = group[key]
                .as_str()
                .unwrap_or_else(|| panic!("{key} stamped on the group"));
            minted.push(input_id.to_string());
            let input = store
                .state()
                .inputs
                .get(input_id)
                .unwrap_or_else(|| panic!("{key} input exists"));
            assert_eq!(input.type_, "commit", "{key}");
            assert_eq!(
                input.location.as_deref(),
                Some("groups/UPDATE_GROUP_BY_KEY"),
                "{key}"
            );
            assert_eq!(input.data["groupId"], json!(group_id), "{key}");
            assert_eq!(input.data["key"], json!(control), "{key}");
            assert!(input.get_location.is_none(), "{key}");
        }
        minted.sort();
        minted.dedup();
        assert_eq!(minted.len(), 6, "the minted ids are distinct");

        // The inputs are dispatched before ADD_GROUP, matching the JS
        // action's `inputs/addInput` calls before the group commit.
        let deltas = store.drain_deltas();
        assert_eq!(deltas.len(), 7);
        for delta in &deltas[..6] {
            assert_eq!(delta.r#type, "inputs/ADD_INPUT");
        }
        assert_eq!(deltas[6].r#type, "groups/ADD_GROUP");
    }

    #[test]
    fn create_group_reuses_supplied_control_input_ids() {
        let mut store = Store::new();
        let group = store
            .dispatch(
                "groups/createGroup",
                json!({
                    "id": "g-1",
                    "name": "Effects",
                    "alphaInputId": "supplied-alpha",
                    "pipelineInputId": null,
                }),
            )
            .expect("createGroup dispatches");

        // A pre-supplied id is trusted verbatim (the preset/Scene reload
        // paths supply them); the engine never mints a second input for it.
        assert_eq!(group["alphaInputId"], json!("supplied-alpha"));
        assert!(!store.state().inputs.contains_key("supplied-alpha"));
        // JS only mints for `undefined` ids: a present-but-null id is kept,
        // not replaced with a fresh input.
        assert!(group.get("pipelineInputId").is_none());
        // The remaining four controls are minted.
        assert_eq!(store.state().inputs.len(), 4);
        for key in [
            "enabledInputId",
            "clearingInputId",
            "inheritInputId",
            "compositeOperationInputId",
        ] {
            let input_id = group[key]
                .as_str()
                .unwrap_or_else(|| panic!("{key} minted"));
            assert!(
                store.state().inputs.contains_key(input_id),
                "{key} input registered"
            );
        }
    }

    #[test]
    fn created_group_inputs_survive_the_preset_round_trip() {
        let mut store = Store::new();
        let group = store
            .dispatch("groups/createGroup", json!({ "name": "Effects" }))
            .expect("createGroup dispatches");
        let group_id = group["id"].as_str().expect("id").to_string();
        let alpha_input_id = group["alphaInputId"]
            .as_str()
            .expect("alpha input id")
            .to_string();

        let preset = create_preset_from_state(store.state());
        let saved = &preset["groups"][0];
        assert_eq!(saved["id"], json!(group_id));
        assert_eq!(saved["alphaInputId"], json!(alpha_input_id));
        let inputs = preset["inputs"]["inputs"].as_object().expect("inputs map");
        for (_, key) in GROUP_CONTROL_KEYS {
            let input_id = group[key]
                .as_str()
                .unwrap_or_else(|| panic!("{key} stamped"));
            assert!(inputs.contains_key(input_id), "{key} input persisted");
        }

        // Restoring the preset keeps the saved ids instead of minting
        // duplicates (the JS load path never re-runs createGroup).
        let mut restored = Store::new();
        restored.restore(&preset).expect("restore dispatches");
        let group = restored
            .state()
            .find_group(&group_id)
            .expect("group restored");
        assert_eq!(
            group.alpha_input_id.as_deref(),
            Some(alpha_input_id.as_str())
        );
        assert_eq!(restored.state().inputs.len(), 6);
    }

    #[test]
    fn update_group_by_key_sets_typed_fields() {
        let (mut store, id) = store_with_group("Group");
        for (key, value) in [
            ("name", json!("Renamed")),
            ("hidden", json!(true)),
            ("enabled", json!(1)),
            ("alpha", json!(0.25)),
            ("inherit", json!(false)),
            ("pipeline", json!(true)),
            ("clearing", json!(true)),
            ("compositeOperation", json!("lighter")),
        ] {
            store
                .dispatch(
                    "groups/UPDATE_GROUP_BY_KEY",
                    json!({"groupId": id, "key": key, "value": value}),
                )
                .expect("update dispatches");
        }

        let group = store.state().find_group(&id).expect("group exists");
        assert_eq!(group.name, "Renamed");
        assert!(group.hidden);
        assert_eq!(group.enabled, 1);
        assert_eq!(group.alpha, 0.25);
        assert!(!group.inherit);
        assert!(group.pipeline);
        assert!(group.clearing);
        assert_eq!(group.composite_operation, "lighter");
    }

    #[test]
    fn update_group_by_key_inherit_from_number_and_string() {
        let (mut store, id) = store_with_group("Group");
        store
            .dispatch(
                "groups/UPDATE_GROUP_BY_KEY",
                json!({"groupId": id, "key": "inheritFrom", "value": "group-b"}),
            )
            .expect("update dispatches");
        assert_eq!(
            store.state().find_group(&id).unwrap().inherit_from,
            InheritFrom::Group("group-b".to_string())
        );

        store
            .dispatch(
                "groups/UPDATE_GROUP_BY_KEY",
                json!({"groupId": id, "key": "inheritFrom", "data": -1}),
            )
            .expect("update dispatches");
        assert_eq!(
            store.state().find_group(&id).unwrap().inherit_from,
            InheritFrom::Previous(-1)
        );
    }

    #[test]
    fn update_group_by_key_unknown_key_goes_to_extra() {
        let (mut store, id) = store_with_group("Group");
        store
            .dispatch(
                "groups/UPDATE_GROUP_BY_KEY",
                json!({"groupId": id, "key": "futureThing", "value": {"a": 1}}),
            )
            .expect("update dispatches");

        let group = store.state().find_group(&id).unwrap();
        assert_eq!(group.extra.get("futureThing"), Some(&json!({"a": 1})));
        // The unknown key round-trips through the preset document.
        let saved = store.snapshot();
        assert_eq!(saved["groups"][0]["futureThing"], json!({"a": 1}));
    }

    #[test]
    fn update_group_by_key_missing_group_is_a_noop() {
        let mut store = Store::new();
        let result = store
            .dispatch(
                "groups/UPDATE_GROUP_BY_KEY",
                json!({"groupId": "nope", "key": "alpha", "value": 0.5}),
            )
            .expect("no-op dispatches");
        assert_eq!(result, Value::Null);
        assert_eq!(store.pending_delta_count(), 0);
    }

    #[test]
    fn add_and_remove_module_to_group() {
        let (mut store, id) = store_with_group("Group");
        store
            .dispatch(
                "groups/ADD_MODULE_TO_GROUP",
                json!({"groupId": id, "moduleId": "m1"}),
            )
            .expect("add dispatches");
        store
            .dispatch(
                "groups/ADD_MODULE_TO_GROUP",
                json!({"groupId": id, "moduleId": "m0", "position": 0}),
            )
            .expect("add dispatches");
        assert_eq!(
            store.state().find_group(&id).unwrap().modules,
            vec!["m0".to_string(), "m1".to_string()]
        );

        store
            .dispatch(
                "groups/REMOVE_MODULE_FROM_GROUP",
                json!({"groupId": id, "moduleId": "m1"}),
            )
            .expect("remove dispatches");
        assert_eq!(
            store.state().find_group(&id).unwrap().modules,
            vec!["m0".to_string()]
        );
    }

    #[test]
    fn remove_module_from_group_unknown_is_a_noop() {
        let (mut store, id) = store_with_group("Group");
        store.drain_deltas(); // discard the fixture's createGroup delta
        let result = store
            .dispatch(
                "groups/REMOVE_MODULE_FROM_GROUP",
                json!({"groupId": id, "moduleId": "missing"}),
            )
            .expect("no-op dispatches");
        assert_eq!(result, Value::Null);
        assert_eq!(store.pending_delta_count(), 0);
    }

    #[test]
    fn update_group_merges_every_supplied_key_and_emits_the_delta() {
        let (mut store, id) = store_with_group("Effects");
        store.drain_deltas();

        store
            .dispatch(
                "groups/UPDATE_GROUP",
                json!({
                    "groupId": id,
                    "data": { "alpha": 0.42, "enabled": 0, "name": "Renamed" }
                }),
            )
            .expect("UPDATE_GROUP dispatches");

        let group = store.state().find_group(&id).expect("group");
        assert!((group.alpha - 0.42).abs() < 1e-9);
        assert_eq!(group.enabled, 0);
        assert_eq!(group.name, "Renamed");
        let deltas = store.drain_deltas();
        assert_eq!(deltas.len(), 1);
        assert_eq!(deltas[0].r#type, "groups/UPDATE_GROUP");
        assert_eq!(deltas[0].payload["groupId"], json!(id));
    }

    #[test]
    fn meyda_smoothing_ids_are_minted_and_removable() {
        // The Input Config smoothing slider dispatches this action and stores
        // the returned id in the link args. It used to hit the wildcard and
        // return Null, which dropped the smoothing arguments (the slider did
        // nothing in engine mode).
        let mut store = Store::new();
        let first = store
            .dispatch("meyda/getSmoothingId", json!({}))
            .expect("getSmoothingId dispatches");
        let second = store
            .dispatch("meyda/getSmoothingId", json!({}))
            .expect("getSmoothingId dispatches");
        let first = first.as_str().expect("id is a string").to_string();
        let second = second.as_str().expect("id is a string").to_string();
        assert_eq!(first.len(), 36);
        assert_ne!(first, second);

        store
            .dispatch("meyda/removeSmoothingId", json!(first))
            .expect("removeSmoothingId accepts the id string");
    }

    #[test]
    fn update_group_coerces_numeric_checkbox_flags() {
        // `Group.vue`'s Checkbox emits `1`/`0`, not booleans; the typed Group
        // and the compositor need real flags (ticking Clearing/Pipeline
        // otherwise failed to decode and snapped back).
        let (mut store, id) = store_with_group("Effects");
        store.drain_deltas();

        store
            .dispatch(
                "groups/UPDATE_GROUP",
                json!({ "groupId": id, "data": { "clearing": 1, "pipeline": 1 } }),
            )
            .expect("numeric flags dispatch");

        let group = store.state().find_group(&id).expect("group");
        assert!(group.clearing);
        assert!(group.pipeline);
        let deltas = store.drain_deltas();
        assert_eq!(deltas[0].r#type, "groups/UPDATE_GROUP");
        assert_eq!(deltas[0].payload["data"]["clearing"], json!(true));
        assert_eq!(deltas[0].payload["data"]["pipeline"], json!(true));

        store
            .dispatch(
                "groups/UPDATE_GROUP",
                json!({ "groupId": id, "data": { "clearing": 0, "pipeline": 0 } }),
            )
            .expect("numeric flags dispatch");
        let group = store.state().find_group(&id).expect("group");
        assert!(!group.clearing);
        assert!(!group.pipeline);
    }

    #[test]
    fn update_meta_coerces_checkbox_enabled_to_a_boolean() {
        let mut store = Store::new();
        let module = store
            .dispatch("modules/makeActiveModule", json!({"moduleName": "Bands"}))
            .expect("makeActiveModule dispatches");
        let id = module["$id"].as_str().unwrap().to_string();
        store.drain_deltas();

        store
            .dispatch(
                "modules/UPDATE_ACTIVE_MODULE_META",
                json!({ "id": id, "metaKey": "enabled", "data": 1 }),
            )
            .expect("numeric enabled dispatches");
        assert_eq!(store.state().modules[&id].meta["enabled"], json!(true));
        let deltas = store.drain_deltas();
        assert_eq!(deltas[0].payload["data"], json!(true));

        store
            .dispatch(
                "modules/UPDATE_ACTIVE_MODULE_META",
                json!({ "id": id, "metaKey": "enabled", "data": 0 }),
            )
            .expect("numeric enabled dispatches");
        assert_eq!(store.state().modules[&id].meta["enabled"], json!(false));
    }

    #[test]
    fn update_group_name_renames_and_emits_the_update_delta() {
        let (mut store, id) = store_with_group("Effects");
        store.drain_deltas();

        store
            .dispatch(
                "groups/updateGroupName",
                json!({ "groupId": id, "name": "Background" }),
            )
            .expect("updateGroupName dispatches");

        assert_eq!(
            store.state().find_group(&id).expect("group").name,
            "Background"
        );
        let deltas = store.drain_deltas();
        assert_eq!(deltas[0].r#type, "groups/UPDATE_GROUP");
        assert_eq!(deltas[0].payload["data"]["name"], json!("Background"));
    }

    #[test]
    fn replace_group_modules_reorders_the_group() {
        let (mut store, id) = store_with_group("Effects");
        store.drain_deltas();

        store
            .dispatch(
                "groups/REPLACE_GROUP_MODULES",
                json!({ "groupId": id, "modules": ["b", "a"] }),
            )
            .expect("REPLACE_GROUP_MODULES dispatches");

        assert_eq!(
            store.state().find_group(&id).expect("group").modules,
            vec!["b".to_string(), "a".to_string()]
        );
        let deltas = store.drain_deltas();
        assert_eq!(deltas[0].r#type, "groups/REPLACE_GROUP_MODULES");
    }

    /// A store with one Group whose module list is `modules`.
    fn store_with_modules(name: &str, modules: &[&str]) -> (Store, String) {
        let (mut store, id) = store_with_group(name);
        store
            .dispatch(
                "groups/REPLACE_GROUP_MODULES",
                json!({ "groupId": id, "modules": modules }),
            )
            .expect("REPLACE_GROUP_MODULES dispatches");
        store.drain_deltas();
        (store, id)
    }

    /// Two Groups with their own module lists.
    fn two_groups_with_modules(first: &[&str], second: &[&str]) -> (Store, String, String) {
        let (mut store, first_id) = store_with_modules("Background", first);
        let created = store
            .dispatch("groups/createGroup", json!({ "name": "Effects" }))
            .expect("createGroup dispatches");
        let second_id = created["id"].as_str().expect("id").to_string();
        store
            .dispatch(
                "groups/REPLACE_GROUP_MODULES",
                json!({ "groupId": second_id, "modules": second }),
            )
            .expect("REPLACE_GROUP_MODULES dispatches");
        store.drain_deltas();
        (store, first_id, second_id)
    }

    fn group_modules(store: &Store, group_id: &str) -> Vec<String> {
        store
            .state()
            .find_group(group_id)
            .expect("group")
            .modules
            .clone()
    }

    #[test]
    fn move_module_down_within_a_group() {
        let (mut store, group_id) = store_with_modules("Effects", &["a", "b", "c"]);

        store
            .dispatch(
                "groups/MOVE_MODULE",
                json!({
                    "moduleId": "a",
                    "fromGroupId": group_id,
                    "toGroupId": group_id,
                    "toIndex": 2,
                }),
            )
            .expect("MOVE_MODULE dispatches");

        assert_eq!(group_modules(&store, &group_id), ["b", "c", "a"]);
        let deltas = store.drain_deltas();
        assert_eq!(deltas.len(), 1, "one mirror delta: {deltas:?}");
        assert_eq!(deltas[0].r#type, "groups/REPLACE_GROUP_MODULES");
        assert_eq!(
            deltas[0].payload,
            json!({ "groupId": group_id, "modules": ["b", "c", "a"] })
        );
    }

    #[test]
    fn move_module_up_within_a_group() {
        let (mut store, group_id) = store_with_modules("Effects", &["a", "b", "c"]);

        store
            .dispatch(
                "groups/MOVE_MODULE",
                json!({
                    "moduleId": "c",
                    "fromGroupId": group_id,
                    "toGroupId": group_id,
                    "toIndex": 0,
                }),
            )
            .expect("MOVE_MODULE dispatches");

        assert_eq!(group_modules(&store, &group_id), ["c", "a", "b"]);
    }

    #[test]
    fn move_module_to_its_own_position_is_a_noop() {
        let (mut store, group_id) = store_with_modules("Effects", &["a", "b", "c"]);

        store
            .dispatch(
                "groups/MOVE_MODULE",
                json!({
                    "moduleId": "b",
                    "fromGroupId": group_id,
                    "toGroupId": group_id,
                    "toIndex": 1,
                }),
            )
            .expect("MOVE_MODULE dispatches");

        assert_eq!(group_modules(&store, &group_id), ["a", "b", "c"]);
        assert!(
            store.drain_deltas().is_empty(),
            "an already-in-place module emits no delta"
        );
    }

    #[test]
    fn move_module_between_groups_inserts_at_the_index() {
        let (mut store, background, effects) = two_groups_with_modules(&["a", "b"], &["c", "d"]);

        store
            .dispatch(
                "groups/MOVE_MODULE",
                json!({
                    "moduleId": "b",
                    "fromGroupId": background,
                    "toGroupId": effects,
                    "toIndex": 1,
                }),
            )
            .expect("MOVE_MODULE dispatches");

        assert_eq!(group_modules(&store, &background), ["a"]);
        assert_eq!(group_modules(&store, &effects), ["c", "b", "d"]);
        let deltas = store.drain_deltas();
        assert_eq!(deltas.len(), 2, "source then target: {deltas:?}");
        assert_eq!(
            deltas[0],
            Mutation {
                r#type: "groups/REPLACE_GROUP_MODULES".to_string(),
                payload: json!({ "groupId": background, "modules": ["a"] }),
            }
        );
        assert_eq!(
            deltas[1],
            Mutation {
                r#type: "groups/REPLACE_GROUP_MODULES".to_string(),
                payload: json!({ "groupId": effects, "modules": ["c", "b", "d"] }),
            }
        );
    }

    #[test]
    fn move_module_between_groups_appends_and_clamps() {
        let (mut store, background, effects) = two_groups_with_modules(&["a", "b"], &["c"]);

        store
            .dispatch(
                "groups/MOVE_MODULE",
                json!({
                    "moduleId": "a",
                    "fromGroupId": background,
                    "toGroupId": effects,
                    "toIndex": 99,
                }),
            )
            .expect("MOVE_MODULE dispatches");

        assert_eq!(group_modules(&store, &background), ["b"]);
        assert_eq!(
            group_modules(&store, &effects),
            ["c", "a"],
            "an out-of-range index appends"
        );
    }

    #[test]
    fn move_module_unknown_group_or_module_is_a_noop() {
        let (mut store, group_id) = store_with_modules("Effects", &["a"]);

        store
            .dispatch(
                "groups/MOVE_MODULE",
                json!({
                    "moduleId": "a",
                    "fromGroupId": group_id,
                    "toGroupId": "missing-group",
                    "toIndex": 0,
                }),
            )
            .expect("an unknown target Group is tolerated");
        store
            .dispatch(
                "groups/MOVE_MODULE",
                json!({
                    "moduleId": "missing-module",
                    "fromGroupId": group_id,
                    "toGroupId": group_id,
                    "toIndex": 0,
                }),
            )
            .expect("an unknown Module is tolerated");

        assert_eq!(group_modules(&store, &group_id), ["a"]);
        assert!(
            store.drain_deltas().is_empty(),
            "neither no-op emits a delta"
        );
    }

    #[test]
    fn move_module_cleans_up_duplicate_ids() {
        // A mirror-restored Group can contain the same id twice; moving the
        // module must not leave a second copy behind in either Group.
        let (mut store, background, effects) =
            two_groups_with_modules(&["a", "a", "b"], &["c", "a"]);

        store
            .dispatch(
                "groups/MOVE_MODULE",
                json!({
                    "moduleId": "a",
                    "fromGroupId": background,
                    "toGroupId": effects,
                    "toIndex": 0,
                }),
            )
            .expect("MOVE_MODULE dispatches");

        assert_eq!(group_modules(&store, &background), ["b"]);
        assert_eq!(group_modules(&store, &effects), ["a", "c"]);
    }

    #[test]
    fn move_module_validates_its_payload() {
        let (mut store, group_id) = store_with_modules("Effects", &["a"]);

        for payload in [
            json!({ "fromGroupId": group_id, "toGroupId": group_id, "toIndex": 0 }),
            json!({ "moduleId": "a", "toGroupId": group_id, "toIndex": 0 }),
            json!({ "moduleId": "a", "fromGroupId": group_id, "toIndex": 0 }),
            json!({ "moduleId": "a", "fromGroupId": group_id, "toGroupId": group_id }),
        ] {
            let error = store
                .dispatch("groups/MOVE_MODULE", payload)
                .expect_err("an incomplete payload is refused");
            assert!(
                matches!(error, StoreError::InvalidPayload { .. }),
                "unexpected error: {error:?}"
            );
        }
    }

    #[test]
    fn move_module_alias_uses_the_same_handler() {
        let (mut store, group_id) = store_with_modules("Effects", &["a", "b"]);

        store
            .dispatch(
                "groups/moveModule",
                json!({
                    "moduleId": "a",
                    "fromGroupId": group_id,
                    "toGroupId": group_id,
                    "toIndex": 1,
                }),
            )
            .expect("moveModule dispatches");

        assert_eq!(group_modules(&store, &group_id), ["b", "a"]);
        let deltas = store.drain_deltas();
        assert_eq!(deltas[0].r#type, "groups/REPLACE_GROUP_MODULES");
    }

    #[test]
    fn remove_group_cleans_its_inputs_and_removes_it() {
        let (mut store, id) = store_with_group("Effects");
        // createGroup mints the six control inputs (`groups.js:174-197`);
        // removeGroup must clean all of them up with the Group.
        assert_eq!(store.state().inputs.len(), 6);
        store.drain_deltas();

        store
            .dispatch("groups/removeGroup", json!({ "groupId": id }))
            .expect("removeGroup dispatches");

        assert!(store.state().find_group(&id).is_none());
        assert!(store.state().inputs.is_empty());
        let deltas = store.drain_deltas();
        assert!(
            deltas
                .iter()
                .any(|delta| delta.r#type == "groups/REMOVE_GROUP")
        );
        assert!(
            deltas
                .iter()
                .filter(|delta| delta.r#type == "inputs/REMOVE_INPUT")
                .count()
                == 6,
            "each control input gets its own REMOVE_INPUT delta"
        );
    }

    #[test]
    fn remove_group_drops_its_modules_from_state_and_presets() {
        let (mut store, group_id) = store_with_group("Effects");
        let module = store
            .dispatch("modules/makeActiveModule", json!({"moduleName": "Bands"}))
            .expect("makeActiveModule dispatches");
        let module_id = module["$id"].as_str().expect("module id").to_string();
        store
            .dispatch(
                "groups/ADD_MODULE_TO_GROUP",
                json!({"groupId": group_id, "moduleId": module_id}),
            )
            .expect("module added to the group");
        assert!(store.state().modules.contains_key(&module_id));

        let mut module_input_ids: Vec<String> = module["$props"]
            .as_object()
            .expect("$props object")
            .values()
            .filter_map(|descriptor| descriptor.get("id").and_then(Value::as_str))
            .map(str::to_string)
            .collect();
        for key in ["alpha", "enabled", "compositeOperation"] {
            module_input_ids.push(
                module["meta"][format!("{key}InputId")]
                    .as_str()
                    .unwrap_or_else(|| panic!("{key} input id"))
                    .to_string(),
            );
        }
        store.drain_deltas();

        store
            .dispatch("groups/removeGroup", json!({ "groupId": group_id }))
            .expect("removeGroup dispatches");

        assert!(store.state().find_group(&group_id).is_none());
        assert!(
            !store.state().modules.contains_key(&module_id),
            "the removed Group's Module must not survive in state.modules"
        );
        for input_id in &module_input_ids {
            assert!(
                !store.state().inputs.contains_key(input_id),
                "the Module's input {input_id} must be cleaned up"
            );
        }
        let preset = create_preset_from_state(store.state());
        assert!(
            preset["modules"].get(&module_id).is_none(),
            "the removed Group's Module must not be written into the next preset"
        );

        let deltas = store.drain_deltas();
        assert!(deltas.iter().any(|delta| {
            delta.r#type == "modules/REMOVE_ACTIVE_MODULE"
                && delta.payload["moduleId"] == json!(module_id)
        }));
        assert!(
            deltas
                .iter()
                .any(|delta| delta.r#type == "groups/REMOVE_GROUP")
        );
    }

    #[test]
    fn replace_groups_preserves_the_gallery_group() {
        let mut store = Store::new();
        store
            .dispatch(
                "groups/REPLACE_GROUPS",
                json!({"groups": [gallery_group()]}),
            )
            .expect("replace dispatches");
        store
            .dispatch(
                "groups/REPLACE_GROUPS",
                json!({"groups": [plain_group("a", "Effects"), plain_group("b", "Foreground")]}),
            )
            .expect("replace dispatches");

        let names: Vec<&str> = store
            .state()
            .groups
            .iter()
            .map(|group| group.name.as_str())
            .collect();
        assert_eq!(names, vec!["Effects", "Foreground", GALLERY_GROUP_NAME]);
    }

    #[test]
    fn replace_groups_without_an_existing_gallery_keeps_the_incoming_list() {
        let mut store = Store::new();
        store
            .dispatch(
                "groups/REPLACE_GROUPS",
                json!({"groups": [plain_group("a", "Effects")]}),
            )
            .expect("replace dispatches");
        assert_eq!(store.state().groups.len(), 1);
        assert_eq!(store.state().groups[0].name, "Effects");
    }

    #[test]
    fn replace_groups_delta_carries_the_final_list_including_the_gallery() {
        let mut store = Store::new();
        store
            .dispatch(
                "groups/createGroup",
                json!({"id": "gallery", "name": GALLERY_GROUP_NAME}),
            )
            .expect("createGroup dispatches");
        store.drain_deltas();

        store
            .dispatch(
                "groups/REPLACE_GROUPS",
                json!({"groups": [plain_group("a", "Effects")]}),
            )
            .expect("replace dispatches");

        let deltas: Vec<Value> = store
            .drain_deltas()
            .into_iter()
            .map(|mutation| serde_json::to_value(mutation).unwrap())
            .collect();
        assert_eq!(deltas.len(), 1);
        assert_eq!(deltas[0]["type"], json!("groups/REPLACE_GROUPS"));
        let groups = deltas[0]["payload"]["groups"].as_array().unwrap();
        assert_eq!(groups.len(), 2);
        assert_eq!(groups[0]["id"], json!("a"));
        assert_eq!(groups[1]["name"], json!(GALLERY_GROUP_NAME));
    }

    #[test]
    fn make_active_module_creates_prop_and_meta_inputs() {
        let mut store = Store::new();
        store.drain_deltas();
        let module = store
            .dispatch("modules/makeActiveModule", json!({"moduleName": "Bands"}))
            .expect("makeActiveModule dispatches");
        let id = module["$id"].as_str().expect("module id").to_string();
        let props = module["$props"].as_object().expect("$props object");
        assert!(!props.is_empty(), "Bands owns prop descriptors");

        for (prop, descriptor) in props {
            let input_id = descriptor["id"]
                .as_str()
                .unwrap_or_else(|| panic!("{prop} has an input id"));
            let input = store
                .state()
                .inputs
                .get(input_id)
                .unwrap_or_else(|| panic!("{prop} input exists"));
            assert_eq!(input.data["moduleId"], json!(id));
            assert_eq!(input.data["prop"], json!(prop));
            assert_eq!(
                input.get_location.as_deref(),
                Some(format!("modules.active[\"{id}\"].props[\"{prop}\"]").as_str())
            );
        }

        for key in ["alpha", "enabled", "compositeOperation"] {
            let input_id = module["meta"]
                .get(format!("{key}InputId"))
                .and_then(Value::as_str)
                .unwrap_or_else(|| panic!("{key} input id in meta"));
            let input = store
                .state()
                .inputs
                .get(input_id)
                .unwrap_or_else(|| panic!("{key} input exists"));
            assert_eq!(input.data["id"], json!(id));
            assert_eq!(input.data["metaKey"], json!(key));
            assert_eq!(input.location.as_deref(), Some("modules/updateMeta"));
        }

        // Inputs arrive before the module, exactly like the JS action's
        // `inputs/addInput` dispatches before `ADD_ACTIVE_MODULE`.
        let deltas = store.drain_deltas();
        assert!(deltas.len() > props.len() + 3);
        assert_eq!(deltas[deltas.len() - 1].r#type, "modules/ADD_ACTIVE_MODULE");
        assert!(
            deltas[..deltas.len() - 1]
                .iter()
                .all(|delta| delta.r#type == "inputs/ADD_INPUT")
        );
    }

    #[test]
    fn make_active_module_gallery_skips_inputs() {
        let mut store = Store::new();
        store.drain_deltas();
        let module = store
            .dispatch(
                "modules/makeActiveModule",
                json!({"moduleName": "Bands", "moduleMeta": {"isGallery": true}}),
            )
            .expect("makeActiveModule dispatches");
        let props = module["$props"].as_object().expect("$props object");
        assert!(!props.is_empty());
        assert!(
            props
                .values()
                .all(|descriptor| descriptor.get("id").is_none())
        );
        assert!(module["meta"].get("alphaInputId").is_none());
        assert!(store.state().inputs.is_empty());
        let deltas = store.drain_deltas();
        assert_eq!(deltas.len(), 1);
        assert_eq!(deltas[0].r#type, "modules/ADD_ACTIVE_MODULE");
    }

    /// Assert the `${parent}-${key}` component inputs a prop's data type
    /// owns (`initialiseModuleProperties`, `modules.js:91-113`), with the
    /// exact JS naming and payloads.
    fn assert_component_inputs(
        store: &Store,
        module_id: &str,
        module: &Value,
        prop: &str,
        keys: &[&str],
    ) {
        let parent = module["$props"][prop]["id"]
            .as_str()
            .unwrap_or_else(|| panic!("{prop} has a parent input id"));
        for key in keys {
            let sub_id = format!("{parent}-{key}");
            let input = store
                .state()
                .inputs
                .get(&sub_id)
                .unwrap_or_else(|| panic!("{prop}.{key} sub-input {sub_id} exists"));
            assert_eq!(input.type_, "action", "{prop}.{key}");
            assert_eq!(
                input.location.as_deref(),
                Some("modules/updateProp"),
                "{prop}.{key}"
            );
            assert_eq!(input.data["moduleId"], json!(module_id), "{prop}.{key}");
            assert_eq!(input.data["prop"], json!(prop), "{prop}.{key}");
            assert_eq!(
                input.data["path"],
                json!(format!("[{key}]")),
                "{prop}.{key} writes the parent at [key]"
            );
            assert_eq!(
                input.get_location.as_deref(),
                Some(
                    format!("modules.active[\"{module_id}\"].props[\"{prop}\"][\"{key}\"]")
                        .as_str()
                ),
                "{prop}.{key}"
            );
        }
    }

    #[test]
    fn make_active_module_mints_color_and_vec_component_inputs() {
        let mut store = Store::new();
        store.drain_deltas();
        // Text owns two `color` props (`fillColor`/`strokeColor`,
        // `Text.js:84-115`); a color's data type exposes r/g/b/a.
        let text = store
            .dispatch("modules/makeActiveModule", json!({"moduleName": "Text"}))
            .expect("makeActiveModule dispatches");
        let text_id = text["$id"].as_str().expect("id").to_string();
        assert_component_inputs(&store, &text_id, &text, "fillColor", &["r", "g", "b", "a"]);
        assert_component_inputs(
            &store,
            &text_id,
            &text,
            "strokeColor",
            &["r", "g", "b", "a"],
        );

        // Webcam's `position` is a vec2 (`Webcam.js:20`): lanes 0 and 1.
        let webcam = store
            .dispatch("modules/makeActiveModule", json!({"moduleName": "Webcam"}))
            .expect("makeActiveModule dispatches");
        let webcam_id = webcam["$id"].as_str().expect("id").to_string();
        assert_component_inputs(&store, &webcam_id, &webcam, "position", &["0", "1"]);
        let position = webcam["$props"]["position"]["id"]
            .as_str()
            .expect("parent id");
        assert!(
            !store.state().inputs.contains_key(&format!("{position}-2")),
            "a vec2 owns no third lane"
        );
    }

    #[test]
    fn make_active_module_mints_no_component_inputs_for_scalar_props() {
        let mut store = Store::new();
        let module = store
            .dispatch("modules/makeActiveModule", json!({"moduleName": "Text"}))
            .expect("makeActiveModule dispatches");
        // Text's scalar props (int/float/bool/text) own no component inputs.
        for prop in ["size", "offsetX", "fill", "text", "font"] {
            let parent = module["$props"][prop]["id"]
                .as_str()
                .unwrap_or_else(|| panic!("{prop} has an input id"));
            for key in ["r", "g", "b", "a", "0", "1", "2", "3"] {
                assert!(
                    !store
                        .state()
                        .inputs
                        .contains_key(&format!("{parent}-{key}")),
                    "{prop} must not own a {key} sub-input"
                );
            }
        }
    }

    #[test]
    fn make_active_module_gallery_skips_component_inputs() {
        let mut store = Store::new();
        let module = store
            .dispatch(
                "modules/makeActiveModule",
                json!({"moduleName": "Text", "moduleMeta": {"isGallery": true}}),
            )
            .expect("makeActiveModule dispatches");
        assert!(
            module["$props"]["fillColor"]
                .as_object()
                .expect("descriptor")
                .get("id")
                .is_none()
        );
        // A Gallery module owns no inputs at all, component inputs included.
        assert!(store.state().inputs.is_empty());
    }

    #[test]
    fn component_link_write_updates_the_parent_prop() {
        let mut store = Store::new();
        let module = store
            .dispatch("modules/makeActiveModule", json!({"moduleName": "Text"}))
            .expect("makeActiveModule dispatches");
        let id = module["$id"].as_str().expect("id").to_string();
        // Meyda links skip a disabled module (`loop.js:164-170`).
        store
            .dispatch(
                "modules/updateMeta",
                json!({"id": id, "metaKey": "enabled", "data": true}),
            )
            .expect("enable dispatches");
        let parent = module["$props"]["fillColor"]["id"]
            .as_str()
            .expect("parent");
        let red = format!("{parent}-r");

        // Bind the red component to the bass feature, like the focused-input
        // editor does.
        store
            .dispatch(
                "inputs/createInputLink",
                json!({
                    "inputId": red,
                    "type": "getter",
                    "location": "meyda/getFeature",
                    "args": ["bass"],
                    "min": 0,
                    "max": 1,
                    "source": "meyda",
                }),
            )
            .expect("createInputLink dispatches");

        let audio = AudioFrame {
            bass: 0.75,
            ..AudioFrame::default()
        };
        store.update_input_links(&audio, Duration::from_millis(0));

        // Only the bound component changes; the rest of the parent keeps its
        // default (`set_prop_value` writes the prop at `[r]`).
        let props = &store.state().modules[&id].props;
        assert_eq!(props["fillColor"]["r"], json!(0.75));
        assert_eq!(props["fillColor"]["g"], json!(1.0));
        assert_eq!(props["fillColor"]["b"], json!(1.0));
        assert_eq!(props["fillColor"]["a"], json!(1.0));

        // The mirror delta carries the sub-path so the UI slider follows.
        let deltas = store.drain_deltas();
        let write = deltas
            .iter()
            .find(|delta| delta.r#type == "modules/UPDATE_ACTIVE_MODULE_PROP")
            .expect("the component write is committed");
        assert_eq!(write.payload["prop"], json!("fillColor"));
        assert_eq!(write.payload["data"]["path"], json!("[r]"));
        assert_eq!(write.payload["data"]["value"], json!(0.75));
    }

    #[test]
    fn set_registry_swaps_the_shared_handle() {
        let mut store = Store::new();
        let replacement = Arc::new(ModuleRegistry::builtin());
        store.set_registry(Arc::clone(&replacement));
        assert!(Arc::ptr_eq(&store.registry_arc(), &replacement));
    }

    #[test]
    fn make_active_module_known_uses_registry_props_and_meta() {
        let mut store = Store::new();
        let module = store
            .dispatch("modules/makeActiveModule", json!({"moduleName": "Bands"}))
            .expect("makeActiveModule dispatches");

        assert_eq!(module["$moduleName"], json!("Bands"));
        assert_eq!(module["meta"]["name"], json!("Bands"));
        assert_eq!(module["meta"]["author"], json!("modV"));
        assert_eq!(module["meta"]["type"], json!("shader"));
        assert_eq!(module["meta"]["category"], json!("2d-scenes"));
        assert_eq!(
            module["meta"]["audioFeatures"],
            json!(["bass", "mid", "treble"])
        );
        assert_eq!(module["meta"]["previewWithOutput"], json!(false));
        assert_eq!(module["meta"]["enabled"], json!(false));
        assert_eq!(module["meta"]["alpha"], json!(1));
        assert_eq!(module["meta"]["compositeOperation"], json!("normal"));
        assert_eq!(module["meta"]["isGallery"], json!(false));
        assert_eq!(module["props"]["u_ringWidth"], json!(0.05));
        assert_eq!(module["data"], json!({}));
        // The Module owns a descriptor (and an Input id) for every prop.
        assert_eq!(module["$props"]["u_ringWidth"]["default"], json!(0.05));
        assert_eq!(module["$props"]["u_ringWidth"]["type"], json!("float"));
        assert!(module["$props"]["u_ringWidth"]["id"].is_string());
        assert!(module["$status"].as_array().unwrap().is_empty());

        let id = module["$id"].as_str().expect("id");
        assert!(store.state().modules.contains_key(id));
    }

    #[test]
    fn make_active_module_two_d_uses_registry_meta_and_props() {
        let mut store = Store::new();
        let module = store
            .dispatch("modules/makeActiveModule", json!({"moduleName": "Ball"}))
            .expect("makeActiveModule dispatches");

        assert_eq!(module["$moduleName"], json!("Ball"));
        assert_eq!(module["meta"]["name"], json!("Ball"));
        assert_eq!(module["meta"]["type"], json!("2d"));
        assert_eq!(module["meta"]["author"], json!("2xAA"));
        assert_eq!(module["meta"]["version"], json!("1.0.1"));
        assert_eq!(module["meta"]["audioFeatures"], json!(["zcr", "rms"]));
        // Ball declares no category and does not set `previewWithOutput`.
        assert!(module["meta"].get("category").is_none());
        assert!(module["meta"].get("previewWithOutput").is_none());
        // The JS defaults and gallery flag still apply.
        assert_eq!(module["meta"]["alpha"], json!(1));
        assert_eq!(module["meta"]["enabled"], json!(false));
        assert_eq!(module["meta"]["compositeOperation"], json!("normal"));
        assert_eq!(module["meta"]["isGallery"], json!(false));

        // Prop defaults come from the 2D descriptors.
        assert_eq!(module["props"]["amount"], json!(10));
        assert_eq!(module["props"]["speed"], json!(2.0));
        assert_eq!(module["props"]["wrap"], json!(false));
        assert_eq!(module["props"]["size"], json!(2));
        assert!(module["props"]["color"]["data"].is_array());

        // `data` is empty: the module instance owns that state (documented).
        assert_eq!(module["data"], json!({}));
        assert_eq!(module["$props"]["amount"]["default"], json!(10));
        assert!(module["$props"]["amount"]["id"].is_string());
        assert!(module["$status"].as_array().unwrap().is_empty());
    }

    #[test]
    fn make_active_module_two_d_keeps_preview_with_output() {
        let mut store = Store::new();
        let module = store
            .dispatch(
                "modules/makeActiveModule",
                json!({"moduleName": "Pixelate"}),
            )
            .expect("makeActiveModule dispatches");
        assert_eq!(module["meta"]["type"], json!("2d"));
        assert_eq!(module["meta"]["category"], json!("effects"));
        assert_eq!(module["meta"]["previewWithOutput"], json!(true));

        // Caller meta still wins over the registry.
        let custom = store
            .dispatch(
                "modules/makeActiveModule",
                json!({"moduleName": "Pixelate", "moduleMeta": {"alpha": 0.25}}),
            )
            .expect("makeActiveModule dispatches");
        assert_eq!(custom["meta"]["alpha"], json!(0.25));
    }

    #[test]
    fn update_prop_coerces_two_d_strict_props() {
        let mut store = Store::new();
        let module = store
            .dispatch("modules/makeActiveModule", json!({"moduleName": "Polygon"}))
            .expect("makeActiveModule dispatches");
        let id = module["$id"].as_str().unwrap().to_string();

        // Polygon.js:29-37 sets `strict: true`, `min: 1`, `max: 20` on an int
        // prop: clamp then round (`modules.js:512-526`).
        store
            .dispatch(
                "modules/updateProp",
                json!({"moduleId": id, "prop": "strokeWeight", "data": {"value": 99}}),
            )
            .expect("updateProp dispatches");
        // The coercion pipeline stores numbers as `f64` values (`Number::Float`),
        // so compare with float literals.
        assert_eq!(
            store.state().modules[&id].props["strokeWeight"],
            json!(20.0)
        );

        store
            .dispatch(
                "modules/updateProp",
                json!({"moduleId": id, "prop": "strokeWeight", "data": {"value": -2.5}}),
            )
            .expect("updateProp dispatches");
        assert_eq!(store.state().modules[&id].props["strokeWeight"], json!(1.0));

        // The delta carries the 2D prop's data type.
        let deltas = store.drain_deltas();
        let last = deltas.last().expect("a delta was emitted");
        assert_eq!(last.r#type, "modules/UPDATE_ACTIVE_MODULE_PROP");
        assert_eq!(last.payload["data"]["type"], json!("int"));
    }

    #[test]
    fn make_active_module_point10_uses_the_scene_meta_and_props() {
        let mut store = Store::new();
        let module = store
            .dispatch(
                "modules/makeActiveModule",
                json!({"moduleName": "Point10 Chromatic Wave"}),
            )
            .expect("makeActiveModule dispatches");

        // The JS wrapper meta (`adapter.js:857-866`): a `2d` module in the
        // `2d-scenes` Gallery category.
        assert_eq!(module["meta"]["name"], json!("Point10 Chromatic Wave"));
        assert_eq!(module["meta"]["author"], json!("Point10"));
        assert_eq!(module["meta"]["version"], json!("1.0.0"));
        assert_eq!(module["meta"]["type"], json!("2d"));
        assert_eq!(module["meta"]["category"], json!("2d-scenes"));
        assert_eq!(
            module["meta"]["audioFeatures"],
            json!(["bass", "mid", "treble"])
        );
        assert_eq!(module["$status"], json!([]), "registered, no error status");

        // Prop defaults: the levers then the scene schema.
        assert_eq!(module["props"]["gain"], json!(1.0));
        assert_eq!(module["props"]["smoothing"], json!(0.0));
        assert_eq!(module["props"]["useAgc"], json!(true));
        assert_eq!(module["props"]["distortion"], json!(0.05));
        assert_eq!(module["props"]["amplitude"], json!(1.0));

        let id = module["$id"].as_str().unwrap().to_string();
        // A Scene document can reference the wrapper name and the apply path
        // rebuilds it through this same action (`scene_ops::build_live_module`).
        assert_eq!(
            store.state().modules[&id].module_name,
            "Point10 Chromatic Wave"
        );
    }

    #[test]
    fn update_prop_coerces_point10_scene_props() {
        let mut store = Store::new();
        let module = store
            .dispatch(
                "modules/makeActiveModule",
                json!({"moduleName": "Point10 Chromatic Wave"}),
            )
            .expect("makeActiveModule dispatches");
        let id = module["$id"].as_str().unwrap().to_string();

        // The scene schema clamps on read, so the engine marks its numeric
        // props strict: the stored value is already inside `[min, max]`.
        store
            .dispatch(
                "modules/updateProp",
                json!({"moduleId": id, "prop": "gain", "data": {"value": 9.0}}),
            )
            .expect("updateProp dispatches");
        assert_eq!(store.state().modules[&id].props["gain"], json!(4.0));

        store
            .dispatch(
                "modules/updateProp",
                json!({"moduleId": id, "prop": "distortion", "data": {"value": -1.0}}),
            )
            .expect("updateProp dispatches");
        assert_eq!(store.state().modules[&id].props["distortion"], json!(0.0));

        store
            .dispatch(
                "modules/updateProp",
                json!({"moduleId": id, "prop": "useAgc", "data": {"value": false}}),
            )
            .expect("updateProp dispatches");
        assert_eq!(store.state().modules[&id].props["useAgc"], json!(false));

        let deltas = store.drain_deltas();
        let prop_delta = deltas
            .iter()
            .find(|delta| delta.r#type == "modules/UPDATE_ACTIVE_MODULE_PROP")
            .expect("a prop delta was emitted");
        assert_eq!(prop_delta.payload["data"]["type"], json!("float"));
    }

    // ————————————————— ISF corpus modules (WS-4) —————————————————

    /// Write one inline ISF shader into a fresh temporary directory.
    fn write_inline_isf(source: &str) -> std::path::PathBuf {
        let unique = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|duration| duration.as_nanos())
            .unwrap_or(0);
        let dir =
            std::env::temp_dir().join(format!("modv-isf-store-{}-{unique}", std::process::id()));
        std::fs::create_dir_all(&dir).expect("temp corpus directory");
        std::fs::write(dir.join("Inline Test.fs"), source).expect("inline shader written");
        dir
    }

    const INLINE_ISF: &str = r#"/*{
        "CREDIT": "by test",
        "VSN": "1.0.0",
        "ISFVSN": "2",
        "INPUTS": [
            { "NAME": "gain", "TYPE": "float", "MIN": 0.0, "MAX": 2.0, "DEFAULT": 0.5 },
            { "NAME": "flip", "TYPE": "bool", "DEFAULT": false },
            { "NAME": "mode", "TYPE": "long", "DEFAULT": 1,
              "VALUES": [0, 1, 2], "LABELS": ["a", "b", "c"] }
        ]
    }*/
    void main() { gl_FragColor = vec4(1.0); }
    "#;

    #[test]
    fn make_active_module_isf_uses_the_registry_meta_and_props() {
        let dir = write_inline_isf(INLINE_ISF);
        let mut store = Store::with_state_path_and_isf(None, Some(&dir));

        let module = store
            .dispatch(
                "modules/makeActiveModule",
                json!({"moduleName": "Inline Test"}),
            )
            .expect("makeActiveModule dispatches");
        assert_eq!(module["meta"]["name"], json!("Inline Test"));
        assert_eq!(module["meta"]["type"], json!("isf"));
        assert_eq!(module["meta"]["author"], json!("by test"));
        assert_eq!(module["meta"]["version"], json!("1.0.0"));
        assert_eq!(module["$status"], json!([]), "registered, no error status");

        assert_eq!(module["props"]["gain"], json!(0.5));
        assert_eq!(module["props"]["flip"], json!(false));
        assert_eq!(module["props"]["mode"], json!(1));

        let id = module["$id"].as_str().unwrap().to_string();
        assert_eq!(store.state().modules[&id].module_name, "Inline Test");
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn update_prop_isf_does_not_clamp_declared_ranges() {
        let dir = write_inline_isf(INLINE_ISF);
        let mut store = Store::with_state_path_and_isf(None, Some(&dir));
        let module = store
            .dispatch(
                "modules/makeActiveModule",
                json!({"moduleName": "Inline Test"}),
            )
            .expect("makeActiveModule dispatches");
        let id = module["$id"].as_str().unwrap().to_string();

        // ISF synthesis never sets `strict`, so the JS renderer stores the
        // out-of-range value unchanged; the shader clamps if it wants to.
        store
            .dispatch(
                "modules/updateProp",
                json!({"moduleId": id, "prop": "gain", "data": {"value": 99.0}}),
            )
            .expect("updateProp dispatches");
        assert_eq!(store.state().modules[&id].props["gain"], json!(99.0));

        store
            .dispatch(
                "modules/updateProp",
                json!({"moduleId": id, "prop": "gain", "data": {"value": -3.0}}),
            )
            .expect("updateProp dispatches");
        assert_eq!(store.state().modules[&id].props["gain"], json!(-3.0));

        // The delta still reports the float data type from the schema.
        let deltas = store.drain_deltas();
        let prop_delta = deltas
            .iter()
            .rev()
            .find(|delta| delta.r#type == "modules/UPDATE_ACTIVE_MODULE_PROP")
            .expect("a prop delta was emitted");
        assert_eq!(prop_delta.payload["data"]["type"], json!("float"));
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn make_active_module_isf_corpus_shader_has_its_props() {
        let corpus = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../resources/isf");
        if !corpus.is_dir() {
            eprintln!("skipping ISF store test: {} is missing", corpus.display());
            return;
        }
        let mut store = Store::with_state_path_and_isf(None, Some(&corpus));
        let module = store
            .dispatch("modules/makeActiveModule", json!({"moduleName": "Bloom"}))
            .expect("makeActiveModule dispatches");

        assert_eq!(module["meta"]["name"], json!("Bloom"));
        assert_eq!(module["meta"]["type"], json!("isf"));
        assert_eq!(module["meta"]["author"], json!("by VIDVOX"));
        assert_eq!(module["meta"]["previewWithOutput"], json!(true));
        assert_eq!(module["$status"], json!([]));

        // `Bloom.fs` declares the image input and the two float props with
        // their header defaults.
        assert_eq!(module["props"]["inputImage"], json!(null));
        assert_eq!(module["props"]["blurAmount"], json!(12));
        assert_eq!(module["props"]["intensity"], json!(0));
        assert!(
            module["props"].get("inputImage").is_some(),
            "the texture prop is registered so panels can show it"
        );
    }

    #[test]
    fn make_active_module_defaults_colour_key_to_copy_and_vhs_glitch_to_normal() {
        let corpus = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../resources/isf");
        if !corpus.is_dir() {
            eprintln!("skipping ISF store test: {} is missing", corpus.display());
            return;
        }
        let mut store = Store::with_state_path_and_isf(None, Some(&corpus));

        // No caller-supplied moduleMeta: these are the defaults produced by
        // the real module-creation path used when adding from the Gallery.
        for (module_name, expected_blend) in [("VHS Glitch", "normal"), ("Colour Key", "copy")] {
            let module = store
                .dispatch(
                    "modules/makeActiveModule",
                    json!({ "moduleName": module_name }),
                )
                .expect("makeActiveModule dispatches");
            assert_eq!(module["meta"]["type"], json!("isf"));
            assert_eq!(module["$status"], json!([]), "{module_name} is registered");
            assert_eq!(
                module["meta"]["compositeOperation"],
                json!(expected_blend),
                "{module_name} must use its ISF-specific default blend"
            );
        }
    }

    #[test]
    fn tween_links_resolve_from_the_runtime_and_advance_per_read() {
        let mut store = Store::new();
        store.state.modules.insert(
            "m-tw".to_string(),
            csv_module("m-tw", json!({ "enabled": true })),
        );
        store.state.modules.get_mut("m-tw").expect("module").props = json!({ "amount": 0.0 });
        store
            .dispatch(
                "inputs/addInput",
                json!({
                    "id": "in-tw",
                    "type": "action",
                    "location": "modules/updateProp",
                    "data": {"moduleId": "m-tw", "prop": "amount"},
                }),
            )
            .expect("addInput");
        store
            .dispatch(
                "inputs/createInputLink",
                json!({
                    "inputId": "in-tw",
                    "type": "state",
                    "location": "tweens.tweens['t1'].value[0]",
                    "source": "tween",
                    "min": null,
                    "max": null,
                }),
            )
            .expect("createInputLink");

        let mut descriptor =
            modv_engine::tweens::TweenDescriptor::new("t1", vec![vec![0.0], vec![1.0]]);
        descriptor.use_bpm = false;
        descriptor.duration = 100.0;
        descriptor.looping = false;
        descriptor.direction = "normal".to_string();
        descriptor.easing = "linear".to_string();
        store.state.tweens = json!([descriptor.to_json()]);
        store.reload_tweens();

        // Frame 0 is 0 (the prop is already 0); the next read advances to 1.
        store.update_input_links(&AudioFrame::default(), Duration::ZERO);
        assert_eq!(
            store.state().modules["m-tw"].props["amount"],
            json!(0.0),
            "first read stays on frame 0"
        );
        store.update_input_links(&AudioFrame::default(), Duration::ZERO);
        // 100 ms of a two-row (non-total) tween at 60 fps records three
        // frames; the second read is one third of the way along.
        let advanced = store.state().modules["m-tw"].props["amount"]
            .as_f64()
            .expect("number");
        assert!(
            (advanced - 1.0 / 3.0).abs() < 1e-5,
            "the second read advanced the tween (got {advanced})"
        );
    }

    #[test]
    fn draw_links_resolve_from_the_same_tween_runtime() {
        let mut store = Store::new();
        store.state.modules.insert(
            "m-draw".to_string(),
            csv_module("m-draw", json!({ "enabled": true })),
        );
        store.state.modules.get_mut("m-draw").expect("module").props = json!({ "amount": 0.0 });
        store
            .dispatch(
                "inputs/addInput",
                json!({
                    "id": "in-draw",
                    "type": "action",
                    "location": "modules/updateProp",
                    "data": {"moduleId": "m-draw", "prop": "amount"},
                }),
            )
            .expect("addInput");
        store
            .dispatch(
                "inputs/createInputLink",
                json!({
                    "inputId": "in-draw",
                    "type": "state",
                    "location": "tweens.tweens['draw-1'].value[0]",
                    "source": "draw",
                    "min": null,
                    "max": null,
                }),
            )
            .expect("createInputLink");

        let mut descriptor =
            modv_engine::tweens::TweenDescriptor::new("draw-1", vec![vec![0.0], vec![1.0]]);
        descriptor.use_bpm = false;
        descriptor.duration = 100.0;
        descriptor.looping = false;
        descriptor.direction = "normal".to_string();
        descriptor.easing = "linear".to_string();
        store.state.tweens = json!([descriptor.to_json()]);
        store.reload_tweens();

        store.update_input_links(&AudioFrame::default(), Duration::ZERO);
        assert_eq!(
            store.state().modules["m-draw"].props["amount"],
            json!(0.0),
            "the draw link starts on frame 0"
        );
        store.update_input_links(&AudioFrame::default(), Duration::ZERO);
        let advanced = store.state().modules["m-draw"].props["amount"]
            .as_f64()
            .expect("number");
        assert!(
            (advanced - 1.0 / 3.0).abs() < 1e-5,
            "the draw link advances like a tween (got {advanced})"
        );
    }

    #[test]
    fn set_bpm_rejects_non_positive_tempos_and_leaves_the_tweens_alone() {
        let mut store = Store::new();
        store.state.tweens = json!([modv_engine::scene_link_defaults::default_link_tween(
            "t1", None
        )]);
        store.reload_tweens();
        let descriptors = store.state.tweens.clone();
        let frames = store.tweens.get("t1").expect("tween").frames().len();

        for bpm in [json!(0), json!(-120), json!(-0.0)] {
            store
                .dispatch("beats/SET_BPM", json!({ "bpm": bpm }))
                .expect("invalid tempo is a no-op");
        }

        assert_eq!(store.bpm(), 0.0, "the engine keeps its 120 BPM fallback");
        assert_eq!(
            store.state.tweens, descriptors,
            "no descriptor may be rewritten (or collapsed to {{}}) by a 0 BPM"
        );
        assert_eq!(
            store.tweens.get("t1").expect("tween").frames().len(),
            frames,
            "the recorded frames stay as they were"
        );
        // A real tempo still applies.
        store
            .dispatch("beats/SET_BPM", json!({ "bpm": 60 }))
            .expect("a positive tempo applies");
        assert_eq!(store.bpm(), 60.0);
        assert_eq!(store.state().tweens[0]["duration"], json!(3840));
    }

    #[test]
    fn fps_rebuild_uses_the_120_bpm_fallback_when_no_tempo_is_known() {
        let mut store = Store::new();
        store.state.tweens = json!([modv_engine::scene_link_defaults::default_link_tween(
            "t1", None
        )]);

        // Reference: a 30 fps rebuild at the JS fallback tempo.
        store.beats.bpm = 120.0;
        store.fps = 30.0;
        store.reload_tweens();
        let expected = store.tweens.get("t1").expect("tween").frames().len();

        // No confident tempo yet (bpm 0): SET_FPS must fall back to 120 BPM
        // instead of rebuilding at 1 BPM (`max(1.0)` -> ~57 s, ~3456 frames).
        store.beats.bpm = 0.0;
        store.fps = 60.0;
        store.reload_tweens();
        store
            .dispatch("fps/SET_FPS", json!({ "fps": 30 }))
            .expect("set fps");

        assert_eq!(
            store.tweens.get("t1").expect("tween").frames().len(),
            expected,
            "a bpm-less rebuild must match the 120 BPM fallback"
        );
        assert!(
            expected < 100,
            "the bpm-less rebuild is the ~480 ms fallback, not a 57 s one ({expected} frames)"
        );
    }

    #[test]
    fn target_fps_follows_set_fps_and_defaults_to_sixty() {
        let mut store = Store::new();
        assert_eq!(store.target_fps(), 60.0);

        store
            .dispatch("fps/SET_FPS", json!({ "fps": 30 }))
            .expect("set fps");
        assert_eq!(store.target_fps(), 30.0);

        // Invalid values are ignored, leaving the previous target.
        store
            .dispatch("fps/SET_FPS", json!({ "fps": 0 }))
            .expect("ignored set fps");
        assert_eq!(store.target_fps(), 30.0);
    }

    #[test]
    fn shader_fps_defaults_to_sixty_and_is_settable() {
        let mut store = Store::new();
        assert_eq!(store.shader_fps(), 60.0);

        store
            .dispatch("fps/SET_SHADER_FPS", json!({ "fps": 24 }))
            .expect("set shader fps");
        assert_eq!(store.shader_fps(), 24.0);

        // Invalid values are ignored.
        store
            .dispatch("fps/SET_SHADER_FPS", json!({ "fps": 0 }))
            .expect("ignored");
        assert_eq!(store.shader_fps(), 24.0);
    }

    #[test]
    fn reload_tweens_skips_one_bad_descriptor_and_keeps_the_rest() {
        let mut store = Store::new();
        let good = modv_engine::scene_link_defaults::default_link_tween("t1", None);
        store.state.tweens = json!([good.clone(), { "id": "bad", "data": "not rows" }]);
        store.reload_tweens();

        assert!(
            store.tweens.contains("t1"),
            "the decodable descriptor survives one bad sibling"
        );
        assert!(!store.tweens.contains("bad"));
        assert_eq!(
            store.state.tweens.as_array().map(Vec::len),
            Some(2),
            "the document itself is not rewritten by a load"
        );

        // The bad entry keeps a previous runtime (and its playhead) rather
        // than being dropped when it is known.
        store.state.tweens = json!([good]);
        store.reload_tweens();
        store.tweens.get_mut("t1").expect("tween").set_frame(3);
        store.state.tweens = json!([good, { "id": "t1", "data": 7 }]);
        store.reload_tweens();
        assert_eq!(
            store.tweens.get("t1").expect("tween").frame(),
            3,
            "an undecodable replacement keeps the previous runtime"
        );
    }

    #[test]
    fn tween_state_writes_skip_an_unserialisable_entry_without_losing_the_others() {
        let mut store = Store::new();
        let first = modv_engine::scene_link_defaults::default_link_tween("t1", None);
        let second = modv_engine::scene_link_defaults::default_link_tween("t2", None);
        store.state.tweens = json!([first, second]);
        store.reload_tweens();

        // A non-finite duration cannot be serialised (serde_json refuses it);
        // that entry must be skipped, not collapse `state.tweens` to `{}`.
        store
            .tweens
            .get_mut("t2")
            .expect("tween")
            .descriptor_mut()
            .duration = f64::INFINITY;
        store.write_tween_state();

        let entries = store.state.tweens.as_array().expect("still an array");
        assert_eq!(entries.len(), 1, "only the offender is skipped");
        assert_eq!(entries[0]["id"], json!("t1"));
    }

    #[test]
    fn bpm_and_fps_changes_rebuild_tween_frames() {
        let mut store = Store::new();
        store.state.tweens = json!([modv_engine::scene_link_defaults::default_link_tween(
            "t1", None
        )]);
        store.reload_tweens();
        let frames_at_default = store.tweens.get("t1").expect("tween").frames().len();

        store
            .dispatch("beats/SET_BPM", json!({ "bpm": 60 }))
            .expect("set bpm");
        let slow = store.tweens.get("t1").expect("tween").frames().len();
        assert!(
            slow > frames_at_default,
            "halving the BPM lengthens the tween ({frames_at_default} -> {slow})"
        );
        // `updateBpm` writes `calculatedBpm * data.length` for a per-row
        // duration: (3600 / 60) * 32 * 2.
        assert_eq!(store.state().tweens[0]["duration"], json!(3840));

        store
            .dispatch("fps/SET_FPS", json!({ "fps": 30 }))
            .expect("set fps");
        let half_rate = store.tweens.get("t1").expect("tween").frames().len();
        assert!(
            half_rate < slow,
            "halving the frame rate halves the recorded frames"
        );
        assert_eq!(store.fps, 30.0);
    }

    #[test]
    fn create_tween_stores_and_prerenders_the_descriptor() {
        let mut store = Store::new();
        store.drain_deltas();
        let tween = store
            .dispatch(
                "tweens/createTween",
                json!({
                    "id": "created",
                    "data": [[0], [1]],
                    "duration": 400,
                    "direction": "alternate",
                    "easing": "easeInOutSine",
                    "loop": true,
                    "useBpm": false,
                }),
            )
            .expect("createTween");
        assert_eq!(tween["id"], json!("created"));
        assert_eq!(store.state().tweens[0]["id"], json!("created"));
        assert!(store.tweens.get("created").is_some());
        let deltas = store.drain_deltas();
        assert_eq!(deltas.len(), 1);
        assert_eq!(deltas[0].r#type, "tweens/ADD_TWEEN");

        store
            .dispatch("tweens/REMOVE_TWEEN", json!({ "id": "created" }))
            .expect("remove tween");
        assert!(!store.tweens.contains("created"));
        assert_eq!(store.state().tweens, json!([]));
    }

    #[test]
    fn create_tween_preserves_restart_loop_mode_and_runtime() {
        let mut store = Store::new();
        store
            .dispatch("fps/SET_FPS", json!({ "fps": 10 }))
            .expect("set fps");
        let tween = store
            .dispatch(
                "tweens/createTween",
                json!({
                    "id": "restart-created",
                    "data": [[0.0], [1.0]],
                    "duration": 1000,
                    "direction": "normal",
                    "easing": "linear",
                    "loop": true,
                    "loopMode": "restart",
                    "useBpm": false,
                }),
            )
            .expect("createTween");

        assert_eq!(
            tween["loopMode"], "restart",
            "createTween must return the requested restart loop mode"
        );
        assert_eq!(
            store.state().tweens[0]["loopMode"],
            "restart",
            "the stored descriptor must retain the requested restart loop mode"
        );

        let runtime = store.tweens.get_mut("restart-created").expect("tween");
        assert_eq!(runtime.descriptor().loop_mode.as_deref(), Some("restart"));
        assert_eq!(
            runtime.frames().len(),
            5,
            "a restart loop records one forward leg, not a ping-pong"
        );

        let frame_count = runtime.frames().len();
        let first_cycle: Vec<Vec<f64>> = (0..frame_count)
            .map(|_| runtime.value().expect("first-cycle frame"))
            .collect();
        let second_cycle: Vec<Vec<f64>> = (0..frame_count)
            .map(|_| runtime.value().expect("second-cycle frame"))
            .collect();
        assert_eq!(
            first_cycle, second_cycle,
            "the registered runtime must restart with the same forward-leg values"
        );
        assert_eq!(runtime.frame(), 0);
    }

    #[test]
    fn sync_state_carries_the_registered_module_map() {
        let store = Store::new();
        let sync = store.sync_state();
        let registered = sync["registered"]
            .as_object()
            .expect("state/sync includes registered modules");
        assert!(
            registered.len() >= 36 + 15 + 27,
            "expected every built-in module, got {}",
            registered.len()
        );
        assert_eq!(registered["Bands"]["meta"]["name"], json!("Bands"));
        assert_eq!(registered["Bands"]["meta"]["type"], json!("shader"));
        assert_eq!(registered["Ball"]["meta"]["type"], json!("2d"));
        assert_eq!(
            registered["Point10 Chromatic Line"]["meta"]["type"],
            json!("2d")
        );
    }

    #[test]
    fn set_bands_updates_the_stored_audio_frame() {
        let mut store = Store::new();
        assert_eq!(store.audio().bass, 0.0);

        store
            .dispatch(
                "meyda/SET_BANDS",
                json!({"bass": 0.5, "mid": 0.25, "treble": 0.125, "cells": [0.1]}),
            )
            .expect("meyda/SET_BANDS dispatches");

        assert_eq!(store.audio().bass, 0.5);
        assert_eq!(store.audio().mid, 0.25);
        assert_eq!(store.audio().treble, 0.125);
        // A wrong-length cells array is ignored rather than corrupting the
        // grid; the renderer computed the bands, so no delta is echoed back.
        assert_eq!(store.audio().cells, [0.0; 16]);
        assert!(store.drain_deltas().is_empty());
    }

    #[test]
    fn set_bands_stores_the_full_analyser_payload() {
        let mut store = Store::new();
        let lanes: Vec<f64> = (0..12).map(|index| index as f64 / 100.0).collect();
        let cells: Vec<f64> = (0..16).map(|index| 0.5 + index as f64 / 100.0).collect();
        let raw_lanes: Vec<f64> = (0..12).map(|index| 1.0 + index as f64 / 100.0).collect();
        let raw_cells: Vec<f64> = (0..16).map(|index| 2.0 + index as f64 / 100.0).collect();
        let wave: Vec<f64> = (0..1024).map(|index| index as f64 / 1024.0).collect();
        let freq: Vec<f64> = (0..1024).map(|index| index as f64).collect();

        store
            .dispatch(
                "meyda/SET_BANDS",
                json!({
                    "bass": 0.5,
                    "mid": 0.25,
                    "treble": 0.75,
                    "beat": 0.4,
                    "lanes": lanes,
                    "cells": cells,
                    "rawLanes": raw_lanes,
                    "rawCells": raw_cells,
                    "wave": wave,
                    "freqMag": freq,
                    "byteFrequencyData": [1, 2, 300, -5],
                    "sampleRate": 48000,
                    "rms": 0.3,
                    "zcr": 0.05,
                    "energy": 0.9,
                    "spectralCentroid": 1200.0,
                    "spectralFlatness": 0.2,
                    "spectralSlope": -0.1,
                    "spectralRolloff": 3000.0,
                    "spectralSpread": 800.0,
                    "spectralSkewness": 0.4,
                    "spectralKurtosis": 1.5,
                    "perceptualSpread": 0.6,
                    "perceptualSharpness": 0.7,
                    "unknownKey": "ignored"
                }),
            )
            .expect("meyda/SET_BANDS dispatches");

        let audio = store.audio();
        assert!((audio.lanes[0] - 0.0).abs() < 1e-6);
        assert!((audio.lanes[11] - 0.11).abs() < 1e-6);
        assert!((audio.cells[0] - 0.5).abs() < 1e-6);
        assert!((audio.cells[15] - 0.65).abs() < 1e-6);
        assert!((audio.raw_lanes[11] - 1.11).abs() < 1e-6);
        assert!((audio.raw_cells[15] - 2.15).abs() < 1e-6);
        assert!((audio.beat - 0.4).abs() < 1e-6);
        assert!((audio.wave[0] - 0.0).abs() < 1e-6);
        assert!((audio.wave[1023] - 1023.0 / 1024.0).abs() < 1e-6);
        assert!((audio.freq_mag[1023] - 1023.0).abs() < 1e-6);
        // Byte values are clamped, not wrapped; a short array pads with zero.
        assert_eq!(&audio.byte_frequency_data[..4], &[1, 2, 255, 0]);
        assert_eq!(audio.byte_frequency_data[1023], 0);
        assert_eq!(audio.sample_rate, 48_000.0);
        // `Waveform` reads `features.buffer`; it mirrors the wave.
        assert_eq!(audio.features.buffer, audio.wave.to_vec());
        assert!((audio.features.rms - 0.3).abs() < 1e-6);
        assert!((audio.features.zcr - 0.05).abs() < 1e-6);
        assert!((audio.features.energy - 0.9).abs() < 1e-6);
        assert!((audio.features.spectral_centroid - 1200.0).abs() < 1e-6);
        assert!((audio.features.spectral_flatness - 0.2).abs() < 1e-6);
        assert!((audio.features.spectral_slope + 0.1).abs() < 1e-6);
        assert!((audio.features.spectral_rolloff - 3000.0).abs() < 1e-6);
        assert!((audio.features.spectral_spread - 800.0).abs() < 1e-6);
        assert!((audio.features.spectral_skewness - 0.4).abs() < 1e-6);
        assert!((audio.features.spectral_kurtosis - 1.5).abs() < 1e-6);
        assert!((audio.features.perceptual_spread - 0.6).abs() < 1e-6);
        assert!((audio.features.perceptual_sharpness - 0.7).abs() < 1e-6);
    }

    #[test]
    fn set_bands_ignores_bad_lengths_and_non_finite_values() {
        let mut store = Store::new();
        // Seed a valid grid.
        let lanes: Vec<f64> = (0..12).map(|_| 0.5).collect();
        let cells: Vec<f64> = (0..16).map(|_| 0.25).collect();
        store
            .dispatch(
                "meyda/SET_BANDS",
                json!({"lanes": lanes, "cells": cells, "sampleRate": 44100}),
            )
            .expect("dispatch");

        // Wrong lengths must not replace the seeded grid.
        store
            .dispatch(
                "meyda/SET_BANDS",
                json!({
                    "lanes": [1, 2, 3],
                    "cells": [1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13, 14, 15, 16, 17],
                    "sampleRate": 0,
                    "rms": "not a number"
                }),
            )
            .expect("dispatch");

        assert_eq!(store.audio().lanes, [0.5; 12]);
        assert_eq!(store.audio().cells, [0.25; 16]);
        // A non-positive sample rate keeps the previous (default) rate rather
        // than storing zero; an unparsable scalar becomes 0.
        assert_eq!(store.audio().sample_rate, 44_100.0);
        assert_eq!(store.audio().features.rms, 0.0);
    }

    #[test]
    fn finite_f32_rejects_json_numbers_that_overflow_the_audio_payload() {
        assert_eq!(finite_f32(Some(&json!(1e100))), None);
        assert_eq!(finite_f32(Some(&json!(-1e100))), None);
        assert_eq!(scalar_field(Some(&json!(1e100))), Some(0.0));
        assert_eq!(
            fixed_f32_array::<3>(Some(&json!([1e100, 0.25, -1e100]))),
            Some([0.0, 0.25, 0.0])
        );
        assert_eq!(
            padded_f32_array::<3>(Some(&json!([1e100, 0.25, -1e100, 1.0]))),
            Some([0.0, 0.25, 0.0])
        );
    }

    #[test]
    fn set_bands_never_stores_an_infinite_f32_from_finite_json() {
        let mut store = Store::new();
        store
            .dispatch(
                "meyda/SET_BANDS",
                json!({"bass": 0.4, "lanes": vec![0.5; 12], "rms": 0.25}),
            )
            .expect("seed valid audio");

        store
            .dispatch(
                "meyda/SET_BANDS",
                json!({
                    "bass": 1e100,
                    "lanes": [1e100, 0.25, -1e100],
                    "wave": [1e100, 0.5],
                    "rms": 1e100,
                    "sampleRate": 1e100
                }),
            )
            .expect("overflowing finite JSON is sanitised");

        let audio = store.audio();
        assert_eq!(
            audio.bass, 0.4,
            "an invalid scalar preserves the previous band"
        );
        assert_eq!(audio.lanes, [0.5; 12], "wrong lengths preserve the grid");
        assert_eq!(audio.wave[0], 0.0);
        assert_eq!(audio.wave[1], 0.5);
        assert_eq!(audio.features.rms, 0.0);
        assert!(audio.sample_rate.is_finite());
        assert!(audio.wave.iter().all(|value| value.is_finite()));
        assert!(audio.freq_mag.iter().all(|value| value.is_finite()));
    }

    #[test]
    fn set_bands_derives_wave_from_the_byte_time_domain_fallback() {
        let mut store = Store::new();
        store
            .dispatch(
                "meyda/SET_BANDS",
                json!({"byteTimeDomainData": [0, 128, 255]}),
            )
            .expect("dispatch");

        assert!((store.audio().wave[0] + 1.0).abs() < 1e-6);
        assert!((store.audio().wave[1] - 0.003_921_569).abs() < 1e-5);
        assert!((store.audio().wave[2] - 1.0).abs() < 1e-6);
        // Unspecified tail bytes are zero, which maps to -1.
        assert!((store.audio().wave[3] + 1.0).abs() < 1e-6);
    }

    #[test]
    fn beats_actions_store_bpm_and_kick_and_echo_deltas() {
        let mut store = Store::new();
        assert_eq!(store.bpm(), 0.0);
        assert!(!store.kick());

        store
            .dispatch(
                "beats/setBpm",
                json!({"bpm": 128, "source": "beatdetektor"}),
            )
            .expect("setBpm dispatches");
        assert_eq!(store.bpm(), 128.0);

        store
            .dispatch("beats/SET_KICK", json!({"kick": true}))
            .expect("SET_KICK dispatches");
        assert!(store.kick());

        let deltas: Vec<String> = store
            .drain_deltas()
            .into_iter()
            .map(|delta| delta.r#type)
            .collect();
        assert_eq!(deltas, vec!["beats/SET_BPM", "beats/SET_KICK"]);

        // An equal value is not re-broadcast.
        store
            .dispatch("beats/SET_KICK", json!({"kick": true}))
            .expect("SET_KICK dispatches");
        assert!(store.drain_deltas().is_empty());

        // A foreign BPM source cannot set the tempo.
        store
            .dispatch("beats/setBpm", json!({"bpm": 90, "source": "tap"}))
            .expect("setBpm dispatches");
        assert_eq!(store.bpm(), 128.0);
    }

    /// A real analyser frame (silent) for the engine-owned audio tests: the
    /// snapshot shape belongs to `modv-media`, so building it through the
    /// analyser (instead of a hand-rolled literal) keeps these tests honest
    /// when the payload grows.
    fn engine_snapshot() -> modv_media::audio::analyser::AudioSnapshot {
        modv_media::audio::analyser::AudioAnalyser::new(48_000.0).frame(0.0)
    }

    /// The delta types in issue order.
    fn delta_types(store: &mut Store) -> Vec<String> {
        store
            .drain_deltas()
            .into_iter()
            .map(|delta| delta.r#type)
            .collect()
    }

    #[test]
    fn bpm_range_action_validates_and_echoes_the_detector_bounds() {
        let mut store = Store::new();
        store.drain_deltas();

        store
            .dispatch("beats/SET_BPM_RANGE", json!({"min": 90.0, "max": 180.0}))
            .expect("a valid detector BPM range dispatches");

        let deltas = store.drain_deltas();
        let range = deltas
            .iter()
            .find(|delta| delta.r#type == "beats/SET_BPM_RANGE")
            .unwrap_or_else(|| panic!("the accepted range must be echoed: {deltas:?}"));
        assert_eq!(range.payload, json!({"min": 90.0, "max": 180.0}));

        for payload in [
            json!({"min": 180.0, "max": 90.0}),
            json!({"min": 10.0, "max": 180.0}),
            json!({"min": 90.0, "max": 400.0}),
            json!({"min": f64::NAN, "max": 180.0}),
        ] {
            store
                .dispatch("beats/SET_BPM_RANGE", payload.clone())
                .expect("an invalid detector BPM range is ignored");
            let deltas = store.drain_deltas();
            assert!(
                deltas
                    .iter()
                    .all(|delta| delta.r#type != "beats/SET_BPM_RANGE"),
                "invalid range {payload:?} must not emit a delta: {deltas:?}"
            );
        }
    }

    #[test]
    fn user_tempo_actions_are_accepted_while_engine_audio_is_active() {
        let mut store = Store::new();
        let mut snapshot = engine_snapshot();
        snapshot.bpm = Some(128.0);
        store.set_engine_audio(&snapshot, false, Duration::ZERO);

        store
            .dispatch("beats/SET_BPM_SOURCE", json!({ "source": "tap" }))
            .expect("tap source dispatches");
        store
            .dispatch("beats/setBpm", json!({"bpm": 140.0, "source": "tap"}))
            .expect("tap BPM dispatches");

        assert_eq!(
            store.bpm(),
            140.0,
            "a user tap must apply even while engine audio capture is active"
        );
    }

    #[test]
    fn manual_tempo_source_is_accepted_and_not_overwritten_by_the_detector() {
        let mut store = Store::new();
        let mut snapshot = engine_snapshot();
        snapshot.bpm = Some(128.0);
        store.set_engine_audio(&snapshot, false, Duration::ZERO);

        store
            .dispatch("beats/SET_BPM_SOURCE", json!({ "source": "manual" }))
            .expect("manual source dispatches");
        assert_eq!(
            store.bpm_source, "manual",
            "manual must be a valid tempo source"
        );
        store
            .dispatch("beats/setBpm", json!({"bpm": 100.0, "source": "manual"}))
            .expect("manual BPM dispatches");
        assert_eq!(store.bpm(), 100.0);

        store.set_engine_audio(&snapshot, false, Duration::from_millis(100));
        assert_eq!(
            store.bpm(),
            100.0,
            "the detector must not overwrite a manually selected tempo"
        );
    }

    #[test]
    fn switching_to_beatdetektor_clears_a_manual_tempo_until_the_detector_reports() {
        let mut store = Store::new();
        store
            .dispatch("beats/SET_BPM_SOURCE", json!({ "source": "manual" }))
            .expect("manual source dispatches");
        store
            .dispatch("beats/setBpm", json!({"bpm": 100.0, "source": "manual"}))
            .expect("manual BPM dispatches");
        assert_eq!(store.bpm(), 100.0);

        store
            .dispatch("beats/SET_BPM_SOURCE", json!({ "source": "beatdetektor" }))
            .expect("detector source dispatches");
        assert_eq!(
            store.bpm(),
            0.0,
            "selecting the detector must not keep a stale manual tempo"
        );

        let mut detected = engine_snapshot();
        detected.bpm = Some(128.0);
        store.set_engine_audio(&detected, false, Duration::ZERO);
        assert_eq!(store.bpm(), 128.0);
    }

    #[test]
    fn switching_back_to_beatdetektor_resumes_detected_tempo() {
        let mut store = Store::new();
        let mut detected = engine_snapshot();
        detected.bpm = Some(120.0);
        store.set_engine_audio(&detected, false, Duration::ZERO);

        store
            .dispatch("beats/SET_BPM_SOURCE", json!({ "source": "manual" }))
            .expect("manual source dispatches");
        store
            .dispatch("beats/setBpm", json!({"bpm": 100.0, "source": "manual"}))
            .expect("manual BPM dispatches");
        assert_eq!(
            store.bpm(),
            100.0,
            "the manual tempo must first take effect"
        );

        store
            .dispatch("beats/SET_BPM_SOURCE", json!({ "source": "beatdetektor" }))
            .expect("detector source dispatches");
        detected.bpm = Some(128.0);
        store.set_engine_audio(&detected, false, Duration::from_millis(100));

        assert_eq!(
            store.bpm(),
            128.0,
            "selecting beatdetektor must resume detector tempo publication"
        );
    }

    #[test]
    fn engine_audio_frame_becomes_the_stored_audio_frame() {
        let mut store = Store::new();
        assert!(!store.engine_audio_active());

        let mut snapshot = engine_snapshot();
        snapshot.bands = [0.6, 0.4, 0.3];
        snapshot.cells = [0.25; 16];
        snapshot.lanes = [0.5; 12];
        snapshot.beat = 0.2;
        snapshot.sample_rate = 48_000.0;
        snapshot.features.rms = 0.3;
        store.set_engine_audio(&snapshot, false, Duration::ZERO);

        assert!(store.engine_audio_active());
        assert_eq!(store.audio().bass, 0.6);
        assert_eq!(store.audio().mid, 0.4);
        assert_eq!(store.audio().treble, 0.3);
        assert_eq!(store.audio().cells, [0.25; 16]);
        assert_eq!(store.audio().lanes, [0.5; 12]);
        assert_eq!(store.audio().beat, 0.2);
        assert_eq!(store.audio().sample_rate, 48_000.0);
        assert_eq!(store.audio().features.rms, 0.3);
    }

    #[test]
    fn renderer_bands_are_accepted_until_engine_audio_starts() {
        let mut store = Store::new();
        store
            .dispatch("meyda/SET_BANDS", json!({"bass": 0.5, "mid": 0.25}))
            .expect("renderer bands");

        assert_eq!(store.audio().bass, 0.5);
        assert_eq!(store.audio().mid, 0.25);
    }

    #[test]
    fn engine_audio_ignores_renderer_bands_and_tempo() {
        let mut store = Store::new();
        let mut snapshot = engine_snapshot();
        snapshot.bands = [0.6, 0.4, 0.3];
        snapshot.bpm = Some(128.0);
        store.set_engine_audio(&snapshot, true, Duration::ZERO);
        store.drain_deltas();

        // The renderer's pump keeps running in engine mode; its frames (usually
        // silence, because the engine owns the device) must not win.
        store
            .dispatch(
                "meyda/SET_BANDS",
                json!({"bass": 0.9, "mid": 0.9, "treble": 0.9, "cells": [1.0]}),
            )
            .expect("ignored bands");
        store
            .dispatch("beats/setBpm", json!({"bpm": 90, "source": "beatdetektor"}))
            .expect("ignored bpm");
        store
            .dispatch("beats/SET_KICK", json!({"kick": false}))
            .expect("ignored kick");

        assert_eq!(store.audio().bass, 0.6, "engine bands stay authoritative");
        assert_eq!(store.audio().mid, 0.4);
        assert_eq!(store.bpm(), 128.0, "engine tempo stays authoritative");
        assert!(store.kick(), "engine kick stays authoritative");
        assert!(
            store.drain_deltas().is_empty(),
            "ignored writes emit nothing"
        );
    }

    #[test]
    fn engine_audio_publishes_bpm_and_kick_only_on_change() {
        let mut store = Store::new();
        let mut snapshot = engine_snapshot();
        snapshot.bpm = Some(120.0);

        store.set_engine_audio(&snapshot, true, Duration::ZERO);
        assert_eq!(
            delta_types(&mut store),
            vec!["beats/SET_BPM", "beats/SET_KICK", "meyda/SET_BANDS"]
        );
        assert_eq!(store.bpm(), 120.0);
        assert!(store.kick());

        // The same tempo/kick a frame later: no beats deltas, only the
        // throttled meter is due at 100 ms.
        store.set_engine_audio(&snapshot, true, Duration::from_millis(100));
        assert_eq!(delta_types(&mut store), vec!["meyda/SET_BANDS"]);

        // A tempo change (and a kick release) is published once.
        let mut changed = engine_snapshot();
        changed.bpm = Some(128.0);
        store.set_engine_audio(&changed, false, Duration::from_millis(200));
        assert_eq!(
            delta_types(&mut store),
            vec!["beats/SET_BPM", "beats/SET_KICK", "meyda/SET_BANDS"]
        );
        assert_eq!(store.bpm(), 128.0);
        assert!(!store.kick());

        // An unconfident estimate (`None`) keeps the last tempo.
        store.set_engine_audio(&engine_snapshot(), false, Duration::from_millis(300));
        assert_eq!(store.bpm(), 128.0);
        assert_eq!(delta_types(&mut store), vec!["meyda/SET_BANDS"]);
    }

    #[test]
    fn engine_audio_quantises_bpm_wobble_to_five_hundredths() {
        let mut store = Store::new();
        let mut snapshot = engine_snapshot();
        snapshot.bpm = Some(120.0);
        store.set_engine_audio(&snapshot, true, Duration::ZERO);
        assert_eq!(store.bpm(), 120.0);
        assert!(delta_types(&mut store).contains(&"beats/SET_BPM".to_string()));

        // Third-decimal analyser wobble must not republish (or rebuild tweens).
        for wobble in [120.004, 120.011, 120.024, 120.0249] {
            snapshot.bpm = Some(wobble);
            store.set_engine_audio(&snapshot, true, Duration::from_millis(50));
            assert!(!delta_types(&mut store).contains(&"beats/SET_BPM".to_string()));
            assert_eq!(store.bpm(), 120.0);
        }

        // Crossing a 0.05 step does publish, at the quantised value.
        snapshot.bpm = Some(120.026);
        store.set_engine_audio(&snapshot, true, Duration::from_millis(100));
        assert!(delta_types(&mut store).contains(&"beats/SET_BPM".to_string()));
        assert_eq!(store.bpm(), 120.05);

        // A sub-step value that rounds to zero is rejected, not stored as 0.
        snapshot.bpm = Some(0.01);
        store.set_engine_audio(&snapshot, true, Duration::from_millis(150));
        assert_eq!(store.bpm(), 120.05);
    }

    #[test]
    fn engine_audio_clears_a_stale_bpm_after_the_hold_window() {
        let mut store = Store::new();
        let mut detected = engine_snapshot();
        detected.bpm = Some(128.0);
        store.set_engine_audio(&detected, false, Duration::ZERO);
        assert_eq!(store.bpm(), 128.0);

        store.set_engine_audio(&engine_snapshot(), false, Duration::from_secs(4));
        assert_eq!(
            store.bpm(),
            128.0,
            "a short unconfident stretch must hold the tempo"
        );

        store.set_engine_audio(&engine_snapshot(), false, Duration::from_secs(6));
        assert_eq!(
            store.bpm(),
            0.0,
            "a stale detected tempo must not stick forever"
        );
    }

    #[test]
    fn kick_threshold_and_meter_slot_boundaries_are_exact() {
        let mut store = Store::new();
        store.beats.kick = false;
        for (beat, expected) in [(0.499_999_97, false), (0.5, true), (0.500_000_06, true)] {
            store.audio.beat = beat;
            assert_eq!(store.kick(), expected, "beat {beat}");
        }

        let mut snapshot = engine_snapshot();
        snapshot.bands = [0.25, 0.0, 0.0];
        store.set_engine_audio(&snapshot, false, Duration::ZERO);
        assert_eq!(delta_types(&mut store), vec!["meyda/SET_BANDS"]);

        snapshot.bands[0] = 0.5;
        store.set_engine_audio(&snapshot, false, Duration::from_millis(99));
        assert!(store.drain_deltas().is_empty());
        snapshot.bands[0] = 0.75;
        store.set_engine_audio(&snapshot, false, Duration::from_millis(100));
        let deltas = store.drain_deltas();
        assert_eq!(deltas.len(), 1);
        assert_eq!(deltas[0].payload["bass"], json!(0.75));

        snapshot.bands[0] = 1.0;
        store.set_engine_audio(&snapshot, false, Duration::from_millis(199));
        assert!(store.drain_deltas().is_empty());
        store.flush_link_deltas();
        let deltas = store.drain_deltas();
        assert_eq!(deltas.len(), 1);
        assert_eq!(deltas[0].payload["bass"], json!(1.0));
    }

    #[test]
    fn engine_audio_meter_deltas_are_throttled_to_ten_hertz() {
        let mut store = Store::new();
        let mut snapshot = engine_snapshot();
        snapshot.bands = [0.5, 0.0, 0.0];

        // A 60 Hz pump over 250 ms: publishes at 0, 100 and 200 ms only.
        let mut published = 0;
        for frame in 0..16 {
            let now = Duration::from_millis(frame * 16);
            let mut frame_snapshot = snapshot.clone();
            frame_snapshot.bands[0] = frame as f32 / 16.0;
            store.set_engine_audio(&frame_snapshot, false, now);
            published += delta_types(&mut store)
                .iter()
                .filter(|delta| delta.as_str() == "meyda/SET_BANDS")
                .count();
        }

        assert_eq!(published, 3, "one publish per 100 ms, not per frame");
        // The newest value is held until the next slot and flushed on quit.
        store.flush_link_deltas();
        let deltas = store.drain_deltas();
        assert_eq!(deltas.len(), 1);
        assert_eq!(deltas[0].r#type, "meyda/SET_BANDS");
        assert_eq!(deltas[0].payload["bass"], json!(15.0 / 16.0));
        assert!(deltas[0].payload["cells"].is_array());
    }

    #[test]
    fn engine_audio_tempo_rebuilds_tween_durations() {
        let mut store = Store::new();
        store.state.tweens = json!([modv_engine::scene_link_defaults::default_link_tween(
            "t1", None
        )]);
        store.reload_tweens();

        let mut snapshot = engine_snapshot();
        snapshot.bpm = Some(120.0);
        store.set_engine_audio(&snapshot, false, Duration::ZERO);

        // `updateBpm` writes `calculatedBpm * data.length` for a per-row
        // duration: (3600 / 120) * 32 * 2.
        assert_eq!(store.state().tweens[0]["duration"], json!(1920));
    }

    #[test]
    fn clearing_detected_bpm_rebuilds_bpm_tweens_to_the_fallback_clock() {
        let mut store = Store::new();
        store.state.tweens = json!([modv_engine::scene_link_defaults::default_link_tween(
            "t1", None
        )]);
        store.reload_tweens();
        let mut detected = engine_snapshot();
        detected.bpm = Some(128.0);
        store.set_engine_audio(&detected, false, Duration::ZERO);
        assert_eq!(store.state().tweens[0]["duration"], json!(1800));

        store.set_engine_audio(&engine_snapshot(), false, Duration::from_millis(4_999));
        assert_eq!(store.bpm(), 128.0);
        assert_eq!(store.state().tweens[0]["duration"], json!(1800));
        store.set_engine_audio(&engine_snapshot(), false, Duration::from_millis(5_000));
        assert_eq!(store.bpm(), 0.0);
        assert_eq!(store.state().tweens[0]["duration"], json!(1920));
    }

    #[test]
    fn switching_to_detector_and_disabling_capture_rebuild_bpm_tweens() {
        let mut store = Store::new();
        store.state.tweens = json!([modv_engine::scene_link_defaults::default_link_tween(
            "t1", None
        )]);
        store.reload_tweens();
        store
            .dispatch("beats/SET_BPM_SOURCE", json!({"source": "manual"}))
            .expect("manual source");
        store
            .dispatch("beats/setBpm", json!({"bpm": 90, "source": "manual"}))
            .expect("manual bpm");
        assert_eq!(store.state().tweens[0]["duration"], json!(2560));

        store
            .dispatch("beats/SET_BPM_SOURCE", json!({"source": "beatdetektor"}))
            .expect("detector source");
        assert_eq!(store.bpm(), 0.0);
        assert_eq!(store.state().tweens[0]["duration"], json!(1920));

        let mut detected = engine_snapshot();
        detected.bpm = Some(128.0);
        store.set_engine_audio(&detected, false, Duration::ZERO);
        assert_eq!(store.state().tweens[0]["duration"], json!(1800));
        store.disable_engine_audio();
        assert_eq!(store.bpm(), 0.0);
        assert_eq!(store.state().tweens[0]["duration"], json!(1920));
        let audio = store.audio();
        assert_eq!([audio.bass, audio.mid, audio.treble, audio.beat], [0.0; 4]);
        assert!(audio.wave.iter().all(|value| *value == 0.0));
        assert!(audio.lanes.iter().all(|value| *value == 0.0));
        assert!(audio.cells.iter().all(|value| *value == 0.0));
    }

    #[test]
    fn disabling_engine_audio_preserves_a_manual_tempo_and_its_tween_clock() {
        let mut store = Store::new();
        store.state.tweens = json!([modv_engine::scene_link_defaults::default_link_tween(
            "t1", None
        )]);
        store.reload_tweens();
        store
            .dispatch("beats/SET_BPM_SOURCE", json!({"source": "manual"}))
            .expect("manual source");
        store
            .dispatch("beats/setBpm", json!({"bpm": 90, "source": "manual"}))
            .expect("manual bpm");
        let mut detected = engine_snapshot();
        detected.bpm = Some(128.0);
        store.set_engine_audio(&detected, true, Duration::ZERO);
        assert_eq!(store.bpm(), 90.0);
        store.disable_engine_audio();
        assert_eq!(store.bpm(), 90.0);
        assert!(!store.kick());
        assert_eq!(store.state().tweens[0]["duration"], json!(2560));
    }

    #[test]
    fn disabling_engine_audio_clears_a_detected_tempo_and_kick() {
        let mut store = Store::new();
        let mut detected = engine_snapshot();
        detected.bpm = Some(128.0);
        detected.beat = 0.8;
        store.set_engine_audio(&detected, true, Duration::ZERO);
        assert_eq!(store.bpm(), 128.0);
        assert!(store.kick());

        store.disable_engine_audio();

        assert_eq!(
            store.bpm(),
            0.0,
            "a stopped capture must not leave a detected tempo"
        );
        assert!(
            !store.kick(),
            "a stopped capture must not leave the kick latched"
        );
    }

    #[test]
    fn disabling_engine_audio_hands_ownership_back_to_the_renderer() {
        let mut store = Store::new();
        store.set_engine_audio(&engine_snapshot(), false, Duration::ZERO);
        assert!(store.engine_audio_active());

        store.disable_engine_audio();
        assert!(!store.engine_audio_active());

        store
            .dispatch("meyda/SET_BANDS", json!({"bass": 0.75}))
            .expect("renderer bands after fallback");
        assert_eq!(store.audio().bass, 0.75);
    }

    /// A preset with one module, one action input and one getter link.
    fn link_preset(feature: &str) -> Value {
        json!({
            "groups": [],
            "modules": {
                "m1": {
                    "$id": "m1",
                    "$moduleName": "Bands",
                    "meta": { "name": "Bands", "type": "shader", "enabled": true },
                    "props": { "amount": 0.0 },
                    "data": {},
                    "$props": { "amount": { "id": "input-a", "type": "float" } }
                }
            },
            "inputs": {
                "focusedInput": { "id": null, "title": null },
                "inputs": {
                    "input-a": {
                        "id": "input-a",
                        "type": "action",
                        "data": { "moduleId": "m1", "prop": "amount" },
                        "getLocation": "modules.active[\"m1\"].props[\"amount\"]",
                        "location": "modules/updateProp"
                    }
                },
                "inputLinks": {
                    "input-a": {
                        "id": "input-a",
                        "type": "getter",
                        "location": "meyda/getFeature",
                        "source": "meyda",
                        "args": [feature]
                    }
                }
            },
            "expressions": { "assignments": {} },
            "tweens": [],
            "midi": {}
        })
    }

    fn audio_with_bass(bass: f32) -> AudioFrame {
        AudioFrame {
            bass,
            ..AudioFrame::default()
        }
    }

    #[test]
    fn input_links_write_module_props_from_audio() {
        let mut store = Store::new();
        store.restore(&link_preset("bass")).expect("preset loads");
        store.drain_deltas();

        store.update_input_links(&audio_with_bass(0.75), Duration::from_millis(0));

        // Values are coerced through the prop schema; the registry's Bands
        // `amount` prop is a plain float.
        let amount = store.state().modules["m1"].props["amount"]
            .as_f64()
            .expect("amount is numeric");
        assert!((amount - 0.75).abs() < 1e-6);
        assert_eq!(store.drain_deltas().len(), 1);
    }

    #[test]
    fn bpm_input_links_wait_for_a_tempo_and_then_pass_it_through() {
        let mut preset = link_preset("bass");
        // A saved value the sentinel must not overwrite (the engine's
        // `beats.bpm` starts at 0 until the detector reports).
        preset["modules"]["m1"]["props"]["amount"] = json!(140.0);

        let mut store = Store::new();
        store.restore(&preset).expect("preset loads");
        store.drain_deltas();

        // Exactly what the Audio panel's "bpm" feature dispatches.
        store
            .dispatch(
                "inputs/createInputLink",
                json!({
                    "inputId": "input-a",
                    "type": "state",
                    "location": "beats.bpm",
                    "source": "bpm",
                }),
            )
            .expect("create BPM link");
        store.drain_deltas();

        // No estimate yet: the saved value stays (0 is the sentinel).
        store.update_input_links(&AudioFrame::default(), Duration::ZERO);
        assert!((amount(&store) - 140.0).abs() < 1e-6);

        // A detected tempo passes straight through, not through a 0..1 remap.
        store
            .dispatch("beats/SET_BPM", json!({ "bpm": 174 }))
            .expect("set bpm");
        store.update_input_links(&AudioFrame::default(), Duration::from_millis(200));
        assert!((amount(&store) - 174.0).abs() < 1e-6);

        // A later zero report cannot overwrite the last real tempo.
        store
            .dispatch("beats/SET_BPM", json!({ "bpm": 0 }))
            .expect("set bpm");
        store.update_input_links(&AudioFrame::default(), Duration::from_millis(400));
        assert!((amount(&store) - 174.0).abs() < 1e-6);

        let link = &store.state().input_links["input-a"];
        assert_eq!(link.kind, modv_engine::inputs::InputLinkKind::State);
        assert_eq!(link.source.as_deref(), Some("bpm"));
        assert_eq!(link.min, Some(0.0));
        assert_eq!(link.max, Some(1.0));
    }

    #[test]
    fn input_link_deltas_are_throttled_to_one_per_interval() {
        let mut store = Store::new();
        store.restore(&link_preset("bass")).expect("preset loads");
        store.drain_deltas();

        // First frame always emits.
        store.update_input_links(&audio_with_bass(0.1), Duration::from_millis(0));
        assert_eq!(store.drain_deltas().len(), 1);

        // Within 100 ms the prop still updates (the compositor reads it) but
        // no delta reaches the mirror.
        store.update_input_links(&audio_with_bass(0.4), Duration::from_millis(50));
        assert_eq!(store.drain_deltas().len(), 0);
        assert!(
            (store.state().modules["m1"].props["amount"]
                .as_f64()
                .unwrap()
                - 0.4)
                .abs()
                < 1e-6
        );

        // At 100 ms (and a >1e-3 change) exactly one delta goes out.
        store.update_input_links(&audio_with_bass(0.6), Duration::from_millis(100));
        let deltas = store.drain_deltas();
        assert_eq!(deltas.len(), 1);
        assert_eq!(deltas[0].r#type, "modules/UPDATE_ACTIVE_MODULE_PROP");
        assert!((deltas[0].payload["data"]["value"].as_f64().unwrap() - 0.6).abs() < 1e-6);

        // A pending within-interval value is flushed on request.
        store.update_input_links(&audio_with_bass(0.9), Duration::from_millis(150));
        assert_eq!(store.drain_deltas().len(), 0);
        store.flush_link_deltas();
        let deltas = store.drain_deltas();
        assert_eq!(deltas.len(), 1);
        assert!((deltas[0].payload["data"]["value"].as_f64().unwrap() - 0.9).abs() < 1e-6);
    }

    #[test]
    fn input_links_skip_unchanged_values() {
        let mut store = Store::new();
        store.restore(&link_preset("bass")).expect("preset loads");
        store.drain_deltas();

        store.update_input_links(&audio_with_bass(0.5), Duration::from_millis(0));
        assert_eq!(store.drain_deltas().len(), 1);

        store.update_input_links(&audio_with_bass(0.500_000_1), Duration::from_millis(200));
        assert_eq!(store.drain_deltas().len(), 0);
    }

    #[test]
    fn a_value_that_settles_inside_the_throttle_interval_reaches_the_mirror() {
        let mut store = Store::new();
        store.restore(&link_preset("bass")).expect("preset loads");
        store.drain_deltas();

        // The mirror receives 0.1.
        store.update_input_links(&audio_with_bass(0.1), Duration::from_millis(0));
        assert_eq!(store.drain_deltas().len(), 1);

        // Inside the interval the prop moves to 0.6 but the delta is held.
        store.update_input_links(&audio_with_bass(0.6), Duration::from_millis(50));
        assert_eq!(store.drain_deltas().len(), 0);

        // The next frame writes the same value: the prop is already correct,
        // but the mirror is still at 0.1. It must receive the final value now
        // instead of being cleared as "unchanged".
        store.update_input_links(&audio_with_bass(0.6), Duration::from_millis(60));
        let deltas = store.drain_deltas();
        assert_eq!(deltas.len(), 1);
        assert_eq!(deltas[0].r#type, "modules/UPDATE_ACTIVE_MODULE_PROP");
        assert!((deltas[0].payload["data"]["value"].as_f64().unwrap() - 0.6).abs() < 1e-6);

        // Once the mirror carries it, a steady value emits nothing more.
        store.update_input_links(&audio_with_bass(0.6), Duration::from_millis(200));
        assert_eq!(store.drain_deltas().len(), 0);
    }

    #[test]
    fn input_links_write_sub_prop_paths() {
        let mut preset = link_preset("bass");
        preset["modules"]["m1"]["props"]["position"] = json!([0.0, 0.0]);
        preset["inputs"]["inputs"]["input-a"]["data"] =
            json!({ "moduleId": "m1", "prop": "position", "path": "[1]" });
        preset["modules"]["m1"]["$props"]["position"] = json!({ "id": "input-a", "type": "float" });

        let mut store = Store::new();
        store.restore(&preset).expect("preset loads");
        store.update_input_links(&audio_with_bass(0.25), Duration::from_millis(0));

        // The registry's Bands module has no `position` prop, so the value is
        // stored without coercion, exactly like `updateProp`'s fallback.
        assert_eq!(
            store.state().modules["m1"].props["position"],
            json!([0.0, 0.25])
        );
    }

    #[test]
    fn make_active_module_unknown_sets_error_status() {
        let mut store = Store::new();
        let module = store
            .dispatch(
                "modules/makeActiveModule",
                json!({"moduleName": "Not A Module"}),
            )
            .expect("makeActiveModule dispatches");

        assert_eq!(module["$moduleName"], json!("Not A Module"));
        assert_eq!(module["meta"]["name"], json!("Not A Module"));
        assert_eq!(module["meta"]["alpha"], json!(1));
        assert_eq!(module["meta"]["enabled"], json!(false));
        assert_eq!(module["meta"]["compositeOperation"], json!("normal"));
        assert_eq!(module["props"], json!({}));
        let status = module["$status"].as_array().expect("status array");
        assert_eq!(status.len(), 1);
        assert_eq!(status[0]["type"], json!("error"));
        assert!(
            status[0]["message"]
                .as_str()
                .unwrap()
                .contains("is not registered")
        );
    }

    #[test]
    fn update_prop_stores_the_registry_default_shape() {
        let mut store = Store::new();
        let module = store
            .dispatch("modules/makeActiveModule", json!({"moduleName": "Wobble"}))
            .expect("makeActiveModule dispatches");
        let id = module["$id"].as_str().unwrap().to_string();

        store
            .dispatch(
                "modules/updateProp",
                json!({"moduleId": id, "prop": "strength", "data": {"value": 0.02}}),
            )
            .expect("updateProp dispatches");

        let module = &store.state().modules[&id];
        assert_eq!(module.props["strength"], json!(0.02));
    }

    #[test]
    fn update_prop_coerces_with_a_synthetic_strict_schema() {
        // No in-tree shader prop sets `strict`; pin the coercion call itself
        // with a synthetic schema so the pipeline is exercised.
        let mut schema = PropSchema {
            type_: "float".to_string(),
            min: Some(0.0),
            max: Some(1.0),
            strict: true,
            ..PropSchema::default()
        };
        assert_eq!(coerce_prop_value(&schema, &json!(42.0)), json!(1.0));
        assert_eq!(coerce_prop_value(&schema, &json!(-5.0)), json!(0.0));

        schema.type_ = "int".to_string();
        schema.strict = false;
        assert_eq!(coerce_prop_value(&schema, &json!(-2.5)), json!(-2.0));

        // The store applies the same pipeline for registry props (no strict):
        // values outside [min, max] pass through untouched.
        let mut store = Store::new();
        let module = store
            .dispatch("modules/makeActiveModule", json!({"moduleName": "Bands"}))
            .expect("makeActiveModule dispatches");
        let id = module["$id"].as_str().unwrap().to_string();
        store
            .dispatch(
                "modules/updateProp",
                json!({"moduleId": id, "prop": "u_ringWidth", "data": {"value": 9.0}}),
            )
            .expect("updateProp dispatches");
        assert_eq!(store.state().modules[&id].props["u_ringWidth"], json!(9.0));
    }

    #[test]
    fn update_prop_with_path_writes_the_nested_value() {
        let mut store = Store::new();
        let module = store
            .dispatch(
                "modules/makeActiveModule",
                json!({
                    "moduleName": "Not A Module",
                    "moduleMeta": {"name": "Custom"},
                }),
            )
            .expect("makeActiveModule dispatches");
        let id = module["$id"].as_str().unwrap().to_string();

        // The module has no registry schema; the fallback schema stores the
        // value as-is, and the path writes through a created array.
        store
            .dispatch(
                "modules/updateProp",
                json!({"moduleId": id, "prop": "colour", "data": {"value": 0.5, "path": "[1]"}}),
            )
            .expect("updateProp dispatches");

        assert_eq!(
            store.state().modules[&id].props["colour"],
            json!([null, 0.5])
        );
    }

    #[test]
    fn update_meta_sets_the_field() {
        let mut store = Store::new();
        let module = store
            .dispatch("modules/makeActiveModule", json!({"moduleName": "Bands"}))
            .expect("makeActiveModule dispatches");
        let id = module["$id"].as_str().unwrap().to_string();

        store
            .dispatch(
                "modules/updateMeta",
                json!({"id": id, "metaKey": "alpha", "data": 0.5}),
            )
            .expect("updateMeta dispatches");

        assert_eq!(store.state().modules[&id].meta["alpha"], json!(0.5));
    }

    #[test]
    fn set_tags_persists_globally_and_empty_tags_restore_the_registry() {
        let dir = snapshot_test_dir("module-tags-store");
        let state_path = dir.join("engine-state.json");
        let tags_path = dir.join(crate::module_tags::MODULE_TAGS_STORAGE_FILENAME);
        let mut store = Store::with_state_path(Some(&state_path));

        store
            .dispatch(
                "modules/setTags",
                json!({
                    "moduleName": "Spore Grove",
                    "tags": [" Mushroom ", "spore", "MUSHROOM", ""],
                }),
            )
            .expect("setTags dispatches");
        assert_eq!(
            store.module_tag_overrides()["Spore Grove"],
            vec!["Mushroom".to_string(), "spore".to_string()]
        );
        assert_eq!(
            crate::module_tags::load(&tags_path)["Spore Grove"],
            vec!["Mushroom".to_string(), "spore".to_string()]
        );

        // A fresh store reads the persisted overrides during construction.
        let fresh = Store::with_state_path(Some(&state_path));
        assert_eq!(
            fresh.module_tag_overrides()["Spore Grove"],
            vec!["Mushroom".to_string(), "spore".to_string()]
        );

        // The registry's own seeds stay available behind the override.
        assert!(
            fresh
                .registry_arc()
                .descriptive_tags("Spore Grove")
                .expect("Spore Grove is registered")
                .iter()
                .any(|tag| tag == "mushroom")
        );

        // Venue changes are app metadata, not preset edits: no undo entry.
        store
            .dispatch(
                "modules/setTags",
                json!({"moduleName": "Spore Grove", "tags": []}),
            )
            .expect("clearing tags dispatches");
        assert!(!store.module_tag_overrides().contains_key("Spore Grove"));
        assert!(store.undo_stack.is_empty(), "tag edits are not undoable");
        assert!(crate::module_tags::load(&tags_path).is_empty());

        fs::remove_dir_all(&dir).ok();
    }

    /// The Module Inspector's Alpha/Enable/Blend controls `commit`
    /// `modules/UPDATE_ACTIVE_MODULE_META` (`ActiveModule.vue`), so the engine
    /// must handle the mutation name itself — the action name alone left the
    /// inspector inert under engine mode.
    #[test]
    fn mutation_update_active_module_meta_sets_the_field_and_emits_the_delta() {
        let mut store = Store::new();
        let module = store
            .dispatch("modules/makeActiveModule", json!({"moduleName": "Bands"}))
            .expect("makeActiveModule dispatches");
        let id = module["$id"].as_str().unwrap().to_string();
        store.drain_deltas();

        store
            .dispatch(
                "modules/UPDATE_ACTIVE_MODULE_META",
                json!({"id": id, "metaKey": "alpha", "data": 0.5}),
            )
            .expect("the commit-shaped mutation dispatches");
        assert_eq!(store.state().modules[&id].meta["alpha"], json!(0.5));

        let deltas = store.drain_deltas();
        assert_eq!(deltas.len(), 1);
        assert_eq!(deltas[0].r#type, "modules/UPDATE_ACTIVE_MODULE_META");
        assert_eq!(
            deltas[0].payload,
            json!({"id": id, "metaKey": "alpha", "data": 0.5})
        );

        store
            .dispatch(
                "modules/UPDATE_ACTIVE_MODULE_META",
                json!({"id": id, "metaKey": "enabled", "data": false}),
            )
            .expect("the mutation handles enabled");
        assert_eq!(store.state().modules[&id].meta["enabled"], json!(false));
        let deltas = store.drain_deltas();
        assert_eq!(deltas.len(), 1);
        assert_eq!(deltas[0].payload["metaKey"], json!("enabled"));
        assert_eq!(deltas[0].payload["data"], json!(false));

        // The Blend control writes `compositeOperation` through the same
        // mutation; any meta key is stored and echoed.
        store
            .dispatch(
                "modules/UPDATE_ACTIVE_MODULE_META",
                json!({"id": id, "metaKey": "compositeOperation", "data": "multiply"}),
            )
            .expect("the mutation handles compositeOperation");
        assert_eq!(
            store.state().modules[&id].meta["compositeOperation"],
            json!("multiply")
        );
        assert_eq!(store.drain_deltas().len(), 1);
    }

    #[test]
    fn mutation_update_active_module_meta_unknown_id_is_a_noop() {
        let mut store = Store::new();
        store.drain_deltas();

        let result = store
            .dispatch(
                "modules/UPDATE_ACTIVE_MODULE_META",
                json!({"id": "missing", "metaKey": "alpha", "data": 0.5}),
            )
            .expect("an unknown module is not an error");
        assert_eq!(result, Value::Null);
        assert!(
            store.drain_deltas().is_empty(),
            "a dropped inspector write must not emit a mirror delta"
        );
    }

    #[test]
    fn update_active_module_sets_typed_keys() {
        let mut store = Store::new();
        let module = store
            .dispatch("modules/makeActiveModule", json!({"moduleName": "Bands"}))
            .expect("makeActiveModule dispatches");
        let id = module["$id"].as_str().unwrap().to_string();

        store
            .dispatch(
                "modules/updateActiveModule",
                json!({"id": id, "key": "data", "value": {"seed": 7}}),
            )
            .expect("updateActiveModule dispatches");
        store
            .dispatch(
                "modules/updateActiveModule",
                json!({"id": id, "key": "$status", "value": [{"type": "warn", "message": "hm"}]}),
            )
            .expect("updateActiveModule dispatches");

        let module = &store.state().modules[&id];
        assert_eq!(module.data, json!({"seed": 7}));
        assert_eq!(module.status.len(), 1);
    }

    /// `modules/UPDATE_ACTIVE_MODULE` is the mutation the renderer commits for
    /// renderer-owned module fields (`worker/loop.js`, the 2D Buffer module).
    /// It must share the action's typed-key semantics and delta name.
    #[test]
    fn mutation_update_active_module_sets_typed_keys() {
        let mut store = Store::new();
        let module = store
            .dispatch("modules/makeActiveModule", json!({"moduleName": "Bands"}))
            .expect("makeActiveModule dispatches");
        let id = module["$id"].as_str().unwrap().to_string();
        store.drain_deltas();

        store
            .dispatch(
                "modules/UPDATE_ACTIVE_MODULE",
                json!({"id": id, "key": "data", "value": {"seed": 3}}),
            )
            .expect("the mutation dispatches");
        assert_eq!(store.state().modules[&id].data, json!({"seed": 3}));

        let deltas = store.drain_deltas();
        assert_eq!(deltas.len(), 1);
        assert_eq!(deltas[0].r#type, "modules/UPDATE_ACTIVE_MODULE");
        assert_eq!(
            deltas[0].payload,
            json!({"id": id, "key": "data", "value": {"seed": 3}})
        );

        // An unknown id drops the write without a delta.
        let result = store
            .dispatch(
                "modules/UPDATE_ACTIVE_MODULE",
                json!({"id": "missing", "key": "data", "value": {}}),
            )
            .expect("an unknown module is not an error");
        assert_eq!(result, Value::Null);
        assert!(store.drain_deltas().is_empty());
    }

    /// `modules/UPDATE_ACTIVE_MODULE_PROP` is the mutation form of
    /// `modules/updateProp` (2D renderer data writes and plugin commits).
    #[test]
    fn mutation_update_active_module_prop_reaches_the_prop() {
        let mut store = Store::new();
        let module = store
            .dispatch("modules/makeActiveModule", json!({"moduleName": "Bands"}))
            .expect("makeActiveModule dispatches");
        let id = module["$id"].as_str().unwrap().to_string();
        store.drain_deltas();

        store
            .dispatch(
                "modules/UPDATE_ACTIVE_MODULE_PROP",
                json!({
                    "moduleId": id,
                    "prop": "u_ringWidth",
                    "data": {"value": 0.2, "type": "float", "path": ""},
                }),
            )
            .expect("the mutation dispatches");
        assert_eq!(store.state().modules[&id].props["u_ringWidth"], json!(0.2));

        let deltas = store.drain_deltas();
        assert_eq!(deltas.len(), 1);
        assert_eq!(deltas[0].r#type, "modules/UPDATE_ACTIVE_MODULE_PROP");
        assert_eq!(deltas[0].payload["moduleId"], json!(id));
        assert_eq!(deltas[0].payload["data"]["value"], json!(0.2));
    }

    #[test]
    fn remove_active_module_deletes_the_instance() {
        let mut store = Store::new();
        let module = store
            .dispatch("modules/makeActiveModule", json!({"moduleName": "Bands"}))
            .expect("makeActiveModule dispatches");
        let id = module["$id"].as_str().unwrap().to_string();

        store
            .dispatch("modules/removeActiveModule", json!({"moduleId": id}))
            .expect("remove dispatches");
        assert!(!store.state().modules.contains_key(&id));

        // Removing it again is a no-op, not an error.
        let result = store
            .dispatch("modules/removeActiveModule", json!({"moduleId": id}))
            .expect("second remove dispatches");
        assert_eq!(result, Value::Null);
    }

    #[test]
    fn every_mutation_pushes_one_delta_with_the_mirror_payload() {
        let mut store = Store::new();

        let group = store
            .dispatch("groups/createGroup", json!({"name": "Effects"}))
            .expect("createGroup dispatches");
        let group_id = group["id"].as_str().unwrap().to_string();
        let module = store
            .dispatch("modules/makeActiveModule", json!({"moduleName": "Bands"}))
            .expect("makeActiveModule dispatches");
        let module_id = module["$id"].as_str().unwrap().to_string();
        store
            .dispatch(
                "groups/ADD_MODULE_TO_GROUP",
                json!({"groupId": group_id, "moduleId": module_id}),
            )
            .expect("add dispatches");
        store
            .dispatch(
                "groups/UPDATE_GROUP_BY_KEY",
                json!({"groupId": group_id, "key": "alpha", "value": 0.5}),
            )
            .expect("update dispatches");
        store
            .dispatch(
                "modules/updateProp",
                json!({"moduleId": module_id, "prop": "u_ringWidth", "data": {"value": 0.2}}),
            )
            .expect("updateProp dispatches");
        store
            .dispatch(
                "modules/updateMeta",
                json!({"id": module_id, "metaKey": "alpha", "data": 1}),
            )
            .expect("updateMeta dispatches");
        store
            .dispatch(
                "modules/updateActiveModule",
                json!({"id": module_id, "key": "data", "value": {}}),
            )
            .expect("updateActiveModule dispatches");
        store
            .dispatch(
                "groups/REMOVE_MODULE_FROM_GROUP",
                json!({"groupId": group_id, "moduleId": module_id}),
            )
            .expect("remove-module dispatches");
        store
            .dispatch("modules/removeActiveModule", json!({"moduleId": module_id}))
            .expect("remove dispatches");

        let deltas: Vec<Value> = store
            .drain_deltas()
            .into_iter()
            .map(|mutation| serde_json::to_value(mutation).unwrap())
            .collect();

        // 6 group control inputs + group, 4 module inputs (Bands' one prop +
        // three meta), module, plus the mutations below.
        assert_eq!(deltas.len(), 19);
        // The Group's six control inputs arrive before the Group itself
        // (`groups.js:174-197`).
        for delta in &deltas[..6] {
            assert_eq!(delta["type"], json!("inputs/ADD_INPUT"));
            assert!(
                delta["payload"]["input"]["id"].is_string(),
                "every input carries its id"
            );
            assert_eq!(
                delta["payload"]["input"]["location"],
                json!("groups/UPDATE_GROUP_BY_KEY")
            );
        }
        assert_eq!(deltas[6]["type"], json!("groups/ADD_GROUP"));
        assert_eq!(deltas[6]["payload"]["group"], group);
        for delta in &deltas[7..11] {
            assert_eq!(delta["type"], json!("inputs/ADD_INPUT"));
            assert!(
                delta["payload"]["input"]["id"].is_string(),
                "every input carries its id"
            );
        }
        assert_eq!(
            deltas[7]["payload"]["input"]["data"]["prop"],
            json!("u_ringWidth")
        );
        assert_eq!(
            deltas[8]["payload"]["input"]["data"]["metaKey"],
            json!("alpha")
        );
        assert_eq!(deltas[11]["type"], json!("modules/ADD_ACTIVE_MODULE"));
        assert_eq!(deltas[11]["payload"]["module"], module);
        assert_eq!(
            deltas[12],
            json!({
                "type": "groups/ADD_MODULE_TO_GROUP",
                "payload": {"moduleId": module_id, "groupId": group_id, "position": 0}
            })
        );
        assert_eq!(
            deltas[13],
            json!({
                "type": "groups/UPDATE_GROUP_BY_KEY",
                "payload": {"groupId": group_id, "key": "alpha", "data": 0.5}
            })
        );
        assert_eq!(
            deltas[14],
            json!({
                "type": "modules/UPDATE_ACTIVE_MODULE_PROP",
                "payload": {
                    "moduleId": module_id,
                    "prop": "u_ringWidth",
                    "data": {"value": 0.2, "type": "float", "path": ""}
                }
            })
        );
        assert_eq!(
            deltas[15],
            json!({
                "type": "modules/UPDATE_ACTIVE_MODULE_META",
                "payload": {"id": module_id, "metaKey": "alpha", "data": 1}
            })
        );
        assert_eq!(
            deltas[16],
            json!({
                "type": "modules/UPDATE_ACTIVE_MODULE",
                "payload": {"id": module_id, "key": "data", "value": {}}
            })
        );
        assert_eq!(deltas[17]["type"], json!("groups/REMOVE_MODULE_FROM_GROUP"));
        assert_eq!(deltas[18]["type"], json!("modules/REMOVE_ACTIVE_MODULE"));
        assert_eq!(deltas[18]["payload"], json!({"moduleId": module_id}));
    }

    #[test]
    fn unknown_action_returns_null_and_emits_nothing() {
        let mut store = Store::new();
        let result = store
            .dispatch("scenes/hydrateScenes", json!({"anything": true}))
            .expect("unknown actions are accepted");
        assert_eq!(result, Value::Null);
        assert!(store.drain_deltas().is_empty());
    }

    #[test]
    fn missing_required_field_is_a_structured_error() {
        let mut store = Store::new();
        let error = store
            .dispatch("groups/ADD_MODULE_TO_GROUP", json!({"groupId": "g1"}))
            .expect_err("missing moduleId must error");
        match error {
            StoreError::InvalidPayload { action, detail } => {
                assert_eq!(action, "groups/ADD_MODULE_TO_GROUP");
                assert!(detail.contains("moduleId"));
            }
            other => panic!("unexpected error: {other}"),
        }
    }

    // ————————————————— Output Windows —————————————————

    #[test]
    fn create_window_mints_an_id_emits_the_mirror_record_and_queues_the_native_window() {
        let mut store = Store::new();
        let id = store
            .dispatch("windows/createWindow", json!({}))
            .expect("createWindow dispatches");
        let id = id.as_str().expect("the action returns the window id");
        assert_eq!(id.len(), 36, "UUID v4 length");

        let deltas = store.drain_deltas();
        assert_eq!(deltas.len(), 1);
        assert_eq!(deltas[0].r#type, "windows/ADD_WINDOW");
        assert_eq!(deltas[0].payload["id"], json!(id));
        assert_eq!(deltas[0].payload["width"], json!(300));
        assert_eq!(deltas[0].payload["height"], json!(300));
        assert_eq!(deltas[0].payload["title"], json!("VmodV Output"));
        assert_eq!(deltas[0].payload["fullscreen"], json!(false));
        assert_eq!(deltas[0].payload["outputId"], json!(""));

        assert_eq!(store.window_registry().len(), 1);
        let commands = store.take_window_commands();
        assert_eq!(commands.len(), 1);
        match &commands[0] {
            WindowCommand::Open(spec) => {
                assert_eq!(spec.id, id);
                assert_eq!((spec.width, spec.height), (300, 300));
                assert_eq!(spec.x, None);
            }
            other => panic!("expected Open, got {other:?}"),
        }
        // The loop applies each command exactly once.
        assert!(store.take_window_commands().is_empty());
    }

    #[test]
    fn create_window_applies_requested_fields_with_clamping() {
        let mut store = Store::new();
        let result = store
            .dispatch(
                "windows/createWindow",
                json!({
                    "id": "window-left",
                    "name": "Left Screen",
                    "width": 4,
                    "height": 40000,
                    "x": -1200,
                    "y": 30,
                    "monitor": 1,
                    "fullscreen": true,
                }),
            )
            .expect("createWindow dispatches");
        assert_eq!(result, json!("window-left"));

        let deltas = store.drain_deltas();
        assert_eq!(deltas[0].r#type, "windows/ADD_WINDOW");
        assert_eq!(deltas[0].payload["title"], json!("Left Screen"));
        assert_eq!(deltas[0].payload["width"], json!(64));
        assert_eq!(deltas[0].payload["height"], json!(8192));
        assert_eq!(deltas[0].payload["x"], json!(-1200));
        assert_eq!(deltas[0].payload["y"], json!(30));
        assert_eq!(deltas[0].payload["fullscreen"], json!(true));

        match &store.take_window_commands()[0] {
            WindowCommand::Open(spec) => {
                assert_eq!(spec.monitor, Some(1));
                assert!(spec.fullscreen);
            }
            other => panic!("expected Open, got {other:?}"),
        }
    }

    #[test]
    fn create_window_rejects_a_duplicate_id_without_a_delta_or_command() {
        let mut store = Store::new();
        store
            .dispatch("windows/createWindow", json!({"id": "dup"}))
            .expect("first create");
        let _ = store.drain_deltas();
        let _ = store.take_window_commands();

        let error = store
            .dispatch("windows/createWindow", json!({"id": "dup"}))
            .expect_err("a duplicate id must not silently replace the window");
        match error {
            StoreError::InvalidPayload { action, detail } => {
                assert_eq!(action, "windows/createWindow");
                assert!(detail.contains("dup"), "detail: {detail}");
            }
            other => panic!("unexpected error: {other}"),
        }
        assert!(store.drain_deltas().is_empty());
        assert!(store.take_window_commands().is_empty());
        assert_eq!(store.window_registry().len(), 1);
    }

    #[test]
    fn add_window_replay_registers_the_same_mirror_record() {
        let mut store = Store::new();
        store
            .dispatch(
                "windows/ADD_WINDOW",
                json!({
                    "id": "replayed",
                    "title": "Replayed",
                    "width": 1280,
                    "height": 720,
                    "pixelRatio": 1,
                    "x": 0,
                    "y": 0,
                    "fullscreen": false,
                    "backgroundColor": "#000",
                    "outputId": "",
                }),
            )
            .expect("ADD_WINDOW registers");

        let deltas = store.drain_deltas();
        assert_eq!(deltas[0].payload["title"], json!("Replayed"));
        assert_eq!(deltas[0].payload["width"], json!(1280));
        assert!(store.window_registry().spec("replayed").is_some());
        match &store.take_window_commands()[0] {
            WindowCommand::Open(spec) => {
                assert_eq!(spec.title, "Replayed");
                assert_eq!((spec.width, spec.height), (1280, 720));
            }
            other => panic!("expected Open, got {other:?}"),
        }
    }

    #[test]
    fn remove_window_emits_the_mirror_delta_and_queues_close() {
        let mut store = Store::new();
        store
            .dispatch("windows/createWindow", json!({"id": "a"}))
            .expect("create");
        let _ = store.drain_deltas();
        let _ = store.take_window_commands();

        let result = store
            .dispatch("windows/removeWindow", json!({"id": "a"}))
            .expect("removeWindow dispatches");
        assert_eq!(result, Value::Null);

        let deltas = store.drain_deltas();
        assert_eq!(deltas.len(), 1);
        assert_eq!(deltas[0].r#type, "windows/REMOVE_WINDOW");
        assert_eq!(deltas[0].payload, json!("a"));
        assert!(store.window_registry().is_empty());
        assert_eq!(
            store.take_window_commands(),
            vec![WindowCommand::Close("a".to_string())]
        );
    }

    #[test]
    fn removing_an_unknown_window_is_a_silent_noop() {
        let mut store = Store::new();
        let result = store
            .dispatch("windows/removeWindow", json!({"id": "missing"}))
            .expect("removeWindow dispatches");
        assert_eq!(result, Value::Null);
        assert!(store.drain_deltas().is_empty());
        assert!(store.take_window_commands().is_empty());

        let error = store
            .dispatch("windows/removeWindow", json!({}))
            .expect_err("the id is required");
        assert!(matches!(
            error,
            StoreError::InvalidPayload { action, .. } if action == "windows/removeWindow"
        ));
    }

    #[test]
    fn a_natively_closed_window_emits_remove_without_a_close_command() {
        let mut store = Store::new();
        store
            .dispatch("windows/createWindow", json!({"id": "native"}))
            .expect("create");
        let _ = store.drain_deltas();
        let _ = store.take_window_commands();

        assert!(store.window_closed_natively("native"));
        let deltas = store.drain_deltas();
        assert_eq!(deltas[0].r#type, "windows/REMOVE_WINDOW");
        assert_eq!(deltas[0].payload, json!("native"));
        assert!(store.window_registry().is_empty());
        assert!(
            store.take_window_commands().is_empty(),
            "the window is already gone; the loop must not close it again"
        );
        assert!(!store.window_closed_natively("native"));
    }

    #[test]
    fn sync_state_lists_the_open_output_windows() {
        let mut store = Store::new();
        store
            .dispatch(
                "windows/createWindow",
                json!({"id": "sync-a", "name": "A", "width": 800}),
            )
            .expect("create");
        store
            .dispatch("windows/createWindow", json!({"id": "sync-b"}))
            .expect("create");

        let sync = store.sync_state();
        let windows = sync["windows"].as_array().expect("windows array");
        assert_eq!(windows.len(), 2);
        assert_eq!(windows[0]["id"], json!("sync-a"));
        assert_eq!(windows[0]["title"], json!("A"));
        assert_eq!(windows[0]["width"], json!(800));
        assert_eq!(windows[1]["id"], json!("sync-b"));
    }

    #[test]
    fn snapshot_has_six_keys_plus_version_and_render_order() {
        let mut store = Store::new();
        store
            .dispatch(
                "groups/createGroup",
                json!({"id": "a", "name": "Effects", "enabled": 1}),
            )
            .expect("createGroup dispatches");
        store
            .dispatch(
                "groups/createGroup",
                json!({"id": "gallery", "name": GALLERY_GROUP_NAME}),
            )
            .expect("createGroup dispatches");

        let snapshot = store.snapshot();
        for key in [
            "groups",
            "modules",
            "inputs",
            "expressions",
            "tweens",
            "midi",
            "version",
            "renderOrder",
        ] {
            assert!(snapshot.get(key).is_some(), "snapshot is missing key {key}");
        }
        assert_eq!(snapshot["version"], json!(1));
        // Gallery group is dropped from the preset, and the render order moves
        // it to the end of the live list: [a, gallery] -> [0, 1].
        assert_eq!(snapshot["groups"].as_array().unwrap().len(), 1);
        assert_eq!(snapshot["renderOrder"], json!([0, 1]));
    }

    #[test]
    fn snapshot_round_trips_through_the_preset_loader() {
        let mut store = Store::new();
        store
            .dispatch(
                "groups/createGroup",
                json!({"id": "a", "name": "Effects", "enabled": 1, "clearing": true}),
            )
            .expect("createGroup dispatches");
        let module = store
            .dispatch("modules/makeActiveModule", json!({"moduleName": "Bands"}))
            .expect("makeActiveModule dispatches");
        let module_id = module["$id"].as_str().unwrap().to_string();
        store
            .dispatch(
                "groups/ADD_MODULE_TO_GROUP",
                json!({"groupId": "a", "moduleId": module_id}),
            )
            .expect("add dispatches");
        store
            .dispatch(
                "modules/updateProp",
                json!({"moduleId": module_id, "prop": "u_ringWidth", "data": {"value": 0.3}}),
            )
            .expect("updateProp dispatches");

        let snapshot = store.snapshot();
        let mut restored = Store::new();
        restored
            .restore(&snapshot)
            .expect("the engine snapshot loads");

        assert_eq!(restored.state().groups, store.state().groups);
        assert_eq!(restored.state().modules, store.state().modules);
        assert_eq!(
            restored.state().modules[&module_id].props["u_ringWidth"],
            json!(0.3)
        );
    }

    #[test]
    fn snapshot_with_engine_sidecar_round_trips_and_is_ignored_by_the_loader() {
        let mut store = Store::new();
        store
            .dispatch("groups/createGroup", json!({"id": "a", "name": "Effects"}))
            .expect("createGroup dispatches");

        let snapshot = store.snapshot_with_engine(42);
        assert_eq!(snapshot[ENGINE_SIDECAR_KEY], json!({"framesPresented": 42}));
        assert_eq!(frames_presented_in(&snapshot), Some(42));

        // The sidecar is not a preset key: loading it leaves the state intact
        // and the loader treats it as (ignored) metadata.
        let mut restored = Store::new();
        restored.restore(&snapshot).expect("snapshot loads");
        assert_eq!(restored.state().groups.len(), 1);
        assert!(restored.snapshot().get(ENGINE_SIDECAR_KEY).is_none());
    }

    #[test]
    fn deferred_snapshot_payload_matches_the_synchronous_document() {
        let mut store = Store::new();
        store
            .dispatch(
                "groups/createGroup",
                json!({"id": "a", "name": "Effects", "enabled": 1}),
            )
            .expect("createGroup dispatches");
        store
            .dispatch(
                "groups/createGroup",
                json!({"id": "gallery", "name": GALLERY_GROUP_NAME}),
            )
            .expect("createGroup dispatches");
        store.state.tweens = json!([
            {"id": "tween-1", "duration": 1000, "data": [[0], [1]]},
            {"id": "tween-2", "duration": 2000, "data": [[1], [0]]},
        ]);
        store.state.midi = json!({"devices": {"kbd": {"name": "Keys"}}});

        let expected = store.snapshot_with_engine(7);
        let payload = SnapshotPayload::Deferred {
            state: Box::new(store.state.clone_for_snapshot()),
            tweens: clone_snapshot_slot(&store.state.tweens),
            frames_presented: Some(7),
        };
        assert_eq!(
            payload.build(),
            expected,
            "the worker-built document must be byte-identical to the synchronous one"
        );
    }

    #[test]
    fn restore_replaces_the_state_and_drops_pending_deltas() {
        let mut store = Store::new();
        store
            .dispatch("groups/createGroup", json!({"id": "old", "name": "Old"}))
            .expect("createGroup dispatches");
        assert!(store.pending_delta_count() > 0);

        store
            .restore(&json!({"groups": [plain_group("new", "New")]}))
            .expect("restore loads");
        assert_eq!(store.state().groups.len(), 1);
        assert_eq!(store.state().groups[0].id, "new");
        // Every pre-restore mutation is dropped (they reference deleted
        // objects); the only queued delta is the post-restore row re-publish.
        let deltas = store.drain_deltas();
        assert_eq!(deltas.len(), 1, "{deltas:?}");
        assert_eq!(deltas[0].r#type, "scenes/SET_ACTIVE_ROWS");
        assert_eq!(deltas[0].payload, json!({}), "no Scene-stamped Group");
    }

    #[test]
    fn prop_path_writer_handles_lodash_style_paths() {
        let mut value = json!({"a": [1, 2], "b": {"c": 0}});
        set_json_path(&mut value, "b.c", json!(5));
        assert_eq!(value["b"]["c"], json!(5));

        set_json_path(&mut value, "a[1]", json!(9));
        assert_eq!(value["a"], json!([1, 9]));

        let mut colour = json!({"r": 0, "g": 0, "b": 0, "a": 0});
        set_json_path(&mut colour, "[g]", json!(1.0));
        assert_eq!(colour["g"], json!(1.0));

        let mut nested = Value::Null;
        set_json_path(&mut nested, "[0].x", json!(true));
        assert_eq!(nested, json!([{"x": true}]));
    }

    /// A minimal module instance for tests that seed the state directly.
    fn csv_module(id: &str, meta: Value) -> ModuleInstance {
        ModuleInstance {
            id: id.to_string(),
            module_name: "Bands".to_string(),
            meta,
            props: json!({}),
            data: json!({}),
            dollar_props: json!({}),
            status: Vec::new(),
            extra: serde_json::Map::new(),
        }
    }

    #[test]
    fn add_input_returns_the_record_and_emits_the_mirror_delta() {
        let mut store = Store::new();
        let input = store
            .dispatch(
                "inputs/addInput",
                json!({
                    "type": "action",
                    "getLocation": "modules.active[\"m\"].props.alpha",
                    "location": "modules/updateProp",
                    "data": { "moduleId": "m", "prop": "alpha" },
                }),
            )
            .expect("addInput dispatches");
        let id = input["id"].as_str().expect("id assigned").to_string();
        assert_eq!(input["type"], json!("action"));
        assert_eq!(
            input["getLocation"],
            json!("modules.active[\"m\"].props.alpha")
        );
        assert!(store.state().inputs.contains_key(&id));

        let deltas = store.drain_deltas();
        assert_eq!(deltas.len(), 1);
        assert_eq!(deltas[0].r#type, "inputs/ADD_INPUT");
        assert_eq!(deltas[0].payload["input"]["id"], json!(id));

        // The mutation-shaped `{ input }` payload is accepted too.
        store
            .dispatch(
                "inputs/addInput",
                json!({"input": {"id": "known", "type": "commit"}}),
            )
            .expect("addInput accepts a mutation payload");
        assert!(store.state().inputs.contains_key("known"));
    }

    #[test]
    fn create_input_link_defaults_bounds_and_requires_source_and_target() {
        let mut store = Store::new();
        store
            .dispatch(
                "inputs/addInput",
                json!({"id": "input-1", "type": "action", "location": "modules/updateProp"}),
            )
            .expect("addInput");
        store.drain_deltas();

        assert_eq!(
            store
                .dispatch(
                    "inputs/createInputLink",
                    json!({"inputId": "missing", "source": "meyda", "type": "getter"}),
                )
                .expect("createInputLink"),
            json!(false)
        );
        assert_eq!(
            store
                .dispatch(
                    "inputs/createInputLink",
                    json!({"inputId": "input-1", "type": "getter"}),
                )
                .expect("createInputLink"),
            json!(false)
        );

        let created = store
            .dispatch(
                "inputs/createInputLink",
                json!({
                    "inputId": "input-1",
                    "type": "getter",
                    "location": "meyda/getFeature",
                    "source": "meyda",
                    "args": ["bass"],
                }),
            )
            .expect("createInputLink");
        assert_eq!(created, json!(true));

        let link = &store.state().input_links["input-1"];
        assert!(link.is_getter());
        assert_eq!(link.args, Some(vec![json!("bass")]));
        // JS destructuring defaults: absent bounds become 0/1.
        assert_eq!(link.min, Some(0.0));
        assert_eq!(link.max, Some(1.0));

        let deltas = store.drain_deltas();
        assert_eq!(deltas.len(), 1);
        assert_eq!(deltas[0].r#type, "inputs/ADD_INPUT_LINK");
        assert_eq!(deltas[0].payload["inputLink"]["id"], json!("input-1"));
    }

    #[test]
    fn update_and_remove_input_link_edit_the_record_and_drop_tweens() {
        let mut store = Store::new();
        store
            .dispatch(
                "inputs/addInput",
                json!({"id": "input-2", "type": "action", "location": "modules/updateProp"}),
            )
            .expect("addInput");
        store
            .dispatch(
                "inputs/createInputLink",
                json!({
                    "inputId": "input-2",
                    "type": "state",
                    "location": "beats.kick",
                    "source": "tween",
                }),
            )
            .expect("createInputLink");
        store.state.tweens = json!([{"id": "input-2", "data": [[0], [1]]}]);
        store.drain_deltas();

        store
            .dispatch(
                "inputs/updateInputLink",
                json!({"inputId": "input-2", "key": "min", "value": 2}),
            )
            .expect("updateInputLink");
        assert_eq!(store.state().input_links["input-2"].min, Some(2.0));
        assert_eq!(store.state().input_links["input-2"].max, Some(1.0));

        store
            .dispatch("inputs/removeInputLink", json!({"inputId": "input-2"}))
            .expect("removeInputLink");
        assert!(!store.state().input_links.contains_key("input-2"));
        assert_eq!(store.state().tweens, json!([]));

        let deltas = store.drain_deltas();
        let names: Vec<&str> = deltas.iter().map(|delta| delta.r#type.as_str()).collect();
        assert_eq!(
            names,
            vec![
                "inputs/UPDATE_INPUT_LINK",
                "inputs/REMOVE_INPUT_LINK",
                "tweens/REMOVE_TWEEN"
            ]
        );
    }

    #[test]
    fn recreating_a_tween_link_as_meyda_drops_the_old_descriptor() {
        let mut store = Store::new();
        store
            .dispatch(
                "inputs/addInput",
                json!({"id": "input-replace", "type": "action", "location": "modules/updateProp"}),
            )
            .expect("addInput");
        store
            .dispatch(
                "inputs/createInputLink",
                json!({
                    "inputId": "input-replace",
                    "type": "state",
                    "location": "beats.kick",
                    "source": "tween"
                }),
            )
            .expect("create tween link");
        store
            .dispatch(
                "tweens/createTween",
                json!({"id": "input-replace", "data": [[0.0], [1.0]], "duration": 2.0}),
            )
            .expect("createTween");
        store.drain_deltas();

        store
            .dispatch(
                "inputs/createInputLink",
                json!({
                    "inputId": "input-replace",
                    "type": "getter",
                    "location": "meyda/getFeature",
                    "args": ["mid"],
                    "source": "meyda"
                }),
            )
            .expect("replace tween link");

        assert_eq!(
            store.state().input_links["input-replace"].source.as_deref(),
            Some("meyda")
        );
        assert_eq!(store.state().tweens, json!([]));
        let deltas = store.drain_deltas();
        assert!(
            deltas
                .iter()
                .any(|delta| delta.r#type == "tweens/REMOVE_TWEEN")
        );
    }

    #[test]
    fn updating_a_draw_link_source_drops_the_old_curve_descriptor() {
        let mut store = Store::new();
        store
            .dispatch(
                "inputs/addInput",
                json!({"id": "input-draw-replace", "type": "action", "location": "modules/updateProp"}),
            )
            .expect("addInput");
        store
            .dispatch(
                "inputs/createInputLink",
                json!({
                    "inputId": "input-draw-replace",
                    "type": "state",
                    "location": "draw.get.value",
                    "source": "draw"
                }),
            )
            .expect("create draw link");
        store.state.tweens = json!([{
            "id": "input-draw-replace",
            "data": [[0.0, 0.0], [1.0, 1.0]]
        }]);
        store.drain_deltas();

        store
            .dispatch(
                "inputs/updateInputLink",
                json!({"inputId": "input-draw-replace", "key": "source", "value": "meyda"}),
            )
            .expect("replace draw source");

        assert_eq!(
            store.state().input_links["input-draw-replace"]
                .source
                .as_deref(),
            Some("meyda")
        );
        assert_eq!(store.state().tweens, json!([]));
        let deltas = store.drain_deltas();
        assert!(
            deltas
                .iter()
                .any(|delta| delta.r#type == "tweens/REMOVE_TWEEN")
        );
    }

    #[test]
    fn removing_a_draw_link_drops_the_curve_descriptor() {
        let mut store = Store::new();
        store
            .dispatch(
                "inputs/addInput",
                json!({"id": "input-draw", "type": "action", "location": "modules/updateProp"}),
            )
            .expect("addInput");
        store
            .dispatch(
                "inputs/createInputLink",
                json!({
                    "inputId": "input-draw",
                    "type": "state",
                    "location": "tweens.tweens['input-draw'].value[0]",
                    "source": "draw",
                }),
            )
            .expect("createInputLink");
        store.state.tweens = json!([{
            "id": "input-draw",
            "data": [[0.0], [0.5], [1.0]],
            "keyframeTimes": [0.0, 0.5, 1.0],
            "easing": "linear",
        }]);
        store.drain_deltas();

        store
            .dispatch("inputs/removeInputLink", json!({"inputId": "input-draw"}))
            .expect("removeInputLink");

        assert!(!store.state().input_links.contains_key("input-draw"));
        assert_eq!(
            store.state().tweens,
            json!([]),
            "the drawn descriptor is owned by its link"
        );
        let deltas = store.drain_deltas();
        assert!(
            deltas
                .iter()
                .any(|delta| delta.r#type == "tweens/REMOVE_TWEEN")
        );
    }

    /// The Input Config min/max fields commit `inputs/UPDATE_INPUT_LINK`
    /// (`InputConfig.vue`); the mutation name must reach the same record the
    /// action edits and emit the mirror's mutation delta.
    #[test]
    fn mutation_update_input_link_edits_an_existing_link() {
        let mut store = Store::new();
        store
            .dispatch(
                "inputs/addInput",
                json!({"id": "input-link", "type": "action", "location": "modules/updateProp"}),
            )
            .expect("addInput");
        store
            .dispatch(
                "inputs/createInputLink",
                json!({"inputId": "input-link", "type": "getter", "source": "meyda"}),
            )
            .expect("createInputLink");
        store.drain_deltas();

        store
            .dispatch(
                "inputs/UPDATE_INPUT_LINK",
                json!({"inputId": "input-link", "key": "min", "value": 0.25}),
            )
            .expect("the mutation dispatches");
        assert_eq!(store.state().input_links["input-link"].min, Some(0.25));

        let deltas = store.drain_deltas();
        assert_eq!(deltas.len(), 1);
        assert_eq!(deltas[0].r#type, "inputs/UPDATE_INPUT_LINK");
        assert_eq!(
            deltas[0].payload,
            json!({"inputId": "input-link", "key": "min", "value": 0.25})
        );

        // JS returns early when the link does not exist — no state, no delta.
        let result = store
            .dispatch(
                "inputs/UPDATE_INPUT_LINK",
                json!({"inputId": "missing", "key": "min", "value": 0.5}),
            )
            .expect("an unknown link is not an error");
        assert_eq!(result, Value::Null);
        assert!(store.drain_deltas().is_empty());
    }

    #[test]
    fn focused_input_round_trips_and_clears() {
        let mut store = Store::new();
        store
            .dispatch(
                "inputs/setFocusedInput",
                json!({"id": "input-3", "title": "Gain"}),
            )
            .expect("setFocusedInput");
        assert_eq!(
            store.state().focused_input,
            json!({"id": "input-3", "title": "Gain"})
        );
        store
            .dispatch("inputs/clearFocusedInput", Value::Null)
            .expect("clearFocusedInput");
        assert_eq!(
            store.state().focused_input,
            json!({"id": null, "title": null})
        );
        let deltas = store.drain_deltas();
        assert_eq!(deltas.len(), 2);
        assert_eq!(deltas[1].r#type, "inputs/SET_FOCUSED_INPUT");
    }

    #[test]
    fn meta_links_write_module_meta_and_emit_the_update_meta_delta() {
        use std::time::Duration;
        let mut store = Store::new();
        store.state.modules.insert(
            "m-meta".to_string(),
            csv_module("m-meta", json!({ "alpha": 1.0, "enabled": true })),
        );
        store
            .dispatch(
                "inputs/addInput",
                json!({
                    "id": "input-meta",
                    "type": "action",
                    "location": "modules/updateMeta",
                    "data": {"id": "m-meta", "metaKey": "alpha"},
                }),
            )
            .expect("addInput");
        store
            .dispatch(
                "inputs/createInputLink",
                json!({
                    "inputId": "input-meta",
                    "type": "getter",
                    "location": "meyda/getFeature",
                    "source": "meyda",
                    "args": ["bass"],
                    "min": 0.2,
                    "max": 0.8,
                }),
            )
            .expect("createInputLink");
        store.drain_deltas();

        let audio = AudioFrame {
            bass: 0.5,
            ..Default::default()
        };
        store.update_input_links(&audio, Duration::ZERO);

        let module = store.state().modules.get("m-meta").expect("module");
        assert!((module.meta["alpha"].as_f64().unwrap() - 0.5).abs() < 1e-6);
        let deltas = store.drain_deltas();
        assert_eq!(deltas.len(), 1);
        assert_eq!(deltas[0].r#type, "modules/UPDATE_ACTIVE_MODULE_META");
        assert_eq!(deltas[0].payload["id"], json!("m-meta"));
        assert_eq!(deltas[0].payload["metaKey"], json!("alpha"));
        assert!((deltas[0].payload["data"].as_f64().unwrap() - 0.5).abs() < 1e-6);
    }

    #[test]
    fn module_registry_schema_for_bands_ring_width() {
        let registry = ModuleRegistry::builtin();
        let schema = registry
            .prop_schema("Bands", "u_ringWidth")
            .expect("Bands declares u_ringWidth");
        assert_eq!(schema.type_, "float");
        assert_eq!(schema.min, Some(0.01));
        assert_eq!(schema.max, Some(0.5));
        assert!(!schema.strict);
        assert_eq!(schema.default, Some(json!(0.05)));
        assert!(registry.prop_schema("Bands", "nope").is_none());
        assert!(registry.prop_schema("Nope", "u_ringWidth").is_none());
    }

    // ————————————————— Expressions (WS-12) —————————————————

    /// A one-module preset with no links and no expressions.
    fn expression_preset() -> Value {
        let mut preset = link_preset("bass");
        preset["inputs"]["inputLinks"] = json!({});
        preset["expressions"] = json!({ "assignments": {} });
        preset
    }

    /// [`expression_preset`] plus one assignment on `input-a`.
    fn preset_with_expression(expression: &str, evaluate_every_frame: bool) -> Value {
        let mut preset = expression_preset();
        preset["expressions"] = json!({
            "assignments": {
                "ex-1": {
                    "id": "ex-1",
                    "inputId": "input-a",
                    "expression": expression,
                    "evaluateEveryFrame": evaluate_every_frame,
                }
            }
        });
        preset
    }

    fn amount(store: &Store) -> f64 {
        store.state().modules["m1"].props["amount"]
            .as_f64()
            .expect("amount is numeric")
    }

    #[test]
    fn expression_transforms_a_manual_update_prop_write() {
        let mut store = Store::new();
        store
            .restore(&preset_with_expression("value * 3", false))
            .expect("preset loads");
        store.drain_deltas();

        store
            .dispatch(
                "modules/updateProp",
                json!({
                    "moduleId": "m1",
                    "prop": "amount",
                    "data": { "value": 2.0 },
                }),
            )
            .expect("updateProp dispatches");

        assert!((amount(&store) - 6.0).abs() < 1e-6);
        let deltas = store.drain_deltas();
        assert_eq!(deltas.len(), 1);
        assert_eq!(deltas[0].r#type, "modules/UPDATE_ACTIVE_MODULE_PROP");
        assert!((deltas[0].payload["data"]["value"].as_f64().unwrap() - 6.0).abs() < 1e-6);
    }

    #[test]
    fn expression_transforms_an_audio_link_write() {
        let mut preset = preset_with_expression("value * 2", false);
        preset["inputs"]["inputLinks"] = link_preset("bass")["inputs"]["inputLinks"].clone();
        let mut store = Store::new();
        store.restore(&preset).expect("preset loads");
        store.drain_deltas();

        store.update_input_links(&audio_with_bass(0.25), Duration::from_millis(0));

        assert!((amount(&store) - 0.5).abs() < 1e-6);
        let deltas = store.drain_deltas();
        assert_eq!(deltas.len(), 1);
        assert!((deltas[0].payload["data"]["value"].as_f64().unwrap() - 0.5).abs() < 1e-6);
    }

    #[test]
    fn expression_transforms_a_meta_link_write() {
        let mut preset = expression_preset();
        preset["modules"]["m1"]["meta"]["alphaInputId"] = json!("input-meta");
        preset["inputs"]["inputs"]["input-meta"] = json!({
            "id": "input-meta",
            "type": "action",
            "data": { "id": "m1", "metaKey": "alpha" },
            "getLocation": "modules.active[\"m1\"].meta.alpha",
            "location": "modules/updateMeta",
        });
        preset["inputs"]["inputLinks"]["input-meta"] = json!({
            "id": "input-meta",
            "type": "getter",
            "location": "meyda/getFeature",
            "source": "meyda",
            "args": ["bass"],
        });
        preset["expressions"] = json!({
            "assignments": {
                "ex-meta": {
                    "id": "ex-meta",
                    "inputId": "input-meta",
                    "expression": "value * 2",
                    "evaluateEveryFrame": false,
                }
            }
        });

        let mut store = Store::new();
        store.restore(&preset).expect("preset loads");
        store.drain_deltas();
        store.update_input_links(&audio_with_bass(0.25), Duration::from_millis(0));

        let module = store.state().modules.get("m1").expect("module");
        assert!((module.meta["alpha"].as_f64().unwrap() - 0.5).abs() < 1e-6);
        let deltas = store.drain_deltas();
        assert_eq!(deltas.len(), 1);
        assert_eq!(deltas[0].r#type, "modules/UPDATE_ACTIVE_MODULE_META");
        assert!((deltas[0].payload["data"].as_f64().unwrap() - 0.5).abs() < 1e-6);
    }

    #[test]
    fn expression_transforms_a_group_link_write() {
        let mut store = Store::new();
        let group = store
            .dispatch("groups/createGroup", json!({ "name": "Effects" }))
            .expect("createGroup dispatches");
        let group_id = group["id"].as_str().expect("id").to_string();
        let input = store
            .dispatch(
                "inputs/addInput",
                json!({
                    "id": "input-alpha",
                    "type": "commit",
                    "location": "groups/UPDATE_GROUP_BY_KEY",
                    "data": { "groupId": group_id, "key": "alpha" },
                }),
            )
            .expect("addInput dispatches");
        assert_eq!(input["id"], json!("input-alpha"));
        store
            .dispatch(
                "groups/UPDATE_GROUP_BY_KEY",
                json!({ "groupId": group_id, "key": "alphaInputId", "value": "input-alpha" }),
            )
            .expect("bind alpha input");
        store
            .dispatch(
                "expressions/create",
                json!({
                    "id": "ex-group",
                    "inputId": "input-alpha",
                    "expression": "value * 2",
                }),
            )
            .expect("create expression");
        store
            .dispatch(
                "inputs/createInputLink",
                json!({
                    "inputId": "input-alpha",
                    "source": "meyda",
                    "type": "getter",
                    "location": "meyda/getFeature",
                    "args": ["bass"],
                }),
            )
            .expect("create link");
        store.drain_deltas();

        store.update_input_links(&audio_with_bass(0.25), Duration::from_millis(0));

        let live = store.state().find_group(&group_id).expect("group");
        assert!((live.alpha - 0.5).abs() < 1e-6);
        let deltas = store.drain_deltas();
        assert_eq!(deltas.len(), 1);
        assert_eq!(deltas[0].r#type, "groups/UPDATE_GROUP_BY_KEY");
        assert_eq!(deltas[0].payload["key"], json!("alpha"));
        assert!((deltas[0].payload["data"].as_f64().unwrap() - 0.5).abs() < 1e-6);
    }

    #[test]
    fn evaluate_every_frame_runs_once_per_frame_without_recursion() {
        let mut store = Store::new();
        store
            .restore(&preset_with_expression("value + 1", true))
            .expect("preset loads");
        store.drain_deltas();

        store.update_input_links(&AudioFrame::default(), Duration::from_millis(0));
        assert!((amount(&store) - 1.0).abs() < 1e-6);

        store.update_input_links(&AudioFrame::default(), Duration::from_millis(16));
        // Exactly one evaluation per frame: 0 → 1 → 2, never 3.
        assert!((amount(&store) - 2.0).abs() < 1e-6);

        store.update_input_links(&AudioFrame::default(), Duration::from_millis(32));
        assert!((amount(&store) - 3.0).abs() < 1e-6);
    }

    #[test]
    fn expressions_actions_mutate_state_and_emit_mirror_deltas() {
        let mut store = Store::new();
        store.restore(&expression_preset()).expect("preset loads");
        store.drain_deltas();

        let created = store
            .dispatch(
                "expressions/create",
                json!({ "id": "ex-new", "inputId": "input-a", "expression": "value * 2" }),
            )
            .expect("create dispatches");
        assert_eq!(created, json!("ex-new"));
        assert_eq!(store.state().expressions["ex-new"].expression, "value * 2");
        let deltas = store.drain_deltas();
        assert_eq!(deltas.len(), 1);
        assert_eq!(deltas[0].r#type, "expressions/ADD_EXPRESSION");
        assert_eq!(
            deltas[0].payload["assignment"]["expression"],
            json!("value * 2")
        );
        assert_eq!(deltas[0].payload["assignment"]["inputId"], json!("input-a"));

        store
            .dispatch(
                "modules/updateProp",
                json!({
                    "moduleId": "m1",
                    "prop": "amount",
                    "data": { "value": 4.0 },
                }),
            )
            .expect("updateProp dispatches");
        assert!((amount(&store) - 8.0).abs() < 1e-6);
        store.drain_deltas();

        let updated = store
            .dispatch(
                "expressions/update",
                json!({ "id": "ex-new", "expression": "value + 5" }),
            )
            .expect("update dispatches");
        assert_eq!(updated, json!("ex-new"));
        let deltas = store.drain_deltas();
        assert_eq!(deltas.len(), 1);
        assert_eq!(deltas[0].r#type, "expressions/ADD_EXPRESSION");

        store
            .dispatch(
                "modules/updateProp",
                json!({
                    "moduleId": "m1",
                    "prop": "amount",
                    "data": { "value": 4.0 },
                }),
            )
            .expect("updateProp dispatches");
        assert!((amount(&store) - 9.0).abs() < 1e-6);
        store.drain_deltas();

        // `updateEvaluation` persists the flag and re-announces the assignment.
        store
            .dispatch(
                "expressions/updateEvaluation",
                json!({ "id": "ex-new", "evaluateEveryFrame": true }),
            )
            .expect("updateEvaluation dispatches");
        assert!(store.state().expressions["ex-new"].evaluate_every_frame);
        let deltas = store.drain_deltas();
        assert_eq!(deltas.len(), 1);
        assert_eq!(deltas[0].r#type, "expressions/ADD_EXPRESSION");
        assert_eq!(
            deltas[0].payload["assignment"]["evaluateEveryFrame"],
            json!(true)
        );

        store
            .dispatch("expressions/remove", json!({ "id": "ex-new" }))
            .expect("remove dispatches");
        assert!(!store.state().expressions.contains_key("ex-new"));
        let deltas = store.drain_deltas();
        assert_eq!(deltas.len(), 1);
        assert_eq!(deltas[0].r#type, "expressions/REMOVE_EXPRESSION");
    }

    #[test]
    fn invalid_expression_leaves_values_untouched() {
        let mut store = Store::new();
        store
            .restore(&preset_with_expression("value +", false))
            .expect("preset loads");

        store
            .dispatch(
                "modules/updateProp",
                json!({
                    "moduleId": "m1",
                    "prop": "amount",
                    "data": { "value": 2.0 },
                }),
            )
            .expect("updateProp dispatches");
        assert!((amount(&store) - 2.0).abs() < 1e-6);

        // `create` with an invalid source is rejected and nothing is stored.
        let created = store
            .dispatch(
                "expressions/create",
                json!({ "id": "bad", "inputId": "input-a", "expression": "value +" }),
            )
            .expect("create dispatches");
        assert_eq!(created, Value::Null);
        assert!(!store.state().expressions.contains_key("bad"));
    }

    #[test]
    fn expression_returning_value_is_treated_as_no_assignment() {
        let mut store = Store::new();
        store.restore(&expression_preset()).expect("preset loads");
        store.drain_deltas();

        let created = store
            .dispatch(
                "expressions/create",
                json!({ "inputId": "input-a", "expression": " value " }),
            )
            .expect("create dispatches");
        assert_eq!(created, Value::Null);
        assert!(store.state().expressions.is_empty());
        assert!(store.drain_deltas().is_empty());
    }

    #[test]
    fn runtime_throwing_expression_keeps_the_previous_value() {
        let mut store = Store::new();
        store
            .restore(&preset_with_expression("inputValue.missing.deeper", false))
            .expect("preset loads");
        store.drain_deltas();

        store
            .dispatch(
                "modules/updateProp",
                json!({
                    "moduleId": "m1",
                    "prop": "amount",
                    "data": { "value": 2.0 },
                }),
            )
            .expect("updateProp dispatches");
        assert!((amount(&store) - 2.0).abs() < 1e-6);
    }

    #[test]
    fn bpm_source_selects_which_tempo_writes_apply() {
        let mut store = Store::new();
        // The engine defaults to the beat detector; a tap write is ignored.
        store
            .dispatch("beats/setBpm", json!({ "bpm": 90, "source": "tap" }))
            .expect("tap bpm dispatches");
        assert_eq!(store.beats().bpm, 0.0);

        store
            .dispatch("beats/SET_BPM_SOURCE", json!({ "source": "tap" }))
            .expect("bpm source dispatches");
        store
            .dispatch("beats/setBpm", json!({ "bpm": 90, "source": "tap" }))
            .expect("tap bpm dispatches");
        assert_eq!(store.beats().bpm, 90.0);

        // Another source can no longer write the tempo.
        store
            .dispatch("beats/setBpm", json!({ "bpm": 120, "source": "midi" }))
            .expect("midi bpm dispatches");
        assert_eq!(store.beats().bpm, 90.0);

        // An unknown source is ignored, leaving tap selected.
        store
            .dispatch("beats/SET_BPM_SOURCE", json!({ "source": "nope" }))
            .expect("invalid source dispatches");
        store
            .dispatch("beats/setBpm", json!({ "bpm": 140, "source": "tap" }))
            .expect("tap bpm dispatches");
        assert_eq!(store.beats().bpm, 140.0);
    }

    #[test]
    fn local_fonts_are_stored_and_echoed_to_the_mirror() {
        let mut store = Store::new();
        store.drain_deltas();
        let fonts = json!([{ "family": "Inter", "style": "Regular" }]);

        store
            .dispatch("fonts/SET_LOCAL_FONTS", fonts.clone())
            .expect("local fonts dispatch");

        let deltas = store.drain_deltas();
        let echoed = deltas
            .iter()
            .find(|delta| delta.r#type == "fonts/SET_LOCAL_FONTS")
            .expect("the mirror receives the font list");
        assert_eq!(echoed.payload, fonts);
    }

    #[test]
    fn removing_a_group_releases_owned_links_tweens_and_expressions() {
        let mut store = Store::new();
        let group = store
            .dispatch("groups/createGroup", json!({"name": "Layer"}))
            .expect("group");
        let group_id = group["id"].as_str().unwrap().to_string();
        let module = store
            .dispatch("modules/makeActiveModule", json!({"moduleName": "Bands"}))
            .expect("module");
        let module_id = module["$id"].as_str().unwrap().to_string();
        store
            .dispatch(
                "groups/ADD_MODULE_TO_GROUP",
                json!({"groupId": group_id, "moduleId": module_id}),
            )
            .expect("add module");
        let prop = module["$props"]
            .as_object()
            .unwrap()
            .iter()
            .find(|(_, descriptor)| descriptor.get("id").is_some())
            .map(|(prop, _)| prop.clone())
            .expect("Bands has a prop input");
        let input_id = module["$props"][&prop]["id"].as_str().unwrap().to_string();
        store
            .dispatch(
                "inputs/createInputLink",
                json!({
                    "inputId": input_id,
                    "type": "state",
                    "location": "beats.kick",
                    "source": "tween"
                }),
            )
            .expect("tween link");
        store.state.tweens = json!([{
            "id": input_id,
            "data": [[0.0], [1.0]],
            "duration": 3.0
        }]);
        let expression_id = store
            .dispatch(
                "expressions/create",
                json!({"inputId": input_id, "expression": "value * 2"}),
            )
            .expect("expression")
            .as_str()
            .unwrap()
            .to_string();
        assert!(store.expression_cache.has(&input_id));
        store.drain_deltas();

        store
            .dispatch("groups/removeGroup", json!({"groupId": group_id}))
            .expect("removeGroup");

        assert!(!store.state().inputs.contains_key(&input_id));
        assert!(!store.state().input_links.contains_key(&input_id));
        assert_eq!(store.state().tweens, json!([]));
        assert!(
            store
                .state()
                .expressions
                .values()
                .all(|assignment| assignment.input_id != input_id)
        );
        assert!(!store.expression_cache.has(&input_id));
        let snapshot = serde_json::to_string(&store.snapshot()).expect("snapshot serialises");
        assert!(!snapshot.contains(&input_id));
        assert!(!snapshot.contains(&expression_id));
        let deltas = store.drain_deltas();
        for name in [
            "inputs/REMOVE_INPUT",
            "tweens/REMOVE_TWEEN",
            "expressions/REMOVE_EXPRESSION",
        ] {
            assert!(deltas.iter().any(|delta| delta.r#type == name), "{name}");
        }
    }

    #[test]
    fn duplicate_module_copies_component_input_links_and_expressions() {
        let mut store = Store::new();
        let group = store
            .dispatch("groups/createGroup", json!({"name": "Text layer"}))
            .expect("group");
        let group_id = group["id"].as_str().unwrap().to_string();
        let module = store
            .dispatch("modules/makeActiveModule", json!({"moduleName": "Text"}))
            .expect("module");
        let module_id = module["$id"].as_str().unwrap().to_string();
        store
            .dispatch(
                "groups/ADD_MODULE_TO_GROUP",
                json!({"groupId": group_id, "moduleId": module_id}),
            )
            .expect("add module");
        let parent = module["$props"]["fillColor"]["id"]
            .as_str()
            .unwrap()
            .to_string();
        let source_red = format!("{parent}-r");
        store
            .dispatch(
                "inputs/createInputLink",
                json!({
                    "inputId": source_red,
                    "type": "getter",
                    "location": "meyda/getFeature",
                    "args": ["bass"],
                    "source": "meyda"
                }),
            )
            .expect("component link");
        store
            .dispatch(
                "expressions/create",
                json!({"inputId": source_red, "expression": "value * 0.5"}),
            )
            .expect("component expression");

        let duplicate = store
            .dispatch(
                "groups/duplicateModule",
                json!({"groupId": group_id, "moduleId": module_id}),
            )
            .expect("duplicateModule");
        let duplicate_parent = duplicate["$props"]["fillColor"]["id"]
            .as_str()
            .unwrap()
            .to_string();
        let duplicate_red = format!("{duplicate_parent}-r");
        assert_ne!(source_red, duplicate_red);
        assert!(store.state().inputs.contains_key(&duplicate_red));
        let link = store
            .state()
            .input_links
            .get(&duplicate_red)
            .expect("duplicate component link");
        assert_eq!(link.source.as_deref(), Some("meyda"));
        assert_eq!(link.args, Some(vec![json!("bass")]));
        assert!(store.state().expressions.values().any(|assignment| {
            assignment.input_id == duplicate_red && assignment.expression == "value * 0.5"
        }));
    }

    #[test]
    fn duplicate_module_clones_tween_links_and_descriptors_independently() {
        let mut store = Store::new();
        let group = store
            .dispatch("groups/createGroup", json!({"name": "Tween layer"}))
            .expect("group");
        let group_id = group["id"].as_str().unwrap().to_string();
        let module = store
            .dispatch("modules/makeActiveModule", json!({"moduleName": "Bands"}))
            .expect("module");
        let module_id = module["$id"].as_str().unwrap().to_string();
        store
            .dispatch(
                "groups/ADD_MODULE_TO_GROUP",
                json!({"groupId": group_id, "moduleId": module_id}),
            )
            .expect("add module");
        let prop = module["$props"]
            .as_object()
            .unwrap()
            .iter()
            .find(|(_, descriptor)| descriptor.get("id").is_some())
            .map(|(prop, _)| prop.clone())
            .expect("prop input");
        let source_input = module["$props"][&prop]["id"].as_str().unwrap().to_string();
        store
            .dispatch(
                "inputs/createInputLink",
                json!({
                    "inputId": source_input,
                    "type": "state",
                    "location": "beats.kick",
                    "source": "tween"
                }),
            )
            .expect("tween link");
        store
            .dispatch(
                "tweens/createTween",
                json!({
                    "id": source_input,
                    "data": [[0.0], [0.25], [1.0]],
                    "duration": 4.0,
                    "easing": "easeInOut"
                }),
            )
            .expect("descriptor");

        let duplicate = store
            .dispatch(
                "groups/duplicateModule",
                json!({"groupId": group_id, "moduleId": module_id}),
            )
            .expect("duplicateModule");
        let duplicate_input = duplicate["$props"][&prop]["id"]
            .as_str()
            .unwrap()
            .to_string();
        let link = store
            .state()
            .input_links
            .get(&duplicate_input)
            .expect("duplicate tween link");
        assert_eq!(
            link.location.as_deref(),
            Some(format!("tweens.tweens['{duplicate_input}'].value[0]").as_str())
        );
        let descriptors = tween_state_entries(&store.state().tweens);
        let source = descriptors
            .iter()
            .find(|(id, descriptor)| {
                id.as_deref() == Some(source_input.as_str())
                    || descriptor.get("id").and_then(Value::as_str) == Some(source_input.as_str())
            })
            .map(|(_, value)| value)
            .expect("source descriptor");
        let copied = descriptors
            .iter()
            .find(|(id, descriptor)| {
                id.as_deref() == Some(duplicate_input.as_str())
                    || descriptor.get("id").and_then(Value::as_str)
                        == Some(duplicate_input.as_str())
            })
            .map(|(_, value)| value)
            .expect("copied descriptor");
        assert_eq!(copied["data"], source["data"]);
        assert_eq!(copied["duration"], source["duration"]);
        assert_eq!(copied["easing"], source["easing"]);
        assert_ne!(copied, source);
    }

    #[test]
    fn duplicate_module_copies_props_links_and_expressions() {
        let mut store = Store::new();
        let group = store
            .dispatch("groups/createGroup", json!({ "name": "Layer" }))
            .expect("group");
        let group_id = group["id"].as_str().unwrap().to_string();
        let module = store
            .dispatch("modules/makeActiveModule", json!({ "moduleName": "Bands" }))
            .expect("module");
        let module_id = module["$id"].as_str().unwrap().to_string();
        store
            .dispatch(
                "groups/ADD_MODULE_TO_GROUP",
                json!({ "groupId": group_id, "moduleId": module_id }),
            )
            .expect("add module");

        let prop = module["$props"]
            .as_object()
            .unwrap()
            .iter()
            .find(|(_, descriptor)| descriptor.get("id").is_some())
            .map(|(prop, _)| prop.clone())
            .expect("Bands has a prop input");
        let prop_input = module["$props"][&prop]["id"].as_str().unwrap().to_string();

        store
            .dispatch(
                "modules/updateProp",
                json!({ "moduleId": module_id, "prop": prop, "data": { "value": 0.7 } }),
            )
            .expect("updateProp");
        store
            .dispatch(
                "inputs/createInputLink",
                json!({
                    "inputId": prop_input,
                    "type": "getter",
                    "location": "meyda/getFeature",
                    "args": ["bass"],
                    "source": "meyda",
                }),
            )
            .expect("link");
        store
            .dispatch(
                "expressions/create",
                json!({ "inputId": prop_input, "expression": "value * 2" }),
            )
            .expect("expression");

        let duplicate = store
            .dispatch(
                "groups/duplicateModule",
                json!({ "groupId": group_id, "moduleId": module_id }),
            )
            .expect("duplicateModule dispatches");
        let duplicate_id = duplicate["$id"].as_str().unwrap().to_string();
        assert_ne!(duplicate_id, module_id);
        assert_eq!(duplicate["meta"]["name"], json!("Bands"));
        assert_eq!(
            duplicate["props"][&prop],
            json!(0.7),
            "duplicate props: {}",
            duplicate["props"]
        );

        let group = store
            .state()
            .groups
            .iter()
            .find(|group| group.id == group_id)
            .expect("group");
        assert_eq!(group.modules, vec![module_id.clone(), duplicate_id.clone()]);

        let duplicate_input = duplicate["$props"][&prop]["id"]
            .as_str()
            .unwrap()
            .to_string();
        let link = store
            .state()
            .input_links
            .get(&duplicate_input)
            .expect("the duplicated prop input has its link");
        assert_eq!(link.source.as_deref(), Some("meyda"));
        assert!(
            store
                .state()
                .expressions
                .values()
                .any(|assignment| assignment.input_id == duplicate_input
                    && assignment.expression == "value * 2"),
            "the expression rides along"
        );
    }

    #[test]
    fn midi_actions_store_the_mirror_shape() {
        let mut store = Store::new();
        store.drain_deltas();

        store
            .dispatch(
                "midi/ADD_DEVICE",
                json!({ "id": "dev-1", "name": "Pad", "manufacturer": "Acme" }),
            )
            .expect("add device");
        let key = "dev-1-Pad-Acme";
        assert_eq!(
            store.state().midi["devices"][key]["listenForInput"],
            json!(true)
        );
        assert_eq!(
            store.state().midi["devices"][key]["listenForClock"],
            json!(false)
        );

        store
            .dispatch(
                "midi/UPDATE_DEVICE",
                json!({ "id": key, "key": "listenForClock", "value": true }),
            )
            .expect("update device");
        assert_eq!(
            store.state().midi["devices"][key]["listenForClock"],
            json!(true)
        );

        store
            .dispatch(
                "midi/WRITE_DATA",
                json!({ "id": key, "channel": 1, "type": 144, "data": 1 }),
            )
            .expect("write data");
        assert_eq!(
            store.state().midi["devices"][key]["channelData"]["1"]["144"],
            json!(1)
        );

        let deltas = store.drain_deltas();
        assert!(deltas.iter().any(|delta| delta.r#type == "midi/ADD_DEVICE"));
        assert!(
            deltas
                .iter()
                .any(|delta| delta.r#type == "midi/UPDATE_DEVICE")
        );
        let write = deltas
            .iter()
            .find(|delta| delta.r#type == "midi/WRITE_DATA")
            .expect("write delta");
        assert_eq!(write.payload["id"], json!(key));
    }

    #[test]
    fn midi_set_state_merges_top_level_keys_and_keeps_unknown_keys() {
        let mut store = Store::new();
        store.drain_deltas();

        // `midi/loadPresetData` is the Scene/preset restore path; the JS
        // action commits `SET_STATE`, which assigns every top-level key.
        store
            .dispatch(
                "midi/loadPresetData",
                json!({
                    "devices": {
                        "ctrl-1-Launchpad-Novation": {
                            "id": "ctrl-1-Launchpad-Novation",
                            "name": "Launchpad",
                            "manufacturer": "Novation",
                            "channelData": { "1": { "144": 64 } },
                            "listenForInput": true,
                            "listenForClock": true,
                        },
                    },
                    "learning": true,
                    "meter": { "peak": 0.5 },
                }),
            )
            .expect("midi/loadPresetData dispatches");
        assert_eq!(store.state().midi["learning"], json!(true));
        assert_eq!(store.state().midi["meter"], json!({ "peak": 0.5 }));
        assert_eq!(
            store.state().midi["devices"]["ctrl-1-Launchpad-Novation"]["channelData"]["1"]["144"],
            json!(64)
        );

        // A second state without those keys merges over the live object, so
        // an unknown top-level key (`meter`) survives (`SET_STATE` loops over
        // `Object.keys(newState)` instead of replacing the state).
        store
            .dispatch(
                "midi/SET_STATE",
                json!({
                    "devices": {
                        "ctrl-2-Keystep-Arturia": {
                            "id": "ctrl-2-Keystep-Arturia",
                            "name": "Keystep",
                            "manufacturer": "Arturia",
                        },
                    },
                }),
            )
            .expect("midi/SET_STATE dispatches");
        assert_eq!(
            store.state().midi["meter"]["peak"],
            json!(0.5),
            "keys absent from the payload survive the merge"
        );
        assert_eq!(
            store.state().midi["learning"],
            json!(true),
            "a top-level key the payload omits keeps its live value"
        );
        assert!(
            store.state().midi["devices"]
                .get("ctrl-2-Keystep-Arturia")
                .is_some(),
            "the provided devices key replaces the device map"
        );
        assert!(
            store.state().midi["devices"]
                .get("ctrl-1-Launchpad-Novation")
                .is_none(),
            "SET_STATE replaces the provided top-level key wholesale"
        );

        let deltas = store.drain_deltas();
        assert_eq!(
            deltas
                .iter()
                .filter(|delta| delta.r#type == "midi/SET_STATE")
                .count(),
            2,
            "both entry points emit the mirror's SET_STATE mutation: {deltas:?}"
        );
        assert_eq!(deltas[0].payload["learning"], json!(true));
        assert!(
            deltas[1].payload["devices"]["ctrl-2-Keystep-Arturia"].is_object(),
            "the last delta carries the devices so the mirror sees them"
        );
    }

    #[test]
    fn midi_set_state_rejects_non_object_payloads() {
        let mut store = Store::new();
        store
            .dispatch(
                "midi/ADD_DEVICE",
                json!({ "id": "keep", "name": "Pad", "manufacturer": "Acme" }),
            )
            .expect("add device");
        let before = store.state().midi.clone();
        store.drain_deltas();

        for payload in [Value::Null, json!("devices"), json!(["devices"]), json!(7)] {
            let error = store
                .dispatch("midi/SET_STATE", payload.clone())
                .expect_err("a non-object MIDI state is refused");
            assert!(
                matches!(error, StoreError::InvalidPayload { .. }),
                "unexpected error for {payload}: {error:?}"
            );
            let error = store
                .dispatch("midi/loadPresetData", payload.clone())
                .expect_err("the alias validates too");
            assert!(
                matches!(error, StoreError::InvalidPayload { .. }),
                "unexpected alias error for {payload}: {error:?}"
            );
        }
        assert_eq!(
            store.state().midi,
            before,
            "the live MIDI state is untouched"
        );
        assert!(
            store.drain_deltas().is_empty(),
            "a refused payload emits no delta"
        );
    }

    #[test]
    fn a_learned_midi_link_replaces_an_audio_link_with_the_legacy_payload() {
        let mut store = Store::new();
        store
            .dispatch(
                "inputs/addInput",
                json!({"id": "input-midi", "type": "action", "location": "modules/updateProp"}),
            )
            .expect("addInput");
        store
            .dispatch(
                "inputs/createInputLink",
                json!({
                    "inputId": "input-midi",
                    "type": "getter",
                    "source": "meyda",
                    "location": "meyda/getFeature",
                    "args": ["bass", "sm-1", 0.4],
                    "min": 0,
                    "max": 1,
                }),
            )
            .expect("audio link");
        store
            .dispatch(
                "midi/ADD_DEVICE",
                json!({ "id": "dev-1", "name": "Pad", "manufacturer": "Acme" }),
            )
            .expect("add device");
        let key = "dev-1-Pad-Acme";
        let location = format!("midi.devices['{key}'].channelData['1']['144']");

        // The payload `MIDI.vue` builds from the learned message. A mutation
        // replaces the audio link record; the editor releases the old smoothing
        // id separately (input_link.rs).
        assert_eq!(
            store
                .dispatch(
                    "inputs/createInputLink",
                    json!({
                        "inputId": "input-midi",
                        "type": "mutation",
                        "source": "midi",
                        "location": location,
                        "match": {
                            "type": "midi/WRITE_DATA",
                            "payload": { "id": key, "channel": 1, "type": 144 },
                        },
                        "min": 0,
                        "max": 1,
                    }),
                )
                .expect("createInputLink"),
            json!(true)
        );

        let link = &store.state().input_links["input-midi"];
        assert!(link.is_mutation());
        assert_eq!(link.source.as_deref(), Some("midi"));
        assert_eq!(link.location.as_deref(), Some(location.as_str()));
        assert_eq!(link.args, None, "a learned MIDI link carries no args");
        assert_eq!(link.min, Some(0.0));
        assert_eq!(link.max, Some(1.0));
        assert_eq!(
            link.matcher,
            Some(json!({
                "type": "midi/WRITE_DATA",
                "payload": { "id": key, "channel": 1, "type": 144 },
            }))
        );

        // The learned location is where the MIDI pump stores the value, so the
        // mutation link reads the same number the event wrote.
        store
            .dispatch(
                "midi/WRITE_DATA",
                json!({ "id": key, "channel": 1, "type": 144, "data": 1 }),
            )
            .expect("write data");
        assert_eq!(
            store.state().midi["devices"][key]["channelData"]["1"]["144"],
            json!(1)
        );
    }

    // ————————————————— NDI (WS-11) —————————————————

    #[test]
    fn ndi_settings_mirror_the_js_state_and_mutations() {
        let mut store = Store::new();
        store.drain_deltas();

        store
            .dispatch("ndi/SET_OUTPUT_ENABLED", json!(true))
            .expect("enable dispatches");
        store
            .dispatch("ndi/SET_OUTPUT_NAME", json!("Studio Output"))
            .expect("name dispatches");
        store
            .dispatch("ndi/SET_OUTPUT_SIZE", json!({ "width": 1280 }))
            .expect("size dispatches");
        store
            .dispatch("ndi/SET_FOLLOW_MODV_OUTPUT_SIZE", json!(false))
            .expect("follow size dispatches");
        store
            .dispatch("ndi/SET_FOLLOW_MODV_FPS", json!(false))
            .expect("follow fps dispatches");
        store
            .dispatch("ndi/SET_OUTPUT_TARGET_FPS", json!(30))
            .expect("target fps dispatches");

        let config = store.ndi().config();
        assert!(config.output_enabled);
        assert_eq!(config.output_name, "Studio Output");
        assert_eq!((config.output_width, config.output_height), (1280, 1080));
        assert!(!config.follow_modv_output_size);
        assert!(!config.follow_modv_fps);
        assert_eq!(config.output_target_fps, 30.0);

        let deltas = store.drain_deltas();
        let types: Vec<&str> = deltas.iter().map(|delta| delta.r#type.as_str()).collect();
        assert_eq!(
            types,
            vec![
                "ndi/SET_OUTPUT_ENABLED",
                "ndi/SET_OUTPUT_NAME",
                "ndi/SET_OUTPUT_SIZE",
                "ndi/SET_FOLLOW_MODV_OUTPUT_SIZE",
                "ndi/SET_FOLLOW_MODV_FPS",
                "ndi/SET_OUTPUT_TARGET_FPS",
            ]
        );
        assert_eq!(deltas[0].payload, json!(true));
        assert_eq!(deltas[1].payload, json!("Studio Output"));
        assert_eq!(deltas[2].payload, json!({ "width": 1280 }));
        assert_eq!(deltas[5].payload, json!(30.0));
    }

    #[test]
    fn ndi_output_settings_clamp_and_default_like_the_js_mutations() {
        let mut store = Store::new();
        store.drain_deltas();

        store
            .dispatch("ndi/SET_OUTPUT_NAME", json!("   "))
            .expect("blank names dispatch");
        store
            .dispatch(
                "ndi/SET_OUTPUT_SIZE",
                json!({ "width": 0, "height": 100_000 }),
            )
            .expect("out-of-range sizes dispatch");
        store
            .dispatch("ndi/SET_OUTPUT_TARGET_FPS", json!(0))
            .expect("invalid fps is ignored");

        let config = store.ndi().config();
        assert_eq!(config.output_name, crate::ndi_runtime::DEFAULT_OUTPUT_NAME);
        assert_eq!(config.output_width, 1);
        assert_eq!(
            config.output_height,
            crate::ndi_runtime::MAX_OUTPUT_DIMENSION
        );
        assert_eq!(
            config.output_target_fps,
            crate::ndi_runtime::DEFAULT_OUTPUT_TARGET_FPS
        );
    }

    #[test]
    fn ndi_receiver_actions_emit_the_js_mirror_records() {
        let mut store = Store::new();
        store.drain_deltas();

        let created = store
            .dispatch(
                "ndi/createReceiver",
                json!({
                    "source": {
                        "name": "STUDIO (Test Pattern)",
                        "urlAddress": "10.0.0.2:5961",
                    },
                }),
            )
            .expect("createReceiver dispatches");
        let id = created["id"].as_str().expect("receiver id").to_string();
        assert_eq!(created["outputId"], json!(format!("ndi:{id}")));
        assert_eq!(
            created["receiver"]["source"]["name"],
            json!("STUDIO (Test Pattern)")
        );

        let deltas = store.drain_deltas();
        let types: Vec<&str> = deltas.iter().map(|delta| delta.r#type.as_str()).collect();
        assert_eq!(types, vec!["outputs/ADD_AUXILLARY", "ndi/ADD_RECIEVER"]);
        assert_eq!(deltas[0].payload["id"], json!(format!("ndi:{id}")));
        assert_eq!(deltas[0].payload["group"], json!("NDI"));
        assert_eq!(deltas[0].payload["reactToResize"], json!(false));
        assert_eq!(deltas[1].payload["id"], json!(id));

        let enabled = store
            .dispatch("ndi/enableReceiver", json!({ "receiverId": id }))
            .expect("enableReceiver dispatches");
        assert_eq!(enabled["enabled"], json!(true));
        // libndi is absent in CI, so enabling reports the unavailable error
        // instead of spawning a receiver (the live path is manual).
        assert_eq!(enabled["state"], json!("error"));
        assert!(
            enabled["error"]
                .as_str()
                .expect("error text")
                .contains("libndi")
        );

        let disabled = store
            .dispatch("ndi/disableReceiver", json!({ "receiverId": id }))
            .expect("disableReceiver dispatches");
        assert_eq!(disabled["enabled"], json!(false));
        assert_eq!(disabled["state"], json!("idle"));

        // The enable/disable deltas above are drained so the removal sequence
        // can be asserted on its own.
        store.drain_deltas();

        store
            .dispatch("ndi/removeReceiver", json!({ "receiverId": id }))
            .expect("removeReceiver dispatches");
        let deltas = store.drain_deltas();
        let types: Vec<&str> = deltas.iter().map(|delta| delta.r#type.as_str()).collect();
        assert_eq!(
            types,
            vec![
                "ndi/UPDATE_RECIEVER",
                "outputs/REMOVE_AUXILLARY",
                "ndi/DELETE_RECIEVER",
            ]
        );
        assert_eq!(deltas[1].payload, json!(format!("ndi:{id}")));

        // An unknown id is ignored (the JS action throws; the engine logs once
        // and returns null rather than failing the control request).
        let missing = store
            .dispatch("ndi/enableReceiver", json!({ "receiverId": "missing" }))
            .expect("unknown receiver is a no-op");
        assert_eq!(missing, Value::Null);
    }

    #[test]
    fn ndi_discovery_reports_unavailability_without_spawning() {
        let mut store = Store::new();
        store.drain_deltas();

        let result = store
            .dispatch("ndi/discoverSources", json!({}))
            .expect("discoverSources dispatches");
        assert_eq!(
            result["available"],
            json!(store.ndi().available()),
            "the reply reports the real library state"
        );

        let deltas = store.drain_deltas();
        if !store.ndi().available() {
            let types: Vec<&str> = deltas.iter().map(|delta| delta.r#type.as_str()).collect();
            assert_eq!(types, vec!["ndi/SET_SOURCES", "ndi/SET_DISCOVERING"]);
            assert_eq!(deltas[0].payload, json!([]));
            assert_eq!(deltas[1].payload, json!(false));
        }

        let availability = store
            .dispatch("ndi/getAvailability", json!({}))
            .expect("getAvailability dispatches");
        assert_eq!(availability["available"], json!(store.ndi().available()));
    }

    #[test]
    fn ndi_get_state_reports_availability_sender_and_sources() {
        let mut store = Store::new();
        let state = store
            .dispatch("ndi/getState", json!({}))
            .expect("getState dispatches");

        let available = store.ndi().available();
        assert_eq!(state["available"], json!(available));
        assert!(state["sender"]["running"].is_boolean());
        assert!(state["sender"]["unavailable"].is_boolean());
        assert_eq!(state["config"]["outputName"], json!("VmodV"));
        assert_eq!(state["config"]["outputWidth"], json!(1920));
        assert_eq!(state["config"]["outputHeight"], json!(1080));
        assert_eq!(state["config"]["followModVOutputSize"], json!(true));
        assert!(state["sources"].is_array());
        assert!(state["receivers"].is_array());
        assert_eq!(state["discovering"], json!(false));
    }

    #[test]
    fn ndi_poll_emits_receiver_status_updates() {
        let mut store = Store::new();
        store.drain_deltas();

        let created = store
            .dispatch(
                "ndi/createReceiver",
                json!({ "source": { "name": "STUDIO (Test Pattern)" } }),
            )
            .expect("createReceiver dispatches");
        let id = created["id"].as_str().expect("receiver id").to_string();
        store
            .dispatch("ndi/enableReceiver", json!({ "receiverId": id }))
            .expect("enableReceiver dispatches");
        store.drain_deltas();

        // `poll_ndi` drains async status changes (an unavailable receiver
        // reports its error from `create`/`enable`, the live receiver from its
        // thread). Whatever is pending must be an UPDATE_RECIEVER for this id.
        store.poll_ndi();
        for delta in store.drain_deltas() {
            if delta.r#type == "ndi/UPDATE_RECIEVER" {
                assert_eq!(delta.payload["id"], json!(id));
            }
        }
    }

    #[test]
    fn osc_create_server_defaults_to_loopback() {
        let mut store = Store::new();
        let created = match store.dispatch("osc/createServer", json!({ "port": 0 })) {
            Ok(created) => created,
            Err(err) => {
                eprintln!("skipping OSC loopback-default test: {err}");
                return;
            }
        };
        let returned_host = created["host"].as_str().unwrap_or("<missing>");
        assert!(
            returned_host == "127.0.0.1" && modv_media::osc::DEFAULT_OSC_HOST == "127.0.0.1",
            "osc/createServer returned host {returned_host:?}; DEFAULT_OSC_HOST is {:?}",
            modv_media::osc::DEFAULT_OSC_HOST
        );
        let id = created["id"].as_str().expect("server id");
        let bound = store.osc_servers.get(id).expect("live server").local_addr();
        assert!(bound.ip().is_loopback(), "the socket is bound to loopback");
        assert_ne!(bound.port(), 0, "port 0 selects an ephemeral port");
    }

    #[test]
    fn osc_production_writes_obey_the_value_byte_budget() {
        let mut store = Store::new();
        store.drain_deltas();
        let before = store.state().osc.clone();

        store.apply_osc_datagram(
            "server-1",
            "/modv/oversized",
            &[OscValue::Blob(vec![0xab; 512 * 1024])],
        );

        let unchanged = store.state().osc == before;
        let writes = store
            .drain_deltas()
            .iter()
            .filter(|delta| delta.r#type == "osc/WRITE_DATA")
            .count();
        assert!(
            unchanged,
            "an OSC value whose compact JSON exceeds 1 MiB does not reach state.osc.data"
        );
        assert_eq!(writes, 0, "a rejected OSC value emits no mirror write");
    }

    #[test]
    fn drain_osc_caps_each_frame_and_preserves_the_backlog() {
        let mut store = Store::new();
        let Some(server_id) = loopback_osc_server(&mut store) else {
            return;
        };
        let tx = store.osc_tx.as_ref().expect("OSC channel").clone();
        let queued = MAX_OSC_MESSAGES_PER_FRAME + 44;
        for index in 0..queued {
            tx.send((
                server_id.clone(),
                format!("/frame/{index}"),
                vec![OscValue::Int(index as i32)],
            ))
            .expect("queue OSC message");
        }

        store.drain_osc();
        let first = store
            .drain_deltas()
            .iter()
            .filter(|delta| delta.r#type == "osc/WRITE_DATA")
            .count();
        assert_eq!(
            store.state().osc["data"]["frame"]
                .as_array()
                .expect("OSC frame array")
                .len(),
            MAX_OSC_MESSAGES_PER_FRAME,
            "the first frame applies only its capped share"
        );
        store.drain_osc();
        let second = store
            .drain_deltas()
            .iter()
            .filter(|delta| delta.r#type == "osc/WRITE_DATA")
            .count();

        assert_eq!(
            (first, second),
            (
                MAX_OSC_MESSAGES_PER_FRAME,
                queued - MAX_OSC_MESSAGES_PER_FRAME
            ),
            "each frame applies at most 256 messages and leaves the remainder queued"
        );
        assert_eq!(
            store.state().osc["data"]["frame"]
                .as_array()
                .expect("OSC frame array")
                .len(),
            queued,
            "the second frame applies the preserved backlog"
        );
    }

    #[test]
    fn osc_listener_queue_is_bounded_under_overload() {
        let mut store = Store::new();
        let Some(server_id) = loopback_osc_server(&mut store) else {
            return;
        };
        store
            .dispatch("osc/removeServer", json!({ "id": server_id }))
            .expect("remove OSC server");
        let tx = store.osc_tx.as_ref().expect("OSC channel").clone();
        let receiver = store.osc_rx.take().expect("OSC receiver");

        for index in 0..OSC_QUEUE_CAPACITY {
            tx.send((
                "server-1".to_string(),
                format!("/overload/{index}"),
                vec![OscValue::Int(index as i32)],
            ))
            .expect("fill OSC queue");
        }

        // The reader's production path drops on a full queue: blocking here
        // would stall the UDP socket instead of bounding the channel.
        try_enqueue_osc(&tx, "server-1", "/dropped", &[OscValue::Int(1)]);

        assert_eq!(
            receiver.try_iter().count(),
            OSC_QUEUE_CAPACITY,
            "a full queue accepts no extra datagram"
        );
        assert!(receiver.try_recv().is_err(), "the queue stays bounded");
    }

    #[test]
    fn osc_datagrams_apply_to_state_and_mirror() {
        let mut store = Store::new();
        store.drain_deltas();

        store.apply_osc_datagram(
            "server-1",
            "/modv/bass",
            &[modv_media::osc::OscValue::Float(0.5)],
        );
        assert_eq!(
            store.state().osc["data"]["modv"]["bass"],
            json!([0.5]),
            "the OSC address is written as an array like msg.slice(1)"
        );

        let deltas = store.drain_deltas();
        let write = deltas
            .iter()
            .find(|delta| delta.r#type == "osc/WRITE_DATA")
            .expect("osc write delta");
        assert_eq!(write.payload["id"], json!("server-1"));
        assert_eq!(write.payload["msg"], json!(["/modv/bass", 0.5]));
    }

    #[test]
    fn data_types_create_type_mints_a_tween() {
        let mut store = Store::new();
        store.drain_deltas();

        let tween = store
            .dispatch(
                "dataTypes/createType",
                json!({
                    "type": "tween",
                    "args": {
                        "id": "in-1",
                        "data": [[0], [1]],
                        "duration": 400,
                        "easing": "easeInOutSine",
                    },
                }),
            )
            .expect("createType dispatches");

        assert_eq!(tween["id"], json!("in-1"));
        assert!(store.tweens.contains("in-1"));
        assert!(
            store
                .drain_deltas()
                .iter()
                .any(|delta| delta.r#type == "tweens/ADD_TWEEN")
        );

        // Types the engine does not own are UI-only.
        assert_eq!(
            store
                .dispatch(
                    "dataTypes/createType",
                    json!({ "type": "nope", "args": {} })
                )
                .expect("unknown type dispatches"),
            Value::Null
        );
    }

    #[test]
    fn blocking_save_supersedes_a_paused_periodic_write() {
        let dir = snapshot_test_dir("blocking-save");
        let _cleanup = SnapshotTestDirCleanup(dir.clone());
        let path = dir.join("engine-state.json");

        let first_write = Arc::new(AtomicBool::new(true));
        let (started_tx, started_rx) = mpsc::channel();
        let (release_tx, release_rx) = mpsc::channel();
        let release_rx = Arc::new(std::sync::Mutex::new(release_rx));
        let (log_tx, log_rx) = mpsc::channel();
        let hook_log_tx = log_tx.clone();
        let hook_first_write = Arc::clone(&first_write);
        let before_write = move |_path: &Path, snapshot: &Value| {
            let frames = snapshot[ENGINE_SIDECAR_KEY]["framesPresented"]
                .as_u64()
                .expect("snapshot frame counter");
            hook_log_tx
                .send(("periodic", frames))
                .expect("snapshot write log receiver is alive");
            if hook_first_write.swap(false, Ordering::SeqCst) {
                started_tx.send(()).expect("test is waiting for the writer");
                release_rx
                    .lock()
                    .expect("release mutex")
                    .recv()
                    .expect("test releases the paused periodic writer");
            }
        };

        let store = Store::new();
        *store.snapshot_writer.lock().expect("writer mutex") =
            Some(SnapshotWriter::with_before_write(Arc::new(before_write)).expect("test writer"));
        store
            .save_snapshot(&path, 1)
            .expect("periodic save is queued");

        struct ReleaseOnDrop(mpsc::Sender<()>);
        impl Drop for ReleaseOnDrop {
            fn drop(&mut self) {
                let _ = self.0.send(());
            }
        }
        let release = ReleaseOnDrop(release_tx);
        started_rx
            .recv_timeout(Duration::from_secs(10))
            .expect("periodic writer reaches the pause seam");

        let (done_tx, done_rx) = mpsc::channel();
        let blocking_started = Instant::now();
        let blocking_state = store.state.clone();
        let blocking_path = path.clone();
        // `Store` is intentionally !Sync (its Boa expression context is local
        // to the UI thread). Build the caller inside the scope and connect it
        // to the same writer queue, so the real blocking method still runs in
        // a scoped thread without sharing the whole Store across threads.
        let connected_writer = store
            .snapshot_writer
            .lock()
            .expect("writer mutex")
            .as_ref()
            .expect("injected snapshot writer")
            .connected_test_handle();
        let blocking_result = std::thread::scope(|scope| {
            let blocking = scope.spawn(move || {
                let mut store = Store::new();
                store.state = blocking_state;
                *store.snapshot_writer.lock().expect("writer mutex") = Some(connected_writer);
                let result = store.save_snapshot_blocking(&blocking_path, 2);
                let _ = done_tx.send(());
                result
            });
            let returned_while_paused = done_rx.recv_timeout(Duration::from_millis(100));
            release
                .0
                .send(())
                .expect("paused periodic writer can be released");
            assert!(
                returned_while_paused.is_err(),
                "save_snapshot_blocking returned within {:?} while the periodic writer was paused; it must wait for the writer barrier",
                blocking_started.elapsed()
            );
            blocking.join().expect("blocking save thread")
        });
        blocking_result.expect("blocking snapshot save succeeds");

        log_tx
            .send(("blocking", 2))
            .expect("snapshot write log receiver is alive");
        drop(log_tx);
        // Joining the writer also proves no queued periodic job can overwrite
        // the newer blocking save after the store is dropped.
        drop(store);
        let writes: Vec<_> = log_rx.iter().collect();
        assert_eq!(
            writes,
            vec![("periodic", 1), ("blocking", 2)],
            "no periodic write may be recorded after the blocking save"
        );

        let written: Value =
            serde_json::from_str(&fs::read_to_string(&path).expect("snapshot file is readable"))
                .expect("snapshot file is valid JSON");
        assert_eq!(
            written[ENGINE_SIDECAR_KEY]["framesPresented"],
            json!(2),
            "the newer blocking save must supersede the paused periodic snapshot"
        );
    }

    #[test]
    fn concurrent_atomic_writes_use_unique_temps() {
        let dir = snapshot_test_dir("concurrent-snapshot");
        let _cleanup = SnapshotTestDirCleanup(dir.clone());
        let path = dir.join("engine-state.json");
        let documents: Vec<Value> = (0..8)
            .map(|writer| json!({ "writer": writer, "payload": "x".repeat(512 * 1024) }))
            .collect();
        let barrier = Arc::new(Barrier::new(documents.len()));

        let results: Vec<io::Result<()>> = std::thread::scope(|scope| {
            let handles: Vec<_> = documents
                .iter()
                .map(|document| {
                    let path = path.clone();
                    let document = document.clone();
                    let barrier = Arc::clone(&barrier);
                    scope.spawn(move || {
                        barrier.wait();
                        write_snapshot_atomically(&path, &document)
                    })
                })
                .collect();
            handles
                .into_iter()
                .map(|handle| handle.join().expect("snapshot writer thread"))
                .collect()
        });

        let failures: Vec<_> = results
            .iter()
            .enumerate()
            .filter_map(|(index, result)| result.as_ref().err().map(|error| (index, error)))
            .collect();
        assert!(
            failures.is_empty(),
            "concurrent snapshot writes all succeeded: {failures:?}"
        );

        let written: Value =
            serde_json::from_slice(&fs::read(&path).expect("final snapshot file is readable"))
                .expect("final snapshot is valid JSON");
        assert!(
            documents.contains(&written),
            "the final snapshot must be one complete writer document"
        );

        let leftover_temps: Vec<PathBuf> = fs::read_dir(&dir)
            .expect("snapshot test directory is readable")
            .filter_map(|entry| entry.ok())
            .filter(|entry| {
                entry
                    .path()
                    .extension()
                    .is_some_and(|extension| extension == "tmp")
            })
            .map(|entry| entry.path())
            .collect();
        assert!(
            leftover_temps.is_empty(),
            "temporary snapshot files were left behind: {leftover_temps:?}"
        );
    }

    #[test]
    fn snapshot_writer_flushes_newest_periodic_write_when_shutdown_is_in_the_same_batch() {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .expect("clock is after the epoch")
            .as_nanos();
        let name = format!("vmodv-shutdown-snapshot-{}-{nanos}", std::process::id());
        let temp_dir = std::env::temp_dir();
        let path = temp_dir.join(format!("{name}.json"));
        let tmp = PathBuf::from(format!("{}.tmp", path.display()));
        let missing_parent = temp_dir.join(format!("{name}-missing"));
        let unwritable_path = missing_parent.join("snapshot.json");

        struct Cleanup(PathBuf, PathBuf, PathBuf);
        impl Drop for Cleanup {
            fn drop(&mut self) {
                let _ = fs::remove_file(&self.0);
                let _ = fs::remove_file(&self.1);
                let _ = fs::remove_dir_all(&self.2);
            }
        }
        let _cleanup = Cleanup(path.clone(), tmp.clone(), missing_parent);

        let (tx, rx) = mpsc::channel::<SnapshotJob>();
        tx.send(SnapshotJob::Write {
            path: unwritable_path,
            payload: SnapshotPayload::Ready(json!({ "marker": "old" })),
            ack: None,
        })
        .expect("queue the older periodic snapshot");
        tx.send(SnapshotJob::Write {
            path: path.clone(),
            payload: SnapshotPayload::Ready(json!({ "marker": "newest" })),
            ack: None,
        })
        .expect("queue the newest periodic snapshot");
        tx.send(SnapshotJob::Shutdown)
            .expect("queue shutdown after both periodic snapshots");
        drop(tx);

        run_snapshot_writer(&rx, Arc::new(|_path: &Path, _snapshot: &Value| {}));

        assert!(
            path.exists(),
            "shutdown must flush the newest periodic snapshot before returning"
        );
        let written: Value = serde_json::from_str(
            &fs::read_to_string(&path).expect("the newest periodic snapshot is readable"),
        )
        .expect("the newest periodic snapshot is valid JSON");
        assert_eq!(written["marker"], json!("newest"));
        assert!(
            !tmp.exists(),
            "the atomic write must not leave its temp file"
        );

        let temp_prefix = format!(
            ".{}.",
            path.file_name()
                .expect("snapshot file name")
                .to_string_lossy()
        );
        let leftover_temps: Vec<PathBuf> = fs::read_dir(&temp_dir)
            .expect("the temp directory is readable")
            .filter_map(|entry| entry.ok())
            .filter(|entry| {
                entry
                    .file_name()
                    .to_string_lossy()
                    .starts_with(&temp_prefix)
                    && entry
                        .path()
                        .extension()
                        .is_some_and(|extension| extension == "tmp")
            })
            .map(|entry| entry.path())
            .collect();
        assert!(
            leftover_temps.is_empty(),
            "the atomic write left temporary files behind: {leftover_temps:?}"
        );
    }

    #[test]
    fn save_snapshot_queues_for_a_worker_and_flushes_on_drop() {
        let expected_tweens = json!([
            {
                "id": "tween-1",
                "duration": 1000,
                "easing": "easeInOutSine",
                "data": [[0, 1, 2], [2, 4, 6]],
                "label": "first",
            },
            {
                "id": "tween-2",
                "duration": 2000,
                "easing": "linear",
                "data": [[1, 2, 3], [3, 6, 9]],
                "label": "second",
            },
        ]);
        let mut store = Store::new();
        store.state.tweens = expected_tweens.clone();

        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .expect("clock is after the epoch")
            .as_nanos();
        let name = format!("vmodv-deferred-snapshot-{}-{nanos}", std::process::id());
        let path = std::env::temp_dir().join(format!("{name}.json"));
        let tmp = PathBuf::from(format!("{}.tmp", path.display()));
        let missing_parent = std::env::temp_dir().join(format!("{name}-missing"));
        let unwritable_path = missing_parent.join("snapshot.json");

        struct Cleanup(PathBuf, PathBuf, PathBuf);
        impl Drop for Cleanup {
            fn drop(&mut self) {
                let _ = fs::remove_file(&self.0);
                let _ = fs::remove_file(&self.1);
                let _ = fs::remove_dir_all(&self.2);
            }
        }
        let _cleanup = Cleanup(path.clone(), tmp.clone(), missing_parent);

        // A blocking implementation would attempt this write and return Err.
        // The queued implementation accepts the request and reports the failure
        // from its worker, so no wall-clock threshold is needed to distinguish
        // the two behaviours.
        store
            .save_snapshot(&unwritable_path, 8)
            .expect("an unwritable destination is still queued");
        store
            .save_snapshot(&path, 7)
            .expect("valid save request after a failed write is accepted");

        let caller_thread = std::thread::current().id();
        let worker_thread = store
            .snapshot_writer
            .lock()
            .expect("snapshot writer lock is not poisoned")
            .as_ref()
            .expect("save_snapshot initialized the writer")
            .thread
            .as_ref()
            .expect("snapshot worker is running")
            .thread()
            .id();
        assert_ne!(
            worker_thread, caller_thread,
            "snapshot writes must be handed to a distinct worker thread"
        );

        // SnapshotWriter::drop sends Shutdown and joins the FIFO worker, making
        // the completed file observable without polling or racing its creation.
        drop(store);

        let written: Value = serde_json::from_str(
            &fs::read_to_string(&path).expect("queued snapshot file is readable"),
        )
        .expect("queued snapshot file is valid JSON");
        assert_eq!(
            written["tweens"], expected_tweens,
            "the deferred write must round-trip the whole snapshot"
        );
        assert_eq!(written[ENGINE_SIDECAR_KEY]["framesPresented"], json!(7));
        assert!(
            !tmp.exists(),
            "the atomic write must not leave its temp file"
        );
    }
}
