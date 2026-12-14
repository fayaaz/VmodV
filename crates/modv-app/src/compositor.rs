//! GPU compositor — the M2/M3 render loop (WS-2 / WS-5).
//!
//! The compositor evaluates [`EngineState`] groups in
//! `group_index_render_order`, draws each group's modules (shader modules
//! through [`ShaderRenderer`], 2D modules through the
//! [`modv_renderers::two_d`] canvas facade), and composites the result onto the
//! main texture that is presented to the window and published as preview
//! frames.
//!
//! ## Frame shape (port of `worker/loop.js:239-663`)
//!
//! For every group in render order:
//!
//! 1. Skip when `enabled == GROUP_DISABLED`, the group has no modules, or
//!    `alpha < 0.001` (the transition exception is a documented no-op in M2 —
//!    see below).
//! 2. Clear the group target when `clearing` is set (or when the texture was
//!    just allocated — a fresh texture must not sample undefined memory).
//! 3. Inherit: resolve `inheritFrom` with
//!    [`EngineState::resolve_inherit_source`] and composite the resolved
//!    source into the group target at alpha 1 / `normal` (`loop.js:338-379`).
//!    The first group of a frame inherits nothing, never last frame's root
//!    canvas, so transparent scenes cannot accumulate trails.
//! 4. Modules, in `group.modules` order:
//!    * **Shader** (`meta.type == "shader"`): copy the group target into the
//!      module input texture, run the shader renderer into the module output
//!      texture (its `group_view` and `target_view` **must** differ — wgpu
//!      rejects sampling the attachment), then composite the module output
//!      back onto the group target with the module's `meta.alpha` and
//!      `meta.compositeOperation`.
//!    * **2D** (`meta.type == "2d"`): build/refresh the module's own
//!      [`Canvas`] at the output size, run `init` once, `resize` when the size
//!      changes, `update` each frame, `draw` into the canvas, `submit`, then
//!      composite the canvas texture onto the group target with the module's
//!      `meta.alpha`/`meta.compositeOperation` (`loop.js:409-470`,
//!      `renderers/2d/index.js:29-96`). A registered Point10 scene also
//!      reports `meta.type: "2d"` but takes the scene path instead — see
//!      "Point10 scenes (M4)" below.
//!
//! Then the main texture is composited from every group in render order,
//! skipping the Gallery group **by name** (`loop.js:628-637` — the order
//! guarantees the Gallery is last, not that the last entry is the Gallery),
//! groups that are not `GROUP_ENABLED`, groups with no modules, and groups at
//! alpha 0.
//!
//! ## 2D canvas semantics (M3 deviation, documented)
//!
//! The JS 2D renderer draws every module of a group into that group's single
//! `CanvasRenderingContext2D` (`loop.js:383`; `renderers/2d/index.js:75-95`),
//! so a module that samples "the canvas" (`drawImage(canvas, …)`) reads
//! whatever the *earlier modules of the same group* drew this frame on top of
//! the group's own persistent content. The port isolates each module with its
//! own output-sized canvas, which is required because the facade has no GPU
//! equivalent of sampling an in-flight render target for arbitrary modules and
//! because per-module canvases let `Canvas` keep its content between frames
//! without re-uploading the group target.
//!
//! Consequences:
//!
//! * Every self-sampling module (`Smear`, `Pixelate`, `GridStretch`, `Buffer`)
//!   samples **its own** previous output, which is the intended effect and
//!   matches the JS whenever it is the only self-sampling module in the group
//!   (it only ever reads what it drew).
//! * With two self-sampling modules in the same group, the later one does not
//!   see the earlier one's output inside its own `drawImage(canvas)` — it sees
//!   the composited group target instead once the compositor blends it. This
//!   is the one observable difference and is accepted for M3; fixing it would
//!   require a shared per-group canvas (a group-sized GPU canvas with a
//!   cross-module command list), which is a follow-up.
//! * Canvas content persists between frames exactly like the shared group
//!   canvas; `group.clearing` clears the group target **and** every 2D canvas
//!   the group owns, so the "clear then redraw" behaviour is preserved.
//! * `meta.alpha` and `meta.compositeOperation` are applied **once**, when the
//!   module's finished canvas is composited onto the group target. The JS sets
//!   `globalAlpha`/`globalCompositeOperation` on the shared group context
//!   *before* `module.draw` (`loop.js:409-412`), so there they apply to every
//!   individual canvas operation. The two are identical for opaque output; they
//!   differ when a module draws overlapping semi-transparent primitives with
//!   `meta.alpha < 1` or a non-`normal` blend (the JS accumulates per shape, the
//!   port blends the flat layer). This is the standard layer reading of a
//!   module and is accepted for M3.
//! * Each module instance owns an output-sized canvas (plus its MSAA and
//!   snapshot targets), so a group with N 2D modules costs roughly N+1 output
//!   textures instead of one. Acceptable for the corpus' handful of 2D layers;
//!   a shared per-group GPU canvas would remove both this and the sampling
//!   difference above.
//! * `pipeline` mode is the same code path. JS pipeline mode draws the first
//!   module into the group canvas, then every later module into a scratch that
//!   is composited back (`loop.js:391-402`, `renderers/2d/index.js:48-74`),
//!   costing an extra full-frame copy per module. The Rust loop already
//!   samples the accumulated group target and composites each module output
//!   back, so the visual result is identical (for shader modules) and no
//!   scratch ping-pong is needed; for 2D modules the per-module canvas replaces
//!   the group canvas entirely, so `pipeline` also changes nothing.
//!
//! ## Deliberate M3/M4 limitations
//!
//! * **three modules do not render.** They log once and are skipped (their
//!   renderer is out of scope for the hybrid engine).
//! * **Media inputs (WS-10) only reach `Webcam`.** The engine owns the video
//!   capture (cameras, video files, PipeWire screen nodes) and uploads each
//!   source's newest frame into a per-source texture
//!   ([`Compositor::sync_media`]); the `Webcam` module samples the source its
//!   1-based `camera` prop selects (the start order, like
//!   `selectWebcamSource`). Every other 2D module keeps
//!   `input_texture: None`: `Texture2D`/`Video` resolves its own `texture` prop
//!   (an image asset the engine has no registry for yet) and the rest draw from
//!   their props alone. With no running source the Webcam module draws
//!   nothing, exactly like the JS with an unset `video`.
//! * **ISF image inputs bind a resolved texture, else the group canvas.** A
//!   texture prop is parsed by [`crate::texture_sources::TextureRequest`] and
//!   resolved to a live GPU texture: an image asset from the media directory,
//!   a running media source (camera/screen/video), a module output, another
//!   group's canvas, or the current group canvas (the JS default for an
//!   unassigned or unresolvable prop, `renderers/isf/index.js:84-91`). A filter
//!   whose canvas-sampling input is bound to that canvas keeps the alpha mask
//!   described in [`Compositor::render_isf_module`]. Its blend is the module's
//!   selected `meta.compositeOperation`, unchanged: the default `normal` is
//!   premultiplied source-over, so translucent shader output blends with the
//!   canvas. A module that must remove canvas pixels (Colour Key's chroma key)
//!   declares `copy`, which replaces the canvas instead of layering over it. A
//!   filter whose image inputs are all external does not sample the canvas, so
//!   an assigned photo is not erased by a transparent group.
//! * **ISF whole-scene transitions run through the ISF runtime.** The six
//!   native transitions are WGSL ports ([`crate::scene_transition`]) that bind
//!   the captured outgoing frame and the incoming main frame; a registered ISF
//!   transition-shaped module binds the same two frames as `startImage`/
//!   `endImage` and runs through [`modv_renderers::isf::IsfRuntime`] on the
//!   transition scratch target. A non-transition or unloadable name still falls
//!   back to Fade in `scene_ops`.
//! * **Row crossfades (M5c).** A row fade keeps the old group alive with
//!   `transitionGhost: true`. The compositor renders both halves even when
//!   their alpha would be culled (the transition-group exception,
//!   `loop.js:257-266`), blends them with `modv_render::frame_graph`'s
//!   `RowFade` pass, and assigns the blend to **both** group ids so a later
//!   row of the same frame inherits the crossfade (`loop.js:498-537`). The
//!   ghost itself is never composited to main and never becomes `last_canvas`;
//!   the incoming group composites the blend instead.
//! * **Whole-scene Fade is per-group alpha.** `applySceneNow`'s Fade branch
//!   keeps the outgoing groups as ordinary (non-ghost) layers and crossfades
//!   every group's alpha; the compositor's normal `group.alpha` composite is
//!   therefore the whole-scene fade.
//! * **Whole-scene shader transitions (WS-8).** When the picked transition is
//!   a native effect or a registered ISF transition
//!   ([`crate::scene_transition`]) the switch is composited by a shader over two
//!   frames instead of animating alphas: the outgoing frame is captured from
//!   the main texture of the last presented frame
//!   ([`Compositor::capture_transition_source`]) and the incoming frame is this
//!   frame's main composite. The outgoing Groups stay in the state at full
//!   alpha but are **hidden** for the duration (their ids travel in
//!   [`SceneTransitionInfo::from_groups`]), so they neither pollute `main` nor
//!   are faded a second time. The pass writes into its scratch target and the
//!   result is copied back into main, which keeps `present`, `read_preview`
//!   and `read_main_rgba8` unchanged.
//! * **The Gallery group is inert.** In JS the Gallery group renders its
//!   preview modules into an auxiliary canvas (the hovered item's) and the
//!   loop skips everything when that canvas is absent (`loop.js:332-338`,
//!   `:401-407`). The Rust loop has no auxiliary targets, so the group renders
//!   nothing, inherits nothing and never reaches the main canvas.
//! * **`hidden` only affects inheritance.** Faithful to JS: the group loop does
//!   not cull hidden groups, and the main composite does not check `hidden`
//!   either — it only stops a group from becoming `lastCanvas`
//!   (`loop.js:538-557`).
//!
//! ## Point10 scenes (M4)
//!
//! Point10 modules are registered with `meta.type: "2d"` (the JS
//! `createPoint10Module` meta), so the 2D branch of [`Compositor::render_module`]
//! refines the dispatch through [`ModuleRegistry::kind`] and sends a
//! [`ModuleKind::Point10`] module to [`Compositor::render_point10_module`]:
//!
//! 1. Build the scene once (`create_point10_instance`), `init` it with a
//!    [`SceneContext`] sized to the output, `resize` it on later size changes.
//! 2. Apply the module's props to the scene every frame (the JS
//!    `applyProps`/`readLevers` pair, `adapter.js:797-804`), then advance the
//!    [`AudioBridge`] with the resolved responsiveness levers.
//! 3. `update(dt, &bridge)` and `render` into the scene's own
//!    output-sized [`OutputTexture`].
//! 4. Composite that texture onto the group target with the module's
//!    `meta.alpha`/`meta.compositeOperation` — the same helper (and therefore
//!    the same canvas blend math) the 2D canvas path uses.
//!
//! The JS adapter draws each scene into an `OffscreenCanvas` and blits it into
//! the 2D group canvas one frame later (`adapter.js:818-836`); rendering into a
//! texture removes both the blit and that lag. The scene target is
//! `Rgba8Unorm` (the group format) because none of the batch-1 scenes use the
//! postfx chain: `Point10Scene::render` clears to transparent black and the
//! scene's own alpha blending lands directly on canvas-space values. The
//! [`modv_renderers::point10::postfx::Composer`] and
//! [`modv_renderers::point10::HDR_FORMAT`] stay available for the bloom scenes
//! in later batches — a scene that needs bloom will grow a flag on its meta or
//! schema and get a composer here, not a second render path.
//!
//! ### Audio mapping (WS-9)
//!
//! The renderer performs the analysis and commits the full `audio-bands.js`
//! payload through `meyda/SET_BANDS`; [`FrameInfo::audio`] carries it.
//! [`interim_band_payload`] converts the store's [`AudioFrame`] into the
//! `BandPayload` the Point10 bridge consumes — damping lanes, the 16-cell grid,
//! the AGC-free raw twins, wave, linear FFT magnitudes, beat envelope, sample
//! rate and the byte spectrum all come from the analyser, not a three-band
//! replication. ISF modules with `audio`/`audioFFT` inputs get a per-instance
//! 512×2 texture pair ([`IsfAudioTextures`]) uploaded every frame; 2D modules
//! receive the frame through `ModuleContext`/`DrawContext`.
//!
//! ## ISF corpus (WS-4)
//!
//! `meta.type == "isf"` modules are registered from the vendored corpus (see
//! [`crate::module_registry`]) and rendered through
//! [`modv_renderers::isf`]. The first time a module id draws:
//!
//! 1. The registry's parsed [`IsfDocument`] is compiled with
//!    [`IsfRuntime::compile`] for `Rgba8Unorm` (the group format). Compilation
//!    is per **instance**, while the translated pipeline is cached in the
//!    runtime's bounded LRU; the [`CompiledIsf`] owns the pass buffers and the
//!    uniform buffer.
//! 2. A module-sized target texture is allocated (rebuilt when the output
//!    resizes; the pass buffers themselves are resized inside
//!    [`IsfRuntime::draw`], so a resize never recompiles).
//! 3. Every frame `IsfRuntime::draw` renders the passes into that target with
//!    `TIME`/`TIMEDELTA`/`FRAMEINDEX`/`DATE` (wall clock, month 1-based,
//!    `DATE.w` = seconds since midnight) and the module's coerced prop values.
//! 4. The target is composited onto the group with the module's
//!    `meta.alpha`/`meta.compositeOperation`, the same helper the shader, 2D
//!    and Point10 paths use.
//!
//! Input images: every declared `image` input receives the **group canvas**
//! view, the JS default when no texture prop is resolved
//! (`renderers/isf/index.js:84-91`). There is no texture registry yet, so a
//! texture prop's value cannot be turned into a GPU texture; the group-canvas
//! default is the implemented behaviour for every image input.
//!
//! Audio inputs: documents that declare `audio`/`audioFFT` get a per-instance
//! 512×2 RGBA8 texture pair ([`IsfAudioTextures`]) uploaded from
//! [`FrameInfo::audio`] every frame — the time-domain wave and the byte
//! frequency spectrum, exactly like `ISFAudio.js`. Documents without audio
//! inputs never allocate the textures.
//!
//! Compile-on-activate cost: the first frame after a module is added runs the
//! GLSL → WGSL translation and pipeline creation on the render thread. The
//! corpus translates in a few milliseconds per shader on the reference
//! machine, but a heavy multi-pass shader can stall that frame. Predictive
//! Scene pre-warming removes that cost from the crossfade: the mid-dwell
//! request compiles the incoming Scene's Point10/ISF/MilkDrop modules ahead of
//! the first live draw, and the live path adopts the matching warm template.
//!
//! ## Gallery thumbnails (WS-14)
//!
//! [`Compositor::render_module_preview`] answers `preview/module`: it renders
//! one registered module into a `width × height` RGBA8 frame **without**
//! touching the live groups/modules. The isolated instance, its target and the
//! per-kind scratch state live in [`crate::module_preview`] (a small LRU keyed
//! by module name and size), and every kind takes the same path the live loop
//! takes: shader via a dedicated [`ShaderRenderer`] slot, 2D through a
//! [`Canvas`], Point10 through its scene + target, ISF through [`IsfRuntime`].
//! The finished layer is composited onto a transparent target (alpha 1,
//! `normal` — a fresh module's defaults) and read back tightly packed.
//!
//! ## Scene hover previews (WS-8 / WS-14)
//!
//! [`Compositor::render_scene_preview`] answers `preview/scene`: it renders one
//! Scene grid cell from the Scene's **saved** Group/Module snapshots through a
//! private [`Compositor`] of its own, at the requested size. The isolated
//! Group/Module state, the LRU and the revision-based invalidation live in
//! [`crate::scene_preview`]; using a private compositor gives the preview the
//! live loop's exact per-module alpha/blend and renderer-kind behaviour
//! without sharing a texture, pipeline slot or module instance with the main
//! composition. The cell Group clears every request and composites over a
//! transparent main texture, so the UI can blit the frame with
//! `putImageData`.
//!
//! ## Present boundary
//!
//! All internal textures are `Rgba8Unorm`; canvas blend math is done on the
//! same UNORM values the browser canvas stores, which keeps the compositor
//! pixel-compatible with the JS renderer (see `modv_render::blend`).
//! [`Compositor::present`] is the only place that touches colour space. The
//! surface format chosen by [`modv_render::surface::create_surface`] is usually
//! sRGB, whose hardware encode would gamma-lift the already display-referred
//! main values (and make the output window brighter than the LIVE OUTPUT
//! panel, which egui decodes correctly). The present fragment shader therefore
//! decodes main to linear for sRGB targets so the hardware encode reproduces
//! the stored byte; non-sRGB targets are a raw pass-through. This is the
//! documented "sRGB at present only" contract of the frame graph, not a
//! per-pass conversion: module-to-group and group-to-main composites never
//! linearise.
//!
//! The presented frame is **opaque black-backed**: the engine output is a
//! desktop visualiser, not a transparent overlay. `present` clears the
//! swapchain to `wgpu::Color::BLACK` before the premultiplied main blit and
//! [`Compositor::read_preview`] forces the VMP1 preview's alpha to opaque
//! (compositing premultiplied main over black leaves RGB unchanged). Both
//! surfaces therefore show black where nothing drew instead of the app or
//! desktop background. The isolated Gallery/Scene previews keep their
//! transparency — they are deliberately drawn over UI panels.

use std::collections::{HashMap, HashSet};
use std::str::FromStr;
use std::sync::Arc;
#[cfg(not(target_arch = "wasm32"))]
use std::time::{SystemTime, UNIX_EPOCH};
#[cfg(target_arch = "wasm32")]
use web_time::{SystemTime, UNIX_EPOCH};

use serde_json::Value;

use modv_engine::blend::BlendMode as EngineBlendMode;
use modv_engine::engine_state::{
    EngineState, GALLERY_GROUP_NAME, GROUP_DISABLED, GROUP_ENABLED, Group, ModuleInstance,
};
use modv_engine::scene_prewarm::{
    DEFAULT_SCENE_PREWARM_CACHE_LIMIT, PrewarmCache, PrewarmKey, PrewarmKind, PrewarmSignature,
    ScenePrewarmRequest,
};
#[cfg(not(feature = "web"))]
use modv_ipc::preview::{PreviewFrame, PreviewRing};
#[cfg(not(feature = "web"))]
use modv_media::video::VideoFrame;
use modv_render::TexturePool;
use modv_render::frame_graph::{
    Executor, FrameGraph, GraphError, MAIN_TEXTURE_ID, PassNode, TextureId, TextureSurfaces,
};
use modv_render::wgpu;
#[cfg(not(feature = "web"))]
use modv_render::{TexturePoolKey, UsageClass};
use modv_renderers::isf::{
    CompiledIsf, IsfDocument, IsfFrameUniforms, IsfRuntime, IsfValue, IsfValues,
};
use modv_renderers::milkdrop::{
    DEFAULT_PIPELINE_CACHE_CAPACITY, MILKDROP_LOOK_PROP_NAMES, MilkAudio, MilkFrameInfo,
    MilkGpuTargets, MilkInstance, MilkRuntime, begin_frame, compile_preset, evaluate_mesh,
    new_instance,
};
use modv_renderers::point10::audio_bridge::{
    AudioBridge, BandPayload, RawBands, ResponsivenessLevers,
};
use modv_renderers::point10::{Point10Scene, SceneContext};
use modv_renderers::shader::ShaderModule;
use modv_renderers::shader::pipeline::{ShaderAudioUniforms, ShaderError, ShaderRenderer};
use modv_renderers::shader::uniforms::{PropKind, PropSlots, ShaderProp};
use modv_renderers::two_d::{AudioFrame, Canvas, DrawContext, ModuleContext, TwoDModule};

use crate::civil::civil_from_days;
#[cfg(not(feature = "web"))]
use crate::media::{MediaHub, padded_rows};
use crate::module_preview::{ModulePreviews, PreviewError};
use crate::module_registry::{ModuleKind, ModuleRegistry, Point10SceneKind};
use crate::quality::{module_render_size, module_render_size_for};
#[cfg(not(feature = "web"))]
use crate::scene_preview::ScenePreviews;
use crate::scene_transition::{SceneTransitionInfo, SceneTransitionPass};
use crate::texture_sources::{ImageTextures, TextureRequest};

/// Preview frame width published to the UI (`modv-ipc` `VMP1` ring).
pub const PREVIEW_WIDTH: u32 = 640;
/// Preview frame height published to the UI.
pub const PREVIEW_HEIGHT: u32 = 360;

/// The alpha below which a group (and a module) is culled (`loop.js:268`,
/// `:390`).
const ALPHA_CULL: f64 = 0.001;

/// Frame rate reported to MilkDrop's EEL `fps` global.
///
/// [`FrameInfo`] carries no frame-rate field, so the engine's conventional
/// 60 fps is used. Deriving fps from `frame_index / time_seconds` would be
/// noisy at startup and divide by zero on the first frame.
pub(crate) const MILKDROP_FPS: f32 = 60.0;

/// Default warp/comp mesh grid (`meshx`/`meshy` globals) for MilkDrop.
///
/// The mesh UV grid is not uploaded in this cycle (waves/shapes are a separate
/// pass), so the preset sees MilkDrop's usual 32×24 default.
pub(crate) const MILKDROP_MESH_X: u32 = 32;
pub(crate) const MILKDROP_MESH_Y: u32 = 24;

/// Fixed seed for a new MilkDrop instance's EEL variable pool.
///
/// Kept deterministic so a preset's `rand`-style initial state is reproducible
/// across runs; this is the analogue of the JS renderer's initial seed.
pub(crate) const MILKDROP_INITIAL_SEED: u64 = 1;

/// One in-flight row crossfade, handed to the compositor for this frame
/// (`rowTransitions[row]`, `scenes.js:2502-2512`).
///
/// The runtime updates the Groups' alphas; the compositor additionally blends
/// the outgoing ghost and incoming Group textures so later rows inherit the
/// crossfade instead of just the incoming half (`loop.js:498-537`).
#[derive(Clone, Debug, PartialEq)]
pub struct RowFadeInfo {
    /// Row index.
    pub row: usize,
    /// The incoming Group ids, one per Group in the Layer.
    pub group_ids: Vec<String>,
    /// The outgoing ghost Group ids, aligned with `group_ids` by position
    /// when both halves have the same Group count.
    pub ghost_group_ids: Vec<String>,
    /// Each ghost's starting alpha, aligned with `ghost_group_ids`.
    pub from_alphas: Vec<f64>,
    /// Each incoming Group's target alpha, aligned with `group_ids`.
    pub target_alphas: Vec<f64>,
    /// Transition progress in `[0, 1]`.
    pub progress: f64,
}

impl RowFadeInfo {
    /// How many ghost/incoming pairs this fade blends: pairs are formed by
    /// position, so the shorter half bounds the count. Groups beyond it have
    /// no counterpart and fade through their own (runtime-animated) alpha.
    pub fn pair_count(&self) -> usize {
        self.group_ids.len().min(self.ghost_group_ids.len())
    }

    /// Ghost `index`'s starting alpha (missing entries read as opaque).
    pub fn from_alpha_at(&self, index: usize) -> f64 {
        self.from_alphas.get(index).copied().unwrap_or(1.0)
    }

    /// Incoming Group `index`'s target alpha (missing entries read as opaque).
    pub fn target_alpha_at(&self, index: usize) -> f64 {
        self.target_alphas.get(index).copied().unwrap_or(1.0)
    }
}

/// Per-frame row-fade bookkeeping.
///
/// `row_of` maps both halves' Group ids to their row so the alpha-cull
/// exemption can find the fade, and `pair_of` maps paired Groups to their
/// `(row, pair index)` blend target; `sources` is the "two
/// ids" assignment (`loop.js:530-535`) — once both halves have rendered, both
/// ids resolve to the same blended texture for inheritance, so a later row
/// samples the crossfade rather than just the incoming canvas.
#[derive(Default)]
struct RowFadeState {
    by_row: HashMap<usize, RowFadeInfo>,
    /// Every Group participating in a fade (either half, paired or not) to
    /// its row: drives the alpha-cull exemption.
    row_of: HashMap<String, usize>,
    /// Paired Groups (ghost and incoming at the same Layer position) to
    /// `(row, pair index)`: drives the per-pair blend target.
    pair_of: HashMap<String, (usize, usize)>,
    sources: HashMap<String, TextureId>,
    blended: HashSet<(usize, usize)>,
    halves: HashMap<(usize, usize), (Option<TextureId>, Option<TextureId>)>,
}

impl RowFadeState {
    fn from_frame(frame: &FrameInfo) -> Self {
        let mut by_row = HashMap::new();
        let mut row_of = HashMap::new();
        let mut pair_of = HashMap::new();
        for fade in &frame.row_fades {
            by_row.insert(fade.row, fade.clone());
            for (index, group_id) in fade.group_ids.iter().enumerate() {
                row_of.insert(group_id.clone(), fade.row);
                if index < fade.pair_count() {
                    pair_of.insert(group_id.clone(), (fade.row, index));
                }
            }
            for (index, ghost_id) in fade.ghost_group_ids.iter().enumerate() {
                row_of.insert(ghost_id.clone(), fade.row);
                if index < fade.pair_count() {
                    pair_of.insert(ghost_id.clone(), (fade.row, index));
                }
            }
        }
        Self {
            by_row,
            row_of,
            pair_of,
            sources: HashMap::new(),
            blended: HashSet::new(),
            halves: HashMap::new(),
        }
    }

    /// The `(row, pair index)` a Group blends through, when it is one half of
    /// a ghost/incoming pair.
    fn pair_for(&self, group_id: &str) -> Option<(usize, usize)> {
        self.pair_of.get(group_id).copied()
    }

    /// Whether `group_id`'s pixels reach `main` through a pair blend (paired
    /// ghosts are skipped there; unpaired ghosts still fade via alpha).
    fn is_paired(&self, group_id: &str) -> bool {
        self.pair_of.contains_key(group_id)
    }
}

/// Everything a frame needs besides the state itself.
#[derive(Clone, Debug)]
pub struct FrameInfo {
    /// Virtual shader time in seconds (`iGlobalTime` family).
    ///
    /// This advances at the configured shader FPS (virtualized), not the render
    /// FPS limit, so changing render FPS does not change shader animation speed.
    pub time_seconds: f32,
    /// Virtual shader frame index (`iFrame` / ISF FRAMEINDEX source).
    pub frame_index: u64,
    /// `[year, month (0-based), weekday (0 = Sunday), seconds]` — `iDate`.
    pub date: [f32; 4],
    /// The engine's full audio frame (bands, lanes/cells, wave, FFT
    /// magnitudes, sample rate and the Meyda scalars).
    pub audio: AudioFrame,
    /// Virtual shader FPS used for this frame (e.g. 60). Passed to renderers
    /// that need an FPS value (MilkDrop).
    pub shader_fps: f32,
    /// Row crossfades running this frame (empty when performance is idle).
    pub row_fades: Vec<RowFadeInfo>,
    /// Whole-scene shader transition running this frame, if any.
    pub scene_transition: Option<SceneTransitionInfo>,
    /// Accumulated musical beats from the live tempo, for beat-synced
    /// modules. Integrated frame by frame so a tempo change never rewinds it.
    pub beat_phase: f32,
}

impl Default for FrameInfo {
    fn default() -> Self {
        Self {
            time_seconds: 0.0,
            frame_index: 0,
            date: [0.0; 4],
            audio: AudioFrame::default(),
            shader_fps: MILKDROP_FPS,
            row_fades: Vec::new(),
            scene_transition: None,
            beat_phase: 0.0,
        }
    }
}

impl FrameInfo {
    /// The shader uniform view of [`Self::audio`].
    ///
    /// `u_kick` is the analyser's kick envelope thresholded at 0.5 (the
    /// renderer forwards `features.p10.beat`; the shader uniform is a boolean
    /// in GLSL). `u_bass`/`u_mid`/`u_treble` are the AGC band features.
    pub fn shader_audio(&self) -> ShaderAudioUniforms {
        ShaderAudioUniforms {
            kick: self.audio.beat >= 0.5,
            bass: self.audio.bass,
            mid: self.audio.mid,
            treble: self.audio.treble,
            beat_phase: self.beat_phase,
        }
    }
}

/// Errors from [`Compositor::render_frame`] and the read-back helpers.
#[derive(Debug)]
pub enum CompositorError {
    /// A frame graph pass failed (missing texture, size mismatch, ...).
    Graph(GraphError),
    /// The shader renderer rejected a slot or prop payload.
    Shader(ShaderError),
    /// GPU read-back failed (map/poll/copy).
    ReadBack(String),
    /// The preview ring rejected the frame.
    Preview(String),
}

impl std::fmt::Display for CompositorError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Graph(error) => write!(f, "{error}"),
            Self::Shader(error) => write!(f, "{error}"),
            Self::ReadBack(detail) => write!(f, "read-back failed: {detail}"),
            Self::Preview(detail) => write!(f, "preview write failed: {detail}"),
        }
    }
}

impl std::error::Error for CompositorError {}

impl From<GraphError> for CompositorError {
    fn from(error: GraphError) -> Self {
        Self::Graph(error)
    }
}

impl From<ShaderError> for CompositorError {
    fn from(error: ShaderError) -> Self {
        Self::Shader(error)
    }
}

/// An output-sized texture and its view.
///
/// Shared with [`crate::module_preview`], which allocates its own targets at
/// the requested thumbnail size (the preview cache is independent of the
/// output size).
pub(crate) struct OutputTexture {
    pub(crate) texture: wgpu::Texture,
    pub(crate) view: wgpu::TextureView,
}

/// One 2D module's live state: the ported instance plus its own canvas.
///
/// The JS keeps module state in the module definition's `data` object; the
/// port keeps it inside the [`TwoDModule`] instance (see
/// `modv_renderers::two_d::modules`), so this struct is the per-instance state
/// the store's `data` field deliberately does not mirror.
struct TwoDInstance {
    /// The module instance (owns `update`/`draw` state).
    module: Box<dyn TwoDModule>,
    /// The output-sized canvas, created on first draw and dropped on resize.
    canvas: Option<Canvas>,
    /// Size the module was last initialised/resized for.
    size: Option<(u32, u32)>,
    /// `init` runs once, on the first frame the module draws.
    initialised: bool,
    /// Frames drawn since activation (`ModuleContext::frame`).
    frame: u64,
    /// Set when the owning group cleared; the canvas is cleared as part of the
    /// module's next draw pass (see [`Compositor::request_two_d_clears`]).
    clear_requested: bool,
}

impl TwoDInstance {
    fn new(module: Box<dyn TwoDModule>) -> Self {
        Self {
            module,
            canvas: None,
            size: None,
            initialised: false,
            frame: 0,
            clear_requested: false,
        }
    }
}

/// One Point10 module's live state: the scene, its bridge and its target.
///
/// The JS adapter keeps one scene instance, one `OffscreenCanvas` and one
/// `AudioBridge` per module id (`adapter.js:296-323`); this struct is that
/// state. The target texture replaces the `OffscreenCanvas` + blit.
struct Point10Instance {
    /// The concrete scene wrapper (needs the inherent prop binder).
    scene: Point10SceneKind,
    /// Device/queue clones plus the shared quad, sized to the output.
    context: SceneContext,
    /// Per-instance audio bridge (lever state is per module in the JS).
    bridge: AudioBridge,
    /// The output-sized scene target, rebuilt when the output resizes.
    target: Option<OutputTexture>,
    /// Size the scene was last initialised/resized for.
    size: Option<(u32, u32)>,
    /// `init` runs once, on the first frame the scene draws.
    initialised: bool,
    /// `FrameInfo::time_seconds` of the previous frame, for the scene clock.
    last_time: Option<f32>,
}

/// One ISF module's live GPU state.
///
/// The JS renderer keeps one `ISFRenderer` and one input list per module id
/// (`renderers/isf/index.js:283-291`); this struct is that state. The
/// [`CompiledIsf`] is built lazily on the module's first draw and then reused
/// (the runtime's bounded cache only holds the pipelines).
struct IsfInstance {
    /// The compiled shader, or `None` until the first draw.
    compiled: Option<CompiledIsf>,
    /// The module-sized render target, rebuilt when the output resizes.
    target: Option<OutputTexture>,
    /// Size the target was allocated for.
    size: Option<(u32, u32)>,
    /// `FrameInfo::time_seconds` when this instance first drew, for `TIME`.
    ///
    /// The legacy `ISFRenderer` sets `startTime` in its constructor
    /// (`ISFRenderer.js`), so a module load/reload restarts `TIME` at 0. The
    /// port tracks the same epoch per module instance instead of feeding the
    /// engine-global clock to every shader.
    started_at: Option<f32>,
    /// Per-instance `FRAMEINDEX`; the first draw sees 1, as in the JS renderer.
    frame_index: i32,
    /// `FrameInfo::time_seconds` of the previous frame, for `TIMEDELTA`.
    last_time: Option<f32>,
    /// The `audio`/`audioFFT` texture pair, allocated only when the compiled
    /// document declares audio inputs.
    audio: Option<IsfAudioTextures>,
    /// Output copy with `alpha = module.a * group.a`, used for filters so a
    /// transparent group canvas stays transparent (Vignette/Edge Blur and co.
    /// write alpha 1 and would otherwise black out every group below).
    masked: Option<OutputTexture>,
}

/// One MilkDrop module's live CPU/GPU state, mirroring [`IsfInstance`].
///
/// The runtime keeps one compiled preset + variable pool per module id (the
/// analogue of the JS `Milkdrop` renderer instance). The GPU targets own the
/// warp/comp/blur intermediates and resize themselves only on a size change;
/// the output target is the module-sized texture registered in the frame graph.
struct MilkdropInstance {
    /// Compiled equations and the persistent variable pool.
    instance: MilkInstance,
    /// Warp/comp/blur intermediate targets.
    gpu: MilkGpuTargets,
    /// The most recently rendered module-sized output, registered in the frame
    /// graph. Rebuilt on resize; ping-pongs with [`Self::feedback`] so the warp
    /// pass can resample the preset's own previous frame.
    target: Option<OutputTexture>,
    /// The other half of the output ping-pong, used as the next render target.
    feedback: Option<OutputTexture>,
    /// Size the targets were allocated for.
    size: Option<(u32, u32)>,
}

/// GPU-owned templates parked by predictive Scene pre-warming during dwell.
/// A compatible first live draw moves them into the per-module maps; stale or
/// size-mismatched entries are dropped instead.
#[allow(clippy::large_enum_variant)]
enum CompositorPrewarmEntry {
    Point10(Point10Instance),
    Isf(IsfPrewarmEntry),
    Milkdrop(MilkdropPrewarmEntry),
}

struct IsfPrewarmEntry {
    compiled: CompiledIsf,
    target: OutputTexture,
    masked: OutputTexture,
    audio: Option<IsfAudioTextures>,
    size: (u32, u32),
}

struct MilkdropPrewarmEntry {
    instance: MilkInstance,
    gpu: MilkGpuTargets,
    target: OutputTexture,
    feedback: OutputTexture,
    size: (u32, u32),
}

/// The two ISF audio input textures (`ISFAudio.js`).
///
/// The JS `ISFAudioTexture` is `fftSize` (512) wide by 2 rows, RGBA with
/// `r = g = b = level` and `a = 255`. The analyser is mono here, so both rows
/// carry the same data (the JS duplicate of left/right also collapses to the
/// same values for a mono analysis). `audio` carries the time-domain wave,
/// `audioFFT` the byte frequency spectrum.
struct IsfAudioTextures {
    /// Backing texture for `audio` (kept for the view's lifetime).
    _wave: wgpu::Texture,
    /// `audio` input view.
    wave_view: wgpu::TextureView,
    /// Backing texture for `audioFFT`.
    _fft: wgpu::Texture,
    /// `audioFFT` input view.
    fft_view: wgpu::TextureView,
    /// Row-major pixel upload buffer (`width * height * 4`).
    pixels: Vec<u8>,
    /// One `audio` row, reused every frame.
    wave_row: Vec<u8>,
    /// One `audioFFT` row, reused every frame.
    fft_row: Vec<u8>,
}

impl IsfAudioTextures {
    /// ISF's audio textures are `fftSize` wide by two rows.
    const WIDTH: u32 = 512;
    const HEIGHT: u32 = 2;

    fn new(device: &wgpu::Device) -> Self {
        let create = |label: &str| {
            device.create_texture(&wgpu::TextureDescriptor {
                label: Some(label),
                size: wgpu::Extent3d {
                    width: Self::WIDTH,
                    height: Self::HEIGHT,
                    depth_or_array_layers: 1,
                },
                mip_level_count: 1,
                sample_count: 1,
                dimension: wgpu::TextureDimension::D2,
                format: wgpu::TextureFormat::Rgba8Unorm,
                usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
                view_formats: &[],
            })
        };
        let wave = create("modv-isf-audio");
        let fft = create("modv-isf-audio-fft");
        Self {
            wave_view: wave.create_view(&wgpu::TextureViewDescriptor::default()),
            _wave: wave,
            fft_view: fft.create_view(&wgpu::TextureViewDescriptor::default()),
            _fft: fft,
            pixels: vec![0; (Self::WIDTH * Self::HEIGHT * 4) as usize],
            wave_row: vec![0; (Self::WIDTH * 4) as usize],
            fft_row: vec![0; (Self::WIDTH * 4) as usize],
        }
    }

    /// Upload one analyser frame into both textures.
    ///
    /// `audio` takes the last 512 wave samples (the renderer's
    /// `byteTimeDomainData` is `timeDomain.slice(-AUDIO_BUFFER_SIZE)`); the
    /// wave is `-1..1` and maps to `0..255`. `audioFFT` takes the first 512
    /// byte frequency bins. Both rows duplicate the mono data.
    fn upload(&mut self, queue: &wgpu::Queue, audio: &AudioFrame) {
        let row_bytes = (Self::WIDTH * 4) as usize;
        for (index, slot) in self.wave_row.iter_mut().enumerate() {
            // RGBA cycle: r, g, b = level, a = 255.
            if index % 4 == 3 {
                *slot = 255;
                continue;
            }
            let sample = 512 + index / 4;
            let value = audio.wave.get(sample).copied().unwrap_or(0.0);
            *slot = (((value.clamp(-1.0, 1.0) + 1.0) * 0.5) * 255.0).round() as u8;
        }
        for (index, slot) in self.fft_row.iter_mut().enumerate() {
            if index % 4 == 3 {
                *slot = 255;
                continue;
            }
            *slot = audio
                .byte_frequency_data
                .get(index / 4)
                .copied()
                .unwrap_or(0);
        }

        for row in 0..Self::HEIGHT as usize {
            self.pixels[row * row_bytes..(row + 1) * row_bytes].copy_from_slice(&self.wave_row);
        }
        queue.write_texture(
            wgpu::TexelCopyTextureInfo {
                texture: &self._wave,
                mip_level: 0,
                origin: wgpu::Origin3d::ZERO,
                aspect: wgpu::TextureAspect::All,
            },
            &self.pixels,
            wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(row_bytes as u32),
                rows_per_image: Some(Self::HEIGHT),
            },
            wgpu::Extent3d {
                width: Self::WIDTH,
                height: Self::HEIGHT,
                depth_or_array_layers: 1,
            },
        );

        for row in 0..Self::HEIGHT as usize {
            self.pixels[row * row_bytes..(row + 1) * row_bytes].copy_from_slice(&self.fft_row);
        }
        queue.write_texture(
            wgpu::TexelCopyTextureInfo {
                texture: &self._fft,
                mip_level: 0,
                origin: wgpu::Origin3d::ZERO,
                aspect: wgpu::TextureAspect::All,
            },
            &self.pixels,
            wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(row_bytes as u32),
                rows_per_image: Some(Self::HEIGHT),
            },
            wgpu::Extent3d {
                width: Self::WIDTH,
                height: Self::HEIGHT,
                depth_or_array_layers: 1,
            },
        );
    }
}

/// One video source's uploaded frame texture (WS-10).
///
/// The engine owns one of these per running media source, keyed by the source
/// id the control plane gave it. A new frame is uploaded with
/// `Queue::write_texture` into an `Rgba8Unorm` `UsageClass::InputFrame` texture;
/// the texture is rebuilt only when the frame size changes (a camera that
/// negotiates a new mode, a screen node resizing, a different file).
///
/// The pool is **per source**: [`TexturePoolKey`] only carries
/// `(width, height, format, class)`, so two sources at the same size would
/// otherwise be handed the same texture and overwrite each other.
#[cfg_attr(feature = "web", allow(dead_code))]
struct MediaTexture {
    /// Size-keyed pool for this source (one live size, one spare).
    pool: TexturePool,
    /// The uploaded texture and its sampled view.
    texture: Option<wgpu::Texture>,
    view: Option<wgpu::TextureView>,
    /// Size of [`Self::texture`].
    size: (u32, u32),
    /// Row-padding scratch for widths whose `width * 4` is not 256-aligned.
    /// Reused across frames so the padded path allocates nothing in steady
    /// state.
    scratch: Vec<u8>,
}

#[cfg_attr(feature = "web", allow(dead_code))]
impl MediaTexture {
    fn new(device: &wgpu::Device) -> Self {
        Self {
            pool: TexturePool::new(device),
            texture: None,
            view: None,
            size: (0, 0),
            scratch: Vec::new(),
        }
    }

    /// Upload one tightly packed RGBA8 frame, allocating/resizing on demand.
    #[cfg(not(feature = "web"))]
    fn upload(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        frame: &VideoFrame,
    ) -> Result<(), String> {
        if frame.width == 0 || frame.height == 0 {
            return Err("the frame has no size".to_string());
        }
        // A misbehaving screen/camera node can advertise absurd caps; refuse
        // before the texture pool reserves gigabytes (R-33/P2 review item).
        // 8192² covers 8K video with headroom.
        const MAX_FRAME_PIXELS: u64 = 8192 * 8192;
        if u64::from(frame.width) * u64::from(frame.height) > MAX_FRAME_PIXELS {
            return Err(format!(
                "the frame is {}x{} (more than {MAX_FRAME_PIXELS} pixels)",
                frame.width, frame.height
            ));
        }
        if !frame.is_tightly_packed() {
            return Err(format!(
                "the frame buffer is {} bytes; {}x{} RGBA8 needs {}",
                frame.rgba.len(),
                frame.width,
                frame.height,
                frame.pixel_count() * 4
            ));
        }

        let size = (frame.width, frame.height);
        if self.view.is_none() || self.size != size {
            let key = TexturePoolKey {
                width: size.0,
                height: size.1,
                format: wgpu::TextureFormat::Rgba8Unorm,
                usage_class: UsageClass::InputFrame,
            };
            let pooled = self.pool.acquire(device, queue, key);
            // Keep the live size plus one spare (a camera renegotiating back
            // and forth reuses both instead of allocating each time).
            self.pool.evict_lru(2);
            self.texture = Some(pooled.texture().clone());
            self.view = Some(
                pooled
                    .texture()
                    .create_view(&wgpu::TextureViewDescriptor::default()),
            );
            self.size = size;
        }

        let Some(texture) = &self.texture else {
            return Err("the texture pool returned no texture".to_string());
        };
        let (data, bytes_per_row) = padded_rows(frame, &mut self.scratch);

        queue.write_texture(
            wgpu::TexelCopyTextureInfo {
                texture,
                mip_level: 0,
                origin: wgpu::Origin3d::ZERO,
                aspect: wgpu::TextureAspect::All,
            },
            data,
            wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(bytes_per_row),
                rows_per_image: Some(size.1),
            },
            wgpu::Extent3d {
                width: size.0,
                height: size.1,
                depth_or_array_layers: 1,
            },
        );

        Ok(())
    }
}

/// The GPU compositor: shader renderer, frame-graph executor, textures.
pub struct Compositor {
    device: wgpu::Device,
    queue: wgpu::Queue,
    shader: ShaderRenderer,
    executor: Executor,
    surfaces: TextureSurfaces,
    registry: Arc<ModuleRegistry>,
    isf_runtime: IsfRuntime,
    /// Per-compositor MilkDrop runtime (preset failure cache + GPU caches).
    milkdrop_runtime: MilkRuntime,
    size: (u32, u32),
    /// Linear scale of the internal render targets (default 1.0 = full
    /// output resolution). The window/present path still uses the full
    /// surface; only the offscreen textures render at `size * scale`.
    render_scale: f32,
    main: Option<OutputTexture>,
    module_input: Option<OutputTexture>,
    module_output: Option<OutputTexture>,
    /// Ids of the groups that have a texture registered in [`TextureSurfaces`].
    group_targets: HashSet<String>,
    /// Row-fade blend targets keyed by row index (`loop.js:498-537`).
    row_fade_targets: HashMap<(usize, usize), OutputTexture>,
    /// Row-monitor snapshot textures keyed by Group id (the VmodV Scenes
    /// grid's per-row thumbnails). One plain GPU-GPU copy of the Group's
    /// rendered texture, taken at the UI's slow monitor cadence; dropped with
    /// the Group on prune/resize/reset, never sharing a production pass.
    row_monitors: HashMap<String, OutputTexture>,
    /// The captured outgoing frame of a whole-scene shader transition.
    ///
    /// Copied once from main when the transition starts (main then holds the
    /// outgoing Scene) and sampled as `startImage` every frame. Dropped on
    /// resize, reset and when the transition ends.
    transition_from: Option<OutputTexture>,
    /// The whole-scene transition pass, created on the first shader
    /// transition. Owns one pipeline per native effect, the compiled ISF
    /// transitions and the scratch target.
    scene_transition: Option<SceneTransitionPass>,
    /// Pipeline slot per active module id.
    slots: HashMap<String, usize>,
    /// Modules whose slot creation failed; skipped without retrying each frame.
    failed_modules: HashSet<String>,
    /// Live 2D module instances keyed by module id.
    two_d: HashMap<String, TwoDInstance>,
    /// 2D module ids whose instance could not be created; skipped without
    /// retrying each frame.
    failed_two_d: HashSet<String>,
    /// Live Point10 scene instances keyed by module id.
    point10: HashMap<String, Point10Instance>,
    /// Point10 module ids whose scene could not be created; skipped without
    /// retrying each frame.
    failed_point10: HashSet<String>,
    /// Live ISF instances keyed by module id.
    isf: HashMap<String, IsfInstance>,
    /// Pipeline/layout for masking an ISF filter's output by the group
    /// canvas alpha (filters must not turn transparent canvas areas opaque).
    isf_mask_layout: wgpu::BindGroupLayout,
    isf_mask_pipeline: wgpu::RenderPipeline,
    /// ISF module ids whose compile failed; skipped without retrying each
    /// frame.
    failed_isf: HashSet<String>,
    /// Live MilkDrop instances keyed by module id.
    milkdrop: HashMap<String, MilkdropInstance>,
    /// MilkDrop module ids whose preset failed; skipped without retrying each
    /// frame.
    failed_milkdrop: HashSet<String>,
    /// Bounded, epoch-aware templates warmed during performance-mode dwell.
    prewarm_cache: PrewarmCache<CompositorPrewarmEntry>,
    /// Number of matching warm templates adopted by a first live draw.
    prewarm_adoptions: usize,
    /// Uploaded video frames keyed by media source id (WS-10).
    media_textures: HashMap<String, MediaTexture>,
    /// Decoded image assets keyed by `(path, requested size)` — the image
    /// half of a texture prop (`Images/image` in the legacy store).
    images: ImageTextures,
    /// Media source ids in start order (all kinds; textures are uploaded for
    /// every source).
    media_order: Vec<String>,
    /// Camera-like source ids in start order — the list the Webcam module's
    /// 1-based `camera` prop indexes (`media-inputs.js:150-158`). Files are
    /// excluded; screen nodes count as cameras.
    media_camera_order: Vec<String>,
    /// Enabled NDI receivers' uploaded frames, keyed by `ndi:<receiverId>`
    /// (WS-11). Kept separate from [`Self::media_textures`] because media
    /// sources are retained by [`Self::sync_media`] against `media_order`, while
    /// NDI receivers are retained by [`Self::sync_ndi`] against `ndi_order`.
    ndi_textures: HashMap<String, MediaTexture>,
    /// Enabled NDI receiver ids in registry order. Appended after the cameras
    /// when the Webcam module resolves its `camera` index, so a receiver can be
    /// drawn by a camera slot without shifting any camera's index.
    ndi_order: Vec<String>,
    /// Last uploaded frame sequence per `ndi:<receiverId>`. One upload per new
    /// frame, exactly like the media sources' `is_new` gate.
    #[cfg_attr(feature = "web", allow(dead_code))]
    ndi_sequences: HashMap<String, u64>,
    /// One-shot log keys (unknown blend mode, skipped module type, ...).
    warned: HashSet<String>,
    /// Isolated gallery-thumbnail renderer (`preview/module`), created on the
    /// first request so headless/bench runs never allocate it.
    previews: Option<ModulePreviews>,
    /// Isolated Scene hover-preview renderer (`preview/scene`), created on the
    /// first request. It owns a private compositor, so it never shares a
    /// texture, pipeline slot or module instance with the live composition.
    #[cfg(not(feature = "web"))]
    scene_previews: Option<ScenePreviews>,
    /// The most recent frame's audio clock, reused by preview renders so a
    /// Gallery tile animates on the same clock (and with the same audio) as
    /// the live composition.
    preview_frame: FrameInfo,
    /// Wall-clock `DATE` uniform sampled once per frame and shared by every ISF
    /// module, instead of reading `SystemTime::now()` per module.
    frame_date: [f32; 4],
    /// Sampler for module input textures — Repeat/Linear, matching
    /// `renderers/shader/index.js:271-280`.
    group_sampler: wgpu::Sampler,
    /// Sampler for the present pass — clamp/linear, a 1:1 blit.
    present_sampler: wgpu::Sampler,
    present_layout: wgpu::BindGroupLayout,
    present_pipeline: Option<(wgpu::TextureFormat, wgpu::RenderPipeline)>,
    /// Cached present bind group. `main.view` and the sampler are stable until
    /// the output textures are dropped (resize/reset), so recreating this every
    /// frame was pure overhead.
    present_bind_group: Option<wgpu::BindGroup>,
}

/// Instance ids a frame's prune must keep alive although they are not in the
/// rendered [`EngineState`].
///
/// A Scene hover preview renders one cached cell at a time through a private
/// [`Compositor`]: the state it passes to [`Compositor::render_frame`] holds
/// only the cell being rendered, so an unscoped prune would dispose the shader
/// slots, 2D instances, Point10 scenes and ISF pipelines of every other cached
/// cell each time the hover moves (R-10). The preview retains the ids of all
/// its cached slots here and disposes exactly the evicted cell's ids itself
/// ([`Compositor::dispose_instances`]).
#[derive(Debug, Default)]
pub struct RetainedInstances {
    /// Group ids to keep (their textures/surfaces survive the prune).
    groups: HashSet<String>,
    /// Module ids to keep (shader slot / 2D / Point10 / ISF instance).
    modules: HashSet<String>,
}

impl RetainedInstances {
    /// An empty set: [`Compositor::render_frame`]'s default (prune everything
    /// the state does not reference).
    pub fn new() -> Self {
        Self::default()
    }

    /// Keep the Group `id` alive across the next frame's prune.
    pub fn retain_group(&mut self, id: impl Into<String>) {
        self.groups.insert(id.into());
    }

    /// Keep the Module `id` alive across the next frame's prune.
    pub fn retain_module(&mut self, id: impl Into<String>) {
        self.modules.insert(id.into());
    }
}

/// The Webcam module's 1-based `camera` prop, rounded and clamped to 1.
///
/// Mirrors `MediaHub::camera_index`; the web compositor has no media hub, and
/// the native upload path still feeds the same texture map.
fn camera_index(props: &Value) -> i64 {
    let Some(value) = props.get("camera") else {
        return 1;
    };
    let Some(number) = value.get("value").unwrap_or(value).as_f64() else {
        return 1;
    };
    if !number.is_finite() {
        return 1;
    }
    (number.round() as i64).max(1)
}

impl Compositor {
    /// Build the compositor against the engine's device and queue with the
    /// built-in shader/2D/Point10 modules only (no ISF corpus).
    ///
    /// The engine path uses [`Compositor::with_registry`] so the compositor
    /// shares the store's registry and its scanned ISF definitions.
    #[cfg_attr(not(test), allow(dead_code))]
    pub fn new(device: &wgpu::Device, queue: &wgpu::Queue) -> Self {
        Self::with_registry(device, queue, Arc::new(ModuleRegistry::builtin()))
    }

    /// Build the compositor against a shared [`ModuleRegistry`].
    pub fn with_registry(
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        registry: Arc<ModuleRegistry>,
    ) -> Self {
        let shader = ShaderRenderer::new(
            device.clone(),
            queue.clone(),
            wgpu::TextureFormat::Rgba8Unorm,
        );
        let executor = Executor::new(device, queue);

        let group_sampler = device.create_sampler(&wgpu::SamplerDescriptor {
            label: Some("modv-group-sampler"),
            address_mode_u: wgpu::AddressMode::Repeat,
            address_mode_v: wgpu::AddressMode::Repeat,
            address_mode_w: wgpu::AddressMode::Repeat,
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            mipmap_filter: wgpu::MipmapFilterMode::Nearest,
            lod_min_clamp: 0.0,
            lod_max_clamp: 0.0,
            compare: None,
            anisotropy_clamp: 1,
            border_color: None,
        });
        let present_sampler = device.create_sampler(&wgpu::SamplerDescriptor {
            label: Some("modv-present-sampler"),
            address_mode_u: wgpu::AddressMode::ClampToEdge,
            address_mode_v: wgpu::AddressMode::ClampToEdge,
            address_mode_w: wgpu::AddressMode::ClampToEdge,
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            mipmap_filter: wgpu::MipmapFilterMode::Nearest,
            lod_min_clamp: 0.0,
            lod_max_clamp: 0.0,
            compare: None,
            anisotropy_clamp: 1,
            border_color: None,
        });
        let (isf_mask_layout, isf_mask_pipeline) = create_isf_mask_pipeline(device);
        let present_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("modv-present-bind-group-layout"),
            entries: &[
                wgpu::BindGroupLayoutEntry {
                    binding: 0,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Texture {
                        sample_type: wgpu::TextureSampleType::Float { filterable: true },
                        view_dimension: wgpu::TextureViewDimension::D2,
                        multisampled: false,
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 1,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
                    count: None,
                },
            ],
        });

        Self {
            device: device.clone(),
            queue: queue.clone(),
            shader,
            executor,
            surfaces: TextureSurfaces::new(),
            registry,
            isf_runtime: IsfRuntime::new(device.clone(), queue.clone(), 4),
            milkdrop_runtime: create_milk_runtime(device, queue),
            size: (0, 0),
            render_scale: 1.0,
            main: None,
            module_input: None,
            module_output: None,
            group_targets: HashSet::new(),
            row_fade_targets: HashMap::new(),
            row_monitors: HashMap::new(),
            transition_from: None,
            scene_transition: None,
            slots: HashMap::new(),
            failed_modules: HashSet::new(),
            two_d: HashMap::new(),
            failed_two_d: HashSet::new(),
            point10: HashMap::new(),
            failed_point10: HashSet::new(),
            isf: HashMap::new(),
            isf_mask_layout,
            isf_mask_pipeline,
            failed_isf: HashSet::new(),
            milkdrop: HashMap::new(),
            failed_milkdrop: HashSet::new(),
            prewarm_cache: PrewarmCache::new(DEFAULT_SCENE_PREWARM_CACHE_LIMIT),
            prewarm_adoptions: 0,
            media_textures: HashMap::new(),
            images: ImageTextures::new(),
            media_order: Vec::new(),
            media_camera_order: Vec::new(),
            ndi_textures: HashMap::new(),
            ndi_order: Vec::new(),
            ndi_sequences: HashMap::new(),
            warned: HashSet::new(),
            previews: None,
            #[cfg(not(feature = "web"))]
            scene_previews: None,
            preview_frame: FrameInfo::default(),
            frame_date: [0.0; 4],
            group_sampler,
            present_sampler,
            present_layout,
            present_pipeline: None,
            present_bind_group: None,
        }
    }

    /// Swap in a freshly scanned module registry (user ISF rescan).
    ///
    /// Existing instances stay alive; new definitions can create their
    /// pipelines on the next draw. Failed-module caches are cleared so a
    /// previously broken user shader can be retried.
    pub fn set_registry(&mut self, registry: Arc<ModuleRegistry>) {
        self.registry = registry;
        self.failed_modules.clear();
        self.failed_isf.clear();
        self.failed_milkdrop.clear();
        self.milkdrop_runtime.clear_failures();
    }

    /// Resize the output. Every output-sized texture is dropped and lazily
    /// reallocated at the new size on the next frame.
    pub fn resize(&mut self, width: u32, height: u32) {
        let width = width.max(1);
        let height = height.max(1);
        if (width, height) == self.size {
            return;
        }
        self.size = (width, height);
        self.invalidate_output_textures();
    }

    /// Drop every output-sized texture and force the modules to rebuild on
    /// the next frame. Shared by [`Self::resize`] and [`Self::set_render_scale`].
    fn invalidate_output_textures(&mut self) {
        self.drop_output_textures();
        self.group_targets.clear();
        self.surfaces = TextureSurfaces::new();
        // Warm templates own output-sized targets, so their size signature no
        // longer matches. Drop them without bumping the epoch: the current
        // epoch may warm the new size again during the next dwell.
        self.prewarm_cache.discard_entries();
        // 2D canvases are output-sized too. Dropping them (rather than
        // resizing in place) keeps the next frame on one creation path; the
        // module's `resize` runs when its canvas is rebuilt at the new size.
        for instance in self.two_d.values_mut() {
            instance.canvas = None;
            instance.size = None;
        }
        // Point10 scene targets are output-sized as well. The scenes keep their
        // own pipelines (only `resize` re-derives size-dependent state), so the
        // next frame rebuilds the target and calls `resize` on the scene.
        for instance in self.point10.values_mut() {
            instance.target = None;
            instance.size = None;
        }
        // ISF targets are output-sized too. The compiled shader owns the pass
        // buffers and resizes them itself in `draw`, so only the target is
        // dropped here.
        for instance in self.isf.values_mut() {
            instance.target = None;
            instance.size = None;
        }
        // MilkDrop targets are output-sized too. `MilkGpuTargets` resizes its
        // own intermediates inside `render`, so only the module target is
        // dropped here.
        for instance in self.milkdrop.values_mut() {
            instance.target = None;
            instance.size = None;
        }
    }

    /// Drop all GPU-side state (used after `engine/restore`).
    ///
    /// Module pipelines are rebuilt lazily; a restored state can reference
    /// different modules and different groups, so stale slots, textures and 2D
    /// instances must not survive the swap. Media textures are **kept**: the
    /// sources are user-level and keyed by source id, so a restored Scene list
    /// draws the same live capture.
    pub fn reset(&mut self) {
        self.drop_output_textures();
        self.group_targets.clear();
        self.surfaces = TextureSurfaces::new();
        for slot in std::mem::take(&mut self.slots).into_values() {
            self.shader.remove_slot(slot);
        }
        self.failed_modules.clear();
        for (_, mut instance) in self.two_d.drain() {
            instance.module.dispose();
        }
        self.failed_two_d.clear();
        for (_, mut instance) in self.point10.drain() {
            instance.scene.dispose();
        }
        self.failed_point10.clear();
        self.isf.clear();
        self.failed_isf.clear();
        self.milkdrop.clear();
        self.failed_milkdrop.clear();
        // Warm templates were built by the runtimes dropped below and may
        // belong to the pre-restore Scene graph; none may be adopted.
        self.prewarm_cache.discard_entries();
        // Drop cached MilkDrop pipelines/failures too: a restored state can
        // reference different presets.
        self.milkdrop_runtime = create_milk_runtime(&self.device, &self.queue);
        // Drop translated pipelines too: a restored state can reference
        // different shaders, and the cache is bounded but never expired.
        self.isf_runtime = IsfRuntime::new(self.device.clone(), self.queue.clone(), 4);
        // Preview instances hold pipelines (shader, ISF, Point10) and per-module
        // state tied to the restored state's module registry; release them.
        if let Some(previews) = &mut self.previews {
            previews.reset();
        }
        // Scene hover previews own a private compositor and isolated states;
        // drop both so a restored Scene list cannot reuse stale instances.
        #[cfg(not(feature = "web"))]
        if let Some(previews) = &mut self.scene_previews {
            previews.reset();
        }
        // Transition pipelines are stateless across a restore; drop them with
        // the scratch target so nothing from the old state survives.
        self.scene_transition = None;
    }

    /// Upload any new video frames into their per-source textures (WS-10).
    ///
    /// Called once per frame before [`Self::render_frame`], right after the
    /// control socket has been polled (a `media/start-*` request may have
    /// registered a new source). Per source:
    ///
    /// * the newest frame is drained into the source's reusable
    ///   [`VideoFrame`] (`latest_into`, allocation-free once warm) and only
    ///   uploaded when it is new — a 30 fps camera on a 144 Hz output uploads
    ///   one frame in five instead of repeating the same bytes;
    /// * the texture is created/resized through the per-source
    ///   [`TexturePool`] at the frame's size (`Rgba8Unorm`,
    ///   [`UsageClass::InputFrame`]) and written with `Queue::write_texture`;
    /// * a source that stopped loses its texture (the Webcam module then draws
    ///   nothing, exactly like the JS with no `videos` entry).
    ///
    /// The start order is mirrored in [`Self::media_order`] so the Webcam
    /// module can resolve its `camera` prop without borrowing the hub from the
    /// render path.
    #[cfg(not(feature = "web"))]
    pub fn sync_media(&mut self, media: &mut MediaHub) {
        if self.media_order.as_slice() != media.ids() {
            self.media_order.clear();
            self.media_order.extend_from_slice(media.ids());
        }
        let cameras = media.camera_ids();
        if self.media_camera_order != cameras {
            self.media_camera_order = cameras;
        }
        {
            let order = &self.media_order;
            self.media_textures
                .retain(|source_id, _| order.iter().any(|id| id == source_id));
        }

        let device = self.device.clone();
        let queue = self.queue.clone();

        for index in 0..self.media_order.len() {
            let Some((source_id, frame, is_new)) = media.frame_at(index) else {
                continue;
            };
            if !is_new {
                continue;
            }

            let source_id = source_id.to_string();
            let texture = self
                .media_textures
                .entry(source_id.clone())
                .or_insert_with(|| MediaTexture::new(&device));
            if let Err(error) = texture.upload(&device, &queue, frame) {
                self.warn_once(
                    format!("media-upload:{source_id}"),
                    &format!("engine: WARN could not upload a frame for {source_id:?}: {error}"),
                );
            }
        }
    }

    /// Upload the latest frame of every enabled NDI receiver (WS-11).
    ///
    /// Mirrors [`Self::sync_media`] for the receivers
    /// ([`crate::ndi_runtime::NdiRuntime`]): the newest frame of each enabled
    /// receiver is uploaded into an `Rgba8Unorm` `InputFrame` texture keyed
    /// `ndi:<receiverId>`, and only when its sequence is newer than the last
    /// uploaded one (one upload per new frame). A disabled or removed receiver
    /// loses its texture, so ISF/Texture2D/Video props fall back exactly like a
    /// stopped camera.
    ///
    /// NDI receiver frames are user-level like media sources: they survive
    /// Scene applies, resizes and `engine/restore`.
    #[cfg(not(feature = "web"))]
    pub fn sync_ndi(&mut self, ndi: &crate::ndi_runtime::NdiRuntime) {
        let order = ndi.enabled_receiver_ids();
        if self.ndi_order != order {
            self.ndi_order = order;
        }
        {
            let order = &self.ndi_order;
            self.ndi_textures.retain(|key, _| {
                key.strip_prefix("ndi:")
                    .is_some_and(|id| order.iter().any(|receiver| receiver == id))
            });
            self.ndi_sequences
                .retain(|key, _| self.ndi_textures.contains_key(key));
        }

        if self.ndi_order.is_empty() {
            return;
        }

        let device = self.device.clone();
        let queue = self.queue.clone();

        for receiver_id in self.ndi_order.clone() {
            let Some(slot) = ndi.slot(&receiver_id) else {
                continue;
            };
            let key = ndi_texture_id(&receiver_id);
            let after = self.ndi_sequences.get(&key).copied().unwrap_or(0);
            let Some(frame) = slot.latest_after(after) else {
                continue;
            };

            let texture = self
                .ndi_textures
                .entry(key.clone())
                .or_insert_with(|| MediaTexture::new(&device));
            match texture.upload(&device, &queue, &frame) {
                Ok(()) => {
                    self.ndi_sequences.insert(key, frame.sequence);
                }
                Err(error) => {
                    self.warn_once(
                        format!("ndi-upload:{key}"),
                        &format!(
                            "engine: WARN could not upload the NDI frame for {key:?}: {error}"
                        ),
                    );
                }
            }
        }
    }

    /// The compositor's render size (`width`, `height`).
    pub fn size(&self) -> (u32, u32) {
        self.size
    }

    /// The internal rendering resolution scale (1.0 = full output size).
    pub fn render_scale(&self) -> f32 {
        self.render_scale
    }

    /// Warm every heavy module in one mid-dwell request, isolating failures.
    /// Returns the number of entries parked successfully.
    pub(crate) fn prewarm_scene_request(&mut self, request: &ScenePrewarmRequest) -> usize {
        // An invalidated request must not spend GPU work on a Scene the Store
        // no longer targets; the shell syncs the epoch just before draining.
        if request.epoch != self.prewarm_cache.epoch() {
            return 0;
        }
        let mut warmed = 0;
        for target in &request.modules {
            // Use the same rule as the first live draw (quality prop + heavy
            // classification resolved from the Scene document), not the full
            // output size: a `global` Point10/3D ISF follows the render scale
            // and an explicit `balanced`/`performance` pins its own size.
            let (width, height) = module_render_size_for(
                &target.quality,
                target.heavy,
                self.size,
                self.render_size(),
            );
            let value = match target.kind {
                PrewarmKind::Point10 => self
                    .warm_point10(&target.name, width, height)
                    .map(CompositorPrewarmEntry::Point10),
                PrewarmKind::Isf => self
                    .warm_isf(&target.name, width, height)
                    .map(CompositorPrewarmEntry::Isf),
                PrewarmKind::Milkdrop => self
                    .warm_milkdrop(&target.name, width, height)
                    .map(CompositorPrewarmEntry::Milkdrop),
            };
            // One missing or broken module must not abort its siblings: the
            // match above yields `None` only for that target and the loop
            // continues, leaving the lazy path as the fallback.
            let Some(value) = value else {
                continue;
            };
            let key = PrewarmKey {
                kind: target.kind,
                name: target.name.clone(),
            };
            self.prewarm_cache.insert_at(
                key,
                request.epoch,
                Self::prewarm_signature(width, height),
                value,
            );
            warmed += 1;
        }
        warmed
    }

    /// Synchronise the compositor with the Store's invalidation epoch.
    pub(crate) fn set_scene_prewarm_epoch(&mut self, epoch: u64) {
        self.prewarm_cache.set_epoch(epoch);
    }

    /// Configure the bounded warm-cache limit (the legacy default is one).
    ///
    /// Only tests reconfigure it today; the default stays in production.
    #[cfg(test)]
    pub(crate) fn set_scene_prewarm_cache_limit(&mut self, limit: usize) {
        self.prewarm_cache.set_limit(limit);
    }

    /// Number of epoch-current templates retained by the warm cache.
    #[cfg(test)]
    pub(crate) fn scene_prewarm_cache_len(&self) -> usize {
        self.prewarm_cache.len()
    }

    /// Number of warm templates adopted by matching first live draws.
    #[cfg(test)]
    pub(crate) fn scene_prewarm_adoptions(&self) -> usize {
        self.prewarm_adoptions
    }

    fn prewarm_signature(width: u32, height: u32) -> PrewarmSignature {
        PrewarmSignature {
            width,
            height,
            format: "Rgba8Unorm".to_string(),
        }
    }

    /// Build a Point10 instance and compile its pipelines by running one
    /// zero-delta `update` + `render` into a scratch target.
    fn warm_point10(&self, name: &str, width: u32, height: u32) -> Option<Point10Instance> {
        let scene = self.registry.create_point10_instance(name)?;
        let mut context =
            SceneContext::new(&self.device, &self.queue, wgpu::TextureFormat::Rgba8Unorm);
        context.resize(width, height);
        let target =
            self.create_output_texture(&format!("modv-prewarm-point10-{name}"), width, height);
        self.clear_texture(&target.texture, "point10-prewarm-allocate");
        let mut instance = Point10Instance {
            scene,
            context,
            bridge: AudioBridge::new(),
            target: Some(target),
            size: Some((width, height)),
            initialised: false,
            last_time: None,
        };
        instance.scene.init(&mut instance.context);
        instance.initialised = true;
        instance.scene.update(0.0, &instance.bridge);
        if let Some(target) = instance.target.as_ref() {
            let mut encoder = self
                .device
                .create_command_encoder(&wgpu::CommandEncoderDescriptor {
                    label: Some("modv-point10-prewarm"),
                });
            instance
                .scene
                .render_with_input(&mut encoder, &target.view, None);
            self.queue.submit(Some(encoder.finish()));
        }
        Some(instance)
    }

    /// Compile an ISF document and allocate its output targets for the live
    /// group format.
    fn warm_isf(&mut self, name: &str, width: u32, height: u32) -> Option<IsfPrewarmEntry> {
        let definition = self.registry.isf_definition(name)?;
        let format = wgpu::TextureFormat::Rgba8Unorm;
        let compiled = self
            .isf_runtime
            .compile(&definition.document, &definition.name, format)
            .ok()?;
        let target = self.create_output_texture(&format!("modv-prewarm-isf-{name}"), width, height);
        self.clear_texture(&target.texture, "isf-prewarm-allocate");
        let masked =
            self.create_output_texture(&format!("modv-prewarm-isf-masked-{name}"), width, height);
        self.clear_texture(&masked.texture, "isf-prewarm-masked-allocate");
        let audio = definition
            .document
            .has_audio()
            .then(|| IsfAudioTextures::new(&self.device));
        Some(IsfPrewarmEntry {
            compiled,
            target,
            masked,
            audio,
            size: (width, height),
        })
    }

    /// Compile a MilkDrop preset, create its EEL instance and allocate the
    /// module and intermediate GPU targets.
    fn warm_milkdrop(&self, name: &str, width: u32, height: u32) -> Option<MilkdropPrewarmEntry> {
        let definition = self.registry.milkdrop_definition(name)?;
        let compiled = compile_preset(
            &definition.name,
            &definition.document,
            &self.milkdrop_runtime.failures,
        )
        .ok()?;
        let instance = new_instance(compiled, MILKDROP_INITIAL_SEED);
        let gpu = MilkGpuTargets::new(&self.device, width, height);
        let target =
            self.create_output_texture(&format!("modv-prewarm-milkdrop-{name}-a"), width, height);
        let feedback =
            self.create_output_texture(&format!("modv-prewarm-milkdrop-{name}-b"), width, height);
        self.clear_texture(&target.texture, "milkdrop-prewarm-allocate");
        self.clear_texture(&feedback.texture, "milkdrop-prewarm-allocate");
        Some(MilkdropPrewarmEntry {
            instance,
            gpu,
            target,
            feedback,
            size: (width, height),
        })
    }

    /// Take a compatible Point10 template, counting a real adoption.
    fn take_warm_point10(
        &mut self,
        name: &str,
        width: u32,
        height: u32,
    ) -> Option<Point10Instance> {
        let key = PrewarmKey {
            kind: PrewarmKind::Point10,
            name: name.to_string(),
        };
        let signature = Self::prewarm_signature(width, height);
        match self.prewarm_cache.take_compatible(&key, &signature) {
            Some(CompositorPrewarmEntry::Point10(instance)) => {
                self.prewarm_adoptions += 1;
                Some(instance)
            }
            _ => None,
        }
    }

    /// Take a compatible ISF template, counting a real adoption.
    fn take_warm_isf(&mut self, name: &str, width: u32, height: u32) -> Option<IsfInstance> {
        let key = PrewarmKey {
            kind: PrewarmKind::Isf,
            name: name.to_string(),
        };
        let signature = Self::prewarm_signature(width, height);
        match self.prewarm_cache.take_compatible(&key, &signature) {
            Some(CompositorPrewarmEntry::Isf(warm)) => {
                self.prewarm_adoptions += 1;
                Some(IsfInstance {
                    compiled: Some(warm.compiled),
                    target: Some(warm.target),
                    size: Some(warm.size),
                    started_at: None,
                    frame_index: 0,
                    last_time: None,
                    audio: warm.audio,
                    masked: Some(warm.masked),
                })
            }
            _ => None,
        }
    }

    /// Take a compatible MilkDrop template, counting a real adoption.
    fn take_warm_milkdrop(
        &mut self,
        name: &str,
        width: u32,
        height: u32,
    ) -> Option<MilkdropInstance> {
        let key = PrewarmKey {
            kind: PrewarmKind::Milkdrop,
            name: name.to_string(),
        };
        let signature = Self::prewarm_signature(width, height);
        match self.prewarm_cache.take_compatible(&key, &signature) {
            Some(CompositorPrewarmEntry::Milkdrop(warm)) => {
                self.prewarm_adoptions += 1;
                Some(MilkdropInstance {
                    instance: warm.instance,
                    gpu: warm.gpu,
                    target: Some(warm.target),
                    feedback: Some(warm.feedback),
                    size: Some(warm.size),
                })
            }
            _ => None,
        }
    }

    /// The size a heavy module renders at: its own `quality` prop decides
    /// (`global` defers to the heavy/light split; `full`/`balanced`/
    /// `performance` pin the scale).
    fn module_target_size(&self, module: &ModuleInstance) -> (u32, u32) {
        let point10_heavy =
            (self.registry.kind(&module.module_name) == Some(ModuleKind::Point10)).then_some(true);
        let full_size = self.size;
        let render_size = self.render_size();
        // Borrow the module's meta object instead of cloning the whole map just
        // to read the `category` hint.
        match module.meta.as_object() {
            Some(meta) => {
                module_render_size(full_size, render_size, &module.props, meta, point10_heavy)
            }
            None => module_render_size(
                full_size,
                render_size,
                &module.props,
                &serde_json::Map::new(),
                point10_heavy,
            ),
        }
    }

    /// The size the internal targets render at: `size` scaled by
    /// [`Self::render_scale`], clamped to at least one pixel per axis.
    pub fn render_size(&self) -> (u32, u32) {
        let scale = self.render_scale;
        let scale_dim = |dimension: u32| {
            if dimension == 0 {
                0
            } else {
                (dimension as f32 * scale).round().max(1.0) as u32
            }
        };
        (scale_dim(self.size.0), scale_dim(self.size.1))
    }

    /// Set the internal rendering resolution scale.
    ///
    /// Values are clamped to the admitted range
    /// ([`crate::render_settings::RenderSettings::clamp_scale`]). The stale
    /// output-sized textures are dropped so the next frame re-allocates at
    /// the new size; the window/present path still targets the full
    /// swapchain, so the visible frame only goes a little softer.
    pub fn set_render_scale(&mut self, scale: f32) {
        #[cfg(not(feature = "web"))]
        let scale = crate::render_settings::RenderSettings::clamp_scale(scale);
        #[cfg(feature = "web")]
        let scale = if scale.is_finite() {
            scale.clamp(0.25, 1.0)
        } else {
            1.0
        };
        if (scale - self.render_scale).abs() < f32::EPSILON {
            return;
        }
        self.render_scale = scale;
        self.invalidate_output_textures();
    }

    /// The texture the Webcam module should draw this frame.
    ///
    /// `camera` indexes the camera-only start order
    /// ([`MediaHub::camera_ids`] / [`MediaHub::select_source_id`]), with enabled
    /// NDI receivers appended after the cameras (WS-11) so an NDI source can
    /// occupy a camera slot without renumbering the physical cameras. An index
    /// with no source falls back to the first, and no running source yields
    /// `None` (the module then draws nothing, like `Webcam.js:40-47`).
    fn media_input<'a>(
        media_order: &'a [String],
        media_textures: &'a HashMap<String, MediaTexture>,
        ndi_order: &'a [String],
        ndi_textures: &'a HashMap<String, MediaTexture>,
        props: &Value,
    ) -> Option<(&'a wgpu::TextureView, (u32, u32))> {
        let total = media_order.len() + ndi_order.len();
        if total == 0 {
            return None;
        }

        // `select_source_id` semantics: below 1 clamps to the first source and
        // an out-of-range index falls back to the first.
        let index = camera_index(props).max(1) as usize;
        let position = if index > total { 0 } else { index - 1 };

        let (source_id, textures) = if position < media_order.len() {
            (&media_order[position], media_textures)
        } else {
            (&ndi_order[position - media_order.len()], ndi_textures)
        };
        // Media textures are keyed by the raw source id, NDI textures by their
        // `ndi:<receiverId>` texture id.
        let key = if position < media_order.len() {
            source_id.clone()
        } else {
            ndi_texture_id(source_id)
        };
        let texture = textures.get(&key)?;

        Some((texture.view.as_ref()?, texture.size))
    }

    /// Point the image registry at the project media directory.
    ///
    /// The engine is not told `media/path` over the control socket, so by
    /// default [`ImageTextures`] falls back to `$MODV_MEDIA_DIR` and Electron's
    /// `<userData>/media` for `VmodV`. An explicit root (tests, a future
    /// `media/*` IPC) wins; changing it drops the decoded-image cache.
    #[cfg_attr(not(test), allow(dead_code))]
    pub fn set_media_root(&mut self, root: impl Into<std::path::PathBuf>) {
        let root = root.into();
        self.images.set_media_root(root.clone());
        if let Some(previews) = &mut self.previews {
            previews.set_media_root(root);
        }
    }

    /// Resolve one texture id to a live surface view.
    ///
    /// Tries the NDI receiver textures first (their ids are namespaced
    /// `ndi:<receiverId>`, WS-11), then every module-output kind and the group
    /// canvases, then the raw id (which lets a prop name a registered surface
    /// directly).
    fn surface_view(&self, id: &str) -> Option<wgpu::TextureView> {
        self.surface_input(id).map(|(view, _)| view)
    }

    /// Resolve one texture id to a view and its pixel size.
    fn surface_input(&self, id: &str) -> Option<(wgpu::TextureView, (u32, u32))> {
        if let Some(input) = self.ndi_texture_input(id) {
            return Some(input);
        }

        let candidates = [
            isf_texture_id(id),
            two_d_texture_id(id),
            point10_texture_id(id),
            group_texture_id(id),
            TextureId::from(id),
        ];
        let texture = candidates
            .iter()
            .find_map(|candidate| self.surfaces.get(candidate))?;

        Some((
            texture.create_view(&wgpu::TextureViewDescriptor::default()),
            (texture.width(), texture.height()),
        ))
    }

    /// View of an NDI receiver's latest frame.
    ///
    /// Accepts the texture id (`ndi:<receiverId>`) or the bare receiver id, so
    /// a prop saved against either spelling resolves.
    fn ndi_texture_input(&self, id: &str) -> Option<(wgpu::TextureView, (u32, u32))> {
        let key = if id.starts_with("ndi:") {
            id.to_string()
        } else {
            ndi_texture_id(id)
        };
        let texture = self.ndi_textures.get(&key)?;

        Some((texture.view.as_ref()?.clone(), texture.size))
    }

    /// A media source's (or NDI receiver's) view and size.
    fn media_texture_input(&self, source_id: &str) -> Option<(wgpu::TextureView, (u32, u32))> {
        if let Some(texture) = self.media_textures.get(source_id)
            && let Some(view) = texture.view.as_ref()
        {
            return Some((view.clone(), texture.size));
        }
        self.ndi_texture_input(source_id)
    }

    /// Resolve a texture prop to a running media source.
    ///
    /// Accepts the engine source id verbatim (`camera:<deviceId>`,
    /// `video:<path>`, `screen:<nodeId>`, `ndi:<receiverId>`), a bare key, or a
    /// media-library video path that a file source was started from (the
    /// renderer keys file sources by the absolute path it resolved, e.g.
    /// `video:/home/u/VmodV/media/default/video/clip.mp4`).
    fn media_source_input(
        &self,
        request: &TextureRequest,
    ) -> Option<(wgpu::TextureView, (u32, u32))> {
        for candidate in request.media_ids() {
            if let Some(input) = self.media_texture_input(&candidate) {
                return Some(input);
            }
        }
        self.media_order
            .iter()
            .find(|source_id| request.matches_video_path(source_id))
            .and_then(|source_id| self.media_texture_input(source_id))
    }

    fn media_view_for(&self, request: &TextureRequest) -> Option<wgpu::TextureView> {
        self.media_source_input(request).map(|(view, _)| view)
    }

    /// Decode an image prop path, warning once per path on failure.
    fn image_input(
        &mut self,
        raw: &str,
        max_size: Option<(u32, u32)>,
    ) -> Option<crate::texture_sources::ResolvedImage> {
        let device = self.device.clone();
        let queue = self.queue.clone();
        match self.images.get(&device, &queue, raw, max_size) {
            Ok(image) => Some(image),
            Err(error) => {
                self.warn_once(
                    format!("image:{raw}"),
                    &format!("engine: WARN could not load the image {raw:?}: {error}"),
                );
                None
            }
        }
    }

    /// Decode an image prop path into a sampled view.
    fn image_view(&mut self, raw: &str, max_size: Option<(u32, u32)>) -> Option<wgpu::TextureView> {
        self.image_input(raw, max_size).map(|image| image.view)
    }

    /// Resolve a parsed [`TextureRequest`] to an input texture.
    ///
    /// The precedence matches the legacy texture lookup: an explicitly
    /// requested image path, then a live module/group/NDI surface id, then a
    /// running media source, then any remaining image path for non-image
    /// kinds. `None` means the prop is unassigned, `inherit`, or names a source
    /// that is not currently running.
    fn resolve_texture_request(
        &mut self,
        request: &TextureRequest,
    ) -> Option<(wgpu::TextureView, (u32, u32))> {
        if request.wants_image() {
            for path in request.image_paths() {
                if let Some(image) = self.image_input(path, None) {
                    return Some((image.view, image.size));
                }
            }
        }

        for id in &request.ids {
            if let Some(input) = self.surface_input(id) {
                return Some(input);
            }
        }
        if let Some(input) = self.media_source_input(request) {
            return Some(input);
        }

        if !request.wants_image() {
            for path in request.image_paths() {
                if let Some(image) = self.image_input(path, None) {
                    return Some((image.view, image.size));
                }
            }
        }

        None
    }

    /// Resolve `Texture 2D`/`Video`'s `texture` prop to an input texture.
    ///
    /// The legacy module draws `props.texture.value` (`Texture2d.js:92`); the
    /// engine has no JS texture object, so the saved prop is parsed by
    /// [`TextureRequest`] like an ISF image input: an image asset decodes, a
    /// module/group/NDI/media id resolves to its live texture, and anything
    /// unresolvable draws nothing (the module then no-ops, matching the JS).
    fn two_d_texture_input(&mut self, props: &Value) -> Option<(wgpu::TextureView, (u32, u32))> {
        let request = TextureRequest::from_value(props.get("texture"))?;
        self.resolve_texture_request(&request)
    }

    /// Resolve one ISF image input's texture.
    ///
    /// The rules mirror `renderers/isf/index.js:84-91` with the engine's
    /// texture sources layered in:
    ///
    /// * `image` props resolve their path first (an assigned asset is the
    ///   whole point of the prop);
    /// * any prop id — a module id, a group id or a media source id — resolves
    ///   to that live surface next;
    /// * `group`/`inherit`/unassigned/unresolvable props bind the group canvas
    ///   handed in by the caller.
    ///
    /// The flag reports whether the returned view **is** the group canvas, so
    /// the filter alpha mask only applies when the shader actually samples the
    /// canvas.
    fn resolve_image_input(
        &mut self,
        prop: Option<&Value>,
        group_view: &wgpu::TextureView,
        current_group: &TextureId,
        module_id: &str,
    ) -> (wgpu::TextureView, bool) {
        let Some(request) = TextureRequest::from_value(prop) else {
            return (group_view.clone(), true);
        };

        if request.wants_image() {
            for path in request.image_paths() {
                if let Some(view) = self.image_view(path, None) {
                    return (view, false);
                }
            }
        }

        for id in &request.ids {
            // A prop that names the current group's canvas *is* the canvas;
            // reporting it as external would skip the filter alpha mask.
            if group_texture_id(id) == *current_group {
                return (group_view.clone(), true);
            }
            // A shader cannot sample the target it is about to render into
            // (the runtime requires them not to alias), so a self-reference
            // binds the group canvas — the composited equivalent.
            if id == module_id {
                return (group_view.clone(), true);
            }
            if let Some(view) = self.surface_view(id) {
                return (view, false);
            }
        }
        if let Some(view) = self.media_view_for(&request) {
            return (view, false);
        }

        if !request.wants_image() {
            for path in request.image_paths() {
                if let Some(view) = self.image_view(path, None) {
                    return (view, false);
                }
            }
        }

        (group_view.clone(), true)
    }

    fn drop_output_textures(&mut self) {
        self.main = None;
        self.module_input = None;
        self.module_output = None;
        self.present_bind_group = None;
        self.surfaces.remove(&TextureId::from(MAIN_TEXTURE_ID));
        self.surfaces.remove(&module_output_id());
        self.row_monitors.clear();
        for (row, pair) in std::mem::take(&mut self.row_fade_targets).into_keys() {
            self.surfaces.remove(&row_fade_texture_id(row, pair));
        }
        // Both whole-scene transition halves are output-sized: a resized
        // capture must never be sampled against a differently sized main, so
        // the window loop falls back to Fade instead (see `draw_frame`).
        self.transition_from = None;
        if let Some(pass) = &mut self.scene_transition {
            pass.drop_scratch();
        }
    }

    /// Render one frame from `state`.
    pub fn render_frame(
        &mut self,
        state: &EngineState,
        frame: &FrameInfo,
    ) -> Result<(), CompositorError> {
        self.render_frame_retaining(state, frame, &RetainedInstances::default())
    }

    /// Render one frame from `state`, keeping `retained`'s instances alive.
    ///
    /// Used by the Scene hover previews ([`crate::scene_preview`]): their
    /// private compositor holds several cached cells' instances while only one
    /// cell's state is rendered per frame, so the prune must not treat the
    /// other cells' ids as stale (R-10).
    pub fn render_frame_retaining(
        &mut self,
        state: &EngineState,
        frame: &FrameInfo,
        retained: &RetainedInstances,
    ) -> Result<(), CompositorError> {
        if self.size == (0, 0) {
            return Ok(());
        }
        // Keep the last frame's clock/audio for `render_module_preview` (a
        // preview request is answered between frames, after this call).
        self.preview_frame = frame.clone();
        self.frame_date = isf_wall_clock_date();
        self.ensure_output_textures();
        self.prune(state, retained);

        // Drop blend targets for group pairs that stopped fading.
        let live_pairs: HashSet<(usize, usize)> = frame
            .row_fades
            .iter()
            .flat_map(|fade| (0..fade.pair_count()).map(move |pair| (fade.row, pair)))
            .collect();
        let stale_pairs: Vec<(usize, usize)> = self
            .row_fade_targets
            .keys()
            .copied()
            .filter(|pair| !live_pairs.contains(pair))
            .collect();
        for (row, pair) in stale_pairs {
            self.row_fade_targets.remove(&(row, pair));
            self.surfaces.remove(&row_fade_texture_id(row, pair));
        }

        // The frame graph clears whatever is registered as `main` at the start
        // of every `execute()`. Group passes must not pay that cost, so main is
        // unregistered while groups render and re-registered for the final
        // composite — the (only) texture the graph clears is then exactly the
        // one this frame presents.
        let main_texture = self.surfaces.remove(&main_id());
        let mut rendered: HashSet<String> = HashSet::new();
        let mut fades = RowFadeState::from_frame(frame);
        let hidden_groups = hidden_scene_groups(frame);
        let groups = self.render_groups(state, frame, &mut rendered, &mut fades, &hidden_groups);
        if let Some(texture) = main_texture {
            self.surfaces.insert(main_id(), texture);
        }
        groups?;

        self.compose_main(state, &fades, &hidden_groups)?;

        // Whole-scene shader transition: main now holds the incoming Scene, so
        // mix it with the captured outgoing frame and land the result back in
        // main (present/preview read main). A failed pass drops the capture so
        // the window loop falls back to the Fade ghost path next frame.
        if let Some(transition) = &frame.scene_transition
            && !self.apply_scene_transition(transition, frame.time_seconds)?
        {
            self.transition_from = None;
        }
        // Retain the frame graph's scratch working set once for the whole
        // frame; the per-composite `execute` calls no longer evict.
        self.executor.end_frame();
        Ok(())
    }

    /// Group loop (`worker/loop.js:239-558`).
    ///
    /// Groups listed in `hidden_groups` are the outgoing Scene of a running
    /// shader transition: their pixels are already frozen in the captured
    /// `from` texture, so they neither draw nor reach main.
    fn render_groups(
        &mut self,
        state: &EngineState,
        frame: &FrameInfo,
        rendered: &mut HashSet<String>,
        fades: &mut RowFadeState,
        hidden_groups: &HashSet<String>,
    ) -> Result<(), CompositorError> {
        let order = state.group_index_render_order();

        // Contributions to `main` accumulated so far this frame, in draw order.
        // A `Composition` inheritance target replays these into its own canvas
        // before its modules run, so it sees every earlier Group as composited
        // onto `main` — regardless of those Groups' own `inherit` flags.
        let mut contributions: Vec<(TextureId, f64, RenderBlendMode)> = Vec::new();

        for (position, &index) in order.iter().enumerate() {
            let Some(group) = state.groups.get(index) else {
                continue;
            };
            let is_gallery_group = group.name == GALLERY_GROUP_NAME;

            // M2 has no auxiliary targets; the JS skips the Gallery group's
            // modules, inheritance and main composite in that case
            // (`loop.js:332-338`, `:401-407`, `:635`).
            if is_gallery_group {
                continue;
            }

            // The outgoing Scene of a shader transition is frozen in the
            // captured frame; skip it so it cannot feed inheritance or main.
            if hidden_groups.contains(&group.id) {
                continue;
            }

            // `loop.js:257-266`: a fading Group can dip below the alpha cull
            // at the start/end of its fade. Keep rendering both halves so the
            // inherited row canvas (and the blend) has both.
            let fade_row = fades.row_of.get(&group.id).copied();
            let is_transition_group = group.transition_ghost == Some(true) || fade_row.is_some();

            if group.enabled == GROUP_DISABLED
                || group.modules.is_empty()
                || (group.alpha < ALPHA_CULL && !is_transition_group)
            {
                continue;
            }

            let target_id = self.group_target(&group.id);
            if group.clearing {
                if let Some(texture) = self.surfaces.get(&target_id) {
                    self.clear_texture(texture, "group-clear");
                }
                // JS groups share one 2D context, so clearing the group wipes
                // every module's drawing surface (`loop.js:319-321` has no
                // per-module equivalent). With per-module canvases the
                // equivalent is clearing each canvas the group owns.
                self.request_two_d_clears(group);
            }

            // `loop.js:338-379`: inherit from `lastCanvas` (-1) or an explicit
            // group. `rendered` only holds groups that became `lastCanvas`, so
            // culled groups never feed the next row (`loop.js:538-557`).
            if group.inherit {
                if group.inherit_from.is_composition() {
                    // Composed Output: replay every earlier `main` contribution
                    // into this Group's canvas before its modules run. The
                    // contributions are from this same frame, so there is no
                    // latency. `main` is unregistered during `render_groups`,
                    // so these composites only touch the Group target.
                    //
                    // Composed Output is current-frame-only: without Clearing,
                    // replaying onto the previous frame's target would feed the
                    // stale canvas back into the chain, so start transparent.
                    // The `clearing` branch above already did this when set.
                    if !group.clearing
                        && let Some(texture) = self.surfaces.get(&target_id)
                    {
                        self.clear_texture(texture, "group-clear-composition");
                    }
                    let mut graph = FrameGraph::new();
                    for (source, alpha, blend) in &contributions {
                        graph.push(PassNode::Composite {
                            source: source.clone(),
                            target: target_id.clone(),
                            alpha: *alpha,
                            blend: *blend,
                        });
                    }
                    self.executor.execute(&graph, &mut self.surfaces)?;
                } else {
                    // The resolver's third argument is an `IndexMap<String, ()>`
                    // (insertion = draw order in the JS). `modv-app` does not
                    // depend on `indexmap`, so the map is built by inference from
                    // the resolver's signature: a sentinel entry guarantees the
                    // "frame context" branch, and an all-culled row then inherits
                    // nothing (`lastCanvas == null`) instead of falling back to
                    // the positional previous group.
                    let rendered_map = std::iter::once((String::new(), ()))
                        .chain(rendered.iter().map(|id| (id.clone(), ())))
                        .collect();
                    if let Some(source) =
                        state.resolve_inherit_source(&group.inherit_from, position, &rendered_map)
                        && source.id != group.id
                    {
                        // Both halves of a row crossfade resolve to the same
                        // blended texture; a ghost is never the inheritable
                        // Group itself (`loop.js:530-535`).
                        let source_id = fades
                            .sources
                            .get(&source.id)
                            .cloned()
                            .unwrap_or_else(|| self.group_target(&source.id));
                        self.composite(source_id, target_id.clone(), 1.0, RenderBlendMode::Normal)?;
                    }
                }
            }

            // `loop.js:381-491`: module chain.
            let module_ids = group.modules.clone();
            for module_id in module_ids {
                self.render_module(state, group, &module_id, &target_id, frame)?;
            }

            // `loop.js:498-537`: while this row crossfades, blend each paired
            // outgoing ghost and incoming Group into that pair's fade target.
            // A Layer holding several Groups blends every pair by position;
            // unpaired Groups (the two halves have different Group counts)
            // carry no blend and reach `main` through their own animated
            // alpha instead. The caller assigns each blend to *both* Group
            // ids so a later row (or an explicit inheritFrom target) samples
            // the crossfade, not just the incoming canvas.
            if let Some(pair) = fades.pair_for(&group.id) {
                let fade_target = self.row_fade_target(pair.0, pair.1);
                let entry = fades.halves.entry(pair).or_default();
                if group.transition_ghost == Some(true) {
                    entry.0 = Some(target_id.clone());
                } else {
                    entry.1 = Some(target_id.clone());
                }
                if let (Some(from), Some(to)) = (entry.0.clone(), entry.1.clone())
                    && let Some(fade) = fades.by_row.get(&pair.0).cloned()
                    && let (Some(incoming_id), Some(ghost_id)) =
                        (fade.group_ids.get(pair.1), fade.ghost_group_ids.get(pair.1))
                {
                    self.row_fade(
                        &from,
                        &to,
                        &fade_target,
                        fade.progress,
                        fade.from_alpha_at(pair.1),
                        fade.target_alpha_at(pair.1),
                    )?;
                    fades.blended.insert(pair);
                    fades
                        .sources
                        .insert(incoming_id.clone(), fade_target.clone());
                    fades.sources.insert(ghost_id.clone(), fade_target);
                }
            }

            // Record this Group's contribution to `main` for a later
            // `Composition` inheritance target, mirroring `compose_main`'s
            // culls and source choice exactly. Pushed after the Group has fully
            // rendered (inheritance, modules and the row fade), so its canvas
            // is final and a Group can never inherit its own pixels.
            if group.enabled == GROUP_ENABLED
                && !(group.transition_ghost == Some(true) && fades.is_paired(&group.id))
                && !group.modules.is_empty()
                && let Some(contribution) = self.main_contribution(group, fade_row, fades)
            {
                contributions.push(contribution);
            }

            // `loop.js:538-557`: only a visible, fully-enabled, non-ghost group
            // becomes the inheritance source for the next row.
            if !group.hidden
                && group.enabled == GROUP_ENABLED
                && group.transition_ghost != Some(true)
            {
                rendered.insert(group.id.clone());
            }
        }

        Ok(())
    }

    /// One module draw + its composite back onto the group target
    /// (`loop.js:381-491`, `renderers/shader/index.js:319-345`).
    fn render_module(
        &mut self,
        state: &EngineState,
        group: &Group,
        module_id: &str,
        target: &TextureId,
        frame: &FrameInfo,
    ) -> Result<(), CompositorError> {
        let Some(module) = state.modules.get(module_id) else {
            // `loop.js:385-394`: a group can outlive its module; skip it.
            return Ok(());
        };
        if module.meta.get("enabled").and_then(Value::as_bool) != Some(true) {
            return Ok(());
        }
        let alpha = module
            .meta
            .get("alpha")
            .and_then(Value::as_f64)
            .unwrap_or(1.0);
        if alpha < ALPHA_CULL || !module.status.is_empty() {
            return Ok(());
        }

        let module_type = module
            .meta
            .get("type")
            .and_then(Value::as_str)
            .unwrap_or("shader");
        match module_type {
            // Point10 scenes register as `2d` modules (the JS meta) but render
            // through their own scene + target, so the registry decides.
            "2d" => {
                if self.registry.kind(&module.module_name) == Some(ModuleKind::Point10) {
                    return self.render_point10_module(module, module_id, target, frame);
                }
                return self.render_two_d_module(module, module_id, target, frame);
            }
            // Vendored ISF shaders register with `meta.type: "isf"` and render
            // through the ISF runtime into their own target.
            "isf" => return self.render_isf_module(module, module_id, target, frame),
            // `.mlk` presets register with `meta.type: "milkdrop"` (registry
            // `meta_fields`), and render through the MilkDrop runtime.
            "milkdrop" => return self.render_milkdrop_module(module, module_id, target, frame),
            "shader" => {}
            other => {
                self.warn_once(
                    format!("module-type:{other}"),
                    &format!(
                        "engine: WARN module type '{other}' is not rendered in M3; skipping \
                         (first: {} / {})",
                        group.name, module.module_name
                    ),
                );
                return Ok(());
            }
        }

        let Some(slot) = self.slot_for(&module.module_name, module_id) else {
            return Ok(());
        };

        // Pull the prop payload before any mutable borrow of `self`.
        let params = {
            let Some(definition) = self.registry.shader_module(&module.module_name) else {
                return Ok(());
            };
            encode_props(definition, &module.props)
        };

        let (Some(input), Some(output)) = (&self.module_input, &self.module_output) else {
            return Ok(());
        };
        let input_texture = input.texture.clone();
        // The output textures already own a default view; reuse it instead of
        // creating a fresh view each frame.
        let input_view = input.view.clone();
        let output_view = output.view.clone();

        // A shader module with a texture input (Caustic Observatory's
        // `sample`) binds the selected source as its sampled canvas; `inherit`
        // keeps the copied Group canvas. The copy is still needed for the
        // inherit case, so it runs before this lookup.
        let source_view = if let Some(sample_prop) =
            crate::module_registry::shader_texture_prop(&module.module_name)
        {
            let request = TextureRequest::from_value(module.props.get(sample_prop));
            let resolved = request
                .as_ref()
                .filter(|request| request.kind != "inherit")
                .filter(|request| {
                    !request
                        .ids
                        .iter()
                        .any(|id| id == module_id || id == "module-output")
                })
                .and_then(|request| self.resolve_texture_request(request))
                .map(|(view, _)| view);
            resolved.unwrap_or_else(|| input_view.clone())
        } else {
            input_view.clone()
        };

        // The shader renderer samples `source_view` and writes `target_view`;
        // they must differ (wgpu validation rejects sampling an attachment).
        // The copied Group canvas is only bound when `inherit` (or an
        // unresolvable source) is selected.
        let Some(source_texture) = self.surfaces.get(target).cloned() else {
            return Ok(());
        };
        self.copy_texture(&source_texture, &input_texture);

        let (width, height) = self.size;

        self.shader.render(
            slot,
            &source_view,
            &self.group_sampler,
            // The shader uniform block carries only bands/kick; no shader
            // module in the registry declares `u_fft`, so the FFT texture slot
            // stays on the renderer's 1×1 zero dummy and `u_fftResolution`
            // must then be 1.0.
            None,
            None,
            frame.shader_audio(),
            frame.time_seconds,
            frame.frame_index as i32,
            frame.date,
            [width as f32, height as f32, 1.0],
            1.0,
            &params,
            &output_view,
        )?;

        let blend = self.render_blend_mode(
            module
                .meta
                .get("compositeOperation")
                .and_then(Value::as_str)
                .unwrap_or("normal"),
        );
        self.composite(module_output_id(), target.clone(), alpha, blend)
    }

    /// Mark every 2D canvas owned by `group`'s modules for clearing.
    ///
    /// The JS group clears the shared group context, so every module surface is
    /// empty at the start of the frame (`loop.js:319-321`). The port keeps one
    /// canvas per module, so each is flagged here and cleared inside its own
    /// draw pass ([`Canvas::clear_all`] before the draws, which folds the
    /// clear into the module's single submit). A module that does not render
    /// keeps the flag until it does, so a disabled module never composites
    /// stale content when it is re-enabled.
    fn request_two_d_clears(&mut self, group: &Group) {
        for module_id in &group.modules {
            let Some(instance) = self.two_d.get_mut(module_id) else {
                continue;
            };
            if instance.canvas.is_some() {
                instance.clear_requested = true;
            }
        }
    }

    /// Create the 2D instance for `module_id` if it does not exist yet.
    ///
    /// Returns `false` when `module_name` is not a registered 2D module; the
    /// caller skips the module. The failure is remembered so a group that
    /// outlives its registration does not warn every frame.
    fn create_two_d_instance(&mut self, module_name: &str, module_id: &str) -> bool {
        if self.failed_two_d.contains(module_id) {
            return false;
        }
        match self.registry.create_two_d(module_name) {
            Some(module) => {
                self.two_d
                    .insert(module_id.to_string(), TwoDInstance::new(module));
                true
            }
            None => {
                self.warn_once(
                    format!("unregistered-2d:{module_name}"),
                    &format!(
                        "engine: WARN 2D module '{module_name}' is not in the registry; skipping"
                    ),
                );
                self.failed_two_d.insert(module_id.to_string());
                false
            }
        }
    }

    /// Draw one 2D module into its canvas and composite the result onto the
    /// group target (`loop.js:409-470`, `renderers/2d/index.js:29-96`).
    ///
    /// The module instance owns its `data`-equivalent state, so `update`
    /// mutates the instance rather than the store.
    ///
    /// Media inputs (WS-10): only `Webcam` samples the engine's video capture —
    /// it resolves its 1-based `camera` prop against the running sources
    /// ([`Self::media_input`]). Every other 2D module keeps
    /// `input_texture: None`: `Texture2D`/`Video` draws the texture its own
    /// `texture` prop resolves (an image asset, not a live source), and the remaining
    /// modules draw from their props alone. A module without a source draws
    /// nothing, which is what the JS did with an unset `video`.
    fn render_two_d_module(
        &mut self,
        module: &ModuleInstance,
        module_id: &str,
        target: &TextureId,
        frame: &FrameInfo,
    ) -> Result<(), CompositorError> {
        if !self.two_d.contains_key(module_id)
            && !self.create_two_d_instance(&module.module_name, module_id)
        {
            return Ok(());
        }

        // `loop.js:410-412`: alpha and composite operation come from the meta.
        let alpha = module
            .meta
            .get("alpha")
            .and_then(Value::as_f64)
            .unwrap_or(1.0);
        let blend_token = module
            .meta
            .get("compositeOperation")
            .and_then(Value::as_str)
            .unwrap_or("normal")
            .to_string();
        let blend = self.render_blend_mode(&blend_token);

        let (width, height) = self.size;
        let pixel_scale = 1.0;
        // Cheap handle clones (Arc): they keep the instance borrow below
        // separate from the rest of `self`.
        let device = self.device.clone();
        let queue = self.queue.clone();
        let texture_id = two_d_texture_id(module_id);
        let props = &module.props;
        // Beat-timed 2D modules (Text Cube) read the accumulated tempo
        // clock off the audio frame; stamp the frame's beat phase onto the
        // clone the module contexts borrow.
        let mut audio_owned = frame.audio.clone();
        audio_owned.beat_phase = frame.beat_phase;
        let audio = &audio_owned;
        // The JS `delta` argument is the `requestAnimationFrame` timestamp
        // (`renderers/2d/index.js:24`), i.e. a monotonic millisecond clock —
        // not a frame delta; `Bar.js:62` and `Concentrics.js:78` integrate it.
        let delta_ms = frame.time_seconds * 1000.0;

        // WS-11: `Texture 2D`/`Video` sample the texture their `texture` prop
        // names (an image asset, a module/group canvas, or an NDI receiver).
        // Resolve it before the module instance borrow: image decoding needs
        // the image cache mutably.
        let texture_input = matches!(module.module_name.as_str(), "Texture 2D" | "Video")
            .then(|| self.two_d_texture_input(props))
            .flatten();

        let Some(instance) = self.two_d.get_mut(module_id) else {
            return Ok(());
        };

        // Canvas: created on first draw, rebuilt when the output resizes.
        if instance.canvas.is_none() {
            instance.canvas = Some(Canvas::new(&device, &queue, width, height));
        }
        let size_changed = instance.size != Some((width, height));
        if size_changed
            && instance.initialised
            && let Some(canvas) = instance.canvas.as_mut()
        {
            canvas.resize(&device, &queue, width, height);
        }
        let Some(canvas) = instance.canvas.as_ref() else {
            return Ok(());
        };
        // Register the canvas so the frame-graph composite can sample it.
        self.surfaces
            .insert(texture_id.clone(), canvas.texture().clone());

        // `init` once on creation, `resize` when the output size changed.
        if !instance.initialised {
            instance.initialised = true;
            instance.size = Some((width, height));
            let mut ctx = ModuleContext {
                canvas_width: width,
                canvas_height: height,
                delta: delta_ms,
                audio,
                frame: instance.frame,
                props,
                device: &device,
                queue: &queue,
                pixel_scale,
            };
            instance.module.init(&mut ctx);
        } else if size_changed {
            instance.size = Some((width, height));
            let mut ctx = ModuleContext {
                canvas_width: width,
                canvas_height: height,
                delta: delta_ms,
                audio,
                frame: instance.frame,
                props,
                device: &device,
                queue: &queue,
                pixel_scale,
            };
            instance.module.resize(&mut ctx);
        }

        // The JS calls `update` every frame before `draw` (`loop.js:424-445`);
        // the returned data is the instance's own state in the port.
        instance.frame += 1;
        let frame_index = instance.frame;
        let mut ctx = ModuleContext {
            canvas_width: width,
            canvas_height: height,
            delta: delta_ms,
            audio,
            frame: frame_index,
            props,
            device: &device,
            queue: &queue,
            pixel_scale,
        };
        instance.module.update(&mut ctx);

        let Some(canvas) = instance.canvas.as_mut() else {
            return Ok(());
        };
        // The JS renderer wraps `draw` in `save()`/`restore()`; `begin_frame`
        // is the facade's equivalent state reset. A pending group clear is
        // folded into the draw pass (`clear_all` makes the first pass load with
        // `Clear`), so clearing costs no extra submit.
        canvas.begin_frame();
        if instance.clear_requested {
            instance.clear_requested = false;
            canvas.clear_all();
        }
        {
            // WS-10: a Webcam layer samples the captured source its `camera`
            // prop selects (cameras first, then enabled NDI receivers, WS-11).
            // The borrows are field-level (source order and textures), so the
            // module instance's canvas stays independently mutable.
            let webcam_source = (module.module_name == "Webcam")
                .then(|| {
                    Self::media_input(
                        &self.media_camera_order,
                        &self.media_textures,
                        &self.ndi_order,
                        &self.ndi_textures,
                        props,
                    )
                })
                .flatten();
            let input = match webcam_source {
                Some((view, size)) => Some((view.clone(), size)),
                None => texture_input,
            };
            let input_size = input.as_ref().map(|(_, size)| *size);
            let input_texture = input.as_ref().map(|(view, _)| view);
            let mut draw = DrawContext {
                canvas,
                props,
                audio,
                delta: delta_ms,
                frame: frame_index,
                device: &device,
                queue: &queue,
                input_texture,
                input_size,
                is_gallery: false,
                pixel_scale,
            };
            instance.module.draw(&mut draw);
        }
        if let Some(canvas) = instance.canvas.as_mut() {
            canvas.submit();
        }

        self.composite(texture_id, target.clone(), alpha, blend)
    }

    /// Create the Point10 scene instance for `module_id` if it does not exist.
    ///
    /// Returns `false` when `module_name` is not a registered Point10 scene;
    /// the failure is remembered so a Scene that outlives its registration does
    /// not warn every frame.
    fn create_point10_instance(&mut self, module_name: &str, module_id: &str) -> bool {
        if self.failed_point10.contains(module_id) {
            return false;
        }
        match self.registry.create_point10_instance(module_name) {
            Some(scene) => {
                // The scene target is the group format: none of the batch-1
                // scenes run behind the postfx chain (see the module docs).
                let context =
                    SceneContext::new(&self.device, &self.queue, wgpu::TextureFormat::Rgba8Unorm);
                self.point10.insert(
                    module_id.to_string(),
                    Point10Instance {
                        scene,
                        context,
                        bridge: AudioBridge::new(),
                        target: None,
                        size: None,
                        initialised: false,
                        last_time: None,
                    },
                );
                true
            }
            None => {
                self.warn_once(
                    format!("unregistered-point10:{module_name}"),
                    &format!(
                        "engine: WARN Point10 scene '{module_name}' has no ported scene wrapper; \
                         skipping"
                    ),
                );
                self.failed_point10.insert(module_id.to_string());
                false
            }
        }
    }

    /// Render one Point10 scene into its target and composite it onto the group
    /// target (`adapter.js:780-836`, `renderers/2d/index.js:29-96`).
    ///
    /// The per-instance frame clock matches `point10/timing.js`: the first
    /// frame is `dt = 0` and later frames are clamped to 0.1 s, because Point10
    /// scenes integrate `dt` while the 2D facade passes an absolute
    /// `requestAnimationFrame` timestamp as its `delta`.
    fn render_point10_module(
        &mut self,
        module: &ModuleInstance,
        module_id: &str,
        target: &TextureId,
        frame: &FrameInfo,
    ) -> Result<(), CompositorError> {
        if !self.point10.contains_key(module_id) {
            let adopted = {
                let (width, height) = self.module_target_size(module);
                self.take_warm_point10(&module.module_name, width, height)
            };
            if let Some(instance) = adopted {
                self.point10.insert(module_id.to_string(), instance);
            } else if !self.create_point10_instance(&module.module_name, module_id) {
                return Ok(());
            }
        }

        // `loop.js:410-412`: alpha and composite operation come from the meta.
        let alpha = module
            .meta
            .get("alpha")
            .and_then(Value::as_f64)
            .unwrap_or(1.0);
        let blend_token = module
            .meta
            .get("compositeOperation")
            .and_then(Value::as_str)
            .unwrap_or("normal")
            .to_string();
        let blend = self.render_blend_mode(&blend_token);

        let (width, height) = self.module_target_size(module);
        let texture_id = point10_texture_id(module_id);

        // Rebuild the scene target when it is missing or the output resized.
        // The allocation needs `&self`, so it happens before the instance is
        // borrowed mutably.
        let needs_target = self
            .point10
            .get(module_id)
            .map(|instance| instance.target.is_none() || instance.size != Some((width, height)))
            .unwrap_or(false);
        let new_target = if needs_target {
            let texture =
                self.create_output_texture(&format!("modv-point10-{module_id}"), width, height);
            // wgpu does not zero-initialise allocations; every scene clears its
            // own target on render, but a scene that declines to draw must still
            // composite transparent black rather than undefined memory.
            self.clear_texture(&texture.texture, "point10-allocate");
            Some(texture)
        } else {
            None
        };

        // Register whichever texture the scene draws into so the frame-graph
        // composite can sample it.
        let target_texture = match &new_target {
            Some(texture) => Some(texture.texture.clone()),
            None => self
                .point10
                .get(module_id)
                .and_then(|instance| instance.target.as_ref())
                .map(|texture| texture.texture.clone()),
        };
        let Some(target_texture) = target_texture else {
            return Ok(());
        };
        self.surfaces.insert(texture_id.clone(), target_texture);

        // The scene reads the texture source selected by its input prop.
        // Glyph Rain names it `input`, Caustic Observatory names it `sample`;
        // the default is `inherit`, which is the Group canvas below this module.
        // Webcam/image/video/screen/module sources resolve through the same
        // texture lookup the ISF and 2D modules use. The scene target is
        // separate, so sampling the group texture while drawing into the scene
        // target is legal. Other scenes ignore the input, so skip the
        // per-frame lookup for them.
        let input_prop = self
            .point10
            .get(module_id)
            .and_then(|instance| instance.scene.input_prop());
        let input_view = if let Some(input_prop) = input_prop {
            let group_view = self
                .surfaces
                .get(target)
                .map(|texture| texture.create_view(&wgpu::TextureViewDescriptor::default()));
            let own_texture = point10_texture_id(module_id);
            let request = TextureRequest::from_value(module.props.get(input_prop));
            let resolved = request
                .as_ref()
                .filter(|request| request.kind != "inherit")
                .filter(|request| {
                    !request
                        .ids
                        .iter()
                        .any(|id| id == module_id || id == &own_texture.0)
                })
                .and_then(|request| self.resolve_texture_request(request))
                .map(|(view, _)| view);
            resolved.or(group_view)
        } else {
            None
        };

        // Cheap handle clone (Arc) so the submit below does not borrow `self`
        // while the instance is borrowed.
        let queue = self.queue.clone();
        let time = frame.time_seconds;
        let payload = interim_band_payload(&frame.audio, frame.beat_phase);
        let props = &module.props;

        {
            let Some(instance) = self.point10.get_mut(module_id) else {
                return Ok(());
            };
            if let Some(texture) = new_target {
                instance.target = Some(texture);
            }

            // `init` once, `resize` when the output size changed.
            if instance.size != Some((width, height)) {
                instance.size = Some((width, height));
                instance.context.resize(width, height);
                if instance.initialised {
                    instance.scene.resize(width, height);
                } else {
                    instance.scene.init(&mut instance.context);
                    instance.initialised = true;
                    // `init` builds size-dependent resources (the Composer's
                    // scene/bloom targets and the uniform resolution) from the
                    // scene's own size, which only `resize` updates.
                    instance.scene.resize(width, height);
                }
            }

            // `timing.js: createFrameClock` — first frame 0, then clamped
            // elapsed seconds.
            let dt = match instance.last_time {
                Some(previous) if (time - previous).is_finite() => {
                    (time - previous).clamp(0.0, MAX_POINT10_FRAME_SECONDS)
                }
                Some(_) => 0.0,
                None => 0.0,
            };
            instance.last_time = Some(time);

            // `adapter.js:797-804`: scene props, then the bridge levers, then
            // `update`. Both read the live prop bag; the schema supplies the
            // defaults and the clamps.
            let mut get = |key: &str| props.get(key).and_then(scene_prop_number);
            let mut get_text = |key: &str| {
                props
                    .get(key)
                    .and_then(serde_json::Value::as_str)
                    .map(str::to_string)
            };
            instance.scene.apply_props(&mut get, &mut get_text);
            let levers = ResponsivenessLevers::from_getter(|key| get(key));
            instance.bridge.update(dt, Some(&payload), &levers);
            instance.scene.update(dt, &instance.bridge);

            let Some(texture) = instance.target.as_ref() else {
                return Ok(());
            };
            let mut encoder = self
                .device
                .create_command_encoder(&wgpu::CommandEncoderDescriptor {
                    label: Some("modv-point10-scene"),
                });
            instance
                .scene
                .render_with_input(&mut encoder, &texture.view, input_view.as_ref());
            queue.submit(Some(encoder.finish()));
        }

        self.composite(texture_id, target.clone(), alpha, blend)
    }

    /// Render one MilkDrop `.mlk` preset into its module target and composite
    /// the result onto the group target (mirrors [`Self::render_isf_module`]).
    ///
    /// The definition's parsed `MilkDocument` is compiled once on the module's
    /// first draw and kept for its lifetime. Every frame the EEL state is
    /// advanced ([`begin_frame`], [`evaluate_mesh`]) and the warp → blur → comp
    /// → output graph runs into the module target. `sampler_main` reads the
    /// group canvas (the previous composited frame). Failures disable only
    /// this module instance via [`Self::failed_milkdrop`], never the frame.
    fn render_milkdrop_module(
        &mut self,
        module: &ModuleInstance,
        module_id: &str,
        target: &TextureId,
        frame: &FrameInfo,
    ) -> Result<(), CompositorError> {
        if self.failed_milkdrop.contains(module_id) {
            return Ok(());
        }

        // Clone the `Arc` so the definition borrow is independent of the
        // mutable borrows of `self` below (the ISF path does the same).
        let registry = Arc::clone(&self.registry);
        let Some(definition) = registry.milkdrop_definition(&module.module_name) else {
            self.warn_once(
                format!("unregistered-milkdrop:{}", module.module_name),
                &format!(
                    "engine: WARN MilkDrop preset '{}' is not in the registry; skipping \
                     (was the preset directory missing?)",
                    module.module_name
                ),
            );
            self.failed_milkdrop.insert(module_id.to_string());
            return Ok(());
        };

        // `loop.js:410-412`: alpha and composite operation come from the meta.
        let alpha = module
            .meta
            .get("alpha")
            .and_then(Value::as_f64)
            .unwrap_or(1.0);
        let blend_token = module
            .meta
            .get("compositeOperation")
            .and_then(Value::as_str)
            .unwrap_or("normal")
            .to_string();
        let blend = self.render_blend_mode(&blend_token);

        let (width, height) = self.module_target_size(module);
        let texture_id = milkdrop_texture_id(module_id);

        // Adopt a warm template from this dwell's request instead of compiling
        // and allocating on the crossfade's first live frame.
        if !self.milkdrop.contains_key(module_id)
            && let Some(instance) = self.take_warm_milkdrop(&module.module_name, width, height)
        {
            self.milkdrop.insert(module_id.to_string(), instance);
        }

        // Compile + instantiate lazily, once per module id. `compile_preset`
        // records its own failure in the runtime's shared cache; a failure
        // here disables only this instance.
        if !self.milkdrop.contains_key(module_id) {
            let compiled = match compile_preset(
                &definition.name,
                &definition.document,
                &self.milkdrop_runtime.failures,
            ) {
                Ok(compiled) => compiled,
                Err(error) => {
                    eprintln!(
                        "engine: WARN MilkDrop preset '{}' failed to compile: {error:?}",
                        definition.name
                    );
                    self.failed_milkdrop.insert(module_id.to_string());
                    return Ok(());
                }
            };
            let instance = new_instance(compiled, MILKDROP_INITIAL_SEED);
            let gpu = MilkGpuTargets::new(&self.device, width, height);
            self.milkdrop.insert(
                module_id.to_string(),
                MilkdropInstance {
                    instance,
                    gpu,
                    target: None,
                    feedback: None,
                    size: None,
                },
            );
        }

        // Two output-sized targets ping-pong: `target` holds the most recent
        // frame (and feeds the next warp pass), `feedback` is rendered into now.
        // Both are rebuilt only on a size change.
        let needs_target = self
            .milkdrop
            .get(module_id)
            .map(|milk| {
                milk.target.is_none()
                    || milk.feedback.is_none()
                    || milk.size != Some((width, height))
            })
            .unwrap_or(true);
        if needs_target {
            let front =
                self.create_output_texture(&format!("modv-milkdrop-{module_id}-a"), width, height);
            let back =
                self.create_output_texture(&format!("modv-milkdrop-{module_id}-b"), width, height);
            self.clear_texture(&front.texture, "milkdrop-allocate");
            self.clear_texture(&back.texture, "milkdrop-allocate");
            let milk = self
                .milkdrop
                .get_mut(module_id)
                .expect("MilkDrop instance was just inserted");
            milk.target = Some(front);
            milk.feedback = Some(back);
            milk.size = Some((width, height));
        }

        // Owned view clones so the mutable instance borrow can happen below.
        let Some((previous, output_view)) = (|| {
            let milk = self.milkdrop.get(module_id)?;
            Some((
                milk.target.as_ref()?.view.clone(),
                milk.feedback.as_ref()?.view.clone(),
            ))
        })() else {
            return Ok(());
        };

        // Map the engine frame + audio onto the runtime's frame contract.
        // Use the virtual shader FPS so MilkDrop timing matches the shader clock.
        let milk_frame = MilkFrameInfo {
            time_seconds: frame.time_seconds as f64,
            frame_index: frame.frame_index as u32,
            fps: frame.shader_fps,
            width,
            height,
            meshx: MILKDROP_MESH_X,
            meshy: MILKDROP_MESH_Y,
            audio: MilkAudio {
                bass: frame.audio.bass,
                mid: frame.audio.mid,
                treble: frame.audio.treble,
                sample_rate: frame.audio.sample_rate,
                wave: frame.audio.wave.to_vec(),
                byte_frequency_data: frame.audio.byte_frequency_data.to_vec(),
            },
        };

        // Inspector look controls only override when they differ from the
        // preset's authored base value. Defaults are seeded into every module's
        // props map by the registry; treating them as overrides would freeze
        // presets that animate decay/gamma/warp in EEL.
        let milk_overrides = milkdrop_prop_overrides(definition, &module.props);

        // Split the borrows: the instance lives in `milkdrop`, the runtime in
        // `milkdrop_runtime` (exactly like the ISF draw block). A `String`
        // error keeps the failure path independent of `CompositorError`.
        let render_result: Result<(), String> = (|| {
            let Self {
                milkdrop,
                milkdrop_runtime,
                ..
            } = self;
            let Some(milk) = milkdrop.get_mut(module_id) else {
                return Ok(());
            };
            milk.instance.overrides.clear();
            milk.instance
                .overrides
                .extend(milk_overrides.iter().copied());
            begin_frame(&mut milk.instance, &milk_frame)
                .map_err(|error| format!("frame: {error:?}"))?;
            let mesh = evaluate_mesh(&mut milk.instance, &milk_frame)
                .map_err(|error| format!("mesh: {error:?}"))?;
            milkdrop_runtime
                .render(
                    &mut milk.instance,
                    &milk_frame,
                    &mesh,
                    &previous,
                    &mut milk.gpu,
                    &output_view,
                )
                .map_err(|error| format!("draw: {error:?}"))?;
            // The texture just rendered becomes next frame's feedback source.
            std::mem::swap(&mut milk.target, &mut milk.feedback);
            Ok(())
        })();

        if let Err(error) = render_result {
            eprintln!(
                "engine: WARN MilkDrop preset '{}' failed to render: {error}",
                definition.name
            );
            self.failed_milkdrop.insert(module_id.to_string());
            self.milkdrop.remove(module_id);
            self.surfaces.remove(&texture_id);
            return Ok(());
        }

        // Register the module target so the frame-graph composite can sample
        // it, then blend onto the group canvas with the meta alpha/blend.
        let Some(target_texture) = self
            .milkdrop
            .get(module_id)
            .and_then(|milk| milk.target.as_ref())
            .map(|texture| texture.texture.clone())
        else {
            return Ok(());
        };
        self.surfaces.insert(texture_id.clone(), target_texture);
        self.composite(texture_id, target.clone(), alpha, blend)
    }

    /// Render one ISF shader into its module target and composite the result
    /// onto the group target (`renderers/isf/index.js:58-124`).
    ///
    /// The shader is compiled on the module's first draw and kept for the
    /// instance's lifetime (the runtime's bounded LRU only caches the
    /// pipelines). Frame uniforms follow `ISFRenderer.setDateUniforms`: `TIME`
    /// starts at 0 per module instance, `FRAMEINDEX` is 1-based per instance,
    /// `DATE` is `[year, month 1-based, day, seconds since midnight]`. Audio
    /// inputs sample the per-instance
    /// [`IsfAudioTextures`] pair uploaded from the current [`FrameInfo`];
    /// image inputs resolve their texture prop
    /// ([`Compositor::resolve_image_input`]).
    fn render_isf_module(
        &mut self,
        module: &ModuleInstance,
        module_id: &str,
        target: &TextureId,
        frame: &FrameInfo,
    ) -> Result<(), CompositorError> {
        if self.failed_isf.contains(module_id) {
            return Ok(());
        }

        // Clone the `Arc` so the definition borrow does not conflict with the
        // mutable runtime/instance borrows below.
        let registry = Arc::clone(&self.registry);
        let Some(definition) = registry.isf_definition(&module.module_name) else {
            self.warn_once(
                format!("unregistered-isf:{}", module.module_name),
                &format!(
                    "engine: WARN ISF shader '{}' is not in the registry; skipping \
                     (was the corpus directory missing?)",
                    module.module_name
                ),
            );
            self.failed_isf.insert(module_id.to_string());
            return Ok(());
        };

        // `loop.js:410-412`: alpha and composite operation come from the meta.
        let alpha = module
            .meta
            .get("alpha")
            .and_then(Value::as_f64)
            .unwrap_or(1.0);
        let blend_token = module
            .meta
            .get("compositeOperation")
            .and_then(Value::as_str)
            .unwrap_or("normal")
            .to_string();
        let blend = self.render_blend_mode(&blend_token);

        let (width, height) = self.module_target_size(module);
        let format = wgpu::TextureFormat::Rgba8Unorm;
        let texture_id = isf_texture_id(module_id);

        // Adopt a warm template from this dwell's request instead of
        // translating and compiling on the crossfade's first live frame.
        if !self.isf.contains_key(module_id)
            && let Some(instance) = self.take_warm_isf(&module.module_name, width, height)
        {
            self.isf.insert(module_id.to_string(), instance);
        }

        self.isf
            .entry(module_id.to_string())
            .or_insert(IsfInstance {
                compiled: None,
                target: None,
                size: None,
                started_at: None,
                frame_index: 0,
                last_time: None,
                audio: None,
                masked: None,
            });

        // The module target is output-sized and rebuilt when the output
        // resizes. `IsfRuntime::draw` resizes the pass buffers itself.
        let needs_target = self
            .isf
            .get(module_id)
            .map(|instance| {
                instance.target.is_none()
                    || instance.masked.is_none()
                    || instance.size != Some((width, height))
            })
            .unwrap_or(false);
        let new_target = if needs_target {
            let texture =
                self.create_output_texture(&format!("modv-isf-{module_id}"), width, height);
            // The runtime blits the final pass with a clearing load, so this is
            // only a guard against undefined memory if the shader never draws.
            self.clear_texture(&texture.texture, "isf-allocate");
            let masked =
                self.create_output_texture(&format!("modv-isf-masked-{module_id}"), width, height);
            self.clear_texture(&masked.texture, "isf-masked-allocate");
            Some((texture, masked))
        } else {
            None
        };

        // Register whichever texture the shader draws into so the frame-graph
        // composite can sample it.
        let target_texture = match &new_target {
            Some((texture, _)) => Some(texture.texture.clone()),
            None => self
                .isf
                .get(module_id)
                .and_then(|instance| instance.target.as_ref())
                .map(|texture| texture.texture.clone()),
        };
        let Some(target_texture) = target_texture else {
            return Ok(());
        };

        // Every image input resolves its texture prop (`renderers/isf/index.js:84-91`):
        // an assigned image asset, live media source, module output or other
        // group canvas, falling back to this group's canvas. The canvas is the
        // JS default for an unassigned prop, so a Scene without assigned
        // textures renders exactly as before.
        let Some(group_texture) = self.surfaces.get(target).cloned() else {
            return Ok(());
        };
        let group_view = group_texture.create_view(&wgpu::TextureViewDescriptor::default());
        let mut image_views: Vec<(&str, wgpu::TextureView)> = Vec::new();
        let mut samples_group_canvas = false;
        for input in &definition.document.inputs {
            if input.type_ != "image" {
                continue;
            }
            let (view, is_canvas) = self.resolve_image_input(
                module.props.get(&input.name),
                &group_view,
                target,
                module_id,
            );
            samples_group_canvas |= is_canvas;
            image_views.push((input.name.as_str(), view));
        }
        let image_inputs: Vec<(&str, &wgpu::TextureView)> = image_views
            .iter()
            .map(|(name, view)| (*name, view))
            .collect();

        // Compile lazily. A compiled shader is tied to its target format; the
        // group format is fixed, so this only recompiles if that ever changes.
        let needs_compile = self
            .isf
            .get(module_id)
            .and_then(|instance| instance.compiled.as_ref())
            .map(|compiled| compiled.target_format != format)
            .unwrap_or(true);
        if needs_compile {
            match self
                .isf_runtime
                .compile(&definition.document, &definition.name, format)
            {
                Ok(compiled) => {
                    if let Some(instance) = self.isf.get_mut(module_id) {
                        instance.compiled = Some(compiled);
                    }
                }
                Err(error) => {
                    eprintln!(
                        "engine: WARN ISF shader '{}' failed to compile: {error}",
                        definition.name
                    );
                    self.failed_isf.insert(module_id.to_string());
                    self.isf.remove(module_id);
                    self.surfaces.remove(&texture_id);
                    return Ok(());
                }
            }
        }

        // Allocate the audio input pair only for documents that declare
        // `audio`/`audioFFT`, then upload the current analyser frame. The JS
        // renderer creates these textures in `ISFRenderer` per instance and
        // updates them every frame (`ISFAudio.js`).
        if definition.document.has_audio() {
            if self
                .isf
                .get(module_id)
                .and_then(|instance| instance.audio.as_ref())
                .is_none()
            {
                let audio = IsfAudioTextures::new(&self.device);
                if let Some(instance) = self.isf.get_mut(module_id) {
                    instance.audio = Some(audio);
                }
            }
            if let Some(instance) = self.isf.get_mut(module_id)
                && let Some(audio_textures) = instance.audio.as_mut()
            {
                audio_textures.upload(&self.queue, &frame.audio);
            }
        }

        // Values present in the module's prop bag; the runtime fills anything
        // missing from the document defaults.
        let values = isf_values(&definition.document, &module.props);
        let date = self.frame_date;

        let draw_error = {
            // Split the borrows: the instance lives in `isf`, the compiler and
            // pipeline cache in `isf_runtime`.
            let Self {
                isf, isf_runtime, ..
            } = self;
            let Some(instance) = isf.get_mut(module_id) else {
                return Ok(());
            };
            if let Some((texture, masked)) = new_target {
                instance.target = Some(texture);
                instance.masked = Some(masked);
                instance.size = Some((width, height));
            }

            // `timing.js`-style per-instance delta: the first frame is 0.
            let first_draw = instance.last_time.is_none();
            let time_delta = match instance.last_time {
                Some(previous) if (frame.time_seconds - previous).is_finite() => {
                    (frame.time_seconds - previous).max(0.0)
                }
                _ => 0.0,
            };
            instance.last_time = Some(frame.time_seconds);

            // The legacy `ISFRenderer` starts `TIME` at 0 in its constructor, so
            // adding or reloading a module restarts its clock. Keep the engine
            // clock as the epoch source but offset it per instance; a re-added
            // Scene/module then starts at 0 instead of resuming the live one.
            let time = match instance.started_at {
                Some(started_at) => (frame.time_seconds - started_at).max(0.0),
                None => {
                    instance.started_at = Some(frame.time_seconds);
                    0.0
                }
            };
            // `frameIndex += 1` starts at 1 in the JS renderer and counts only
            // frames this instance actually drew. When the virtual shader clock
            // did not tick (render FPS > shader FPS), keep frame/time stable.
            // When render FPS < shader FPS, advance by the number of virtual ticks
            // so FRAMEINDEX-driven shaders keep correct speed.
            let tick_count = ((f64::from(time_delta)) * f64::from(frame.shader_fps)).round() as i32;
            let advance = if first_draw { 1 } else { tick_count.max(0) };
            if advance > 0 {
                instance.frame_index = instance.frame_index.saturating_add(advance);
            }

            let uniforms = IsfFrameUniforms {
                time,
                time_delta,
                frame_index: instance.frame_index,
                date,
            };

            let Some(compiled) = instance.compiled.as_mut() else {
                return Ok(());
            };
            let Some(render_target) = instance.target.as_ref() else {
                return Ok(());
            };
            let audio_inputs: Vec<(&str, &wgpu::TextureView)> = instance
                .audio
                .as_ref()
                .map(|audio| {
                    definition
                        .document
                        .inputs
                        .iter()
                        .filter(|input| input.type_ == "audio" || input.type_ == "audioFFT")
                        .map(|input| {
                            let view = if input.type_ == "audioFFT" {
                                &audio.fft_view
                            } else {
                                &audio.wave_view
                            };
                            (input.name.as_str(), view)
                        })
                        .collect()
                })
                .unwrap_or_default();
            isf_runtime
                .draw(
                    compiled,
                    &render_target.view,
                    [width, height],
                    uniforms,
                    &values,
                    &image_inputs,
                    &audio_inputs,
                )
                .err()
        };

        // A shader that fails at draw time (an invalid WIDTH formula, a GPU
        // validation error) must not take the render loop down with it: skip
        // the module for the rest of its life, like a compile failure.
        if let Some(error) = draw_error {
            eprintln!(
                "engine: WARN ISF shader '{}' failed to draw: {error}",
                definition.name
            );
            self.failed_isf.insert(module_id.to_string());
            self.isf.remove(module_id);
            self.surfaces.remove(&texture_id);
            return Ok(());
        }

        // Filters that sample the group canvas usually return alpha 1. Mask
        // their output by the canvas alpha so transparent canvas areas stay
        // transparent instead of blacking out the groups below (Vignette over
        // Point10 layers was the reported case). A shader whose image inputs
        // are all external (an assigned photo/video) does not read the canvas,
        // so masking it would erase the assigned texture over an empty group;
        // generators have no image input and keep their own alpha.
        let final_texture = if image_views.is_empty() || !samples_group_canvas {
            target_texture.clone()
        } else {
            let masked = self
                .isf
                .get(module_id)
                .and_then(|instance| instance.masked.as_ref())
                .map(|texture| texture.texture.clone());

            match masked {
                Some(masked_texture) => {
                    self.mask_isf_filter(&target_texture, &group_texture, &masked_texture);
                    masked_texture
                }
                None => target_texture.clone(),
            }
        };

        // The module's selected blend is applied unchanged. A canvas-sampling
        // filter's output is already the sampled canvas plus its effect, so
        // `normal` (premultiplied source-over) is the faithful JS behaviour;
        // shaders that need to remove canvas pixels declare `copy` themselves
        // (Colour Key's default).
        self.surfaces.insert(texture_id.clone(), final_texture);
        self.composite(texture_id, target.clone(), alpha, blend)
    }

    /// The `(source, alpha, blend)` a Group contributes to `main` this frame.
    ///
    /// A blended pair stands in for the incoming Group with alpha 1.0 (the
    /// eased alphas are baked into the blend); unpaired fade Groups — and
    /// every non-fading Group — contribute their own canvas at their current
    /// alpha, which the performance runtime animates during the fade.
    /// Shared by [`Self::compose_main`] and the Composed Output inheritance
    /// replay so the two cannot drift.
    fn main_contribution(
        &mut self,
        group: &Group,
        _fade_row: Option<usize>,
        fades: &RowFadeState,
    ) -> Option<(TextureId, f64, RenderBlendMode)> {
        let blended_pair = fades
            .pair_for(&group.id)
            .filter(|pair| fades.blended.contains(pair));
        let (source, alpha) = match blended_pair {
            Some((row, pair)) => (row_fade_texture_id(row, pair), 1.0),
            None if group.alpha.is_nan() || group.alpha <= 0.0 => return None,
            None => (self.group_target(&group.id), group.alpha),
        };
        let blend = self.render_blend_mode(&group.composite_operation);
        Some((source, alpha, blend))
    }

    /// Main composite (`loop.js:555-663`).
    fn compose_main(
        &mut self,
        state: &EngineState,
        fades: &RowFadeState,
        hidden_groups: &HashSet<String>,
    ) -> Result<(), CompositorError> {
        let order = state.group_index_render_order();
        let mut graph = FrameGraph::new();

        for &index in &order {
            let Some(group) = state.groups.get(index) else {
                continue;
            };
            // Skip the Gallery group by name, not by position: a layout
            // without the Gallery panel renders every row (`loop.js:628-637`).
            if group.name == GALLERY_GROUP_NAME {
                continue;
            }
            // The outgoing Scene of a shader transition is frozen in the
            // captured frame; only the incoming Scene reaches main.
            if hidden_groups.contains(&group.id) {
                continue;
            }
            // A paired row-transition ghost only exists for the crossfade;
            // the blend carries its outgoing contribution to main
            // (`loop.js:498-537`). An unpaired ghost has no blend, so it
            // reaches main at its own fading alpha instead of vanishing.
            if group.transition_ghost == Some(true) && fades.is_paired(&group.id) {
                continue;
            }
            if group.enabled != GROUP_ENABLED || group.modules.is_empty() {
                continue;
            }

            // Once both halves rendered, the blended texture stands in for
            // the incoming Group: it already has the eased alphas baked in.
            let fade_row = fades.row_of.get(&group.id).copied();
            let Some((source, alpha, blend)) = self.main_contribution(group, fade_row, fades)
            else {
                continue;
            };

            graph.push(PassNode::Composite {
                source,
                target: main_id(),
                alpha,
                blend,
            });
        }

        self.executor.execute(&graph, &mut self.surfaces)?;
        Ok(())
    }

    /// Ensure the output-sized textures exist and are registered.
    fn ensure_output_textures(&mut self) {
        let (width, height) = self.size;
        if self.main.is_none() {
            let main = self.create_output_texture("modv-main", width, height);
            self.surfaces.insert(main_id(), main.texture.clone());
            self.main = Some(main);
        }
        if self.module_input.is_none() {
            let input = self.create_output_texture("modv-module-input", width, height);
            self.module_input = Some(input);
        }
        if self.module_output.is_none() {
            let output = self.create_output_texture("modv-module-output", width, height);
            self.surfaces
                .insert(module_output_id(), output.texture.clone());
            self.module_output = Some(output);
        }
    }

    /// A group's texture, allocated on demand and registered for the graph.
    ///
    /// A freshly allocated texture is cleared immediately. wgpu does not
    /// zero-initialise allocations, and an inheritance source can be resolved
    /// (and sampled) before its own group renders — clearing at allocation
    /// keeps that path defined and matches the JS canvas, which starts empty.
    fn group_target(&mut self, group_id: &str) -> TextureId {
        let id = group_texture_id(group_id);
        if self.group_targets.contains(group_id) {
            return id;
        }

        let (width, height) = self.size;
        let texture = self.create_output_texture(&format!("modv-group-{group_id}"), width, height);
        self.clear_texture(&texture.texture, "group-allocate");
        self.surfaces.insert(id.clone(), texture.texture);
        self.group_targets.insert(group_id.to_string());
        id
    }

    /// One fading pair's crossfade blend target, allocated on demand and
    /// registered for the graph (`loop.js:498-537`; one per ghost/incoming
    /// pair in the fading row).
    fn row_fade_target(&mut self, row: usize, pair: usize) -> TextureId {
        let id = row_fade_texture_id(row, pair);
        if self.row_fade_targets.contains_key(&(row, pair)) {
            return id;
        }
        let (width, height) = self.size;
        let texture =
            self.create_output_texture(&format!("modv-row-fade-{row}-{pair}"), width, height);
        self.surfaces.insert(id.clone(), texture.texture.clone());
        self.row_fade_targets.insert((row, pair), texture);
        id
    }

    fn create_output_texture(&self, label: &str, width: u32, height: u32) -> OutputTexture {
        create_output_texture(&self.device, label, width, height)
    }

    /// Drop group textures and module slots for objects that left the state.
    ///
    /// `retained` lists ids a private preview compositor still caches even
    /// though they are not in this frame's state (see [`RetainedInstances`]).
    fn prune(&mut self, state: &EngineState, retained: &RetainedInstances) {
        let live_groups: HashSet<&str> =
            state.groups.iter().map(|group| group.id.as_str()).collect();
        let stale_groups: Vec<String> = self
            .group_targets
            .iter()
            .filter(|id| {
                !live_groups.contains(id.as_str()) && !retained.groups.contains(id.as_str())
            })
            .cloned()
            .collect();
        self.dispose_group_targets(stale_groups);

        // Row monitors follow their Groups: a Scene apply rebuilds Groups
        // with fresh ids, so the outgoing rows' snapshots must not survive
        // the swap — the next frame's prune drops them with the Group
        // textures. `retained` keeps a private preview compositor's cached
        // ids alive exactly as for group targets.
        let retained_groups = &retained.groups;
        self.row_monitors.retain(|group_id, _| {
            live_groups.contains(group_id.as_str())
                || retained_groups.iter().any(|retained| retained == group_id)
        });

        let live_modules: HashSet<&str> = state.modules.keys().map(String::as_str).collect();
        let stale_modules: Vec<String> = self
            .slots
            .keys()
            .chain(self.two_d.keys())
            .chain(self.point10.keys())
            .chain(self.isf.keys())
            .chain(self.milkdrop.keys())
            .filter(|id| {
                !live_modules.contains(id.as_str()) && !retained.modules.contains(id.as_str())
            })
            .cloned()
            .collect();
        self.dispose_module_instances(stale_modules);

        self.failed_modules.retain(|id| {
            live_modules.contains(id.as_str()) || retained.modules.contains(id.as_str())
        });
        self.failed_two_d.retain(|id| {
            live_modules.contains(id.as_str()) || retained.modules.contains(id.as_str())
        });
        self.failed_point10.retain(|id| {
            live_modules.contains(id.as_str()) || retained.modules.contains(id.as_str())
        });
        self.failed_isf.retain(|id| {
            live_modules.contains(id.as_str()) || retained.modules.contains(id.as_str())
        });
        self.failed_milkdrop.retain(|id| {
            live_modules.contains(id.as_str()) || retained.modules.contains(id.as_str())
        });
    }

    /// Release exactly the group targets/textures named in `ids`.
    fn dispose_group_targets(&mut self, ids: Vec<String>) {
        for id in ids {
            self.group_targets.remove(&id);
            self.surfaces.remove(&group_texture_id(&id));
        }
    }

    /// Release exactly the module instances named in `ids`, whichever renderer
    /// kind owns them (shader slot, 2D, Point10, ISF).
    fn dispose_module_instances(&mut self, ids: Vec<String>) {
        for id in ids {
            if let Some(slot) = self.slots.remove(&id) {
                self.shader.remove_slot(slot);
            }
            if let Some(mut instance) = self.two_d.remove(&id) {
                instance.module.dispose();
            }
            self.surfaces.remove(&two_d_texture_id(&id));
            if let Some(mut instance) = self.point10.remove(&id) {
                instance.scene.dispose();
            }
            self.surfaces.remove(&point10_texture_id(&id));
            self.isf.remove(&id);
            self.surfaces.remove(&isf_texture_id(&id));
            self.milkdrop.remove(&id);
            self.surfaces.remove(&milkdrop_texture_id(&id));
        }
    }

    /// Dispose the GPU instances owned by exactly `ids` (Scene preview LRU
    /// eviction).
    ///
    /// Eviction used to reset the whole private compositor, which invalidated
    /// the instances of every still-cached cell (R-10b). The preview keys
    /// every materialisation with fresh ids, so the evicted cell's ids name
    /// exactly its own instances.
    #[cfg_attr(feature = "web", allow(dead_code))]
    pub(crate) fn dispose_instances(&mut self, ids: &RetainedInstances) {
        self.dispose_group_targets(ids.groups.iter().cloned().collect());
        self.dispose_module_instances(ids.modules.iter().cloned().collect());
    }

    /// Number of live module instances (any renderer kind) — cache diagnostics.
    #[cfg_attr(not(test), allow(dead_code))]
    pub(crate) fn live_module_instances(&self) -> usize {
        self.slots.len()
            + self.two_d.len()
            + self.point10.len()
            + self.isf.len()
            + self.milkdrop.len()
    }

    /// Set up (once) and return the shader pipeline slot for a module id.
    fn slot_for(&mut self, module_name: &str, module_id: &str) -> Option<usize> {
        if let Some(slot) = self.slots.get(module_id) {
            return Some(*slot);
        }
        if self.failed_modules.contains(module_id) {
            return None;
        }

        let Some(definition) = self.registry.shader_module(module_name) else {
            self.warn_once(
                format!("unregistered:{module_name}"),
                &format!(
                    "engine: WARN shader module '{module_name}' is not in the registry; skipping"
                ),
            );
            self.failed_modules.insert(module_id.to_string());
            return None;
        };

        match self
            .shader
            .setup_module(definition, wgpu::TextureFormat::Rgba8Unorm, false)
        {
            Ok(slot) => {
                self.slots.insert(module_id.to_string(), slot);
                Some(slot)
            }
            Err(error) => {
                eprintln!("engine: WARN could not set up shader module '{module_name}': {error}");
                self.failed_modules.insert(module_id.to_string());
                None
            }
        }
    }

    /// Copy an ISF filter's output into `masked` with the group canvas alpha.
    fn mask_isf_filter(
        &self,
        module: &wgpu::Texture,
        canvas: &wgpu::Texture,
        masked: &wgpu::Texture,
    ) {
        let module_view = module.create_view(&wgpu::TextureViewDescriptor::default());
        let canvas_view = canvas.create_view(&wgpu::TextureViewDescriptor::default());
        let masked_view = masked.create_view(&wgpu::TextureViewDescriptor::default());
        let bind_group = self.device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("modv-isf-mask-bind-group"),
            layout: &self.isf_mask_layout,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: wgpu::BindingResource::TextureView(&module_view),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: wgpu::BindingResource::TextureView(&canvas_view),
                },
                wgpu::BindGroupEntry {
                    binding: 2,
                    resource: wgpu::BindingResource::Sampler(&self.group_sampler),
                },
            ],
        });
        let mut encoder = self
            .device
            .create_command_encoder(&wgpu::CommandEncoderDescriptor {
                label: Some("modv-isf-mask"),
            });
        {
            let color_attachments = [Some(wgpu::RenderPassColorAttachment {
                view: &masked_view,
                depth_slice: None,
                resolve_target: None,
                ops: wgpu::Operations {
                    load: wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT),
                    store: wgpu::StoreOp::Store,
                },
            })];
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("modv-isf-mask-pass"),
                color_attachments: &color_attachments,
                depth_stencil_attachment: None,
                timestamp_writes: None,
                occlusion_query_set: None,
                multiview_mask: None,
            });
            pass.set_pipeline(&self.isf_mask_pipeline);
            pass.set_bind_group(0, &bind_group, &[]);
            pass.draw(0..3, 0..1);
        }
        self.queue.submit([encoder.finish()]);
    }

    fn copy_texture(&self, from: &wgpu::Texture, to: &wgpu::Texture) {
        if from.width() != to.width() || from.height() != to.height() {
            return;
        }
        let mut encoder = self
            .device
            .create_command_encoder(&wgpu::CommandEncoderDescriptor {
                label: Some("modv-module-input-copy"),
            });
        encoder.copy_texture_to_texture(
            from.as_image_copy(),
            to.as_image_copy(),
            wgpu::Extent3d {
                width: from.width(),
                height: from.height(),
                depth_or_array_layers: 1,
            },
        );
        self.queue.submit(Some(encoder.finish()));
    }

    /// Clear `texture` to transparent black — the canvas `clearRect` state
    /// (`loop.js:319-321`).
    fn clear_texture(&self, texture: &wgpu::Texture, label: &str) {
        clear_texture(&self.device, &self.queue, texture, label);
    }

    /// Run one `Composite` node through the frame graph executor, so canvas
    /// blend semantics live in exactly one place (`modv_render::frame_graph`).
    fn composite(
        &mut self,
        source: TextureId,
        target: TextureId,
        alpha: f64,
        blend: RenderBlendMode,
    ) -> Result<(), CompositorError> {
        let mut graph = FrameGraph::new();
        graph.push(PassNode::Composite {
            source,
            target,
            alpha,
            blend,
        });
        self.executor.execute(&graph, &mut self.surfaces)?;
        Ok(())
    }

    /// Run one `RowFade` node through the frame graph executor
    /// (`renderRowFade`, `worker/row-transition.js:71-115`). The blended
    /// result lands in `target`, which the caller assigns to both Group ids.
    fn row_fade(
        &mut self,
        from: &TextureId,
        to: &TextureId,
        target: &TextureId,
        progress: f64,
        from_alpha: f64,
        to_alpha: f64,
    ) -> Result<(), CompositorError> {
        let mut graph = FrameGraph::new();
        graph.push(PassNode::RowFade {
            from: from.clone(),
            to: to.clone(),
            target: target.clone(),
            progress,
            from_alpha,
            to_alpha,
        });
        self.executor.execute(&graph, &mut self.surfaces)?;
        Ok(())
    }

    /// Capture the current main texture as the outgoing frame of a whole-scene
    /// shader transition (`SceneTransitionInfo`).
    ///
    /// Called by the window loop once, right after `scenes/applyScene` started
    /// a shader transition and before the first frame of the incoming Scene is
    /// rendered: at that point main still holds the last presented frame of the
    /// outgoing Scene. Returns `false` when there is nothing to capture (no
    /// main texture yet, zero-sized output), which makes the caller fall back
    /// to Fade for that change.
    pub fn capture_transition_source(&mut self) -> bool {
        let (width, height) = self.size;
        if width == 0 || height == 0 {
            return false;
        }
        let Some(main) = self.main.as_ref() else {
            return false;
        };
        if main.texture.width() != width || main.texture.height() != height {
            return false;
        }
        let main_texture = main.texture.clone();

        let needs_target = self.transition_from.as_ref().is_none_or(|target| {
            target.texture.width() != width || target.texture.height() != height
        });
        if needs_target {
            self.transition_from =
                Some(self.create_output_texture("modv-transition-from", width, height));
        }
        let Some(from) = self.transition_from.as_ref() else {
            return false;
        };
        self.copy_texture(&main_texture, &from.texture);
        true
    }

    /// Whether a captured outgoing frame is available for this output size.
    pub fn has_transition_capture(&self) -> bool {
        let (width, height) = self.size;
        width > 0
            && height > 0
            && self.transition_from.as_ref().is_some_and(|target| {
                target.texture.width() == width && target.texture.height() == height
            })
    }

    /// Drop the captured outgoing frame (transition ended, resize, fallback).
    ///
    /// Also releases the pass's scratch target: a transition is the only owner
    /// of that output-sized texture, so an idle engine does not keep it alive.
    /// Pipelines stay cached for the next transition ([`Compositor::reset`]
    /// drops them).
    pub fn clear_transition_capture(&mut self) {
        self.transition_from = None;
        if let Some(pass) = &mut self.scene_transition {
            pass.drop_scratch();
        }
    }

    /// Run the active whole-scene shader transition over `main`.
    ///
    /// Pre-build the shader-transition pipeline before the first transition
    /// frame. A false result means the effect cannot run and the store should
    /// fall back to Fade for this same frame. ISF transitions compile their
    /// document here too, so a broken custom shader falls back on the same
    /// frame rather than after one unblended frame.
    pub fn prepare_scene_transition(
        &mut self,
        effect: &crate::scene_transition::TransitionEffect,
    ) -> bool {
        let (width, height) = self.size;
        let pass = self.scene_transition.get_or_insert_with(|| {
            crate::scene_transition::SceneTransitionPass::new(&self.device, &self.queue)
        });
        pass.resize(width, height);
        pass.prepare(effect)
    }

    /// `from` is the captured outgoing frame, `to` is this frame's main
    /// composite. The pass renders into its own scratch target; the result is
    /// copied back into main so every downstream reader (present, preview,
    /// read-back) sees the transition. `time` feeds the ISF frame uniforms for
    /// an ISF transition. Returns `false` when either half is missing or the
    /// shader cannot run, in which case the caller falls back to Fade.
    fn apply_scene_transition(
        &mut self,
        transition: &SceneTransitionInfo,
        time: f32,
    ) -> Result<bool, CompositorError> {
        let (width, height) = self.size;
        let (Some(from), Some(main)) = (self.transition_from.as_ref(), self.main.as_ref()) else {
            return Ok(false);
        };
        if from.texture.width() != width
            || from.texture.height() != height
            || main.texture.width() != width
            || main.texture.height() != height
        {
            return Ok(false);
        }
        let from_view = from.view.clone();
        let main_view = main.view.clone();
        let main_texture = main.texture.clone();

        let mut encoder = self
            .device
            .create_command_encoder(&wgpu::CommandEncoderDescriptor {
                label: Some("modv-scene-transition-frame"),
            });
        let mut applied = false;
        {
            let pass = self
                .scene_transition
                .get_or_insert_with(|| SceneTransitionPass::new(&self.device, &self.queue));
            pass.resize(width, height);
            if let Some(destination) = pass.target_view() {
                applied = pass.encode(
                    &mut encoder,
                    &transition.effect,
                    &from_view,
                    &main_view,
                    transition.progress,
                    time,
                    &destination,
                );
            }
        }
        if !applied {
            return Ok(false);
        }
        let target = self
            .scene_transition
            .as_ref()
            .and_then(SceneTransitionPass::target_texture);
        self.queue.submit(Some(encoder.finish()));
        if let Some(target) = target {
            self.copy_texture(&target, &main_texture);
        }
        Ok(true)
    }

    /// Parse a preset blend token into the renderer's enum.
    ///
    /// Parsing goes through [`modv_engine::blend::BlendMode::from_str`] (the
    /// JS token list) so an unknown token is detected as such and warned about
    /// once; the variants then map 1:1 onto `modv_render::blend::BlendMode`.
    fn render_blend_mode(&mut self, token: &str) -> RenderBlendMode {
        match parse_blend_mode(token) {
            Ok(mode) => mode,
            Err(unknown) => {
                self.warn_once(
                    format!("blend:{unknown}"),
                    &format!("engine: WARN unknown composite operation '{unknown}'; using normal"),
                );
                RenderBlendMode::Normal
            }
        }
    }

    fn warn_once(&mut self, key: String, message: &str) {
        if self.warned.insert(key) {
            eprintln!("{message}");
        }
    }

    /// Present the main texture to the swapchain's `target` view.
    ///
    /// The pass clears the target to opaque black first, so an empty state
    /// still presents a defined colour and transparent main pixels never show
    /// the desktop behind the window, then draws a fullscreen triangle
    /// sampling main with premultiplied source-over ("normal") blending. No
    /// colour-space conversion happens here; see the module docs on the sRGB
    /// present boundary.
    pub fn present(
        &mut self,
        encoder: &mut wgpu::CommandEncoder,
        target: &wgpu::TextureView,
        format: wgpu::TextureFormat,
    ) {
        let Some(main) = &self.main else {
            return;
        };

        if self
            .present_pipeline
            .as_ref()
            .map(|(pipeline_format, _)| *pipeline_format != format)
            .unwrap_or(true)
        {
            let pipeline = self.create_present_pipeline(format);
            self.present_pipeline = Some((format, pipeline));
        }
        let Some((_, pipeline)) = &self.present_pipeline else {
            return;
        };

        let bind_group = match &self.present_bind_group {
            Some(bind_group) => bind_group,
            None => {
                let bind_group = self.device.create_bind_group(&wgpu::BindGroupDescriptor {
                    label: Some("modv-present-bind-group"),
                    layout: &self.present_layout,
                    entries: &[
                        wgpu::BindGroupEntry {
                            binding: 0,
                            resource: wgpu::BindingResource::TextureView(&main.view),
                        },
                        wgpu::BindGroupEntry {
                            binding: 1,
                            resource: wgpu::BindingResource::Sampler(&self.present_sampler),
                        },
                    ],
                });
                self.present_bind_group = Some(bind_group);
                self.present_bind_group
                    .as_ref()
                    .expect("present bind group was just created")
            }
        };

        let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("modv-present"),
            color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                view: target,
                depth_slice: None,
                resolve_target: None,
                ops: wgpu::Operations {
                    // Opaque black: the engine output is a desktop visualiser,
                    // not a transparent overlay. Main is premultiplied and
                    // transparent where nothing drew, so the clear is the
                    // backdrop those pixels flatten onto.
                    load: wgpu::LoadOp::Clear(wgpu::Color::BLACK),
                    store: wgpu::StoreOp::Store,
                },
            })],
            depth_stencil_attachment: None,
            timestamp_writes: None,
            occlusion_query_set: None,
            multiview_mask: None,
        });
        pass.set_pipeline(pipeline);
        pass.set_bind_group(0, bind_group, &[]);
        pass.draw(0..3, 0..1);
    }

    fn create_present_pipeline(&self, format: wgpu::TextureFormat) -> wgpu::RenderPipeline {
        let shader = self
            .device
            .create_shader_module(wgpu::ShaderModuleDescriptor {
                label: Some("modv-present-shader"),
                source: wgpu::ShaderSource::Wgsl(PRESENT_WGSL.into()),
            });
        let layout = self
            .device
            .create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
                label: Some("modv-present-pipeline-layout"),
                bind_group_layouts: &[Some(&self.present_layout)],
                immediate_size: 0,
            });
        // An sRGB target encodes whatever the fragment writes, so the
        // display-referred main value has to be decoded first or the output
        // window becomes brighter than the LIVE OUTPUT panel.
        let fragment_entry = if format.is_srgb() {
            "fs_main_srgb"
        } else {
            "fs_main"
        };
        self.device
            .create_render_pipeline(&wgpu::RenderPipelineDescriptor {
                label: Some("modv-present-pipeline"),
                layout: Some(&layout),
                vertex: wgpu::VertexState {
                    module: &shader,
                    entry_point: Some("vs_main"),
                    compilation_options: wgpu::PipelineCompilationOptions::default(),
                    buffers: &[],
                },
                primitive: wgpu::PrimitiveState {
                    topology: wgpu::PrimitiveTopology::TriangleList,
                    strip_index_format: None,
                    front_face: wgpu::FrontFace::Ccw,
                    cull_mode: None,
                    unclipped_depth: false,
                    polygon_mode: wgpu::PolygonMode::Fill,
                    conservative: false,
                },
                depth_stencil: None,
                multisample: wgpu::MultisampleState::default(),
                fragment: Some(wgpu::FragmentState {
                    module: &shader,
                    entry_point: Some(fragment_entry),
                    compilation_options: wgpu::PipelineCompilationOptions::default(),
                    targets: &[Some(wgpu::ColorTargetState {
                        format,
                        // Premultiplied canvas values composited over the
                        // cleared surface — the canvas "normal" mode.
                        blend: Some(wgpu::BlendState::PREMULTIPLIED_ALPHA_BLENDING),
                        write_mask: wgpu::ColorWrites::ALL,
                    })],
                }),
                multiview_mask: None,
                cache: None,
            })
    }

    /// A clone of the composited main texture view.
    ///
    /// The VmodV UI registers this view with `egui-wgpu` as a native texture,
    /// so the preview path has no readback and no shared-memory ring. The view
    /// is recreated on resize/reset; callers re-register when
    /// [`Self::main_texture_size`] changes.
    pub fn main_texture_view(&self) -> Option<wgpu::TextureView> {
        self.main.as_ref().map(|main| main.view.clone())
    }

    /// Resolve a live-viewer source id to a texture view and its size.
    ///
    /// `main` is the composited output; any other id is a live texture id
    /// (`group:<id>`, `isf:<id>`, `two-d:<id>`, `point10:<id>`, a media
    /// source id such as `camera:<id>`/`screen:<node>`, or `ndi:<id>`),
    /// resolved through the same surface/media lookups texture props use.
    /// Returns the *resolved* id alongside: an unknown or not-yet-rendered
    /// source falls back to `main`, so callers can tell what they actually
    /// registered (and re-check next frame for the picked texture to
    /// appear). `None` only when no main texture exists yet.
    pub fn texture_view_for_source(
        &self,
        source_id: &str,
    ) -> Option<(String, wgpu::TextureView, (u32, u32))> {
        if source_id != MAIN_TEXTURE_ID {
            if let Some((view, size)) = self.surface_input(source_id) {
                return Some((source_id.to_string(), view, size));
            }
            if let Some((view, size)) = self.media_texture_input(source_id) {
                return Some((source_id.to_string(), view, size));
            }
        }
        let size = self.main_texture_size();
        if size == (0, 0) {
            return None;
        }
        self.main_texture_view()
            .map(|view| (MAIN_TEXTURE_ID.to_string(), view, size))
    }

    /// The composited main texture's size, or `(0, 0)` before the first frame.
    pub fn main_texture_size(&self) -> (u32, u32) {
        match &self.main {
            Some(main) => (main.texture.width(), main.texture.height()),
            None => (0, 0),
        }
    }

    /// Copy `group_id`'s current rendered texture into the Group's row-monitor
    /// snapshot (the VmodV Scenes grid's per-row thumbnail source).
    ///
    /// This is a plain GPU-GPU copy at output size — no read-back, no extra
    /// pass in the production frame graph and no isolated state: the Group's
    /// texture is the very one the frame graph already rendered this frame.
    /// The UI samples the snapshot with linear filtering, so no downscale pass
    /// is needed either. Returns `false` when the Group has no rendered
    /// texture (never drawn, or culled before its first draw).
    pub fn refresh_row_monitor(&mut self, group_id: &str) -> bool {
        let Some(group_texture) = self.surfaces.get(&group_texture_id(group_id)).cloned() else {
            return false;
        };
        let (width, height) = self.size;
        if width == 0 || height == 0 {
            return false;
        }
        let stale = self.row_monitors.get(group_id).is_none_or(|monitor| {
            monitor.texture.width() != width || monitor.texture.height() != height
        });
        if stale {
            self.row_monitors.insert(
                group_id.to_string(),
                self.create_output_texture(&format!("modv-row-monitor-{group_id}"), width, height),
            );
        }
        let monitor = &self.row_monitors[group_id];
        self.copy_texture(&group_texture, &monitor.texture);
        true
    }

    /// The row-monitor snapshot view for a Group refreshed through
    /// [`Self::refresh_row_monitor`].
    ///
    /// Like the main preview view, this is registered with `egui-wgpu` as a
    /// native texture; the content is premultiplied (the frame graph's blend
    /// output), which is exactly what egui-wgpu's premultiplied blending
    /// consumes — no per-pixel conversion happens on this path.
    pub fn row_monitor_view(&self, group_id: &str) -> Option<wgpu::TextureView> {
        self.row_monitors
            .get(group_id)
            .map(|monitor| monitor.view.clone())
    }

    /// Read the main texture back as tightly packed RGBA8
    /// (`width * height * 4` bytes).
    ///
    /// This is a synchronised read-back and only runs at the preview cadence
    /// (≤ 30 fps). The no-readback hot path promised by WS-2 applies to
    /// presentation; shared-memory / DMA-BUF preview transport lands later.
    pub fn read_main_rgba8(&mut self) -> Result<Vec<u8>, CompositorError> {
        match self.begin_read_main_rgba8()? {
            Some(pending) => pending.wait().map_err(CompositorError::ReadBack),
            None => Ok(Vec::new()),
        }
    }

    /// Start a main-texture read-back without waiting for the map.
    pub(crate) fn begin_read_main_rgba8(
        &mut self,
    ) -> Result<Option<PendingReadback>, CompositorError> {
        let (width, height) = self.size;
        let Some(main) = &self.main else {
            return Ok(None);
        };
        Ok(Some(begin_read_back_texture(
            &self.device,
            &self.queue,
            &main.texture,
            width,
            height,
        )))
    }

    /// Copy the main texture into the preview ring, nearest-neighbour
    /// downsampled to the ring's 640 × 360 RGBA8 frame.
    ///
    /// The panel is the only in-app picture in engine mode, so a 320 × 180
    /// frame read as visibly soft even when upscaled; 640 × 360 costs four
    /// times the CPU downsample but is dwarfed by the full-resolution
    /// read-back that precedes it.
    ///
    /// Returns the written [`PreviewFrame`] so the supervisor can publish the
    /// `preview/frame` event, or `None` when there is nothing to publish (no
    /// groups have ever rendered yet).
    #[cfg(not(feature = "web"))]
    pub fn read_preview(
        &mut self,
        ring: &mut PreviewRing,
    ) -> Result<Option<PreviewFrame>, CompositorError> {
        let Some(preview) = self.read_frame_at(PREVIEW_WIDTH, PREVIEW_HEIGHT)? else {
            return Ok(None);
        };
        ring.write_frame(&preview)
            .map(Some)
            .map_err(|error| CompositorError::Preview(error.to_string()))
    }

    /// Read the main texture back and box-downsample it to `width` × `height`.
    ///
    /// This is the shared body of [`Self::read_preview`] (the VMP1 preview at
    /// 640 × 360) and the plugin capture path, which reads only the size a
    /// running plugin declared so a plugin never receives a full-resolution
    /// frame. The read-back itself is synchronised and must be throttled by the
    /// caller; `read_preview` pays it once per published preview, the plugin
    /// runtime at most 20 Hz and only when a plugin asks.
    ///
    /// The result is tightly packed RGBA8 with alpha flattened to opaque
    /// (matching the presented window); `None` when nothing has rendered yet.
    pub fn read_frame_at(
        &mut self,
        width: u32,
        height: u32,
    ) -> Result<Option<Vec<u8>>, CompositorError> {
        let (source_width, source_height) = self.size;
        if width == 0
            || height == 0
            || source_width == 0
            || source_height == 0
            || self.main.is_none()
        {
            return Ok(None);
        }

        let pixels = self.read_main_rgba8()?;
        if pixels.len() != (source_width as usize * source_height as usize * 4) {
            return Ok(None);
        }

        let mut frame = vec![0u8; (width as usize) * (height as usize) * 4];
        for y in 0..height {
            let source_y = (u64::from(y) * u64::from(source_height) / u64::from(height)) as usize;
            for x in 0..width {
                let source_x = (u64::from(x) * u64::from(source_width) / u64::from(width)) as usize;
                let source = ((source_y * source_width as usize) + source_x) * 4;
                let target = ((y as usize * width as usize) + x as usize) * 4;
                frame[target..target + 4].copy_from_slice(&pixels[source..source + 4]);
            }
        }

        // Flatten onto opaque black. Main is premultiplied, so compositing it
        // over black leaves RGB unchanged; only the alpha channel becomes
        // opaque. Without this the panel painted the raw alpha-0 pixels and
        // whatever sat behind its canvas (the app background) showed through
        // a transparent foreground instead of the engine's black output, and
        // the premultiplied values read back as straight `ImageData`.
        for alpha in frame.iter_mut().skip(3).step_by(4) {
            *alpha = 255;
        }
        Ok(Some(frame))
    }

    /// Render one Gallery thumbnail from an **isolated** module instance.
    ///
    /// This is the engine side of the renderer's
    /// `window.engine.requestModulePreview({ moduleName, width, height })`
    /// (WS-14): the live groups and modules are never touched, so hovering a
    /// tile cannot disturb the running composition. The request's size is
    /// clamped to `1..=512` on each edge, a frame is rendered exactly like the
    /// live loop renders that module kind (see [`crate::module_preview`]), and
    /// the result is returned as **tightly packed** `width × height` RGBA8.
    ///
    /// The frame clock and audio come from the last [`Self::render_frame`] call
    /// (the store's `AudioFrame`), so a tile animates and reacts like the live
    /// composition. Rendering before any frame presents uses a silent frame.
    pub fn render_module_preview(
        &mut self,
        registry: &ModuleRegistry,
        module_name: &str,
        width: u32,
        height: u32,
        with_output: bool,
    ) -> Result<Vec<u8>, PreviewError> {
        let frame = self.preview_frame.clone();
        let device = self.device.clone();
        let queue = self.queue.clone();
        // Hover previews (`withOutput`) composite the module over the frame
        // that is currently presented, like adding it to the live mix. With no
        // main texture yet (startup, reset) the preview falls back to the
        // isolated thumbnail.
        let base = with_output
            .then(|| self.main.as_ref().map(|main| main.view.clone()))
            .flatten();
        let previews = self
            .previews
            .get_or_insert_with(|| ModulePreviews::new(&device, &queue));
        previews.render(registry, module_name, width, height, &frame, base.as_ref())
    }

    /// [`Self::render_module_preview`] without waiting for the read-back map.
    pub fn render_module_preview_pending(
        &mut self,
        registry: &ModuleRegistry,
        module_name: &str,
        width: u32,
        height: u32,
        with_output: bool,
    ) -> Result<crate::module_preview::PendingPreview, PreviewError> {
        let frame = self.preview_frame.clone();
        let device = self.device.clone();
        let queue = self.queue.clone();
        let base = with_output
            .then(|| self.main.as_ref().map(|main| main.view.clone()))
            .flatten();
        let previews = self
            .previews
            .get_or_insert_with(|| ModulePreviews::new(&device, &queue));
        previews.render_pending(registry, module_name, width, height, &frame, base.as_ref())
    }

    /// Render one Scene hover preview from an **isolated** copy of the Scene
    /// cell.
    ///
    /// This is the engine side of the renderer's
    /// `window.engine.requestScenePreview({ sceneId, rowIndex, width, height })`
    /// (WS-8 / WS-14): `scene` is the Scene document the caller resolved from
    /// the store and `revision` the store's Scene-list revision (bumped by any
    /// Scene mutation). The live Groups and Modules are never touched.
    ///
    /// The cell's single Group renders through a private [`Compositor`] at the
    /// requested size (clamped to 480 per edge), so every module kind and the
    /// per-module alpha/blend follow the live loop exactly. The frame is
    /// transparent outside the cell's Modules and is returned as **tightly
    /// packed** `width × height` RGBA8.
    ///
    /// See [`crate::scene_preview`] for the isolation, cache and cost notes.
    #[cfg(not(feature = "web"))]
    #[allow(clippy::too_many_arguments)]
    pub fn render_scene_preview(
        &mut self,
        scene: &Value,
        scene_id: &str,
        row_index: usize,
        width: u32,
        height: u32,
        revision: u64,
    ) -> Result<Vec<u8>, PreviewError> {
        let frame = self.preview_frame.clone();
        let device = self.device.clone();
        let queue = self.queue.clone();
        let registry = Arc::clone(&self.registry);
        let previews = self
            .scene_previews
            .get_or_insert_with(|| ScenePreviews::new(&device, &queue, registry));
        previews.render(scene, scene_id, row_index, width, height, revision, &frame)
    }

    /// [`Self::render_scene_preview`] without waiting for the read-back map.
    #[cfg(not(feature = "web"))]
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn render_scene_preview_pending(
        &mut self,
        scene: &Value,
        scene_id: &str,
        row_index: usize,
        width: u32,
        height: u32,
        revision: u64,
    ) -> Result<crate::module_preview::PendingPreview, PreviewError> {
        let frame = self.preview_frame.clone();
        let device = self.device.clone();
        let queue = self.queue.clone();
        let registry = Arc::clone(&self.registry);
        let previews = self
            .scene_previews
            .get_or_insert_with(|| ScenePreviews::new(&device, &queue, registry));
        previews.render_pending(scene, scene_id, row_index, width, height, revision, &frame)
    }

    /// The Scene hover-preview cache (tests/diagnostics).
    #[cfg(not(feature = "web"))]
    #[cfg_attr(not(test), allow(dead_code))]
    pub(crate) fn scene_previews(&mut self) -> &mut ScenePreviews {
        let device = self.device.clone();
        let queue = self.queue.clone();
        let registry = Arc::clone(&self.registry);
        self.scene_previews
            .get_or_insert_with(|| ScenePreviews::new(&device, &queue, registry))
    }
}

/// WGSL for the present blit: one fullscreen triangle sampling main.
///
/// `textureDimensions` supplies the uv scale so no uniform buffer is needed and
/// the sampler is clamp/linear. Main holds display-referred (canvas-compatible)
/// values, so writing them raw into an sRGB surface would apply a second sRGB
/// encode and brighten the output window relative to the LIVE OUTPUT panel.
/// [`create_present_pipeline`] therefore selects `fs_main_srgb` for sRGB
/// targets (it decodes to linear so the hardware's encode restores the stored
/// value) and `fs_main` for non-sRGB targets (raw pass-through).
const PRESENT_WGSL: &str = r#"// modV present blit — main texture to the swapchain.
// The uv is derived from the fullscreen triangle's NDC, not from the
// texture's own size: the main texture may render at a fraction of the
// target (the internal rendering resolution preference), and a
// position/target division is exactly the stretch that preference wants.
// x is y-down-agnostic; y needs the negation because clip space is y-up
// while texture rows are stored top-down.
struct VertexOutput {
  @builtin(position) position: vec4<f32>,
  @location(0) uv: vec2<f32>,
};
// Bindings are part of the present pipeline layout and must stay.
@group(0) @binding(0) var main_texture: texture_2d<f32>;
@group(0) @binding(1) var main_sampler: sampler;
@vertex fn vs_main(@builtin(vertex_index) vertex_index: u32) -> VertexOutput {
  let positions = array<vec2<f32>, 3>(
    vec2<f32>(-1.0, -1.0),
    vec2<f32>(3.0, -1.0),
    vec2<f32>(-1.0, 3.0),
  );
  var out: VertexOutput;
  out.position = vec4<f32>(positions[vertex_index], 0.0, 1.0);
  out.uv = vec2<f32>(positions[vertex_index].x * 0.5 + 0.5, 0.5 - positions[vertex_index].y * 0.5);
  return out;
}
// 0-1 linear from 0-1 sRGB gamma.
fn srgb_to_linear(c: vec3<f32>) -> vec3<f32> {
  let cutoff = c < vec3<f32>(0.04045);
  let lower = c / vec3<f32>(12.92);
  let higher = pow((c + vec3<f32>(0.055)) / vec3<f32>(1.055), vec3<f32>(2.4));
  return select(higher, lower, cutoff);
}
// Non-sRGB target: the swapchain performs no conversion, so the stored
// display-referred value is already the byte the display should show.
@fragment fn fs_main(input: VertexOutput) -> @location(0) vec4<f32> {
  return textureSample(main_texture, main_sampler, input.uv);
}
// sRGB target: decode the display-referred sample so the hardware's sRGB
// encode reproduces the stored value instead of gamma-lifting it again.
@fragment fn fs_main_srgb(input: VertexOutput) -> @location(0) vec4<f32> {
  let sampled = textureSample(main_texture, main_sampler, input.uv);
  return vec4<f32>(srgb_to_linear(sampled.rgb), sampled.a);
}
"#;
/// Mask an ISF filter's output by the group canvas alpha.
///
/// ISF filters sample the group canvas as `inputImage` but commonly write
/// `vec4(colour, 1.0)`. The engine keeps a transparent group canvas between
/// rows, so an opaque filter output would black out every group before it
/// (Vignette over point10 layers was the reported case). The mask keeps the
/// filter's colour and uses the *canvas* alpha, so transparent input stays
/// transparent while the effect still applies where there is content.
const ISF_MASK_WGSL: &str = r#"// modV ISF filter alpha mask.
@group(0) @binding(0) var module_texture: texture_2d<f32>;
@group(0) @binding(1) var canvas_texture: texture_2d<f32>;
@group(0) @binding(2) var mask_sampler: sampler;

@vertex fn vs_main(@builtin(vertex_index) vertex_index: u32) -> @builtin(position) vec4<f32> {
  var positions = array<vec2<f32>, 3>(
    vec2<f32>(-1.0, -1.0),
    vec2<f32>(3.0, -1.0),
    vec2<f32>(-1.0, 3.0),
  );
  return vec4<f32>(positions[vertex_index], 0.0, 1.0);
}

@fragment fn fs_main(@builtin(position) position: vec4<f32>) -> @location(0) vec4<f32> {
  let size = vec2<f32>(textureDimensions(module_texture));
  let uv = position.xy / size;
  let filtered = textureSample(module_texture, mask_sampler, uv);
  let canvas = textureSample(canvas_texture, mask_sampler, uv);
  return vec4<f32>(filtered.rgb, filtered.a * canvas.a);
}
"#;

/// Build the filter-mask pipeline (fixed `Rgba8Unorm` group format).
fn create_isf_mask_pipeline(
    device: &wgpu::Device,
) -> (wgpu::BindGroupLayout, wgpu::RenderPipeline) {
    let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
        label: Some("modv-isf-mask-shader"),
        source: wgpu::ShaderSource::Wgsl(ISF_MASK_WGSL.into()),
    });
    let texture = |binding: u32| wgpu::BindGroupLayoutEntry {
        binding,
        visibility: wgpu::ShaderStages::FRAGMENT,
        ty: wgpu::BindingType::Texture {
            sample_type: wgpu::TextureSampleType::Float { filterable: true },
            view_dimension: wgpu::TextureViewDimension::D2,
            multisampled: false,
        },
        count: None,
    };
    let layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
        label: Some("modv-isf-mask-layout"),
        entries: &[
            texture(0),
            texture(1),
            wgpu::BindGroupLayoutEntry {
                binding: 2,
                visibility: wgpu::ShaderStages::FRAGMENT,
                ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
                count: None,
            },
        ],
    });
    let pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
        label: Some("modv-isf-mask-pipeline-layout"),
        bind_group_layouts: &[Some(&layout)],
        immediate_size: 0,
    });
    let pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
        label: Some("modv-isf-mask-pipeline"),
        layout: Some(&pipeline_layout),
        vertex: wgpu::VertexState {
            module: &shader,
            entry_point: Some("vs_main"),
            compilation_options: wgpu::PipelineCompilationOptions::default(),
            buffers: &[],
        },
        primitive: wgpu::PrimitiveState::default(),
        depth_stencil: None,
        multisample: wgpu::MultisampleState::default(),
        fragment: Some(wgpu::FragmentState {
            module: &shader,
            entry_point: Some("fs_main"),
            compilation_options: wgpu::PipelineCompilationOptions::default(),
            targets: &[Some(wgpu::ColorTargetState {
                format: wgpu::TextureFormat::Rgba8Unorm,
                blend: None,
                write_mask: wgpu::ColorWrites::ALL,
            })],
        }),
        multiview_mask: None,
        cache: None,
    });
    (layout, pipeline)
}

type RenderBlendMode = modv_render::blend::BlendMode;

/// Numeric Point10 scene prop, including the boolean levers.
///
/// `Value::as_f64` returns `None` for JSON booleans, so `useAgc: false` (the
/// Inspector's checkbox value) was silently read as the default `true` and the
/// AGC toggle did nothing in engine mode.
pub(crate) fn scene_prop_number(value: &Value) -> Option<f32> {
    match value {
        Value::Bool(flag) => Some(if *flag { 1.0 } else { 0.0 }),
        Value::Number(number) => number.as_f64().map(|value| value as f32),
        _ => None,
    }
    .filter(|value| value.is_finite())
}

/// Inspector look-control overrides for one MilkDrop module.
///
/// Defaults are seeded into every module's props map by the registry; treating
/// them as overrides would freeze presets that animate decay/gamma/warp in EEL.
/// Shared with the Gallery preview path so a thumbnail honours the same
/// Inspector values as the live compositor.
pub(crate) fn milkdrop_prop_overrides(
    definition: &crate::module_registry::MilkdropDefinition,
    props: &Value,
) -> Vec<(&'static str, f32)> {
    MILKDROP_LOOK_PROP_NAMES
        .iter()
        .filter_map(|name| {
            let declared = definition.props.get(*name)?;
            let raw = props.get(*name)?;
            if Some(raw) == declared.default.as_ref() {
                return None;
            }
            scene_prop_number(raw).map(|value| (*name, value))
        })
        .collect()
}

/// Build a device-backed [`MilkRuntime`] with the compositor's cache capacity.
///
/// Used both on construction and on [`Compositor::reset`] (a restored state can
/// reference different presets, so no cached pipelines or failures survive).
/// The runtime owns `Arc` clones of the device/queue and uses the MilkDrop
/// default capacity, which holds the full per-frame pipeline working set.
pub(crate) fn create_milk_runtime(device: &wgpu::Device, queue: &wgpu::Queue) -> MilkRuntime {
    MilkRuntime::new(
        Arc::new(device.clone()),
        Arc::new(queue.clone()),
        DEFAULT_PIPELINE_CACHE_CAPACITY,
    )
}

/// Allocate an `Rgba8Unorm` texture usable as a render target, a sampled
/// source and a read-back copy source — the format every module target uses.
///
/// Shared with [`crate::module_preview`], which sizes its own targets to the
/// requested thumbnail.
pub(crate) fn create_output_texture(
    device: &wgpu::Device,
    label: &str,
    width: u32,
    height: u32,
) -> OutputTexture {
    let texture = device.create_texture(&wgpu::TextureDescriptor {
        label: Some(label),
        size: wgpu::Extent3d {
            width,
            height,
            depth_or_array_layers: 1,
        },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: wgpu::TextureFormat::Rgba8Unorm,
        usage: wgpu::TextureUsages::RENDER_ATTACHMENT
            | wgpu::TextureUsages::TEXTURE_BINDING
            | wgpu::TextureUsages::COPY_SRC
            | wgpu::TextureUsages::COPY_DST,
        view_formats: &[],
    });
    let view = texture.create_view(&wgpu::TextureViewDescriptor::default());
    OutputTexture { texture, view }
}

/// Clear `texture` to transparent black — the canvas `clearRect` state
/// (`loop.js:319-321`).
///
/// wgpu does not zero-initialise allocations, so every newly allocated target
/// is cleared before it can be sampled or composited.
pub(crate) fn clear_texture(
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    texture: &wgpu::Texture,
    label: &str,
) {
    let view = texture.create_view(&wgpu::TextureViewDescriptor::default());
    let mut encoder =
        device.create_command_encoder(&wgpu::CommandEncoderDescriptor { label: Some(label) });
    {
        let _pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some(label),
            color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                view: &view,
                depth_slice: None,
                resolve_target: None,
                ops: wgpu::Operations {
                    load: wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT),
                    store: wgpu::StoreOp::Store,
                },
            })],
            depth_stencil_attachment: None,
            timestamp_writes: None,
            occlusion_query_set: None,
            multiview_mask: None,
        });
    }
    queue.submit(Some(encoder.finish()));
}

/// One texture→buffer read-back that is already submitted to the GPU.
///
/// Polling [`Self::try_finish`] never blocks: it drives the map callback and
/// returns `None` until the GPU has finished. Preview surfaces use this so a
/// hover thumbnail cannot stall the output frame on a blocking map.
pub(crate) struct PendingReadback {
    device: wgpu::Device,
    buffer: wgpu::Buffer,
    unpadded_bytes_per_row: u32,
    padded_bytes_per_row: u32,
    height: u32,
    receiver: std::sync::mpsc::Receiver<Result<(), wgpu::BufferAsyncError>>,
}

impl PendingReadback {
    /// Try to finish without blocking. `Ok(None)` means the GPU still owes us
    /// the copy; call again on a later frame (each call polls the device).
    pub(crate) fn try_finish(&mut self) -> Result<Option<Vec<u8>>, String> {
        if let Err(error) = self.device.poll(wgpu::PollType::Poll) {
            return Err(error.to_string());
        }
        match self.receiver.try_recv() {
            Ok(result) => {
                result.map_err(|error| error.to_string())?;
                self.read_mapped().map(Some)
            }
            Err(std::sync::mpsc::TryRecvError::Empty) => Ok(None),
            Err(std::sync::mpsc::TryRecvError::Disconnected) => {
                Err("map callback channel closed".to_string())
            }
        }
    }

    /// Block until the copy and map complete (tests, screenshots).
    pub(crate) fn wait(self) -> Result<Vec<u8>, String> {
        self.device
            .poll(wgpu::PollType::wait_indefinitely())
            .map_err(|error| error.to_string())?;
        self.receiver
            .recv()
            .map_err(|error| format!("map callback channel closed: {error}"))?
            .map_err(|error| error.to_string())?;
        self.read_mapped()
    }

    fn read_mapped(&self) -> Result<Vec<u8>, String> {
        let slice = self.buffer.slice(..);
        let mapped = slice
            .get_mapped_range()
            .map_err(|error| error.to_string())?;
        let mut out = Vec::with_capacity(
            (u64::from(self.unpadded_bytes_per_row) * u64::from(self.height)) as usize,
        );
        for row in 0..u64::from(self.height) {
            let start = (row * u64::from(self.padded_bytes_per_row)) as usize;
            let end = start + self.unpadded_bytes_per_row as usize;
            out.extend_from_slice(&mapped[start..end]);
        }
        drop(mapped);
        self.buffer.unmap();
        Ok(out)
    }
}

/// Start a texture→buffer read-back as tightly packed RGBA8.
///
/// Ported locally rather than reusing
/// [`modv_render::headless::read_back_rgba8`]: that helper takes `&Engine`
/// (instance + adapter + device + queue), while the compositor deliberately
/// owns only cloned device/queue handles. The copy/map/poll dance is identical.
pub(crate) fn begin_read_back_texture(
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    texture: &wgpu::Texture,
    width: u32,
    height: u32,
) -> PendingReadback {
    let unpadded_bytes_per_row = width * 4;
    let align = wgpu::COPY_BYTES_PER_ROW_ALIGNMENT;
    let padded_bytes_per_row = unpadded_bytes_per_row.div_ceil(align) * align;
    let buffer_size = u64::from(padded_bytes_per_row) * u64::from(height);

    let buffer = device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("modv-preview-read-back"),
        size: buffer_size,
        usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
        mapped_at_creation: false,
    });

    let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
        label: Some("modv-preview-read-back"),
    });
    encoder.copy_texture_to_buffer(
        texture.as_image_copy(),
        wgpu::TexelCopyBufferInfo {
            buffer: &buffer,
            layout: wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(padded_bytes_per_row),
                rows_per_image: Some(height),
            },
        },
        wgpu::Extent3d {
            width,
            height,
            depth_or_array_layers: 1,
        },
    );
    queue.submit(Some(encoder.finish()));

    let slice = buffer.slice(..);
    let (sender, receiver) = std::sync::mpsc::channel();
    slice.map_async(wgpu::MapMode::Read, move |result| {
        let _ = sender.send(result);
    });
    PendingReadback {
        device: device.clone(),
        buffer,
        unpadded_bytes_per_row,
        padded_bytes_per_row,
        height,
        receiver,
    }
}

/// Read a texture back synchronously (tests, screenshots and one-shot paths).
pub(crate) fn read_back_texture(
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    texture: &wgpu::Texture,
    width: u32,
    height: u32,
) -> Result<Vec<u8>, String> {
    begin_read_back_texture(device, queue, texture, width, height).wait()
}

/// Encode the module's prop values as the float lanes its prop buffer expects,
/// in declaration order (`uniforms::PropLayout`).
pub(crate) fn encode_props(definition: &ShaderModule, props: &Value) -> PropSlots {
    let mut floats = Vec::new();
    for prop in &definition.props {
        let value = props.get(prop.name.as_ref()).unwrap_or(&Value::Null);
        push_prop_lanes(&mut floats, prop, value);
    }
    PropSlots { floats }
}

fn push_prop_lanes(floats: &mut Vec<f32>, prop: &ShaderProp, value: &Value) {
    let lane = |value: Option<f64>| value.unwrap_or(prop.default) as f32;
    match prop.kind {
        PropKind::Float => floats.push(lane(value.as_f64())),
        PropKind::Int => floats.push(lane(value.as_f64()).round()),
        PropKind::Enum => floats.push(lane(value.as_f64()).round()),
        PropKind::Bool => floats.push(if value.as_bool() == Some(true) {
            1.0
        } else {
            0.0
        }),
        PropKind::Vec2 | PropKind::Vec3 | PropKind::Vec4 => {
            let count = prop.kind.float_lanes();
            let entries = value.as_array();
            for index in 0..count {
                let entry = entries
                    .and_then(|entries| entries.get(index))
                    .and_then(Value::as_f64);
                floats.push(lane(entry));
            }
        }
        PropKind::Color => {
            for key in ["r", "g", "b", "a"] {
                let entry = value.get(key).and_then(Value::as_f64);
                floats.push(lane(entry));
            }
        }
    }
}

/// Parse a JS blend token (`composite-operations.js`) into the renderer enum.
///
/// `Err` carries the offending token so the caller can warn once.
fn parse_blend_mode(token: &str) -> Result<RenderBlendMode, String> {
    EngineBlendMode::from_str(token)
        .map(map_blend_mode)
        .map_err(|error| error.0)
}

/// Map the engine's blend enum (the JS token set) onto the renderer's.
fn map_blend_mode(mode: EngineBlendMode) -> RenderBlendMode {
    use modv_render::blend::BlendMode as Render;
    match mode {
        EngineBlendMode::Normal => Render::Normal,
        EngineBlendMode::Multiply => Render::Multiply,
        EngineBlendMode::Overlay => Render::Overlay,
        EngineBlendMode::Darken => Render::Darken,
        EngineBlendMode::Lighten => Render::Lighten,
        EngineBlendMode::ColorDodge => Render::ColorDodge,
        EngineBlendMode::ColorBurn => Render::ColorBurn,
        EngineBlendMode::HardLight => Render::HardLight,
        EngineBlendMode::SoftLight => Render::SoftLight,
        EngineBlendMode::Difference => Render::Difference,
        EngineBlendMode::Exclusion => Render::Exclusion,
        EngineBlendMode::Hue => Render::Hue,
        EngineBlendMode::Saturation => Render::Saturation,
        EngineBlendMode::Color => Render::Color,
        EngineBlendMode::Luminosity => Render::Luminosity,
        EngineBlendMode::Screen => Render::Screen,
        EngineBlendMode::Clear => Render::Clear,
        EngineBlendMode::Copy => Render::Copy,
        EngineBlendMode::Destination => Render::Destination,
        EngineBlendMode::SourceOver => Render::SourceOver,
        EngineBlendMode::DestinationOver => Render::DestinationOver,
        EngineBlendMode::SourceIn => Render::SourceIn,
        EngineBlendMode::DestinationIn => Render::DestinationIn,
        EngineBlendMode::SourceOut => Render::SourceOut,
        EngineBlendMode::DestinationOut => Render::DestinationOut,
        EngineBlendMode::SourceAtop => Render::SourceAtop,
        EngineBlendMode::DestinationAtop => Render::DestinationAtop,
        EngineBlendMode::Xor => Render::Xor,
        EngineBlendMode::Lighter => Render::Lighter,
    }
}

fn main_id() -> TextureId {
    TextureId::from(MAIN_TEXTURE_ID)
}

fn module_output_id() -> TextureId {
    TextureId::from("module-output")
}

fn group_texture_id(group_id: &str) -> TextureId {
    TextureId::from(format!("group:{group_id}"))
}

/// The frame-graph texture id of one fading pair's crossfade blend target.
fn row_fade_texture_id(row: usize, pair: usize) -> TextureId {
    TextureId::from(format!("row-fade:{row}:{pair}"))
}

/// The outgoing Scene Group ids hidden while a shader transition owns the
/// frame (`SceneTransitionInfo::from_groups`).
fn hidden_scene_groups(frame: &FrameInfo) -> HashSet<String> {
    frame
        .scene_transition
        .as_ref()
        .map(|transition| transition.from_groups.iter().cloned().collect())
        .unwrap_or_default()
}

/// The frame-graph texture id of a 2D module's canvas.
fn two_d_texture_id(module_id: &str) -> TextureId {
    TextureId::from(format!("two-d:{module_id}"))
}

/// The frame-graph texture id of a Point10 scene's target.
fn point10_texture_id(module_id: &str) -> TextureId {
    TextureId::from(format!("point10:{module_id}"))
}

/// The frame-graph texture id of an ISF module's target.
fn isf_texture_id(module_id: &str) -> TextureId {
    TextureId::from(format!("isf:{module_id}"))
}

/// The frame-graph texture id of a MilkDrop `.mlk` module's target.
fn milkdrop_texture_id(module_id: &str) -> TextureId {
    TextureId::from(format!("milkdrop:{module_id}"))
}

/// The texture id of an NDI receiver's latest frame (`ndi:<receiverId>`).
///
/// This is also the id the mirror records as the receiver's `outputId`, so a
/// texture prop saved from the picker resolves here verbatim.
fn ndi_texture_id(receiver_id: &str) -> String {
    format!("ndi:{receiver_id}")
}

/// Build the per-frame [`IsfValues`] from a module's prop bag.
///
/// Only inputs with a usable value are inserted; anything missing (or of the
/// wrong shape) is left out so the runtime falls back to the document
/// default. Image/audio inputs are textures and are not uniform values.
pub(crate) fn isf_values(document: &IsfDocument, props: &Value) -> IsfValues {
    let mut values = IsfValues::new();
    for input in &document.inputs {
        let value = props.get(&input.name);
        match input.type_.as_str() {
            "float" => {
                if let Some(number) = value
                    .and_then(Value::as_f64)
                    .filter(|value| value.is_finite())
                {
                    values.insert(input.name.clone(), IsfValue::Float(number));
                }
            }
            "long" => {
                if let Some(value) = value {
                    values.insert(input.name.clone(), IsfValue::Int(isf_int(value)));
                }
            }
            "bool" | "event" => {
                // Events have no trigger plumbing yet; a stored value follows
                // JavaScript truthiness (`!!props[NAME]`), so numeric `1` is
                // true and `[]`/`{}` are truthy too.
                values.insert(input.name.clone(), IsfValue::coerce_bool(value));
            }
            "point2D" => {
                if let Some([x, y]) = json_vec2(value) {
                    values.insert(input.name.clone(), IsfValue::Vec2([x, y]));
                }
            }
            "color" => {
                if let Some(colour) = json_vec4(value) {
                    values.insert(input.name.clone(), IsfValue::Vec4(colour));
                }
            }
            // `image`/`audio`/`audioFFT` are texture inputs, not uniform members.
            _ => {}
        }
    }
    values
}

/// Read a `long` value as `i32`, tolerating numbers, numeric strings and bools
/// (presets and input links can carry any of them).
fn isf_int(value: &Value) -> i32 {
    match value {
        Value::Number(number) => number.as_f64().unwrap_or(0.0) as i32,
        Value::String(text) => text.trim().parse().unwrap_or(0),
        Value::Bool(value) => i32::from(*value),
        _ => 0,
    }
}

/// Read a `point2D` prop (`[x, y]`) into two floats.
fn json_vec2(value: Option<&Value>) -> Option<[f32; 2]> {
    let entries = value?.as_array()?;
    Some([
        entries.first()?.as_f64()? as f32,
        entries.get(1)?.as_f64()? as f32,
    ])
}

/// Read a `color` prop (`[r, g, b, a]`) into four floats.
fn json_vec4(value: Option<&Value>) -> Option<[f32; 4]> {
    let entries = value?.as_array()?;
    let mut colour = [0.0f32; 4];
    for (index, slot) in colour.iter_mut().enumerate() {
        *slot = entries.get(index)?.as_f64()? as f32;
    }
    Some(colour)
}

/// `DATE` for [`IsfFrameUniforms`]: `[year, month 1-based, day, seconds since
/// midnight]`, read from the wall clock (the JS renderer's `setDateUniforms`).
/// The clock is UTC so the date and the seconds-since-midnight share a zone
/// (the engine has no timezone database); a visual shader only uses this for
/// slow day/night variation.
pub(crate) fn isf_wall_clock_date() -> [f32; 4] {
    let unix_seconds = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_secs() as i64)
        .unwrap_or(0);
    let days = unix_seconds.div_euclid(86_400);
    let seconds = unix_seconds.rem_euclid(86_400) as f32;
    let (year, month, day) = civil_from_days(days);
    [year as f32, month as f32, day as f32, seconds]
}

/// Longest frame the Point10 scene clock reports, mirroring
/// `MAX_FRAME_SECONDS` in `point10/timing.js`.
pub(crate) const MAX_POINT10_FRAME_SECONDS: f32 = 0.1;

/// Build the `audio-bands.js` payload the Point10 [`AudioBridge`] consumes from
/// the engine's [`AudioFrame`].
///
/// WS-9 makes this a faithful conversion: the renderer's analyser already
/// produced the damping lanes, the 16-cell grid, the wave, the linear FFT
/// magnitudes and the AGC-free twins, and `meyda/SET_BANDS` stores them on the
/// frame. Only silent frames (before the first analyser result) carry zeros,
/// which is exactly what the legacy bridge saw before its first `update`.
///
/// `wave`/`freq_mag` are the renderer's 1024-sample arrays; the byte spectrum
/// is the frame's 1024 bins (the analyser sends 512 and the store pads).
pub(crate) fn interim_band_payload(audio: &AudioFrame, beat_phase: f32) -> BandPayload {
    BandPayload {
        sample_rate: audio.sample_rate,
        lanes: audio.lanes,
        cells: audio.cells,
        beat: audio.beat,
        wave: audio.wave,
        freq_mag: audio.freq_mag,
        raw: RawBands {
            lanes: audio.raw_lanes,
            cells: audio.raw_cells,
        },
        byte_frequency_data: audio.byte_frequency_data.to_vec(),
        beat_phase,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use modv_engine::engine_state::ModuleInstance;
    use modv_render::Engine;
    use modv_renderers::isf::IsfInput;
    use modv_renderers::shader::all_modules;
    use serde_json::json;

    use crate::scene_transition::TransitionEffect;
    use crate::store_ops::Store;

    const SIZE: u32 = 64;

    /// Point10 scenes are rendered a bit larger: their `LineStrip` strips and
    /// glow tails need more than 64 px to cover pixels reliably.
    const POINT10_SIZE: u32 = 128;

    fn try_engine() -> Option<&'static modv_render::Engine> {
        let engine = crate::gpu_test::gpu_engine();
        if engine.is_none() {
            eprintln!("skipping compositor pixel test: no adapter");
        }
        engine
    }

    fn frame_info() -> FrameInfo {
        FrameInfo {
            time_seconds: 0.0,
            frame_index: 0,
            date: [2026.0, 10.0, 4.0, 0.0],
            audio: AudioFrame::default(),
            shader_fps: 60.0,
            row_fades: Vec::new(),
            scene_transition: None,
            beat_phase: 0.0,
        }
    }

    fn prewarm_test_dir(label: &str) -> std::path::PathBuf {
        static COUNTER: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
        let dir = std::env::temp_dir().join(format!(
            "modv-compositor-prewarm-{label}-{}-{}",
            std::process::id(),
            COUNTER.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
        ));
        std::fs::create_dir_all(&dir).expect("prewarm temp dir");
        dir
    }

    fn prewarm_test_scene(
        id: &str,
        row0: Option<Vec<(&str, Value)>>,
        row1: Option<Vec<(&str, Value)>>,
    ) -> Value {
        let mut modules = serde_json::Map::new();
        let mut groups = Vec::new();
        for (row, (group_name, specs)) in [("Background", row0), ("Effects", row1)]
            .into_iter()
            .enumerate()
        {
            let Some(specs) = specs else {
                groups.push(Value::Null);
                continue;
            };
            let mut module_ids = Vec::new();
            for (index, (name, props)) in specs.into_iter().enumerate() {
                let module_id = format!("{id}-r{row}-{index}");
                let mut props = props.as_object().cloned().unwrap_or_default();
                props.insert("quality".to_string(), json!("full"));
                modules.insert(
                    module_id.clone(),
                    json!({
                        "$id": module_id,
                        "$moduleName": name,
                        "meta": { "name": name, "enabled": true },
                        "props": props,
                        "data": {},
                        "$props": {},
                    }),
                );
                module_ids.push(module_id);
            }
            groups.push(json!({
                "id": format!("{id}-group-{row}"),
                "name": group_name,
                "hidden": false,
                "modules": module_ids,
                "enabled": 1,
                "alpha": 1,
                "inherit": row == 1,
                "inheritFrom": if row == 1 { json!(format!("{id}-group-0")) } else { json!(-1) },
                "pipeline": false,
                "clearing": true,
                "compositeOperation": "normal",
            }));
        }
        json!({
            "id": id,
            "name": id,
            "enabled": true,
            "groups": groups,
            "modules": modules,
        })
    }

    fn prewarm_test_store(with_exclusions: bool) -> (Store, std::path::PathBuf) {
        let root = prewarm_test_dir(if with_exclusions {
            "exclusions"
        } else {
            "store"
        });
        let isf = root.join("isf");
        let milkdrop = root.join("milkdrop");
        std::fs::create_dir_all(&isf).expect("isf dir");
        std::fs::create_dir_all(&milkdrop).expect("milkdrop dir");
        std::fs::write(
            isf.join("Prewarm Probe.fs"),
            r#"/*{
  "ISFVSN": "2",
  "CATEGORIES": ["3d-scenes"],
  "INPUTS": []
}*/
void main() { gl_FragColor = vec4(0.25, 0.5, 0.75, 1.0); }
"#,
        )
        .expect("write prewarm ISF");
        std::fs::write(
            milkdrop.join("Prewarm Preset.milk"),
            "[preset00]\ntitle=Prewarm Preset - Test Author\n",
        )
        .expect("write prewarm MilkDrop preset");

        let mut store = Store::with_state_path_and_dirs(None, Some(&isf), &[], &[milkdrop]);
        let light0 = vec![("Bands", json!({})), ("Ball", json!({}))];
        let light1 = vec![("Ball", json!({})), ("Bands", json!({}))];
        let heavy0 = vec![("Point10 Particle Field", json!({})), ("Bands", json!({}))];
        let heavy1 = vec![
            ("Prewarm Probe", json!({})),
            ("Prewarm Preset", json!({})),
            ("Ball", json!({})),
        ];
        let mut scenes = vec![
            prewarm_test_scene("scene-a", Some(light0.clone()), Some(light1.clone())),
            prewarm_test_scene("scene-b", Some(heavy0.clone()), Some(heavy1.clone())),
        ];
        if with_exclusions {
            scenes.push(prewarm_test_scene(
                "scene-c",
                None,
                Some(vec![
                    ("Prewarm Probe", json!({})),
                    ("Prewarm Preset", json!({})),
                ]),
            ));
            scenes.push(prewarm_test_scene(
                "scene-d",
                Some(vec![("Point10 Waveform", json!({}))]),
                None,
            ));
        }
        for scene in scenes {
            store
                .dispatch(
                    "scenes/loadSceneFromJson",
                    json!({ "scene": scene, "apply": false, "persist": false }),
                )
                .expect("load prewarm Scene");
        }
        if with_exclusions {
            store
                .dispatch(
                    "scenes/setCellEnabled",
                    json!({ "sceneId": "scene-b", "rowIndex": 0, "enabled": false }),
                )
                .expect("disable excluded row cell");
        }
        store.performance.rng = crate::performance::Rng::seeded(7);
        store
            .dispatch(
                "scenes/updatePerformance",
                json!({
                    "config": {
                        "minSeconds": 5,
                        "maxSeconds": 5,
                        "transitionSeconds": 0,
                        "order": "in-order",
                        "allowedTransitions": ["None"],
                    }
                }),
            )
            .expect("prewarm performance config");
        store.drain_deltas();
        (store, root)
    }

    fn start_and_advance_prewarm_store(store: &mut Store) {
        store
            .dispatch("scenes/startPerformance", json!({}))
            .expect("start performance");
        for _ in 0..33 {
            store
                .dispatch("scenes/tick", json!({ "delta": 1000.0 / 60.0 }))
                .expect("advance performance dwell");
        }
    }

    fn assert_heavy_prewarm_live_instances(
        compositor: &Compositor,
        store: &Store,
        expected_size: (u32, u32),
    ) {
        let incoming = |row| {
            store
                .state()
                .groups
                .iter()
                .find(|group| {
                    group.scene_id.as_deref() == Some("scene-b")
                        && group.scene_row == Some(row)
                        && group.transition_ghost != Some(true)
                })
                .expect("incoming prewarm Scene group")
        };
        let point10_id = &incoming(0).modules[0];
        let isf_id = &incoming(1).modules[0];
        let milkdrop_id = &incoming(1).modules[1];
        assert_eq!(
            compositor
                .point10
                .get(point10_id)
                .and_then(|entry| entry.size),
            Some(expected_size),
            "Point10 uses the matching adopted/lazy target size"
        );
        assert!(
            compositor
                .isf
                .get(isf_id)
                .and_then(|entry| entry.compiled.as_ref())
                .is_some(),
            "ISF has a compiled live instance"
        );
        assert_eq!(
            compositor.isf.get(isf_id).and_then(|entry| entry.size),
            Some(expected_size),
            "ISF uses the matching adopted/lazy target size"
        );
        let milk = compositor
            .milkdrop
            .get(milkdrop_id)
            .expect("MilkDrop has a live instance");
        assert_eq!((milk.gpu.width, milk.gpu.height), expected_size);
        assert_eq!(milk.size, Some(expected_size));
    }

    #[test]
    fn scene_prewarm_guards_cover_requests_cache_invalidation_and_heavy_adoption() {
        use modv_engine::scene_prewarm::{
            PrewarmKey, PrewarmKind, PrewarmSignature, PrewarmTarget,
        };

        let (mut store, _root) = prewarm_test_store(false);
        start_and_advance_prewarm_store(&mut store);
        let mut requests = store.take_pending_scene_prewarms();
        let registry = store.registry_arc();
        // The test scenes pin `quality: full`; heavy still comes from the
        // registry metadata, exactly as the request builder resolves it.
        let expected_target = |kind, name: &str| PrewarmTarget {
            kind,
            name: name.to_string(),
            quality: "full".to_string(),
            heavy: crate::quality::is_heavy(
                &registry.meta_fields(name).unwrap_or_default(),
                (kind == PrewarmKind::Point10).then_some(true),
            ),
        };
        assert_eq!(
            requests.len(),
            2,
            "the mid-dwell pick emits one request for each live row"
        );
        requests.sort_by_key(|request| request.row);
        for request in &requests {
            assert_eq!(
                store
                    .row_runtime(request.row)
                    .and_then(|runtime| runtime.next_scene_id.as_deref()),
                Some(request.scene_id.as_str()),
                "the request names the Scene already picked for the next advance"
            );
        }
        assert_eq!(requests[0].scene_id, "scene-b");
        assert_eq!(requests[0].row, 0);
        assert_eq!(
            requests[0].modules,
            vec![expected_target(
                PrewarmKind::Point10,
                "Point10 Particle Field"
            )],
            "row 0 lists its Point10 module and skips shader/2D modules"
        );
        assert_eq!(requests[1].scene_id, "scene-b");
        assert_eq!(requests[1].row, 1);
        assert_eq!(
            requests[1].modules,
            vec![
                expected_target(PrewarmKind::Isf, "Prewarm Probe"),
                expected_target(PrewarmKind::Milkdrop, "Prewarm Preset"),
            ],
            "row 1 lists ISF and MilkDrop but skips its 2D module"
        );
        assert_eq!(requests[0].epoch, requests[1].epoch);
        assert!(
            store.take_pending_scene_prewarms().is_empty(),
            "the request queue drains exactly once"
        );
        for _ in 0..12 {
            store
                .dispatch("scenes/tick", json!({ "delta": 1000.0 / 60.0 }))
                .expect("continue same dwell");
        }
        assert!(
            store.take_pending_scene_prewarms().is_empty(),
            "a dwell emits its pre-warm request at most once per row"
        );

        let (mut excluded, _excluded_root) = prewarm_test_store(true);
        start_and_advance_prewarm_store(&mut excluded);
        let mut excluded_requests = excluded.take_pending_scene_prewarms();
        excluded_requests.sort_by_key(|request| request.row);
        let excluded_row0 = excluded_requests
            .iter()
            .find(|request| request.row == 0)
            .expect("row 0 request");
        assert_eq!(excluded_row0.scene_id, "scene-d");
        assert_eq!(excluded_row0.modules[0].name, "Point10 Waveform");
        assert!(
            excluded_requests.iter().all(|request| {
                !(request.row == 0 && request.scene_id == "scene-b")
                    && request.scene_id != "scene-c"
            }),
            "disabled and empty row cells never produce warm requests"
        );

        for invalidation in ["stop", "apply", "scene-list"] {
            let (mut invalidated, _invalidated_root) = prewarm_test_store(false);
            start_and_advance_prewarm_store(&mut invalidated);
            let before = invalidated.scene_prewarm_epoch();
            match invalidation {
                "stop" => {
                    invalidated
                        .dispatch("scenes/stopPerformance", json!({}))
                        .expect("stop performance");
                }
                "apply" => {
                    invalidated
                        .dispatch("scenes/applyScene", json!({ "sceneId": "scene-b" }))
                        .expect("apply whole Scene");
                }
                "scene-list" => {
                    invalidated
                        .dispatch(
                            "scenes/updateSceneName",
                            json!({ "sceneId": "scene-b", "name": "Renamed Beta" }),
                        )
                        .expect("invalidate Scene list");
                }
                other => unreachable!("unknown invalidation {other}"),
            }
            assert!(
                invalidated.take_pending_scene_prewarms().is_empty(),
                "{invalidation} clears queued warm requests"
            );
            assert!(
                invalidated.scene_prewarm_epoch() > before,
                "{invalidation} bumps the warm epoch"
            );
        }

        let signature = PrewarmSignature {
            width: SIZE,
            height: SIZE,
            format: "Rgba8Unorm".to_string(),
        };
        let key_a = PrewarmKey {
            kind: PrewarmKind::Point10,
            name: "A".to_string(),
        };
        let key_b = PrewarmKey {
            kind: PrewarmKind::Isf,
            name: "B".to_string(),
        };
        let key_c = PrewarmKey {
            kind: PrewarmKind::Milkdrop,
            name: "C".to_string(),
        };
        let mut cache = PrewarmCache::<String>::new(2);
        cache.set_epoch(4);
        cache.insert_at(key_a.clone(), 4, signature.clone(), "a".to_string());
        assert!(cache.has(&key_a), "inserted warm entries are visible");
        cache.insert_at(key_b.clone(), 4, signature.clone(), "b".to_string());
        assert!(cache.has(&key_a), "has refreshes A as most-recently-used");
        cache.insert_at(key_c.clone(), 4, signature.clone(), "c".to_string());
        assert!(
            !cache.has(&key_b),
            "the configurable LRU evicts the oldest entry"
        );
        assert_eq!(cache.len(), 2);
        assert_eq!(cache.take(&key_a), Some("a".to_string()));
        assert_eq!(cache.take(&key_a), None, "warm entries are take-once");

        cache.insert_at(key_a.clone(), 4, signature.clone(), "a".to_string());
        let wrong_size = PrewarmSignature {
            width: SIZE / 2,
            height: SIZE,
            format: signature.format.clone(),
        };
        assert_eq!(cache.take_compatible(&key_a, &wrong_size), None);
        assert!(!cache.has(&key_a), "a wrong-size entry is discarded");
        cache.insert_at(key_a.clone(), 4, signature.clone(), "a".to_string());
        let wrong_format = PrewarmSignature {
            width: SIZE,
            height: SIZE,
            format: "Bgra8Unorm".to_string(),
        };
        assert_eq!(cache.take_compatible(&key_a, &wrong_format), None);
        assert!(!cache.has(&key_a), "a wrong-format entry is discarded");

        cache.set_epoch(5);
        assert_eq!(cache.len(), 0, "advancing the epoch discards stale entries");
        cache.insert_at(key_a.clone(), 4, signature.clone(), "stale".to_string());
        assert!(
            !cache.has(&key_a),
            "a warm result authorised by an older epoch is rejected"
        );
        cache.insert_at(key_a.clone(), 5, signature.clone(), "current".to_string());
        assert!(cache.has(&key_a));
        cache.clear();
        assert!(cache.epoch() > 5, "clear bumps the invalidation epoch");
        assert!(cache.is_empty());

        let Some(engine) = try_engine() else {
            return;
        };
        let mut compositor =
            Compositor::with_registry(&engine.device, &engine.queue, registry.clone());
        compositor.set_scene_prewarm_cache_limit(4);
        compositor.resize(SIZE, SIZE);
        let epoch = store.scene_prewarm_epoch();
        compositor.set_scene_prewarm_epoch(epoch);
        let warm_all =
            |compositor: &mut Compositor,
             requests: &[modv_engine::scene_prewarm::ScenePrewarmRequest]| {
                requests
                    .iter()
                    .map(|request| compositor.prewarm_scene_request(request))
                    .sum::<usize>()
            };

        let mut mixed = requests[0].clone();
        mixed.modules.extend([
            PrewarmTarget {
                kind: PrewarmKind::Point10,
                name: "Missing Point10".to_string(),
                quality: "full".to_string(),
                heavy: true,
            },
            PrewarmTarget {
                kind: PrewarmKind::Isf,
                name: "Missing ISF".to_string(),
                quality: "full".to_string(),
                heavy: false,
            },
            PrewarmTarget {
                kind: PrewarmKind::Milkdrop,
                name: "Missing MilkDrop".to_string(),
                quality: "full".to_string(),
                heavy: false,
            },
        ]);
        assert_eq!(
            compositor.prewarm_scene_request(&mixed),
            1,
            "one failed Point10 warm does not block the valid module"
        );
        assert_eq!(
            compositor.prewarm_scene_request(&requests[1]),
            2,
            "ISF and MilkDrop both warm during the same dwell"
        );
        assert_eq!(compositor.scene_prewarm_cache_len(), 3);

        compositor.resize(SIZE * 2, SIZE * 2);
        assert_eq!(
            compositor.scene_prewarm_cache_len(),
            0,
            "resizing drops warm entries whose targets no longer match"
        );
        compositor.resize(SIZE, SIZE);
        assert_eq!(warm_all(&mut compositor, &requests), 3);
        assert_eq!(compositor.scene_prewarm_cache_len(), 3);

        for row in 0..2 {
            store
                .apply_scene_row_transition("scene-b", row)
                .expect("apply warmed row")
                .expect("row apply produces a Group");
        }
        let mut frame = frame_info();
        frame.row_fades = (0..2)
            .filter_map(|row| {
                let transition = store.row_transition(row)?;
                Some(RowFadeInfo {
                    row,
                    group_ids: transition.group_ids.clone(),
                    ghost_group_ids: transition.ghost_group_ids.clone(),
                    from_alphas: transition.from_alphas.clone(),
                    target_alphas: transition.target_alphas.clone(),
                    progress: transition.progress(),
                })
            })
            .collect();
        compositor
            .render_frame(store.state(), &frame)
            .expect("first live draw adopts warm entries");
        assert_eq!(compositor.scene_prewarm_cache_len(), 0);
        assert_eq!(
            compositor.scene_prewarm_adoptions(),
            3,
            "matching Point10, ISF and MilkDrop entries are adopted exactly once"
        );
        assert_heavy_prewarm_live_instances(&compositor, &store, (SIZE, SIZE));

        // Warm at half the output resolution while the applied Scene's modules
        // stay pinned to `full`: the signatures cannot match, so every entry
        // is consumed and discarded and the first live draw builds lazily.
        let mut half_size_requests = requests.clone();
        for request in &mut half_size_requests {
            for target in &mut request.modules {
                target.quality = "performance".to_string();
            }
        }
        let mut wrong_size_compositor =
            Compositor::with_registry(&engine.device, &engine.queue, registry.clone());
        wrong_size_compositor.set_scene_prewarm_cache_limit(4);
        wrong_size_compositor.resize(SIZE * 2, SIZE * 2);
        wrong_size_compositor.set_scene_prewarm_epoch(epoch);
        assert_eq!(warm_all(&mut wrong_size_compositor, &half_size_requests), 3);
        wrong_size_compositor
            .render_frame(store.state(), &frame)
            .expect("wrong-size warm entries fall back to lazy creation");
        assert_eq!(wrong_size_compositor.scene_prewarm_cache_len(), 0);
        assert_eq!(wrong_size_compositor.scene_prewarm_adoptions(), 0);
        assert_heavy_prewarm_live_instances(&wrong_size_compositor, &store, (SIZE * 2, SIZE * 2));

        let mut stale_compositor =
            Compositor::with_registry(&engine.device, &engine.queue, registry);
        stale_compositor.set_scene_prewarm_cache_limit(4);
        stale_compositor.resize(SIZE, SIZE);
        stale_compositor.set_scene_prewarm_epoch(epoch);
        assert_eq!(warm_all(&mut stale_compositor, &requests), 3);
        stale_compositor.set_scene_prewarm_epoch(epoch + 1);
        assert_eq!(stale_compositor.scene_prewarm_cache_len(), 0);
        stale_compositor
            .render_frame(store.state(), &frame)
            .expect("stale warm entries fall back to the normal lazy path");
        assert_eq!(stale_compositor.scene_prewarm_adoptions(), 0);
        assert_heavy_prewarm_live_instances(&stale_compositor, &store, (SIZE, SIZE));

        std::fs::remove_dir_all(_root).ok();
        std::fs::remove_dir_all(_excluded_root).ok();
    }

    /// One group (`Effects`) with one `Point10 Invert` module. The group clears
    /// to transparent black, so Invert's `1 - canvas` yields opaque white.
    fn invert_state(module_alpha: f64) -> EngineState {
        let group: Group = serde_json::from_value(json!({
            "id": "group-a",
            "name": "Effects",
            "hidden": false,
            "modules": ["module-a"],
            "enabled": GROUP_ENABLED,
            "alpha": 1,
            "inherit": true,
            "inheritFrom": -1,
            "pipeline": false,
            "clearing": true,
            "compositeOperation": "normal"
        }))
        .expect("group decodes");

        let module: ModuleInstance = serde_json::from_value(json!({
            "$id": "module-a",
            "$moduleName": "Point10 Invert",
            "meta": {
                "name": "Point10 Invert",
                "type": "shader",
                "enabled": true,
                "alpha": module_alpha,
                "compositeOperation": "normal"
            },
            "props": {},
            "data": {}
        }))
        .expect("module decodes");

        let mut state = EngineState::new();
        state.groups.push(group);
        state.modules.insert("module-a".to_string(), module);
        state
    }

    /// One `Effects` Group holding a `Point10 Invert` module, built through the
    /// same dispatches the UI uses, so module-meta mutations can be exercised
    /// end to end (store → compositor pixels).
    fn store_with_invert_module() -> (Store, String) {
        let mut store = Store::new();
        let group = store
            .dispatch(
                "groups/createGroup",
                json!({"name": "Effects", "clearing": true, "enabled": GROUP_ENABLED}),
            )
            .expect("createGroup dispatches");
        let group_id = group["id"].as_str().expect("group id").to_string();
        let module = store
            .dispatch(
                "modules/makeActiveModule",
                json!({"moduleName": "Point10 Invert"}),
            )
            .expect("makeActiveModule dispatches");
        let module_id = module["$id"].as_str().expect("module id").to_string();
        store
            .dispatch(
                "groups/ADD_MODULE_TO_GROUP",
                json!({"groupId": group_id, "moduleId": module_id}),
            )
            .expect("ADD_MODULE_TO_GROUP dispatches");
        (store, module_id)
    }

    fn assert_pixels_close(actual: &[u8], expected: [u8; 4], tolerance: i16, context: &str) {
        assert_eq!(
            actual.len(),
            (SIZE * SIZE * 4) as usize,
            "{context}: unexpected read-back length"
        );
        for (index, chunk) in actual.as_chunks::<4>().0.iter().enumerate() {
            for channel in 0..4 {
                let diff = chunk[channel] as i16 - expected[channel] as i16;
                assert!(
                    diff.abs() <= tolerance,
                    "{context}: pixel {index} channel {channel} is {} (expected {expected:?} \
                     ±{tolerance})",
                    chunk[channel]
                );
            }
        }
    }

    #[test]
    fn point10_props_read_boolean_levers() {
        // The Inspector's `useAgc` checkbox sends `false`/`true`; the old
        // getter used `Value::as_f64`, which returns `None` for booleans, so
        // AGC could not be turned off.
        assert_eq!(scene_prop_number(&json!(true)), Some(1.0));
        assert_eq!(scene_prop_number(&json!(false)), Some(0.0));
        assert_eq!(scene_prop_number(&json!(0.25)), Some(0.25));
        assert_eq!(scene_prop_number(&json!("1.0")), None);
    }

    #[test]
    fn shader_module_renders_through_copy_and_composite_chain() {
        let Some(engine) = try_engine() else {
            return;
        };
        let mut compositor = Compositor::new(&engine.device, &engine.queue);
        compositor.resize(SIZE, SIZE);

        let state = invert_state(1.0);
        compositor
            .render_frame(&state, &frame_info())
            .expect("frame renders");

        let pixels = compositor.read_main_rgba8().expect("main reads back");
        assert_pixels_close(
            &pixels,
            [255, 255, 255, 255],
            2,
            "invert over cleared group",
        );
    }

    #[test]
    fn viewer_source_resolves_group_canvas_and_falls_back_to_main() {
        let Some(engine) = try_engine() else {
            return;
        };
        let mut compositor = Compositor::new(&engine.device, &engine.queue);
        compositor.resize(SIZE, SIZE);
        compositor
            .render_frame(&invert_state(1.0), &frame_info())
            .expect("frame renders");

        // The picked Group canvas resolves to its own live texture.
        let (resolved, _view, size) = compositor
            .texture_view_for_source("group:group-a")
            .expect("group resolves");
        assert_eq!(resolved, "group:group-a");
        assert_eq!(size, (SIZE, SIZE));

        // Main resolves to the composited output.
        let (resolved, _view, size) = compositor
            .texture_view_for_source("main")
            .expect("main resolves");
        assert_eq!(resolved, "main");
        assert_eq!(size, compositor.main_texture_size());

        // An unknown source falls back to main, reporting the fallback so
        // the shell can re-check once the picked texture appears.
        let (resolved, _view, _size) = compositor
            .texture_view_for_source("group:gone")
            .expect("fallback resolves");
        assert_eq!(resolved, "main");
    }

    #[test]
    fn shader_caustic_sample_prop_binds_an_image_source() {
        let Some(engine) = try_engine() else {
            return;
        };
        let dir = prewarm_test_dir("caustic-shader-sample");
        let path = dir.join("red.png");
        image::RgbaImage::from_pixel(8, 8, image::Rgba([255, 0, 0, 255]))
            .save(&path)
            .expect("sample image writes");

        let mut compositor = Compositor::new(&engine.device, &engine.queue);
        compositor.resize(SIZE, SIZE);
        let mut state = EngineState::new();
        state.groups.push(group_with(
            "group-a",
            "Effects",
            &["module-a"],
            GROUP_ENABLED,
            1.0,
            true,
            true,
            json!(-1),
        ));
        state.modules.insert(
            "module-a".to_string(),
            serde_json::from_value(json!({
                "$id": "module-a",
                "$moduleName": "Caustic Observatory",
                "meta": {
                    "name": "Caustic Observatory",
                    "type": "shader",
                    "enabled": true,
                    "alpha": 1.0,
                    "compositeOperation": "normal"
                },
                "props": {
                    "sample": {
                        "type": "image",
                        "options": { "path": path.to_string_lossy() },
                    },
                    "u_view": 0.0,
                    "u_glow": 0.0,
                    "u_algae": 0.0,
                    "u_particles": 0.0,
                    "u_shafts": 0.0,
                    "u_reflections": 0.0,
                    "u_waves": 0.0,
                    "u_dispersion": 0.0,
                    "u_temperature": 0.0,
                    "u_tint": 0.0,
                    "u_saturation": 1.0,
                    "u_contrast": 1.0,
                    "u_vignette": 0.0,
                },
                "data": {}
            }))
            .expect("shader module decodes"),
        );
        render_two_frames(&mut compositor, &state);
        let pixels = compositor.read_main_rgba8().expect("main reads back");

        let mean = |channel: usize| {
            let mut sum = 0u64;
            let mut count = 0u64;
            let centre = (SIZE / 3) as usize;
            let end = (SIZE * 2 / 3) as usize;
            for y in centre..end {
                for x in centre..end {
                    sum += u64::from(pixels[(y * SIZE as usize + x) * 4 + channel]);
                    count += 1;
                }
            }
            sum as f64 / count as f64
        };
        let (red, green) = (mean(0), mean(1));
        assert!(
            red > green + 25.0,
            "the shader's image sample did not reach the bowl (r {red:.1}, g {green:.1})"
        );

        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn row_monitors_snapshot_the_live_group_and_follow_the_prune() {
        // The Scenes grid's per-row thumbnails copy the Group's rendered
        // texture (option (a): no readback, no isolated state), and the
        // snapshot must not outlive the Group — a Scene apply prunes the old
        // Groups and the monitor goes with them, so no texture leaks across
        // applies or crossfades.
        let Some(engine) = try_engine() else {
            return;
        };
        let mut compositor = Compositor::new(&engine.device, &engine.queue);
        compositor.resize(SIZE, SIZE);

        let state = invert_state(1.0);
        compositor
            .render_frame(&state, &frame_info())
            .expect("frame renders");

        assert!(
            compositor.refresh_row_monitor("group-a"),
            "the live group's texture is copied into its monitor"
        );
        assert!(compositor.row_monitor_view("group-a").is_some());
        assert!(
            !compositor.refresh_row_monitor("definitely-not-a-group"),
            "a Group with no rendered texture has nothing to copy"
        );
        assert!(
            compositor
                .row_monitor_view("definitely-not-a-group")
                .is_none()
        );

        // A frame whose state no longer holds the group prunes it; the
        // monitor snapshot is dropped with the Group's own texture.
        compositor
            .render_frame(&EngineState::new(), &frame_info())
            .expect("empty frame renders");
        assert!(
            compositor.row_monitor_view("group-a").is_none(),
            "the prune drops the stale monitor with its Group"
        );
    }

    /// [`isf_module`] with a category in the meta, so the compositor's
    /// heavy/light classification sees what the registry would produce.
    fn isf_module_cat(module_id: &str, name: &str, props: Value, category: &str) -> ModuleInstance {
        serde_json::from_value(json!({
            "$id": module_id,
            "$moduleName": name,
            "meta": {
                "name": name,
                "type": "isf",
                "enabled": true,
                "alpha": 1.0,
                "compositeOperation": "normal",
                "category": category,
            },
            "props": props,
            "data": {}
        }))
        .expect("ISF module decodes")
    }

    fn isf_state_cat(modules: &[(&str, &str, Value, &str)]) -> EngineState {
        let ids: Vec<&str> = modules.iter().map(|(id, _, _, _)| *id).collect();
        let mut state = EngineState::new();
        state.groups.push(group_with(
            "group-a",
            "Effects",
            &ids,
            GROUP_ENABLED,
            1.0,
            true,
            true,
            json!(-1),
        ));
        for (id, name, props, category) in modules {
            state.modules.insert(
                id.to_string(),
                isf_module_cat(id, name, props.clone(), category),
            );
        }
        state
    }

    #[test]
    fn render_scale_keeps_main_at_output_size_and_heavy_targets_follow_it() {
        let Some(engine) = try_engine() else {
            return;
        };
        let Some(registry) = corpus_registry() else {
            return;
        };
        let mut compositor = isf_compositor(engine, registry);

        let state =
            isf_state_cat(&[("module-a", "digital-crystal-tunnel", json!({}), "3d-scenes")]);
        compositor.set_render_scale(1.0);
        compositor
            .render_frame(&state, &frame_info())
            .expect("frame renders at full size");
        // The main texture is the output resolution, always; the internal
        // resolution preference only shrinks the heavy modules that draw it.
        assert_eq!(compositor.main_texture_size(), (SIZE, SIZE));
        assert_eq!(
            compositor.module_target_size(&state.modules["module-a"]),
            (SIZE, SIZE)
        );

        compositor.set_render_scale(0.5);
        compositor
            .render_frame(&state, &frame_info())
            .expect("frame renders at half size");
        // The main texture is still the output resolution (light modules and
        // the light Group canvas stay full-res), but the heavy ISF module
        // renders at half and the frame graph stretches it into the Group.
        assert_eq!(compositor.main_texture_size(), (SIZE, SIZE));
        assert_eq!(
            compositor.module_target_size(&state.modules["module-a"]),
            (SIZE / 2, SIZE / 2)
        );
        let pixels = compositor.read_main_rgba8().expect("main reads back");
        assert_eq!(
            pixels.len(),
            SIZE as usize * SIZE as usize * 4,
            "read_main_rgba8 returns one RGBA8 pixel per texel of the output texture"
        );

        compositor.set_render_scale(1.0);
        compositor
            .render_frame(&state, &frame_info())
            .expect("frame renders at full size again");
        assert_eq!(compositor.main_texture_size(), (SIZE, SIZE));
    }

    #[test]
    fn a_point10_scene_renders_at_the_quality_setting_unless_it_opts_out() {
        let Some(engine) = try_engine() else {
            return;
        };
        let mut compositor = Compositor::new(&engine.device, &engine.queue);
        compositor.resize(SIZE, SIZE);
        compositor.set_render_scale(0.5);

        for (name, quality, expected) in [
            ("Point10 Smoke Room", "global", SIZE / 2),
            ("Point10 Smoke Room", "full", SIZE),
            ("Point10 Smoke Room", "balanced", (SIZE * 3) / 4),
            ("Point10 Waveform", "global", SIZE / 2),
            ("Point10 Waveform", "performance", SIZE / 2),
        ] {
            let module = point10_module("module-a", name, json!({ "quality": quality }));
            assert_eq!(
                compositor.module_target_size(&module),
                (expected, expected),
                "{name} at quality {quality}"
            );
        }
    }

    /// At the default `quality: "global"` prop, every Point10 scene must
    /// follow the compositor's global render scale — including the scenes
    /// historically whitelisted as "full quality". Only an explicit
    /// per-module override may pin a different resolution.
    #[test]
    fn point10_scenes_follow_global_quality_at_the_default_prop() {
        let Some(engine) = try_engine() else {
            return;
        };
        let mut compositor = Compositor::new(&engine.device, &engine.queue);
        compositor.resize(SIZE, SIZE);
        compositor.set_render_scale(0.5);

        for name in [
            "Point10 Earth",
            "Point10 Sun",
            "Point10 Waveform",
            "Point10 Particle Field",
            "Point10 Spiral Particles",
            "Point10 Chromatic Line",
            "Point10 Chromatic Wave",
            "Point10 The Cave",
            // Heavy control: already followed the global setting before the fix.
            "Point10 Smoke Room",
        ] {
            let module = point10_module("module-a", name, json!({ "quality": "global" }));
            assert_eq!(
                compositor.module_target_size(&module),
                (SIZE / 2, SIZE / 2),
                "{name} at the default quality must render at the global half scale"
            );
        }
    }

    #[test]
    fn render_scale_is_clamped_to_the_admitted_range() {
        let Some(engine) = try_engine() else {
            return;
        };
        let mut compositor = Compositor::new(&engine.device, &engine.queue);
        compositor.set_render_scale(4.0);
        assert_eq!(compositor.render_scale(), 1.0);
        compositor.set_render_scale(0.05);
        assert_eq!(compositor.render_scale(), 0.25);
        compositor.set_render_scale(f32::NAN);
        assert_eq!(compositor.render_scale(), 1.0);
        compositor.set_render_scale(f32::INFINITY);
        assert_eq!(compositor.render_scale(), 1.0);
    }

    #[test]
    fn module_alpha_scales_the_composite() {
        let Some(engine) = try_engine() else {
            return;
        };
        let mut compositor = Compositor::new(&engine.device, &engine.queue);
        compositor.resize(SIZE, SIZE);

        compositor
            .render_frame(&invert_state(0.5), &frame_info())
            .expect("frame renders");

        let pixels = compositor.read_main_rgba8().expect("main reads back");
        // Opaque white at globalAlpha 0.5 over transparent black: premultiplied
        // (0.5, 0.5, 0.5, 0.5) -> every channel 128.
        assert_pixels_close(&pixels, [128, 128, 128, 128], 2, "module alpha 0.5");
    }

    /// The Module Inspector commits `modules/UPDATE_ACTIVE_MODULE_META`; the
    /// engine must store it *and* the live compositor must consume it. Alpha
    /// 0.5 halves the module's contribution (opaque white → premultiplied
    /// 128) and `enabled: false` skips the draw entirely.
    #[test]
    fn inspector_meta_mutations_reach_the_compositor() {
        let Some(engine) = try_engine() else {
            return;
        };
        let (mut store, module_id) = store_with_invert_module();
        let mut compositor = Compositor::new(&engine.device, &engine.queue);
        compositor.resize(SIZE, SIZE);

        // New modules start disabled (JS `modules.js:345`), so the inspector's
        // Enable checkbox is what makes the module draw at all.
        store
            .dispatch(
                "modules/UPDATE_ACTIVE_MODULE_META",
                json!({"id": module_id, "metaKey": "enabled", "data": true}),
            )
            .expect("enabled mutation dispatches");
        compositor
            .render_frame(store.state(), &frame_info())
            .expect("frame renders");
        let pixels = compositor.read_main_rgba8().expect("main reads back");
        assert_pixels_close(&pixels, [255, 255, 255, 255], 2, "enabled + alpha 1");

        store
            .dispatch(
                "modules/UPDATE_ACTIVE_MODULE_META",
                json!({"id": module_id, "metaKey": "alpha", "data": 0.5}),
            )
            .expect("alpha mutation dispatches");
        compositor
            .render_frame(store.state(), &frame_info())
            .expect("frame renders");
        let pixels = compositor.read_main_rgba8().expect("main reads back");
        assert_pixels_close(&pixels, [128, 128, 128, 128], 2, "inspector alpha 0.5");

        store
            .dispatch(
                "modules/UPDATE_ACTIVE_MODULE_META",
                json!({"id": module_id, "metaKey": "enabled", "data": false}),
            )
            .expect("enabled mutation dispatches");
        compositor
            .render_frame(store.state(), &frame_info())
            .expect("frame renders");
        let pixels = compositor.read_main_rgba8().expect("main reads back");
        assert_pixels_close(&pixels, [0, 0, 0, 0], 1, "disabled module is skipped");
    }

    #[test]
    fn read_frame_at_returns_the_requested_small_frame() {
        let Some(engine) = try_engine() else {
            return;
        };
        let mut compositor = Compositor::new(&engine.device, &engine.queue);
        compositor.resize(SIZE, SIZE);
        compositor
            .render_frame(&invert_state(1.0), &frame_info())
            .expect("frame renders");

        let frame = compositor
            .read_frame_at(8, 4)
            .expect("sized read-back succeeds")
            .expect("a frame is returned");
        assert_eq!(
            frame.len(),
            8 * 4 * 4,
            "only the requested size is returned"
        );
        assert!(
            frame.as_chunks::<4>().0.iter().all(|pixel| pixel[0] >= 250
                && pixel[1] >= 250
                && pixel[2] >= 250
                && pixel[3] == 255),
            "downsampled pixels stay white and alpha is flattened opaque"
        );

        assert!(
            compositor
                .read_frame_at(0, 4)
                .expect("empty read")
                .is_none(),
            "a zero edge is not a capture request"
        );
    }

    #[test]
    fn preview_reads_back_a_downsampled_frame() {
        let Some(engine) = try_engine() else {
            return;
        };
        let mut compositor = Compositor::new(&engine.device, &engine.queue);
        compositor.resize(SIZE, SIZE);
        compositor
            .render_frame(&invert_state(1.0), &frame_info())
            .expect("frame renders");

        let path = std::env::temp_dir().join(format!(
            "modv-app-preview-test-{}-{}.bin",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let mut ring = PreviewRing::create(Some(path), 3, PREVIEW_WIDTH, PREVIEW_HEIGHT)
            .expect("preview ring is created");
        let slot_bytes = ring.handshake()["slotBytes"]
            .as_u64()
            .expect("handshake carries slotBytes") as usize;
        let frame = compositor
            .read_preview(&mut ring)
            .expect("preview read-back succeeds")
            .expect("a frame is published");
        assert_eq!(frame.width, PREVIEW_WIDTH);
        assert_eq!(frame.height, PREVIEW_HEIGHT);

        let (header, pixels) = PreviewRing::read_slot(ring.path(), slot_bytes, frame.slot)
            .expect("slot reads")
            .expect("slot holds a consistent frame");
        assert_eq!(header.width, PREVIEW_WIDTH);
        assert_eq!(pixels.len(), (PREVIEW_WIDTH * PREVIEW_HEIGHT * 4) as usize);
        let first = &pixels[0..4];
        assert!(first[0] >= 250 && first[1] >= 250 && first[2] >= 250 && first[3] >= 250);
    }

    /// Create a ring, publish the current main texture into it and return the
    /// slot's tightly packed RGBA8 pixels.
    fn preview_pixels(compositor: &mut Compositor) -> Vec<u8> {
        let path = std::env::temp_dir().join(format!(
            "modv-app-preview-flatten-{}-{}.bin",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let mut ring = PreviewRing::create(Some(path), 3, PREVIEW_WIDTH, PREVIEW_HEIGHT)
            .expect("preview ring is created");
        let slot_bytes = ring.handshake()["slotBytes"]
            .as_u64()
            .expect("handshake carries slotBytes") as usize;
        let frame = compositor
            .read_preview(&mut ring)
            .expect("preview read-back succeeds")
            .expect("a frame is published");
        let (_, pixels) = PreviewRing::read_slot(ring.path(), slot_bytes, frame.slot)
            .expect("slot reads")
            .expect("slot holds a consistent frame");
        pixels
    }

    /// The engine's presented output is opaque: transparent main pixels become
    /// black in the VMP1 preview (the panel's 2D canvas is not a window onto
    /// the app background). Premultiplied semi-transparent pixels flatten onto
    /// the same black, so alpha 0.5 white arrives as 128 with alpha 255.
    #[test]
    fn preview_ring_flattens_transparency_onto_opaque_black() {
        let Some(engine) = try_engine() else {
            return;
        };
        let mut compositor = Compositor::new(&engine.device, &engine.queue);
        compositor.resize(SIZE, SIZE);
        compositor
            .render_frame(&EngineState::new(), &frame_info())
            .expect("empty frame renders");
        let pixels = preview_pixels(&mut compositor);
        assert_eq!(pixels.len(), (PREVIEW_WIDTH * PREVIEW_HEIGHT * 4) as usize);
        assert!(
            pixels
                .as_chunks::<4>()
                .0
                .iter()
                .all(|pixel| pixel == &[0, 0, 0, 255]),
            "an empty (transparent) frame must preview as opaque black"
        );

        compositor
            .render_frame(&invert_state(0.5), &frame_info())
            .expect("half-alpha frame renders");
        let pixels = preview_pixels(&mut compositor);
        let first = &pixels[0..4];
        for (channel, expected) in [128_u8, 128, 128, 255].iter().enumerate() {
            assert!(
                (first[channel] as i16 - *expected as i16).abs() <= 2,
                "premultiplied 0.5 white must preview as opaque 128 grey, got {first:?}"
            );
        }
    }

    /// `present` clears the surface to opaque black before the premultiplied
    /// main blit, so the window never shows a transparent (desktop/white)
    /// background behind alpha-0 pixels.
    #[test]
    fn present_upscales_the_main_texture_to_the_target() {
        // Regression: PRESENT_WGSL sampled the main texture with
        // `position.xy / textureDimensions`, i.e. in units relative to the
        // *texture* rather than the *target*. At render scale < 1.0 the
        // swapchain is bigger than the main texture, uv ran past 1 and the
        // clamp sampler smeared the right/bottom edges while the actual
        // image sat in the top-left quarter.
        let Some(engine) = try_engine() else {
            return;
        };
        const HALF: u32 = SIZE / 2;
        let mut compositor = Compositor::new(&engine.device, &engine.queue);
        compositor.resize(HALF, HALF);
        compositor
            .render_frame(&invert_state(1.0), &frame_info())
            .expect("frame renders");
        assert_eq!(compositor.main_texture_size(), (HALF, HALF));

        // A 2×2-texel white block so bilinear interpolation at exactly 2×
        // upscale has interior target pixels sampling fully inside the
        // marker; where it lands distinguishes a stretch from a 1:1 blit.
        let mut pixels = vec![0u8; (HALF * HALF * 4) as usize];
        let main = compositor.main.as_ref().expect("main exists after a frame");
        let (block_x, block_y) = (HALF - 5, HALF - 5);
        for dy in 0..2u32 {
            for dx in 0..2u32 {
                let index = (((block_y + dy) * HALF + block_x + dx) * 4) as usize;
                pixels[index..index + 4].copy_from_slice(&[255, 255, 255, 255]);
            }
        }
        engine.queue.write_texture(
            wgpu::TexelCopyTextureInfo {
                texture: &main.texture,
                mip_level: 0,
                origin: wgpu::Origin3d::ZERO,
                aspect: wgpu::TextureAspect::All,
            },
            &pixels,
            wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(HALF * 4),
                rows_per_image: Some(HALF),
            },
            wgpu::Extent3d {
                width: HALF,
                height: HALF,
                depth_or_array_layers: 1,
            },
        );

        let target = create_output_texture(&engine.device, "present-target", SIZE, SIZE);
        let view = target
            .texture
            .create_view(&wgpu::TextureViewDescriptor::default());
        let mut encoder = engine
            .device
            .create_command_encoder(&wgpu::CommandEncoderDescriptor {
                label: Some("present-upscale-test"),
            });
        compositor.present(&mut encoder, &view, wgpu::TextureFormat::Rgba8Unorm);
        engine.queue.submit(Some(encoder.finish()));

        let pixels = read_back_texture(&engine.device, &engine.queue, &target.texture, SIZE, SIZE)
            .expect("present target reads back");
        // Correct upscale: the marker texel sits at the centre of the
        // bottom-right quarter, i.e. around (3/4, 3/4) of the target.
        let lit = |x: i32, y: i32| -> [u8; 4] {
            let index = ((y * SIZE as i32 + x) * 4) as usize;
            [
                pixels[index],
                pixels[index + 1],
                pixels[index + 2],
                pixels[index + 3],
            ]
        };
        let lit_in_region = |x0: i32, y0: i32, x1: i32, y1: i32| -> usize {
            let mut count = 0usize;
            for y in y0..y1 {
                for x in x0..x1 {
                    if lit(x, y).iter().all(|channel| *channel > 200) {
                        count += 1;
                    }
                }
            }
            count
        };
        let centre = lit_in_region(
            (SIZE * 11 / 16) as i32,
            (SIZE * 11 / 16) as i32,
            SIZE as i32,
            SIZE as i32,
        );
        let quarter = lit_in_region(0, 0, (SIZE / 2) as i32, (SIZE / 2) as i32);
        assert!(
            centre > 0,
            "the marker should land in the bottom-right quarter when the main texture is stretched to the target (found {centre} lit pixels)"
        );
        assert_eq!(
            quarter, 0,
            "no marker pixels in the top-left quarter; the present must stretch the main texture, not blit it 1:1 anchored at the origin"
        );
    }

    #[test]
    fn present_flattens_transparency_onto_opaque_black() {
        let Some(engine) = try_engine() else {
            return;
        };
        let mut compositor = Compositor::new(&engine.device, &engine.queue);
        compositor.resize(SIZE, SIZE);
        compositor
            .render_frame(&EngineState::new(), &frame_info())
            .expect("empty frame renders");

        let target = create_output_texture(&engine.device, "present-target", SIZE, SIZE);
        let view = target
            .texture
            .create_view(&wgpu::TextureViewDescriptor::default());
        let mut encoder = engine
            .device
            .create_command_encoder(&wgpu::CommandEncoderDescriptor {
                label: Some("present-test"),
            });
        compositor.present(&mut encoder, &view, wgpu::TextureFormat::Rgba8Unorm);
        engine.queue.submit(Some(encoder.finish()));

        let pixels = read_back_texture(&engine.device, &engine.queue, &target.texture, SIZE, SIZE)
            .expect("present target reads back");
        assert_pixels_close(&pixels, [0, 0, 0, 255], 1, "presented empty main");
    }

    /// The output window's swapchain is normally sRGB (see
    /// `modv_render::surface`). Main holds display-referred, canvas-compatible
    /// values, and egui's gamma-aware native-texture path shows them unchanged
    /// in the LIVE OUTPUT panel. The present blit must therefore linearise
    /// before writing into an sRGB target; passing the value through raw makes
    /// the hardware apply a second sRGB encode and the output window renders
    /// brighter than the panel.
    #[test]
    fn present_srgb_target_shows_the_same_values_as_the_live_preview() {
        let Some(engine) = try_engine() else {
            return;
        };
        let mut compositor = Compositor::new(&engine.device, &engine.queue);
        compositor.resize(SIZE, SIZE);
        compositor
            .render_frame(&invert_state(0.5), &frame_info())
            .expect("half-alpha frame renders");

        // The sRGB target is what the output window normally gets; Unorm is
        // the fallback when no sRGB surface format is offered and must stay a
        // pass-through (a blanket decode would darken it).
        for format in [
            wgpu::TextureFormat::Rgba8UnormSrgb,
            wgpu::TextureFormat::Rgba8Unorm,
        ] {
            let target = engine.device.create_texture(&wgpu::TextureDescriptor {
                label: Some("present-target"),
                size: wgpu::Extent3d {
                    width: SIZE,
                    height: SIZE,
                    depth_or_array_layers: 1,
                },
                mip_level_count: 1,
                sample_count: 1,
                dimension: wgpu::TextureDimension::D2,
                format,
                usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
                view_formats: &[],
            });
            let view = target.create_view(&wgpu::TextureViewDescriptor::default());
            let mut encoder =
                engine
                    .device
                    .create_command_encoder(&wgpu::CommandEncoderDescriptor {
                        label: Some("present-test"),
                    });
            compositor.present(&mut encoder, &view, format);
            engine.queue.submit(Some(encoder.finish()));

            let pixels = read_back_texture(&engine.device, &engine.queue, &target, SIZE, SIZE)
                .expect("present target reads back");
            // Premultiplied 0.5 white flattened onto the opaque black clear is
            // 128 grey. Raw pass-through into an sRGB target stores ~188; a
            // blind decode into a non-sRGB target stores ~55.
            assert_pixels_close(
                &pixels,
                [128, 128, 128, 255],
                2,
                &format!("presented 0.5 white on a {format:?} target"),
            );
        }
    }

    #[test]
    fn transition_capture_lifecycle_follows_the_output_size() {
        let Some(engine) = try_engine() else {
            return;
        };
        let mut compositor = Compositor::new(&engine.device, &engine.queue);
        assert!(
            !compositor.capture_transition_source(),
            "nothing to capture before the first frame"
        );

        compositor.resize(SIZE, SIZE);
        compositor
            .render_frame(&invert_state(1.0), &frame_info())
            .expect("outgoing frame renders");
        assert!(compositor.capture_transition_source(), "main captures");
        assert!(compositor.has_transition_capture());

        compositor.clear_transition_capture();
        assert!(!compositor.has_transition_capture());

        assert!(compositor.capture_transition_source());
        compositor.resize(SIZE * 2, SIZE * 2);
        assert!(
            !compositor.has_transition_capture(),
            "a resized output invalidates the captured frame"
        );
    }

    #[test]
    fn shader_transition_mixes_the_captured_frame_with_the_incoming_scene() {
        let Some(engine) = try_engine() else {
            return;
        };
        let mut compositor = Compositor::new(&engine.device, &engine.queue);
        compositor.resize(SIZE, SIZE);
        compositor
            .render_frame(&invert_state(1.0), &frame_info())
            .expect("outgoing frame renders");
        assert!(compositor.capture_transition_source());

        let incoming = EngineState::new();
        let mut frame = frame_info();
        frame.scene_transition = Some(SceneTransitionInfo {
            effect: TransitionEffect::Crossfade,
            progress: 0.0,
            from_groups: vec!["group-a".to_string()],
        });
        compositor
            .render_frame(&incoming, &frame)
            .expect("progress 0 renders");
        let pixels = compositor.read_main_rgba8().expect("main reads back");
        assert_pixels_close(
            &pixels,
            [255, 255, 255, 255],
            2,
            "progress 0 is the outgoing frame",
        );

        frame
            .scene_transition
            .as_mut()
            .expect("transition")
            .progress = 0.5;
        compositor
            .render_frame(&incoming, &frame)
            .expect("progress 0.5 renders");
        let pixels = compositor.read_main_rgba8().expect("main reads back");
        // smoothstep(0.5) = 0.5: white mixed half-way with transparent black.
        assert_pixels_close(&pixels, [128, 128, 128, 128], 3, "half-way crossfade");

        frame
            .scene_transition
            .as_mut()
            .expect("transition")
            .progress = 1.0;
        compositor
            .render_frame(&incoming, &frame)
            .expect("progress 1 renders");
        let pixels = compositor.read_main_rgba8().expect("main reads back");
        assert_pixels_close(&pixels, [0, 0, 0, 0], 1, "progress 1 is the incoming scene");
    }

    #[test]
    fn isf_transition_renders_the_captured_frame_through_the_incoming_scene() {
        let Some(engine) = try_engine() else {
            return;
        };
        let dir = std::env::temp_dir().join(format!(
            "modv-isf-transition-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|elapsed| elapsed.as_nanos())
                .unwrap_or(0)
        ));
        std::fs::create_dir_all(&dir).expect("temp ISF directory");
        std::fs::write(
            dir.join("Scene Fade.fs"),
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
        let registry = Arc::new(ModuleRegistry::build(Some(&dir)));
        let effect = TransitionEffect::from_name("Scene Fade", &registry)
            .expect("the shader is transition-shaped");
        let mut compositor = isf_compositor(engine, Arc::clone(&registry));

        // The outgoing Scene is opaque white; the incoming Scene is empty
        // (transparent), exactly like the VmodV crossfade test.
        compositor
            .render_frame(&invert_state(1.0), &frame_info())
            .expect("outgoing frame renders");
        assert!(compositor.capture_transition_source());

        let incoming = EngineState::new();
        let mut frame = frame_info();
        frame.scene_transition = Some(SceneTransitionInfo {
            effect,
            progress: 0.0,
            from_groups: vec!["group-a".to_string()],
        });
        compositor
            .render_frame(&incoming, &frame)
            .expect("progress 0 renders");
        let pixels = compositor.read_main_rgba8().expect("main reads back");
        assert_pixels_close(
            &pixels,
            [255, 255, 255, 255],
            2,
            "the ISF transition shows startImage at progress 0",
        );

        frame
            .scene_transition
            .as_mut()
            .expect("transition")
            .progress = 0.5;
        compositor
            .render_frame(&incoming, &frame)
            .expect("progress 0.5 renders");
        let pixels = compositor.read_main_rgba8().expect("main reads back");
        assert_pixels_close(
            &pixels,
            [128, 128, 128, 128],
            3,
            "the ISF transition mixes endImage in at progress 0.5",
        );

        frame
            .scene_transition
            .as_mut()
            .expect("transition")
            .progress = 1.0;
        compositor
            .render_frame(&incoming, &frame)
            .expect("progress 1 renders");
        let pixels = compositor.read_main_rgba8().expect("main reads back");
        assert_pixels_close(
            &pixels,
            [0, 0, 0, 0],
            1,
            "the ISF transition shows endImage at progress 1",
        );

        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn gallery_group_never_reaches_the_main_texture() {
        let Some(engine) = try_engine() else {
            return;
        };
        let mut compositor = Compositor::new(&engine.device, &engine.queue);
        compositor.resize(SIZE, SIZE);

        let mut state = invert_state(1.0);
        // Rename the group to the Gallery name: its module must not render and
        // its canvas must not composite to main.
        state.groups[0].name = GALLERY_GROUP_NAME.to_string();
        compositor
            .render_frame(&state, &frame_info())
            .expect("frame renders");

        let pixels = compositor.read_main_rgba8().expect("main reads back");
        assert_pixels_close(&pixels, [0, 0, 0, 0], 0, "gallery group is inert");
    }

    #[test]
    fn blend_tokens_map_and_unknown_tokens_are_rejected() {
        assert_eq!(parse_blend_mode("multiply"), Ok(RenderBlendMode::Multiply));
        assert_eq!(parse_blend_mode("screen"), Ok(RenderBlendMode::Screen));
        assert_eq!(
            parse_blend_mode("source-over"),
            Ok(RenderBlendMode::SourceOver)
        );
        assert_eq!(parse_blend_mode("normal"), Ok(RenderBlendMode::Normal));
        assert_eq!(
            parse_blend_mode("definitely-not-a-blend"),
            Err("definitely-not-a-blend".to_string())
        );
    }

    #[test]
    fn prop_lanes_follow_the_registry_declaration_order() {
        let registry = all_modules();
        let wobble = registry
            .iter()
            .find(|module| module.name == "Wobble")
            .expect("Wobble is registered");
        // Wobble declares `strength` then `size`.
        let props = json!({"strength": 0.02, "size": 7.0});
        let slots = encode_props(wobble, &props);
        assert_eq!(slots.floats, vec![0.02_f32, 7.0_f32]);

        // Missing values fall back to the declared default.
        let slots = encode_props(wobble, &json!({}));
        assert_eq!(slots.floats, vec![0.001_f32, 1.0_f32]);
    }

    // ————————————————— 2D module path —————————————————

    /// A group holding `module_ids`, all render flags explicit.
    #[allow(clippy::too_many_arguments)]
    fn group_with(
        id: &str,
        name: &str,
        module_ids: &[&str],
        enabled: i64,
        alpha: f64,
        clearing: bool,
        inherit: bool,
        inherit_from: Value,
    ) -> Group {
        serde_json::from_value(json!({
            "id": id,
            "name": name,
            "hidden": false,
            "modules": module_ids,
            "enabled": enabled,
            "alpha": alpha,
            "inherit": inherit,
            "inheritFrom": inherit_from,
            "pipeline": false,
            "clearing": clearing,
            "compositeOperation": "normal"
        }))
        .expect("group decodes")
    }

    /// A 2D module record (`meta.type == "2d"`).
    fn two_d_module(module_id: &str, name: &str, props: Value) -> ModuleInstance {
        serde_json::from_value(json!({
            "$id": module_id,
            "$moduleName": name,
            "meta": {
                "name": name,
                "type": "2d",
                "enabled": true,
                "alpha": 1.0,
                "compositeOperation": "normal"
            },
            "props": props,
            "data": {}
        }))
        .expect("2D module decodes")
    }

    fn lit_pixels(pixels: &[u8]) -> usize {
        pixels
            .as_chunks::<4>()
            .0
            .iter()
            .filter(|pixel| pixel[3] > 0)
            .count()
    }

    /// A `Ball` 2D module with the prop shape the 2D-inheritance tests use:
    /// `color.value` is the resolved palette entry, here a flat `[r, g, b]`.
    fn ball_module(module_id: &str, color: [f64; 3]) -> ModuleInstance {
        two_d_module(
            module_id,
            "Ball",
            json!({
                "amount": 12,
                "speed": 2.0,
                "wrap": false,
                "size": 4,
                "intensity": 15,
                "soundType": false,
                "color": { "value": color },
            }),
        )
    }

    /// Lit pixels whose red channel dominates the green/blue channels.
    fn red_dominant_pixels(pixels: &[u8]) -> usize {
        pixels
            .as_chunks::<4>()
            .0
            .iter()
            .filter(|pixel| {
                pixel[0] > 40
                    && pixel[0] > pixel[1].saturating_add(40)
                    && pixel[0] > pixel[2].saturating_add(40)
            })
            .count()
    }

    /// Lit pixels whose green channel dominates the red/blue channels.
    fn green_dominant_pixels(pixels: &[u8]) -> usize {
        pixels
            .as_chunks::<4>()
            .0
            .iter()
            .filter(|pixel| {
                pixel[1] > 40
                    && pixel[1] > pixel[0].saturating_add(40)
                    && pixel[1] > pixel[2].saturating_add(40)
            })
            .count()
    }

    fn read_group_texture(compositor: &Compositor, group_id: &str) -> Vec<u8> {
        let texture = compositor
            .surfaces
            .get(&group_texture_id(group_id))
            .expect("the group rendered a texture");
        read_back_texture(&compositor.device, &compositor.queue, texture, SIZE, SIZE)
            .expect("group texture reads back")
    }

    #[test]
    fn two_d_module_renders_through_the_canvas_facade() {
        let Some(engine) = try_engine() else {
            return;
        };
        let mut compositor = Compositor::new(&engine.device, &engine.queue);
        compositor.resize(SIZE, SIZE);

        let mut state = EngineState::new();
        state.groups.push(group_with(
            "group-a",
            "Effects",
            &["module-a"],
            GROUP_ENABLED,
            1.0,
            true,
            true,
            json!(-1),
        ));
        state.modules.insert(
            "module-a".to_string(),
            two_d_module(
                "module-a",
                "Ball",
                json!({
                    // A resolved palette value so the balls are opaque white
                    // (`props.color.value`; the module falls back to the raw
                    // palette's first entry otherwise).
                    "amount": 12,
                    "speed": 2.0,
                    "wrap": false,
                    "size": 4,
                    "intensity": 15,
                    "soundType": false,
                    "color": { "value": [255.0, 255.0, 255.0] },
                }),
            ),
        );

        compositor
            .render_frame(&state, &frame_info())
            .expect("frame renders");

        let pixels = compositor.read_main_rgba8().expect("main reads back");
        let lit = lit_pixels(&pixels);
        assert!(lit > 0, "Ball drew nothing through the 2D canvas path");
        assert!(
            compositor.two_d.contains_key("module-a"),
            "the 2D instance is kept per module id"
        );

        // `reset` drops the 2D instances and canvases with the rest of the
        // GPU state.
        compositor.reset();
        assert!(compositor.two_d.is_empty());
    }

    #[test]
    fn two_d_group_inheritance_carries_the_previous_group_pixels() {
        let Some(engine) = try_engine() else {
            return;
        };
        let mut compositor = Compositor::new(&engine.device, &engine.queue);
        compositor.resize(SIZE, SIZE);

        let mut state = EngineState::new();
        state.groups.push(group_with(
            "group-a",
            "Effects",
            &["module-a"],
            GROUP_ENABLED,
            1.0,
            true,
            true,
            json!(-1),
        ));
        // The second group clears, inherits the first and draws nothing of its
        // own (`Texture 2D` without an input texture is a no-op), so whatever
        // lands on its target came through inheritance (`loop.js:338-379`).
        state.groups.push(group_with(
            "group-b",
            "Foreground",
            &["module-b"],
            GROUP_ENABLED,
            1.0,
            true,
            true,
            json!(-1),
        ));
        state.modules.insert(
            "module-a".to_string(),
            two_d_module(
                "module-a",
                "Ball",
                json!({
                    "amount": 12,
                    "speed": 2.0,
                    "wrap": false,
                    "size": 4,
                    "intensity": 15,
                    "soundType": false,
                    "color": { "value": [255.0, 255.0, 255.0] },
                }),
            ),
        );
        state.modules.insert(
            "module-b".to_string(),
            two_d_module("module-b", "Texture 2D", json!({})),
        );

        compositor
            .render_frame(&state, &frame_info())
            .expect("frame renders");

        let first = read_group_texture(&compositor, "group-a");
        let second = read_group_texture(&compositor, "group-b");
        assert!(lit_pixels(&first) > 0, "the first group drew nothing");
        assert!(
            lit_pixels(&second) > 0,
            "the second group inherited nothing from the first"
        );
        assert_eq!(
            lit_pixels(&first),
            lit_pixels(&second),
            "inheriting at alpha 1 copies the first group's pixels exactly"
        );
    }

    /// Three-group layout for the `inheritFrom` targets: `Background` draws a
    /// red `Ball`, `Foreground` draws a green `Ball`, and `Effects` clears and
    /// draws a no-op `Texture 2D` — so the Effects Group's texture is pure
    /// inheritance, as the guard tests around `loop.js:338-379` assume.
    fn composition_layout(fx_inherit_from: Value) -> EngineState {
        let mut state = EngineState::new();
        state.groups.push(group_with(
            "group-bg",
            "Background",
            &["module-bg"],
            GROUP_ENABLED,
            1.0,
            true,
            false,
            json!(-1),
        ));
        state.groups.push(group_with(
            "group-fg",
            "Foreground",
            &["module-fg"],
            GROUP_ENABLED,
            1.0,
            true,
            false,
            json!(-1),
        ));
        state.groups.push(group_with(
            "group-fx",
            "Effects",
            &["module-fx"],
            GROUP_ENABLED,
            1.0,
            true,
            true,
            fx_inherit_from,
        ));
        state.modules.insert(
            "module-bg".to_string(),
            ball_module("module-bg", [255.0, 0.0, 0.0]),
        );
        state.modules.insert(
            "module-fg".to_string(),
            ball_module("module-fg", [0.0, 255.0, 0.0]),
        );
        state.modules.insert(
            "module-fx".to_string(),
            two_d_module("module-fx", "Texture 2D", json!({})),
        );
        state
    }

    #[test]
    fn composition_inherit_sees_all_earlier_groups_when_foreground_does_not_inherit() {
        let Some(engine) = try_engine() else {
            return;
        };
        let mut compositor = Compositor::new(&engine.device, &engine.queue);
        compositor.resize(SIZE, SIZE);

        let state = composition_layout(json!("vmodv:composition"));
        compositor
            .render_frame(&state, &frame_info())
            .expect("frame renders");

        let fx = read_group_texture(&compositor, "group-fx");
        assert!(
            red_dominant_pixels(&fx) > 0,
            "Effects did not see the red Background pixels"
        );
        assert!(
            green_dominant_pixels(&fx) > 0,
            "Effects did not see the green Foreground pixels"
        );

        let fg = read_group_texture(&compositor, "group-fg");
        assert!(
            green_dominant_pixels(&fg) > 0,
            "the Foreground drew its green Ball"
        );
        assert_eq!(
            red_dominant_pixels(&fg),
            0,
            "the Foreground must not inherit the Background's red pixels"
        );
    }

    #[test]
    fn previous_inherit_still_copies_only_the_immediate_group() {
        // The `-1` target is unchanged: the Effects Group copies the
        // immediate (Foreground) canvas, not the Background's.
        let Some(engine) = try_engine() else {
            return;
        };
        let mut compositor = Compositor::new(&engine.device, &engine.queue);
        compositor.resize(SIZE, SIZE);

        let state = composition_layout(json!(-1));
        compositor
            .render_frame(&state, &frame_info())
            .expect("frame renders");

        let fx = read_group_texture(&compositor, "group-fx");
        assert!(
            green_dominant_pixels(&fx) > 0,
            "the previous-Group target must inherit the immediate Foreground"
        );
        assert_eq!(
            red_dominant_pixels(&fx),
            0,
            "numeric -1 inherits only the previous Group"
        );
    }

    /// Screenshot regression: the live Vec order is `[InGlass(row 0),
    /// New Group(unstamped), Circular Screen(row 2), Background(row 0)]`
    /// because `createGroup` pushes unstamped and `^`/`v` (`orderByIds`)
    /// reorder the Vec without stamping rows, while the Groups pane
    /// displays by effective layer. Render/inherit order must follow the
    /// displayed layers, so `Background` inherits only `InGlass` — never
    /// the `New Group`/`Circular Screen` chain ahead of it in the Vec
    /// (which put the iq tunnel under the Caustic Observatory group).
    #[test]
    fn previous_inherit_follows_effective_layers_not_vec_position() {
        let Some(engine) = try_engine() else {
            return;
        };
        let mut compositor = Compositor::new(&engine.device, &engine.queue);
        compositor.resize(SIZE, SIZE);

        let mut in_glass = group_with(
            "group-ig",
            "InGlass",
            &["module-ig"],
            GROUP_ENABLED,
            1.0,
            true,
            false,
            json!(-1),
        );
        in_glass.scene_row = Some(0);
        let new_group = group_with(
            "group-ng",
            "New Group",
            &["module-ng"],
            GROUP_ENABLED,
            1.0,
            true,
            true,
            json!(-1),
        );
        let mut circular = group_with(
            "group-circ",
            "Circular Screen",
            &["module-circ"],
            GROUP_ENABLED,
            1.0,
            true,
            true,
            json!(-1),
        );
        circular.scene_row = Some(2);
        let mut background = group_with(
            "group-bg",
            "Background",
            &["module-bg"],
            GROUP_ENABLED,
            1.0,
            true,
            true,
            json!(-1),
        );
        background.scene_row = Some(0);

        let mut state = EngineState::new();
        state.groups = vec![in_glass, new_group, circular, background];
        state.modules.insert(
            "module-ig".to_string(),
            ball_module("module-ig", [255.0, 0.0, 0.0]),
        );
        state.modules.insert(
            "module-ng".to_string(),
            ball_module("module-ng", [0.0, 255.0, 0.0]),
        );
        state.modules.insert(
            "module-circ".to_string(),
            two_d_module("module-circ", "Texture 2D", json!({})),
        );
        state.modules.insert(
            "module-bg".to_string(),
            two_d_module("module-bg", "Texture 2D", json!({})),
        );

        compositor
            .render_frame(&state, &frame_info())
            .expect("frame renders");

        let bg = read_group_texture(&compositor, "group-bg");
        assert!(
            red_dominant_pixels(&bg) > 0,
            "Background must inherit the InGlass canvas (its layer predecessor)"
        );
        assert_eq!(
            green_dominant_pixels(&bg),
            0,
            "Background must not inherit the New Group/Circular Screen chain \
             ahead of it in the Vec but displayed in later Layers"
        );

        let circ = read_group_texture(&compositor, "group-circ");
        assert!(
            green_dominant_pixels(&circ) > 0,
            "Circular Screen (Layer 3) inherits the New Group canvas as before"
        );
    }

    #[test]
    fn explicit_group_inherit_still_copies_the_named_group() {
        // The named-target behaviour is unchanged: the Effects Group copies
        // the `group-fg` canvas, not the Background's.
        let Some(engine) = try_engine() else {
            return;
        };
        let mut compositor = Compositor::new(&engine.device, &engine.queue);
        compositor.resize(SIZE, SIZE);

        let state = composition_layout(json!("group-fg"));
        compositor
            .render_frame(&state, &frame_info())
            .expect("frame renders");

        let fx = read_group_texture(&compositor, "group-fx");
        assert!(
            green_dominant_pixels(&fx) > 0,
            "the named-Group target must inherit the named Foreground"
        );
        assert_eq!(
            red_dominant_pixels(&fx),
            0,
            "the explicit target is only the named Group"
        );
    }

    #[test]
    fn row_crossfade_blends_both_halves_and_drops_the_ghost_after() {
        let Some(engine) = try_engine() else {
            return;
        };
        let mut compositor = Compositor::new(&engine.device, &engine.queue);
        compositor.resize(SIZE, SIZE);

        let ball_props = json!({
            "amount": 12,
            "speed": 2.0,
            "wrap": false,
            "size": 4,
            "intensity": 15,
            "soundType": false,
            "color": { "value": [255.0, 255.0, 255.0] },
        });

        let mut state = EngineState::new();
        // The incoming row is still at alpha 0 (the runtime exempts it from
        // the alpha cull via the active row fade) and draws nothing.
        let mut incoming = group_with(
            "incoming",
            "Effects",
            &["module-to"],
            GROUP_ENABLED,
            0.0,
            true,
            true,
            json!(-1),
        );
        incoming.scene_row = Some(0);
        // The outgoing ghost keeps the old visuals alive at its fade alpha.
        let mut ghost = group_with(
            "ghost",
            "Effects",
            &["module-ghost"],
            GROUP_ENABLED,
            0.5,
            true,
            true,
            json!(-1),
        );
        ghost.scene_row = Some(0);
        ghost.transition_ghost = Some(true);
        // A later row inherits the row's canvas: it must see the *blend*, not
        // the transparent incoming half.
        let mut follower = group_with(
            "follower",
            "Foreground",
            &["module-follow"],
            GROUP_ENABLED,
            1.0,
            true,
            true,
            json!(-1),
        );
        follower.scene_row = Some(1);
        // The store's render order puts a row's ghost before its incoming Group
        // (`orderRowGroups`, `scenes.js:1300`), so the compositor test models the
        // same layout.
        state.groups.push(ghost);
        state.groups.push(incoming);
        state.groups.push(follower);
        state.modules.insert(
            "module-ghost".to_string(),
            two_d_module("module-ghost", "Ball", ball_props),
        );
        state.modules.insert(
            "module-to".to_string(),
            two_d_module("module-to", "Texture 2D", json!({})),
        );
        state.modules.insert(
            "module-follow".to_string(),
            two_d_module("module-follow", "Texture 2D", json!({})),
        );

        let mut frame = frame_info();
        frame.row_fades.push(RowFadeInfo {
            row: 0,
            group_ids: vec!["incoming".to_string()],
            ghost_group_ids: vec!["ghost".to_string()],
            from_alphas: vec![1.0],
            target_alphas: vec![1.0],
            progress: 0.5,
        });

        compositor
            .render_frame(&state, &frame)
            .expect("mid-fade frame renders");

        let main = compositor.read_main_rgba8().expect("main reads back");
        assert!(
            lit_pixels(&main) > 0,
            "the outgoing half must be visible mid-fade"
        );
        let follower_pixels = read_group_texture(&compositor, "follower");
        assert!(
            lit_pixels(&follower_pixels) > 0,
            "the next row inherits the blended crossfade"
        );
        assert_eq!(
            lit_pixels(&follower_pixels),
            lit_pixels(&main),
            "both Group ids resolve to the same blend"
        );

        // Fade finished: the ghost is gone and the incoming row is empty.
        state.groups.retain(|group| group.id != "ghost");
        compositor
            .render_frame(&state, &frame_info())
            .expect("post-fade frame renders");
        let main = compositor.read_main_rgba8().expect("main reads back");
        assert_eq!(
            lit_pixels(&main),
            0,
            "the outgoing contribution disappears with the ghost"
        );
    }

    /// A Layer holding two Groups crossfades *both* pairs: at progress 0 the
    /// second Group's ghost (green) is fully visible over the first Group's
    /// ghost (red) instead of being dropped from the blend.
    #[test]
    fn multi_group_row_fade_blends_every_group_pair() {
        let Some(engine) = try_engine() else {
            return;
        };
        let mut compositor = Compositor::new(&engine.device, &engine.queue);
        compositor.resize(SIZE, SIZE);

        let fade_group =
            |id: &str, name: &str, module_id: &str, alpha: f64, ghost: bool| -> Group {
                let mut group = group_with(
                    id,
                    name,
                    &[module_id],
                    GROUP_ENABLED,
                    alpha,
                    true,
                    false,
                    json!(-1),
                );
                group.scene_row = Some(0);
                if ghost {
                    group.transition_ghost = Some(true);
                }
                group
            };

        let mut state = EngineState::new();
        state.groups = vec![
            fade_group("ghost-a", "Background", "module-ghost-a", 1.0, true),
            fade_group("ghost-b", "Effects", "module-ghost-b", 1.0, true),
            fade_group("incoming-a", "Background", "module-in-a", 0.0, false),
            fade_group("incoming-b", "Effects", "module-in-b", 0.0, false),
        ];
        state.modules.insert(
            "module-ghost-a".to_string(),
            ball_module("module-ghost-a", [255.0, 0.0, 0.0]),
        );
        state.modules.insert(
            "module-ghost-b".to_string(),
            ball_module("module-ghost-b", [0.0, 255.0, 0.0]),
        );
        state.modules.insert(
            "module-in-a".to_string(),
            ball_module("module-in-a", [0.0, 0.0, 255.0]),
        );
        state.modules.insert(
            "module-in-b".to_string(),
            ball_module("module-in-b", [255.0, 255.0, 0.0]),
        );

        let mut frame = frame_info();
        frame.row_fades.push(RowFadeInfo {
            row: 0,
            group_ids: vec!["incoming-a".to_string(), "incoming-b".to_string()],
            ghost_group_ids: vec!["ghost-a".to_string(), "ghost-b".to_string()],
            from_alphas: vec![1.0, 1.0],
            target_alphas: vec![1.0, 1.0],
            progress: 0.0,
        });
        compositor
            .render_frame(&state, &frame)
            .expect("fade start renders");
        let main = compositor.read_main_rgba8().expect("main reads back");
        assert!(
            red_dominant_pixels(&main) > 0,
            "the first ghost pair contributes at fade start"
        );
        assert!(
            green_dominant_pixels(&main) > 0,
            "the second ghost pair must contribute at fade start, not vanish"
        );
    }

    /// The default warm cache must retain every heavy module of the next
    /// cells (several rows can pick in the same frame), not just the last one
    /// inserted.
    #[test]
    fn default_prewarm_cache_retains_a_whole_next_cell() {
        use modv_engine::scene_prewarm::{PrewarmKind, PrewarmTarget, ScenePrewarmRequest};
        let Some(engine) = try_engine() else {
            return;
        };
        let mut compositor = Compositor::new(&engine.device, &engine.queue);
        compositor.resize(SIZE, SIZE);
        let request = ScenePrewarmRequest {
            scene_id: "next".to_string(),
            row: 0,
            epoch: 0,
            modules: vec![
                PrewarmTarget {
                    kind: PrewarmKind::Point10,
                    name: "Point10 Particle Field".to_string(),
                    quality: "full".to_string(),
                    heavy: true,
                },
                PrewarmTarget {
                    kind: PrewarmKind::Point10,
                    name: "Point10 Waveform".to_string(),
                    quality: "full".to_string(),
                    heavy: true,
                },
            ],
        };
        assert_eq!(compositor.prewarm_scene_request(&request), 2);
        assert_eq!(
            compositor.scene_prewarm_cache_len(),
            2,
            "both modules of the next cell stay warmed until the transition"
        );
    }

    #[test]
    fn set_bands_reaches_the_store_and_the_shader_audio_uniforms() {
        let mut store = crate::store_ops::Store::new();
        store
            .dispatch(
                "meyda/SET_BANDS",
                json!({
                    "bass": 0.75,
                    "mid": 0.5,
                    "treble": 0.25,
                    // The 16 band cells have no M3 consumer; they are ignored.
                    "cells": [0.1, 0.2, 0.3],
                }),
            )
            .expect("meyda/SET_BANDS dispatches");

        assert_eq!(store.audio().bass, 0.75);
        assert_eq!(store.audio().mid, 0.5);
        assert_eq!(store.audio().treble, 0.25);
        // This payload carries bands only; wave/FFT stay at their default
        // (zeroed) values until the full analyser payload arrives.
        assert!(store.audio().wave.iter().all(|sample| *sample == 0.0));
        assert_eq!(store.audio().beat, 0.0);

        // The window builds `FrameInfo` from the store; the shader uniforms and
        // the 2D module contexts both read it.
        let frame = FrameInfo {
            audio: store.audio().clone(),
            ..frame_info()
        };
        let uniforms = frame.shader_audio();
        assert_eq!(uniforms.bass, 0.75);
        assert_eq!(uniforms.mid, 0.5);
        assert_eq!(uniforms.treble, 0.25);
        assert!(!uniforms.kick, "no beat in this payload");
    }

    // ————————————————— Point10 scene path (M4) —————————————————

    /// A Point10 module record (`meta.type == "2d"`, as the JS wrapper sets it).
    fn point10_module(module_id: &str, name: &str, props: Value) -> ModuleInstance {
        serde_json::from_value(json!({
            "$id": module_id,
            "$moduleName": name,
            "meta": {
                "name": name,
                "type": "2d",
                "enabled": true,
                "alpha": 1.0,
                "compositeOperation": "normal"
            },
            "props": props,
            "data": {}
        }))
        .expect("Point10 module decodes")
    }

    /// One group holding one Point10 module, sized by the caller's
    /// `Compositor::resize`.
    fn point10_state(name: &str, props: Value) -> EngineState {
        let mut state = EngineState::new();
        state.groups.push(group_with(
            "group-a",
            "Effects",
            &["module-a"],
            GROUP_ENABLED,
            1.0,
            true,
            true,
            json!(-1),
        ));
        state.modules.insert(
            "module-a".to_string(),
            point10_module("module-a", name, props),
        );
        state
    }

    /// Two frames, so the second one proves per-frame scene state survives.
    fn render_two_frames(compositor: &mut Compositor, state: &EngineState) {
        for (index, time) in [(0_u64, 0.0_f32), (1, 1.0 / 60.0)] {
            let frame = FrameInfo {
                time_seconds: time,
                frame_index: index,
                ..frame_info()
            };
            compositor
                .render_frame(state, &frame)
                .expect("Point10 frame renders");
        }
    }

    #[test]
    fn point10_chromatic_wave_renders_through_the_scene_path() {
        let Some(engine) = try_engine() else {
            return;
        };
        let mut compositor = Compositor::new(&engine.device, &engine.queue);
        compositor.resize(POINT10_SIZE, POINT10_SIZE);

        let state = point10_state("Point10 Chromatic Wave", json!({}));
        render_two_frames(&mut compositor, &state);

        let pixels = compositor.read_main_rgba8().expect("main reads back");
        let lit = lit_pixels(&pixels);
        assert!(
            lit > 0,
            "Point10 Chromatic Wave drew nothing through the scene path"
        );
        assert!(
            compositor.point10.contains_key("module-a"),
            "the scene instance is kept per module id"
        );
        // The scene target is registered for the composite pass.
        assert!(
            compositor
                .surfaces
                .get(&point10_texture_id("module-a"))
                .is_some(),
            "the scene target is registered with the frame graph"
        );

        // `reset` drops the scene and its target with the rest of the GPU
        // state.
        compositor.reset();
        assert!(compositor.point10.is_empty());
        assert!(
            compositor
                .surfaces
                .get(&point10_texture_id("module-a"))
                .is_none(),
            "reset drops the scene target"
        );
    }

    /// A Composer-backed Point10 scene initialised on its first live frame
    /// must still get the output size: `init` builds size-dependent resources
    /// (the composer's scene/bloom targets) from the scene's own size, which
    /// only `resize` updates.
    #[test]
    fn point10_composer_scene_renders_at_the_output_size() {
        let Some(engine) = try_engine() else {
            return;
        };
        let mut compositor = Compositor::new(&engine.device, &engine.queue);
        compositor.resize(POINT10_SIZE, POINT10_SIZE);

        let state = point10_state("Caustic Observatory 3D", json!({}));
        render_two_frames(&mut compositor, &state);

        let pixels = compositor.read_main_rgba8().expect("main reads back");
        let mut colours = std::collections::HashSet::new();
        for pixel in pixels.as_chunks::<4>().0 {
            colours.insert([pixel[0], pixel[1], pixel[2]]);
        }
        assert!(
            colours.len() > 8,
            "the composer scene collapsed to {} colour(s): it was initialised at 1x1",
            colours.len()
        );
    }

    #[test]
    fn point10_caustic_sample_prop_binds_an_image_source() {
        let Some(engine) = try_engine() else {
            return;
        };
        let dir = prewarm_test_dir("caustic-sample");
        let path = dir.join("red.png");
        image::RgbaImage::from_pixel(8, 8, image::Rgba([255, 0, 0, 255]))
            .save(&path)
            .expect("sample image writes");

        let mut compositor = Compositor::new(&engine.device, &engine.queue);
        compositor.resize(POINT10_SIZE, POINT10_SIZE);
        let state = point10_state(
            "Caustic Observatory 3D",
            json!({
                "sample": {
                    "type": "image",
                    "options": { "path": path.to_string_lossy() },
                },
                // Strip the room's own light so the sampled image is what the
                // centre box measures.
                "view": 0.0,
                "glow": 0.0,
                "algae": 0.0,
                "particles": 0.0,
                "shafts": 0.0,
                "reflections": 0.0,
                "waves": 0.0,
                "dispersion": 0.0,
                "temperature": 0.0,
                "tint": 0.0,
                "saturation": 1.0,
                "contrast": 1.0,
                "vignette": 0.0,
            }),
        );
        render_two_frames(&mut compositor, &state);
        let pixels = compositor.read_main_rgba8().expect("main reads back");

        let mean = |channel: usize| {
            let mut sum = 0u64;
            let mut count = 0u64;
            let centre = (POINT10_SIZE / 3) as usize;
            let end = (POINT10_SIZE * 2 / 3) as usize;
            for y in centre..end {
                for x in centre..end {
                    sum += u64::from(pixels[(y * POINT10_SIZE as usize + x) * 4 + channel]);
                    count += 1;
                }
            }
            sum as f64 / count as f64
        };
        let (red, green) = (mean(0), mean(1));
        assert!(
            red > green + 25.0,
            "the image sample did not reach the bowl (r {red:.1}, g {green:.1})"
        );

        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn point10_chromatic_wave_reacts_to_the_audio_frame() {
        let Some(engine) = try_engine() else {
            return;
        };

        let render_with = |engine: &Engine, audio: AudioFrame| {
            let mut compositor = Compositor::new(&engine.device, &engine.queue);
            compositor.resize(POINT10_SIZE, POINT10_SIZE);
            let state = point10_state("Point10 Chromatic Wave", json!({}));
            for (index, time) in [(0_u64, 0.0_f32), (1, 1.0 / 60.0), (2, 2.0 / 60.0)] {
                let frame = FrameInfo {
                    time_seconds: time,
                    frame_index: index,
                    audio: audio.clone(),
                    ..frame_info()
                };
                compositor
                    .render_frame(&state, &frame)
                    .expect("Chromatic Wave frame renders");
            }
            compositor.read_main_rgba8().expect("main reads back")
        };

        let silent = render_with(engine, AudioFrame::default());

        let mut loud = AudioFrame {
            bass: 1.0,
            mid: 1.0,
            treble: 1.0,
            beat: 1.0,
            ..AudioFrame::default()
        };
        loud.cells = [1.0; 16];
        loud.lanes = [1.0; 12];
        for (index, sample) in loud.wave.iter_mut().enumerate() {
            *sample = (index as f32 / 1024.0 * std::f32::consts::TAU * 8.0).sin() * 0.9;
        }
        for (index, bin) in loud.byte_frequency_data.iter_mut().enumerate() {
            *bin = (index.min(255)) as u8;
        }
        let loud = render_with(engine, loud);

        assert_ne!(
            silent, loud,
            "the scene must react to the analyser frame (wave/bands), not render silence"
        );
    }

    #[test]
    fn plane9_waves_of_sin_is_visible_through_the_normal_composite() {
        let Some(engine) = try_engine() else {
            return;
        };
        let mut compositor = Compositor::new(&engine.device, &engine.queue);
        compositor.resize(POINT10_SIZE, POINT10_SIZE);

        // Keep the default operation that exposed the bug: the module's final
        // screen pass used to write RGB with alpha 0, which the premultiplied
        // normal composite discarded before it could reach `main`.
        let state = point10_state("Plane9 Waves of Sin", json!({}));
        assert_eq!(
            state.modules["module-a"].meta["compositeOperation"].as_str(),
            Some("normal"),
            "the regression must exercise the default normal composite"
        );

        // Fixed analyser data, matching the renderer contract's deterministic
        // bass/flash injection. The first frame has dt=0; later frames are a
        // fixed 30 Hz sequence, warming the 50-row sound trail past 110 ticks.
        let mut audio = AudioFrame::default();
        audio.lanes[0] = 0.2;
        audio.lanes[4] = 0.8;
        audio.raw_lanes = audio.lanes;
        audio.byte_frequency_data = [180; 1024];
        audio.freq_mag = [0.5; 1024];
        for index in 0..=111_u64 {
            let frame = FrameInfo {
                time_seconds: index as f32 / 30.0,
                frame_index: index,
                audio: audio.clone(),
                ..frame_info()
            };
            compositor
                .render_frame(&state, &frame)
                .expect("Plane9 Waves of Sin frame renders");
        }

        // Read the scene target as well as the composited output: a visible
        // scene target proves a black `main` is the blend discarding it, not an
        // empty scene or a cold audio trail.
        let scene_texture = compositor
            .point10
            .get("module-a")
            .and_then(|instance| instance.target.as_ref())
            .expect("the scene rendered into a module target")
            .texture
            .clone();
        let scene_pixels = read_back_texture(
            &compositor.device,
            &compositor.queue,
            &scene_texture,
            POINT10_SIZE,
            POINT10_SIZE,
        )
        .expect("scene target reads back");
        let pixels = compositor.read_main_rgba8().expect("main reads back");

        let total_pixels = (POINT10_SIZE * POINT10_SIZE) as usize;
        assert_eq!(scene_pixels.len(), total_pixels * 4);
        assert_eq!(pixels.len(), total_pixels * 4);
        let rgb_lit = |pixels: &[u8]| {
            pixels
                .as_chunks::<4>()
                .0
                .iter()
                .filter(|pixel| pixel[0] != 0 || pixel[1] != 0 || pixel[2] != 0)
                .count()
        };
        let visible = pixels
            .as_chunks::<4>()
            .0
            .iter()
            .filter(|pixel| pixel[3] != 0 && (pixel[0] != 0 || pixel[1] != 0 || pixel[2] != 0))
            .count();
        let nonzero_alpha = lit_pixels(&pixels);
        let opaque = pixels
            .as_chunks::<4>()
            .0
            .iter()
            .filter(|pixel| pixel[3] == 255)
            .count();
        let scene_rgb_lit = rgb_lit(&scene_pixels);
        let minimum_visible = (total_pixels / 100).max(1);
        eprintln!(
            "Plane9 Waves of Sin normal composite: scene_rgb={scene_rgb_lit}, \
             main_rgb={}, nonzero_alpha={nonzero_alpha}, visible={visible}, \
             opaque={opaque}, total={total_pixels}",
            rgb_lit(&pixels)
        );

        assert!(
            scene_rgb_lit > 0,
            "non-vacuous check: the warmed scene target itself must contain RGB"
        );
        assert!(
            visible >= minimum_visible,
            "Plane9 Waves of Sin is invisible through the default normal composite: \
             {visible}/{total_pixels} pixels have nonzero RGB and alpha \
             (minimum {minimum_visible}); the scene target has {scene_rgb_lit} RGB-lit pixels"
        );
    }

    #[test]
    fn point10_waveform_renders_through_the_scene_path() {
        let Some(engine) = try_engine() else {
            return;
        };
        let mut compositor = Compositor::new(&engine.device, &engine.queue);
        compositor.resize(POINT10_SIZE, POINT10_SIZE);

        // The prop bag flows through the scene binder; the default opacity is
        // already 1, so setting it explicitly also exercises that path.
        let state = point10_state("Point10 Waveform", json!({"opacity": 1.0}));
        render_two_frames(&mut compositor, &state);

        let pixels = compositor.read_main_rgba8().expect("main reads back");
        assert!(
            lit_pixels(&pixels) > 0,
            "Point10 Waveform (line strips) drew nothing"
        );
    }

    #[test]
    fn point10_instances_are_pruned_when_the_module_leaves_the_state() {
        let Some(engine) = try_engine() else {
            return;
        };
        let mut compositor = Compositor::new(&engine.device, &engine.queue);
        compositor.resize(POINT10_SIZE, POINT10_SIZE);

        let mut state = point10_state("Point10 Waveform", json!({}));
        render_two_frames(&mut compositor, &state);
        assert!(compositor.point10.contains_key("module-a"));

        // The module id survives in the group but the module is gone, exactly
        // like `loop.js:385-394`: the instance and its target are pruned.
        state.modules.clear();
        render_two_frames(&mut compositor, &state);
        assert!(compositor.point10.is_empty());
        assert!(
            compositor
                .surfaces
                .get(&point10_texture_id("module-a"))
                .is_none()
        );
    }

    // ————————————————— Gallery thumbnails (WS-14) —————————————————

    /// Render twice at the same size, advancing the isolated clock by one
    /// 60 Hz frame, so scene state (dt-driven) has one non-zero step.
    fn render_preview_twice(
        compositor: &mut Compositor,
        registry: &ModuleRegistry,
        name: &str,
        width: u32,
        height: u32,
    ) -> Vec<u8> {
        let mut pixels = Vec::new();
        for (index, time) in [(0_u64, 0.0_f32), (1, 1.0 / 60.0)] {
            compositor.preview_frame = FrameInfo {
                time_seconds: time,
                frame_index: index,
                ..frame_info()
            };
            pixels = compositor
                .render_module_preview(registry, name, width, height, false)
                .unwrap_or_else(|error| panic!("{name} preview renders: {error}"));
            assert_eq!(pixels.len(), (width * height * 4) as usize);
        }
        pixels
    }

    #[test]
    fn module_preview_feeds_effects_a_visible_test_card() {
        let Some(engine) = try_engine() else {
            return;
        };
        let registry = ModuleRegistry::builtin();
        let mut compositor = Compositor::new(&engine.device, &engine.queue);

        // Point10 Invert inverts the test card instead of an empty input, so a
        // tile shows the effect rather than opaque white/black.
        let pixels = compositor
            .render_module_preview(&registry, "Point10 Invert", 48, 32, false)
            .expect("shader preview renders");
        assert_eq!(pixels.len(), (48 * 32 * 4) as usize);
        let first = &pixels[0..3];
        assert!(
            pixels
                .as_chunks::<4>()
                .0
                .iter()
                .any(|chunk| chunk[0..3] != first[..]),
            "the inverted test card is uniform"
        );
        assert!(
            pixels.as_chunks::<4>().0.iter().any(|chunk| chunk[3] > 0),
            "the effect preview is fully transparent"
        );

        // The isolated renderer never touches the live module state.
        assert!(compositor.slots.is_empty());
        assert!(compositor.two_d.is_empty());
        assert!(compositor.point10.is_empty());

        // An unregistered module is reported as `module_not_found`, not a
        // generic render failure (the renderer backs off on that code).
        assert!(matches!(
            compositor.render_module_preview(&registry, "definitely not registered", 16, 16, false),
            Err(PreviewError::ModuleNotFound(_))
        ));
    }

    #[test]
    fn module_preview_renders_a_two_d_module() {
        let Some(engine) = try_engine() else {
            return;
        };
        let registry = ModuleRegistry::builtin();
        let mut compositor = Compositor::new(&engine.device, &engine.queue);

        let pixels = render_preview_twice(&mut compositor, &registry, "Ball", 32, 32);
        assert_eq!(pixels.len(), (32 * 32 * 4) as usize);
        assert!(
            pixels.iter().any(|byte| *byte != 0),
            "Ball drew nothing into the thumbnail"
        );
        // The second request reused the cached instance instead of building
        // another one.
        let previews = compositor.previews.as_ref().expect("previews exist");
        assert_eq!(previews.cached_slots(), 1);
    }

    #[test]
    fn module_preview_renders_a_milkdrop_preset() {
        let Some(engine) = try_engine() else {
            return;
        };
        let Some((registry, dir)) = milkdrop_preview_registry() else {
            return;
        };
        let mut compositor = Compositor::new(&engine.device, &engine.queue);

        // Gallery hover previews render at 128×72; use the real size so the
        // test also covers the warp/blur/comp targets at thumbnail scale.
        let pixels = render_preview_twice(&mut compositor, &registry, "Preview Red", 128, 72);
        assert_eq!(pixels.len(), (128 * 72 * 4) as usize);
        let chunks = pixels.as_chunks::<4>().0;
        assert!(
            chunks.iter().all(|pixel| pixel[3] == 255),
            "MilkDrop's post pass must produce an opaque thumbnail"
        );
        assert!(
            chunks.iter().any(|pixel| pixel[0] > 0),
            "the red MilkDrop preset drew nothing into the thumbnail"
        );

        let previews = compositor.previews.as_ref().expect("previews exist");
        assert_eq!(
            previews.cached_slots(),
            1,
            "the second request reused the cached MilkDrop slot"
        );
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn module_preview_composites_over_the_live_output() {
        let Some(engine) = try_engine() else {
            return;
        };
        let registry = ModuleRegistry::builtin();
        let mut compositor = Compositor::new(&engine.device, &engine.queue);
        compositor.resize(64, 64);

        // Paint a solid "live output" and make it the compositor's main
        // texture. Gallery hover previews must show the new module over this,
        // not on black.
        let main = create_output_texture(&engine.device, "test-live-output", 64, 64);
        let row = [0_u8, 200, 40, 255].repeat(64);
        let data = row.repeat(64);
        engine.queue.write_texture(
            wgpu::TexelCopyTextureInfo {
                texture: &main.texture,
                mip_level: 0,
                origin: wgpu::Origin3d::ZERO,
                aspect: wgpu::TextureAspect::All,
            },
            &data,
            wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(64 * 4),
                rows_per_image: Some(64),
            },
            wgpu::Extent3d {
                width: 64,
                height: 64,
                depth_or_array_layers: 1,
            },
        );
        compositor.main = Some(main);

        let pixels = compositor
            .render_module_preview(&registry, "Ball", 32, 32, true)
            .expect("Ball preview renders over the live output");
        assert_eq!(pixels.len(), (32 * 32 * 4) as usize);

        let background = [0_u8, 200, 40, 255];
        let corner = &pixels[0..4];
        assert_eq!(
            corner, background,
            "the live output is not behind the preview"
        );
        assert!(
            pixels
                .as_chunks::<4>()
                .0
                .iter()
                .all(|pixel| pixel[3] == 255),
            "withOutput previews must be flattened over opaque black"
        );
        assert!(
            pixels
                .as_chunks::<4>()
                .0
                .iter()
                .any(|pixel| pixel[0..4] != background),
            "Ball drew nothing over the live output"
        );
    }

    #[test]
    fn module_preview_renders_a_point10_scene() {
        let Some(engine) = try_engine() else {
            return;
        };
        let registry = ModuleRegistry::builtin();
        let mut compositor = Compositor::new(&engine.device, &engine.queue);

        let pixels = render_preview_twice(
            &mut compositor,
            &registry,
            "Point10 Chromatic Line",
            128,
            128,
        );
        assert!(
            lit_pixels(&pixels) > 0,
            "Point10 Chromatic Line drew nothing into the thumbnail"
        );
    }

    #[test]
    fn module_preview_renders_an_isf_module() {
        let Some(engine) = try_engine() else {
            return;
        };
        let Some(dir) = corpus_dir() else {
            return;
        };
        let registry = ModuleRegistry::build(Some(&dir));
        if registry.isf_definition("Color Invert").is_none() {
            eprintln!("skipping ISF preview test: Color Invert is not in the corpus");
            return;
        }

        let mut compositor = Compositor::new(&engine.device, &engine.queue);
        let pixels = compositor
            .render_module_preview(&registry, "Color Invert", 32, 32, false)
            .expect("ISF preview renders");
        assert_eq!(pixels.len(), (32 * 32 * 4) as usize);
        // Filters sample the test card, so the thumbnail is non-uniform and
        // (for an invert over an opaque card) opaque.
        let first = &pixels[0..3];
        assert!(
            pixels
                .as_chunks::<4>()
                .0
                .iter()
                .any(|chunk| chunk[0..3] != first[..]),
            "the ISF filter preview is uniform/blank"
        );
        assert!(
            pixels.as_chunks::<4>().0.iter().all(|chunk| chunk[3] > 0),
            "Color Invert over an opaque card should be opaque"
        );
    }

    #[test]
    fn module_preview_clamps_requested_sizes() {
        let Some(engine) = try_engine() else {
            return;
        };
        let registry = ModuleRegistry::builtin();
        let mut compositor = Compositor::new(&engine.device, &engine.queue);

        // Zero collapses to the smallest legal target.
        let tiny = compositor
            .render_module_preview(&registry, "Point10 Invert", 0, 0, false)
            .expect("clamped preview renders");
        assert_eq!(tiny.len(), 4, "0×0 clamps to 1×1");

        // 513 is clamped to the 512 cap on each edge (1 MiB of RGBA8).
        let big = compositor
            .render_module_preview(&registry, "Point10 Invert", 513, 513, false)
            .expect("oversized preview renders");
        assert_eq!(big.len(), (512 * 512 * 4) as usize);
    }

    #[test]
    fn compositor_reset_drops_the_preview_cache() {
        let Some(engine) = try_engine() else {
            return;
        };
        let registry = ModuleRegistry::builtin();
        let mut compositor = Compositor::new(&engine.device, &engine.queue);

        compositor
            .render_module_preview(&registry, "Ball", 16, 16, false)
            .expect("preview renders");
        let previews = compositor.previews.as_ref().expect("previews exist");
        assert_eq!(previews.cached_slots(), 1);

        compositor.reset();
        let previews = compositor
            .previews
            .as_ref()
            .expect("previews still allocated");
        assert_eq!(
            previews.cached_slots(),
            0,
            "reset disposes cached preview instances"
        );
    }

    // ————————————————— ISF corpus path (WS-4) —————————————————

    /// The vendored corpus directory, or `None` when this checkout does not
    /// have it (the test then skips like a missing GPU adapter).
    fn corpus_dir() -> Option<std::path::PathBuf> {
        let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../resources/isf");
        if dir.is_dir() {
            Some(dir)
        } else {
            eprintln!("skipping ISF compositor test: {} is missing", dir.display());
            None
        }
    }

    /// A registry with the corpus registered, or `None` on a missing corpus.
    fn corpus_registry() -> Option<Arc<ModuleRegistry>> {
        Some(Arc::new(ModuleRegistry::build(Some(&corpus_dir()?))))
    }

    /// An ISF module record (`meta.type == "isf"`).
    fn isf_module(module_id: &str, name: &str, props: Value) -> ModuleInstance {
        serde_json::from_value(json!({
            "$id": module_id,
            "$moduleName": name,
            "meta": {
                "name": name,
                "type": "isf",
                "enabled": true,
                "alpha": 1.0,
                "compositeOperation": "normal"
            },
            "props": props,
            "data": {}
        }))
        .expect("ISF module decodes")
    }

    /// One clearing `Effects` group with the given ISF modules, in draw order.
    fn isf_state(modules: &[(&str, &str, Value)]) -> EngineState {
        let ids: Vec<&str> = modules.iter().map(|(id, _, _)| *id).collect();
        let mut state = EngineState::new();
        state.groups.push(group_with(
            "group-a",
            "Effects",
            &ids,
            GROUP_ENABLED,
            1.0,
            true,
            true,
            json!(-1),
        ));
        for (id, name, props) in modules {
            state
                .modules
                .insert(id.to_string(), isf_module(id, name, props.clone()));
        }
        state
    }

    fn isf_compositor(engine: &Engine, registry: Arc<ModuleRegistry>) -> Compositor {
        let mut compositor = Compositor::with_registry(&engine.device, &engine.queue, registry);
        compositor.resize(SIZE, SIZE);
        compositor
    }

    #[test]
    fn composition_inherit_isf_chain_without_clearing_has_no_frame_feedback() {
        let Some(engine) = try_engine() else {
            return;
        };
        let Some(registry) = corpus_registry() else {
            return;
        };
        let mut compositor = isf_compositor(engine, registry);

        // Solid Color supplies deterministic opaque RGB. Background's partial
        // alpha makes the inherited Composed Output translucent.
        let mut state = EngineState::new();
        state.groups.push(group_with(
            "group-bg",
            "Background",
            &["module-bg"],
            GROUP_ENABLED,
            0.5,
            true,
            false,
            json!(-1),
        ));
        // `group_with` pins pipeline=false. Clearing must not be necessary for
        // Composed Output to replace the previous frame's Effects canvas.
        state.groups.push(group_with(
            "group-fx",
            "Effects",
            &["module-invert-1", "module-invert-2"],
            GROUP_ENABLED,
            1.0,
            false,
            true,
            json!("vmodv:composition"),
        ));
        state.modules.insert(
            "module-bg".to_string(),
            isf_module(
                "module-bg",
                "Solid Color",
                json!({ "Color": [0.25, 0.5, 0.75, 1.0] }),
            ),
        );
        state.modules.insert(
            "module-invert-1".to_string(),
            isf_module("module-invert-1", "Color Invert", json!({})),
        );
        state.modules.insert(
            "module-invert-2".to_string(),
            isf_module("module-invert-2", "Color Invert", json!({})),
        );

        let mut frames = Vec::new();
        for frame_index in 0..2 {
            let mut frame = frame_info();
            frame.frame_index = frame_index;
            compositor
                .render_frame(&state, &frame)
                .expect("static ISF chain frame renders");
            let main = compositor.read_main_rgba8().expect("main reads back");
            assert!(
                isf_non_black_pixels(&main) > 0,
                "frame {frame_index}: the static ISF chain rendered black"
            );
            frames.push((main, read_group_texture(&compositor, "group-fx")));
        }

        let (first_main, first_fx) = &frames[0];
        let (second_main, second_fx) = &frames[1];
        // The policy is stability, not a particular copy-blend pixel value:
        // both frames must consume only this frame's Composed Output.
        let changed_fx_pixels = first_fx
            .as_chunks::<4>()
            .0
            .iter()
            .zip(second_fx.as_chunks::<4>().0)
            .filter(|(before, after)| (0..4).any(|channel| before[channel] != after[channel]))
            .count();
        assert_eq!(
            changed_fx_pixels, 0,
            "a static chain with Clearing off must not feed the previous Effects output back into frame 2"
        );
        let changed_pixels = first_main
            .as_chunks::<4>()
            .0
            .iter()
            .zip(second_main.as_chunks::<4>().0)
            .filter(|(before, after)| (0..4).any(|channel| before[channel] != after[channel]))
            .count();
        assert_eq!(
            changed_pixels, 0,
            "a static chain with Clearing off must not feed the previous Effects output back into frame 2"
        );
    }

    /// A unique temp directory for the image-input tests.
    fn isf_temp_dir(label: &str) -> std::path::PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "modv-app-{label}-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir_all(&dir).expect("temp dir");
        dir
    }

    /// Write a solid-colour PNG for the image-input tests.
    fn write_test_png(path: &std::path::Path, colour: [u8; 4]) {
        let mut image = image::RgbaImage::new(4, 2);
        for pixel in image.pixels_mut() {
            *pixel = image::Rgba(colour);
        }
        image.save(path).expect("test png written");
    }

    #[test]
    fn isf_generator_renders_through_the_runtime() {
        let Some(engine) = try_engine() else {
            return;
        };
        let Some(registry) = corpus_registry() else {
            return;
        };
        let mut compositor = isf_compositor(engine, registry);

        let state = isf_state(&[("module-a", "Checkerboard", json!({}))]);
        compositor
            .render_frame(&state, &frame_info())
            .expect("frame renders");

        let pixels = compositor.read_main_rgba8().expect("main reads back");
        assert!(
            lit_pixels(&pixels) > 0,
            "Checkerboard (a pure ISF generator) drew nothing"
        );
        assert!(compositor.isf.contains_key("module-a"));
        assert!(compositor.isf["module-a"].compiled.is_some());
        assert!(
            compositor.isf["module-a"].audio.is_none(),
            "Checkerboard declares no audio inputs, so no audio textures are allocated"
        );
    }

    /// The tunnel corpus entries the e2e Gallery test files under 3D Scenes
    /// (`isfGalleryCategories.spec.js:4-10`).
    const TUNNEL_ISF_MODULES: &[&str] = &[
        "digital-crystal-tunnel",
        "pixel-tunnel",
        "fractal-mage-tunnel",
        "lopy-frac-tunnel",
        "fractal-mountain-tunnel",
    ];

    /// The NC-SA Shadertoy ports from the same spec (`:16`).
    const NC_SA_ISF_MODULES: &[&str] = &["Helix Eye", "Traced Tunnel", "Hot Shower"];

    /// The e2e "nonBlack" test: `r + g + b > 24` in 8-bit terms.
    fn isf_non_black_pixels(pixels: &[u8]) -> usize {
        pixels
            .as_chunks::<4>()
            .0
            .iter()
            .filter(|pixel| u32::from(pixel[0]) + u32::from(pixel[1]) + u32::from(pixel[2]) > 24)
            .count()
    }

    /// The e2e "changed" test: the per-channel RGB delta exceeds 12.
    fn isf_changed_pixels(first: &[u8], second: &[u8]) -> usize {
        first
            .as_chunks::<4>()
            .0
            .iter()
            .zip(second.as_chunks::<4>().0)
            .filter(|(before, after)| {
                u32::from(before[0].abs_diff(after[0]))
                    + u32::from(before[1].abs_diff(after[1]))
                    + u32::from(before[2].abs_diff(after[2]))
                    > 12
            })
            .count()
    }

    /// Render each named corpus module as the only module in a clearing group
    /// and assert it draws (`isfGalleryCategories.spec.js:32-100`).
    fn assert_isf_modules_draw(names: &[&str]) {
        let Some(engine) = try_engine() else {
            return;
        };
        let Some(registry) = corpus_registry() else {
            return;
        };

        for name in names {
            let mut compositor = isf_compositor(engine, registry.clone());
            let state = isf_state(&[("module-a", name, json!({}))]);

            // Multi-pass shaders keep a one-frame lag per buffer, so a
            // freshly-added chain needs `passes + 1` frames before the whole
            // pyramid has content (the same reason the Edge Blur test loops).
            // Eleven frames also let `TIME`-driven generators produce output.
            for frame in 0..11 {
                let mut info = frame_info();
                info.time_seconds = frame as f32 * 0.04;
                compositor
                    .render_frame(&state, &info)
                    .unwrap_or_else(|error| panic!("{name} failed to render: {error}"));
            }

            let pixels = compositor.read_main_rgba8().expect("main reads back");
            assert!(
                isf_non_black_pixels(&pixels) > 0,
                "{name} compiled but drew a black frame"
            );
        }
    }

    #[test]
    fn tunnel_isf_modules_compile_and_draw() {
        assert_isf_modules_draw(TUNNEL_ISF_MODULES);
    }

    #[test]
    fn nc_sa_scene_isf_modules_compile_and_draw() {
        assert_isf_modules_draw(NC_SA_ISF_MODULES);
    }

    #[test]
    fn plexus_cc0_scene_module_compiles_and_draws() {
        assert_isf_modules_draw(&["Plexus"]);
    }

    /// `isfGalleryCategories.spec.js:182-219`: every tunnel shader renders
    /// something (more than 1% of the frame) and its output moves between the
    /// first draw and ten 40 ms steps later (more than 10 pixels changed).
    #[test]
    fn tunnel_isf_modules_render_and_animate() {
        let Some(engine) = try_engine() else {
            return;
        };
        let Some(registry) = corpus_registry() else {
            return;
        };

        for name in TUNNEL_ISF_MODULES {
            let mut compositor = isf_compositor(engine, registry.clone());
            let state = isf_state(&[("module-a", name, json!({}))]);
            let mut frames = Vec::new();

            // 11 draws at the e2e's 40 ms cadence; the first is the baseline.
            for frame in 0..11 {
                let mut info = frame_info();
                info.time_seconds = frame as f32 * 0.04;
                compositor
                    .render_frame(&state, &info)
                    .unwrap_or_else(|error| panic!("{name} failed to render: {error}"));
                frames.push(compositor.read_main_rgba8().expect("main reads back"));
            }

            let first = &frames[0];
            let last = frames.last().expect("frames were rendered");
            let total = SIZE as usize * SIZE as usize;

            assert!(
                isf_non_black_pixels(last) > total / 100,
                "{name} renders black ({} non-black of {total})",
                isf_non_black_pixels(last)
            );
            assert!(
                isf_changed_pixels(first, last) > 10,
                "{name} does not animate ({} pixels changed)",
                isf_changed_pixels(first, last)
            );
        }
    }

    #[test]
    fn isf_audio_input_samples_the_live_fft_texture() {
        let Some(engine) = try_engine() else {
            return;
        };

        let dir = std::env::temp_dir().join(format!(
            "modv-app-isf-audio-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir_all(&dir).expect("temp dir");
        std::fs::write(
            dir.join("Audio Probe.fs"),
            r#"/*{
                "CREDIT": "by test",
                "VSN": "1.0.0",
                "ISFVSN": "2",
                "INPUTS": [
                    { "NAME": "audioFFT", "TYPE": "audioFFT" }
                ]
            }*/
            void main() {
                gl_FragColor = IMG_NORM_PIXEL(audioFFT, vec2(0.01, 0.5));
            }
            "#,
        )
        .expect("shader written");

        let registry = Arc::new(ModuleRegistry::build(Some(&dir)));
        let mut compositor = isf_compositor(engine, registry);
        let state = isf_state(&[("module-a", "Audio Probe", json!({}))]);

        let mut frame = frame_info();
        frame.audio.byte_frequency_data[5] = 0;
        compositor
            .render_frame(&state, &frame)
            .expect("dark frame renders");
        assert!(
            compositor.isf["module-a"].audio.is_some(),
            "an audio input allocates the 512x2 texture pair"
        );
        let dark = compositor.read_main_rgba8().expect("main reads back");

        frame.audio.byte_frequency_data[5] = 255;
        compositor
            .render_frame(&state, &frame)
            .expect("bright frame renders");
        let bright = compositor.read_main_rgba8().expect("main reads back");

        assert_ne!(
            dark, bright,
            "changing the FFT bin the shader samples must change the output"
        );
        let dark_luma: u64 = dark
            .as_chunks::<4>()
            .0
            .iter()
            .map(|p| u64::from(p[0]))
            .sum();
        let bright_luma: u64 = bright
            .as_chunks::<4>()
            .0
            .iter()
            .map(|p| u64::from(p[0]))
            .sum();
        assert!(
            bright_luma > dark_luma,
            "the brighter FFT bin must raise the sampled channel"
        );

        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn isf_image_input_samples_the_group_canvas() {
        let Some(engine) = try_engine() else {
            return;
        };
        let Some(registry) = corpus_registry() else {
            return;
        };
        let mut compositor = isf_compositor(engine, registry);

        // Checkerboard draws into the group; Color Invert then samples the
        // group canvas through its `inputImage` and inverts it — the JS
        // default binding for an image input (`renderers/isf/index.js:84-91`).
        let mut state = isf_state(&[("module-a", "Checkerboard", json!({}))]);
        compositor
            .render_frame(&state, &frame_info())
            .expect("checkerboard frame renders");
        let checkerboard = compositor.read_main_rgba8().expect("main reads back");

        state.modules.insert(
            "module-b".to_string(),
            isf_module("module-b", "Color Invert", json!({})),
        );
        state.groups[0].modules.push("module-b".to_string());
        compositor
            .render_frame(&state, &frame_info())
            .expect("invert frame renders");
        let inverted = compositor.read_main_rgba8().expect("main reads back");

        assert!(lit_pixels(&inverted) > 0, "the inverted frame is empty");
        assert_ne!(
            checkerboard, inverted,
            "Color Invert did not sample the group canvas"
        );
    }

    #[test]
    fn isf_filter_preserves_the_transparent_group_canvas() {
        let Some(engine) = try_engine() else {
            return;
        };
        let Some(registry) = corpus_registry() else {
            return;
        };
        let mut compositor = isf_compositor(engine, registry);

        // Vignette is a filter with an `inputImage` input: it samples the
        // (empty, transparent) group canvas and writes alpha 1. Without the
        // alpha mask the whole group becomes opaque black, hiding every group
        // below it.
        let state = isf_state(&[("module-a", "Vignette", json!({}))]);
        compositor
            .render_frame(&state, &frame_info())
            .expect("filter frame renders");

        let group_id = group_texture_id("group-a");
        let texture = compositor
            .surfaces
            .get(&group_id)
            .cloned()
            .expect("the rendered group texture is registered");
        let (width, height) = compositor.size;
        let pixels = read_back_texture(
            &compositor.device,
            &compositor.queue,
            &texture,
            width,
            height,
        )
        .expect("group texture reads back");

        assert!(
            pixels.as_chunks::<4>().0.iter().all(|pixel| pixel[3] == 0),
            "an ISF filter turned the transparent group canvas opaque"
        );
    }

    #[test]
    fn colour_key_copy_blend_replaces_the_keyed_pixels_on_the_group() {
        let Some(engine) = try_engine() else {
            return;
        };
        let Some(registry) = corpus_registry() else {
            return;
        };
        let mut compositor = isf_compositor(engine, registry);

        // Solid Color fills the group with opaque red. Colour Key samples that
        // canvas (the Gallery default `inputImage: inherit`) and keys the same
        // red to transparent. Pixel removal is explicit copy-blend behaviour:
        // normal/source-over would preserve the red underneath the keyed alpha.
        let group_id = group_texture_id("group-a");
        let read_group = |compositor: &Compositor| {
            let texture = compositor
                .surfaces
                .get(&group_id)
                .cloned()
                .expect("the rendered group texture is registered");
            let (width, height) = compositor.size;
            read_back_texture(
                &compositor.device,
                &compositor.queue,
                &texture,
                width,
                height,
            )
            .expect("group texture reads back")
        };

        // A non-matching key leaves the red canvas intact, which also proves
        // the Solid Color layer really rendered.
        let mut state = isf_state(&[
            ("module-a", "Solid Color", json!({})),
            (
                "module-b",
                "Colour Key",
                json!({ "keyColor": [0.0, 1.0, 0.0, 1.0] }),
            ),
        ]);
        let key = state.modules.get_mut("module-b").expect("key module");
        key.meta["compositeOperation"] = json!("copy");
        assert_eq!(
            key.meta["compositeOperation"],
            json!("copy"),
            "Colour Key's pixel-removal regression must exercise explicit copy blend"
        );
        compositor
            .render_frame(&state, &frame_info())
            .expect("filter frame renders");
        let kept = read_group(&compositor);
        assert!(
            kept.as_chunks::<4>().0.iter().all(|pixel| pixel[3] == 255),
            "a non-matching key must leave the opaque red canvas intact"
        );

        state.modules.get_mut("module-b").expect("key module").props = json!({
            "keyColor": [1.0, 0.0, 0.0, 1.0]
        });
        compositor
            .render_frame(&state, &frame_info())
            .expect("filter frame renders");
        let keyed = read_group(&compositor);
        assert!(
            keyed.as_chunks::<4>().0.iter().all(|pixel| pixel[3] == 0),
            "keying the canvas colour must leave the group canvas transparent"
        );
    }

    #[test]
    fn vhs_glitch_normal_blend_at_zero_alpha_preserves_solid_color() {
        let Some(engine) = try_engine() else {
            return;
        };
        let Some(registry) = corpus_registry() else {
            return;
        };
        let mut compositor = isf_compositor(engine, registry);

        let generator_state = isf_state(&[("module-a", "Solid Color", json!({}))]);
        compositor
            .render_frame(&generator_state, &frame_info())
            .expect("generator-only frame renders");
        let generator_only = compositor.read_main_rgba8().expect("main reads back");
        assert_pixels_close(
            &generator_only,
            [255, 0, 0, 255],
            0,
            "the Solid Color generator-only baseline",
        );

        let mut state = isf_state(&[
            ("module-a", "Solid Color", json!({})),
            (
                "module-b",
                "VHS Glitch",
                json!({ "inputImage": { "type": "inherit" } }),
            ),
        ]);
        let vhs = state.modules.get_mut("module-b").expect("VHS module");
        vhs.meta["alpha"] = json!(0.0);
        assert_eq!(
            vhs.meta["compositeOperation"],
            json!("normal"),
            "the regression must use VHS Glitch's normal blend, not an explicit copy"
        );
        // The outer module loop culls alpha 0 before dispatching to a renderer.
        // Invoke the ISF layer directly so zero alpha reaches the blend policy
        // being regressed, then composite the resulting Group to main.
        let target = group_texture_id("group-a");
        compositor
            .render_isf_module(
                state.modules.get("module-b").expect("VHS module"),
                "module-b",
                &target,
                &frame_info(),
            )
            .expect("VHS Glitch frame renders");
        compositor
            .compose_main(&state, &RowFadeState::default(), &HashSet::new())
            .expect("VHS Glitch Group composites to main");
        assert!(
            !compositor.failed_isf.contains("module-b"),
            "the real VHS Glitch shader must compile and draw"
        );
        assert!(
            compositor.isf["module-b"].compiled.is_some(),
            "the regression must exercise the compiled corpus shader"
        );
        let target = compositor.isf["module-b"]
            .target
            .as_ref()
            .expect("VHS Glitch rendered into its own target")
            .texture
            .clone();
        let (width, height) = compositor.size;
        let vhs_pixels = read_back_texture(
            &compositor.device,
            &compositor.queue,
            &target,
            width,
            height,
        )
        .expect("VHS Glitch target reads back");
        assert!(
            isf_non_black_pixels(&vhs_pixels) > 0,
            "non-vacuous check: VHS Glitch must produce visible pixels before alpha composition"
        );

        let with_vhs = compositor.read_main_rgba8().expect("main reads back");
        let first_mismatch = with_vhs
            .as_chunks::<4>()
            .0
            .iter()
            .zip(generator_only.as_chunks::<4>().0)
            .find(|(actual, expected)| actual != expected);
        assert!(
            with_vhs == generator_only,
            "normal-blended VHS Glitch at alpha 0 must leave Solid Color unchanged; \
             first mismatch: {first_mismatch:?}"
        );
    }

    #[test]
    fn canvas_sampling_isf_normal_blend_uses_premultiplied_source_over() {
        let Some(engine) = try_engine() else {
            return;
        };
        let Some(corpus) = corpus_dir() else {
            return;
        };
        let dir = isf_temp_dir("isf-normal-blend-probe");
        std::fs::write(
            dir.join("Translucent Canvas Probe.fs"),
            r#"/*{
                "ISFVSN": "2",
                "INPUTS": [
                    { "NAME": "inputImage", "TYPE": "image" }
                ]
            }*/
            void main() {
                // Known premultiplied colour: alpha is 0.5 and every RGB
                // channel is at most alpha. Deliberately independent of the
                // sampled canvas so the composite result is exact.
                gl_FragColor = vec4(0.25, 0.125, 0.0625, 0.5);
            }
            "#,
        )
        .expect("translucent ISF probe written");

        let registry = Arc::new(ModuleRegistry::build_with_extra(
            Some(&corpus),
            std::slice::from_ref(&dir),
        ));
        let mut compositor = isf_compositor(engine, registry);
        let solid_props = json!({ "Color": [0.5, 0.25, 0.5, 1.0] });
        let generator_state = isf_state(&[("module-a", "Solid Color", solid_props.clone())]);
        compositor
            .render_frame(&generator_state, &frame_info())
            .expect("generator-only frame renders");
        let generator_only = compositor.read_main_rgba8().expect("main reads back");
        assert_pixels_close(
            &generator_only,
            [128, 64, 128, 255],
            0,
            "the opaque Solid Color generator-only baseline",
        );

        let mut state = isf_state(&[
            ("module-a", "Solid Color", solid_props),
            (
                "module-b",
                "Translucent Canvas Probe",
                json!({ "inputImage": { "type": "inherit" } }),
            ),
        ]);
        let probe = state.modules.get_mut("module-b").expect("probe module");
        assert_eq!(
            probe.meta["compositeOperation"],
            json!("normal"),
            "the probe must exercise normal blend, not an explicit copy"
        );
        let mut frames = Vec::new();
        for alpha in [1.0, 0.0] {
            state
                .modules
                .get_mut("module-b")
                .expect("probe module")
                .meta["alpha"] = json!(alpha);
            compositor
                .render_frame(&state, &frame_info())
                .expect("translucent probe frame renders");
            frames.push(compositor.read_main_rgba8().expect("main reads back"));
        }
        assert!(
            !compositor.failed_isf.contains("module-b"),
            "the temporary canvas-sampling ISF must compile and draw"
        );

        let target = compositor.isf["module-b"]
            .target
            .as_ref()
            .expect("probe rendered into its own target")
            .texture
            .clone();
        let (width, height) = compositor.size;
        let probe_pixels = read_back_texture(
            &compositor.device,
            &compositor.queue,
            &target,
            width,
            height,
        )
        .expect("probe target reads back");
        assert_pixels_close(
            &probe_pixels,
            [64, 32, 16, 128],
            0,
            "the probe's premultiplied output",
        );

        // [64, 32, 16, 128] over [128, 64, 128, 255] with source-over is
        // [128, 64, 80, 255]. At alpha 0 the generator must remain byte-exact.
        assert_pixels_close(
            &frames[0],
            [128, 64, 80, 255],
            0,
            "normal blend must source-over the translucent premultiplied probe",
        );
        assert!(
            frames[1] == generator_only,
            "normal blend at alpha 0 must leave the generator byte-identical"
        );

        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn isf_image_input_samples_an_assigned_texture() {
        let Some(engine) = try_engine() else {
            return;
        };
        let Some(registry) = corpus_registry() else {
            return;
        };
        let mut compositor = isf_compositor(engine, registry);

        // A solid red PNG stands in for a media-library image. `Color Invert`
        // samples its `inputImage`; with the image assigned it must invert the
        // image (red -> cyan), not the empty transparent group canvas (which
        // would yield white or nothing).
        let dir = isf_temp_dir("isf-image-input");
        let image_dir = dir.join("default/image");
        std::fs::create_dir_all(&image_dir).expect("media folders");
        write_test_png(&image_dir.join("red.png"), [255, 0, 0, 255]);
        // The saved prop carries the media-library path; the engine resolves it
        // against the project media directory.
        compositor.set_media_root(&dir);

        let state = isf_state(&[(
            "module-a",
            "Color Invert",
            json!({
                "inputImage": {
                    "type": "image",
                    "options": { "path": "default/image/red.png" }
                }
            }),
        )]);
        compositor
            .render_frame(&state, &frame_info())
            .expect("image-input frame renders");

        let pixels = compositor.read_main_rgba8().expect("main reads back");
        assert_pixels_close(
            &pixels,
            [0, 255, 255, 255],
            4,
            "the assigned image was not sampled by the image input",
        );

        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn isf_image_input_falls_back_to_the_group_canvas_for_an_unresolved_prop() {
        let Some(engine) = try_engine() else {
            return;
        };
        let Some(registry) = corpus_registry() else {
            return;
        };
        let mut compositor = isf_compositor(engine, registry);

        let dir = isf_temp_dir("isf-image-fallback");
        let missing_path = dir.join("not-there.png");

        // Checkerboard draws into the group; Color Invert then samples the
        // group canvas through `inputImage`.
        let mut state = isf_state(&[("module-a", "Checkerboard", json!({}))]);
        state.modules.insert(
            "module-b".to_string(),
            isf_module(
                "module-b",
                "Color Invert",
                json!({
                    "inputImage": {
                        "type": "image",
                        "options": { "path": missing_path.to_string_lossy() }
                    }
                }),
            ),
        );
        state.groups[0].modules.push("module-b".to_string());

        compositor
            .render_frame(&state, &frame_info())
            .expect("unresolved image prop frame renders");
        let unresolved = compositor.read_main_rgba8().expect("main reads back");

        // Clearing the prop must render exactly the same frame: an unresolved
        // texture source is the JS canvas default, not a transparent dummy.
        if let Some(module) = state.modules.get_mut("module-b") {
            module.props = json!({});
        }
        compositor
            .render_frame(&state, &frame_info())
            .expect("unset image prop frame renders");
        let unset = compositor.read_main_rgba8().expect("main reads back");

        assert!(
            lit_pixels(&unresolved) > 0,
            "the unresolved image prop rendered an empty frame"
        );
        assert_eq!(
            unresolved, unset,
            "an unresolved image prop must fall back to the group canvas"
        );

        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn isf_image_input_samples_an_assigned_module_output() {
        let Some(engine) = try_engine() else {
            return;
        };
        let Some(registry) = corpus_registry() else {
            return;
        };
        let mut compositor = isf_compositor(engine, registry);

        // Checkerboard (module-a) is covered in the group canvas by an opaque
        // yellow solid (module-b), so sampling the canvas and sampling
        // module-a's output are visibly different. Color Invert (module-c)
        // names module-a as its texture source.
        let mut state = isf_state(&[
            ("module-a", "Checkerboard", json!({})),
            (
                "module-b",
                "block-color",
                json!({ "r": 1.0, "g": 1.0, "b": 0.0, "a": 1.0 }),
            ),
        ]);
        state.modules.insert(
            "module-c".to_string(),
            isf_module(
                "module-c",
                "Color Invert",
                json!({ "inputImage": { "type": "canvas", "options": { "id": "module-a" } } }),
            ),
        );
        state.groups[0].modules.push("module-c".to_string());

        compositor
            .render_frame(&state, &frame_info())
            .expect("module-output frame renders");
        let bound = compositor.read_main_rgba8().expect("main reads back");

        // The same shader unbound samples the yellow canvas (inverted: blue).
        if let Some(module) = state.modules.get_mut("module-c") {
            module.props = json!({});
        }
        compositor
            .render_frame(&state, &frame_info())
            .expect("canvas fallback frame renders");
        let canvas = compositor.read_main_rgba8().expect("main reads back");

        assert_ne!(
            bound, canvas,
            "an image input naming a module id did not sample that module's output"
        );
        // Inverted yellow is uniform; the checkerboard (and its inversion) is
        // not, so the bound frame must contain more than one colour.
        let distinct: HashSet<&[u8]> = bound
            .as_chunks::<4>()
            .0
            .iter()
            .map(|chunk| chunk.as_slice())
            .collect();
        assert!(
            distinct.len() > 1,
            "the module-output binding produced a uniform frame, so it sampled the canvas"
        );
    }

    #[test]
    fn isf_image_input_self_reference_falls_back_to_the_group_canvas() {
        let Some(engine) = try_engine() else {
            return;
        };
        let Some(registry) = corpus_registry() else {
            return;
        };
        let mut compositor = isf_compositor(engine, registry);

        // A module naming itself would alias its render target with an input
        // bind group entry, which wgpu rejects. The canvas is the composited
        // equivalent and never aliases the target.
        let state = isf_state(&[(
            "module-a",
            "Color Invert",
            json!({ "inputImage": { "type": "canvas", "options": { "id": "module-a" } } }),
        )]);
        compositor
            .render_frame(&state, &frame_info())
            .expect("self-referencing frame renders");

        assert!(
            !compositor.failed_isf.contains("module-a"),
            "a self-referencing image input disabled the shader"
        );
        let pixels = compositor.read_main_rgba8().expect("main reads back");
        assert_eq!(
            lit_pixels(&pixels),
            0,
            "the self reference should invert the empty group canvas, not its own output"
        );
    }

    #[test]
    fn isf_image_input_samples_a_live_media_source() {
        let Some(engine) = try_engine() else {
            return;
        };
        let Some(registry) = corpus_registry() else {
            return;
        };
        let mut media = crate::media::MediaHub::new();
        if !media.is_available() {
            eprintln!("skipping media compositor test: no GStreamer");
            return;
        }
        if start_test_source(
            &mut media,
            "cam-a",
            modv_media::video::TestPattern::White,
            SIZE,
            SIZE,
        )
        .is_none()
        {
            return;
        }

        let mut compositor = isf_compositor(engine, registry);
        sync_until_uploaded(&mut compositor, &mut media, "cam-a");

        // `Color Invert` samples the white test pattern through an image input
        // naming the camera source. The inverted frame is opaque black; the
        // transparent group-canvas fallback would invert to transparent, so an
        // opaque frame proves the live texture was bound.
        let state = isf_state(&[(
            "module-a",
            "Color Invert",
            json!({
                "inputImage": { "type": "canvas", "options": { "id": "camera:cam-a" } }
            }),
        )]);
        compositor
            .render_frame(&state, &frame_info())
            .expect("media-input frame renders");
        let pixels = compositor.read_main_rgba8().expect("main reads back");

        assert_pixels_close(
            &pixels,
            [0, 0, 0, 255],
            4,
            "the image input did not sample the live media source",
        );

        media.stop_all();
    }

    #[test]
    fn isf_sidecar_vertex_filter_renders_through_the_runtime() {
        let Some(engine) = try_engine() else {
            return;
        };
        let Some(registry) = corpus_registry() else {
            return;
        };
        let mut compositor = isf_compositor(engine, registry);

        // Edge Blur computes its blur offsets and Sobel taps in `Edge Blur.vs`.
        // The runtime must translate that sidecar and link its outputs as
        // fragment inputs; before that support the varyings were zero globals
        // and the effect looked nothing like the legacy renderer.
        let state = isf_state(&[("module-a", "Checkerboard", json!({}))]);
        compositor
            .render_frame(&state, &frame_info())
            .expect("checkerboard frame renders");
        let sharp = compositor.read_main_rgba8().expect("main reads back");

        let blurred_state = isf_state(&[
            ("module-a", "Checkerboard", json!({})),
            (
                "module-b",
                "Edge Blur",
                json!({"blurAmount": 18.0, "intensity": 1.0}),
            ),
        ]);
        // The ISF pass chain preserves the WebGL renderer's one-frame lag per
        // buffer (`ISFRenderer.draw` flips every buffer after all passes), so
        // a freshly-added multi-pass shader needs `passes + 1` frames before
        // the whole pyramid has content. One frame only proves it draws.
        let mut blurred = Vec::new();
        for frame in 0..10 {
            let mut info = frame_info();
            info.time_seconds = frame as f32 * 0.016;
            compositor
                .render_frame(&blurred_state, &info)
                .expect("Edge Blur frame renders");
            blurred = compositor.read_main_rgba8().expect("main reads back");
        }

        assert!(
            lit_pixels(&blurred) > 0,
            "Edge Blur produced an empty frame"
        );
        assert_ne!(
            sharp, blurred,
            "Edge Blur did not change the image (its vertex varyings were lost)"
        );
        assert!(
            blurred
                .as_chunks::<4>()
                .0
                .iter()
                .all(|pixel| pixel[3] == 255),
            "Edge Blur punched holes in an opaque frame"
        );
    }

    /// A sidecar `.vs` must emit `isf_FragNormCoord` with the same top-left
    /// origin the rest of the engine samples with.
    ///
    /// WebGL flips textures on upload and writes `gl_FragCoord` bottom-left;
    /// wgpu does neither. The generated skeleton used to keep the GL origin,
    /// so every sidecar filter sampled the group canvas upside-down (31 of the
    /// 36 corpus sidecars). This probe is a pass-through: the source is red on
    /// top and blue on the bottom, and the filter must reproduce it exactly.
    #[test]
    fn isf_sidecar_varyings_use_the_top_left_origin() {
        let Some(engine) = try_engine() else {
            return;
        };

        let dir = std::env::temp_dir().join(format!(
            "modv-isf-orientation-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|elapsed| elapsed.as_nanos())
                .unwrap_or(0)
        ));
        std::fs::create_dir_all(&dir).expect("temp ISF directory");
        // Red above the half-way line, blue below it. `isf_FragCoord` is
        // bottom-left for a texture-free generator, so the red half is the
        // top of the rendered image.
        std::fs::write(
            dir.join("Orientation Source.fs"),
            r#"/*{ "CATEGORIES": ["Test"], "INPUTS": [] }*/
void main() {
  gl_FragColor = isf_FragCoord.y > RENDERSIZE.y * 0.5
    ? vec4(1.0, 0.0, 0.0, 1.0)
    : vec4(0.0, 0.0, 1.0, 1.0);
}"#,
        )
        .expect("write source shader");
        std::fs::write(
            dir.join("Orientation Probe.fs"),
            r#"/*{
  "CATEGORIES": ["Test"],
  "INPUTS": [ { "NAME": "inputImage", "TYPE": "image" } ]
}*/
void main() {
  gl_FragColor = IMG_NORM_PIXEL(inputImage, isf_FragNormCoord);
}"#,
        )
        .expect("write probe fragment");
        std::fs::write(
            dir.join("Orientation Probe.vs"),
            "void main(void) {\n  isf_vertShaderInit();\n}\n",
        )
        .expect("write probe vertex");

        let registry = Arc::new(ModuleRegistry::build(Some(&dir)));
        let mut compositor = isf_compositor(engine, registry);

        let source = isf_state(&[("module-a", "Orientation Source", json!({}))]);
        compositor
            .render_frame(&source, &frame_info())
            .expect("source frame renders");
        let unprobed = compositor.read_main_rgba8().expect("main reads back");

        let probed_state = isf_state(&[
            ("module-a", "Orientation Source", json!({})),
            ("module-b", "Orientation Probe", json!({})),
        ]);
        compositor
            .render_frame(&probed_state, &frame_info())
            .expect("probe frame renders");
        let probed = compositor.read_main_rgba8().expect("main reads back");

        std::fs::remove_dir_all(&dir).ok();

        let pixel = |pixels: &[u8], x: usize, y: usize| {
            let index = (y * SIZE as usize + x) * 4;
            [
                pixels[index],
                pixels[index + 1],
                pixels[index + 2],
                pixels[index + 3],
            ]
        };
        let top = pixel(&unprobed, SIZE as usize / 2, 2);
        let bottom = pixel(&unprobed, SIZE as usize / 2, SIZE as usize - 3);
        assert!(
            top[0] > 200 && top[2] < 50,
            "the test source should be red at the top, got {top:?}"
        );
        assert!(
            bottom[2] > 200 && bottom[0] < 50,
            "the test source should be blue at the bottom, got {bottom:?}"
        );
        assert_eq!(
            unprobed, probed,
            "a pass-through sidecar flipped the image (bottom-origin isf_FragNormCoord)"
        );
    }

    /// Vertex-stage maths in a `.vs` sidecar must run on the screen corners.
    ///
    /// ISF sidecars evaluate non-linear expressions (`clamp`ed blur offsets,
    /// rotations) in the vertex stage from `isf_FragNormCoord`. Drawing the
    /// legacy oversized triangle evaluates them at off-screen corners
    /// (-1,-1)/(3,-1)/(-1,3) and interpolates the *saturated* values back
    /// across the screen, which stretches and zooms the result (the Edge Blur
    /// "extra zoom", anchored at the bottom-left). The WebGL renderer draws a
    /// six-vertex quad with corners on the screen edge.
    #[test]
    fn isf_sidecar_vertex_math_runs_on_the_screen_quad() {
        let Some(engine) = try_engine() else {
            return;
        };

        let dir = std::env::temp_dir().join(format!(
            "modv-isf-quad-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|elapsed| elapsed.as_nanos())
                .unwrap_or(0)
        ));
        std::fs::create_dir_all(&dir).expect("temp ISF directory");
        std::fs::write(
            dir.join("Quad Probe.fs"),
            r#"/*{ "CATEGORIES": ["Test"], "INPUTS": [] }*/
void main() {
  gl_FragColor = vec4(probe.x, probe.y, 0.0, 1.0);
}"#,
        )
        .expect("write quad probe fragment");
        std::fs::write(
            dir.join("Quad Probe.vs"),
            r#"out vec2 probe;
void main(void) {
  isf_vertShaderInit();
  probe = clamp(vec2(isf_FragNormCoord.x + 0.5, isf_FragNormCoord.y - 0.25), 0.0, 1.0);
}"#,
        )
        .expect("write quad probe vertex");

        let registry = Arc::new(ModuleRegistry::build(Some(&dir)));
        let mut compositor = isf_compositor(engine, registry);
        let state = isf_state(&[("module-a", "Quad Probe", json!({}))]);
        compositor
            .render_frame(&state, &frame_info())
            .expect("quad probe frame renders");
        let pixels = compositor.read_main_rgba8().expect("main reads back");
        std::fs::remove_dir_all(&dir).ok();

        let pixel = |x: usize, y: usize| {
            let index = (y * SIZE as usize + x) * 4;
            [
                pixels[index],
                pixels[index + 1],
                pixels[index + 2],
                pixels[index + 3],
            ]
        };
        // A texture-free sidecar is a self-contained generator, so
        // `isf_FragNormCoord` is bottom-left here: at the right edge x+0.5
        // clamps to 1; the oversized triangle would interpolate the clamped
        // corner back to ~0.75 (a half-size stretch).
        let right = pixel(SIZE as usize - 1, SIZE as usize / 2);
        assert!(
            right[0] >= 250,
            "the right-edge varying is {right:?}, not the clamped 1.0; \
             vertex maths ran off-screen"
        );
        // Top-left: x=0+0.5 -> 0.5, y=1-0.25 -> 0.75 (bottom-left origin).
        let top_left = pixel(1, 1);
        assert!(
            (top_left[0] as i32 - 128).abs() <= 4,
            "top-left x varying is {top_left:?}, expected ~0.5"
        );
        assert!(
            (top_left[1] as i32 - 191).abs() <= 4,
            "top-left y varying is {top_left:?}, expected ~0.75"
        );
        // Bottom-left: y=0-0.25 clamps to 0.
        let bottom_left = pixel(1, SIZE as usize - 1);
        assert!(
            bottom_left[1] <= 4,
            "bottom-left y varying is {bottom_left:?}, expected the 0 clamp"
        );
    }

    /// `TIME` and `FRAMEINDEX` restart with each module instance.
    ///
    /// The legacy `ISFRenderer` sets `startTime`/`frameIndex` in its
    /// constructor (`ISFRenderer.js`), and the wrapper creates a new renderer
    /// whenever a module is added or reloaded. Feeding every module the
    /// engine-global clock made a re-added Traced Tunnel resume in the same
    /// (possibly dark) camera phase instead of starting over.
    #[test]
    fn isf_time_and_frame_index_restart_per_module_instance() {
        let Some(engine) = try_engine() else {
            return;
        };

        let dir = isf_temp_dir("isf-time-reset");
        std::fs::create_dir_all(&dir).expect("temp ISF directory");
        std::fs::write(
            dir.join("Time Probe.fs"),
            r#"/*{ "CATEGORIES": ["Test"], "INPUTS": [] }*/
void main() {
  gl_FragColor = vec4(TIME / 10.0, float(FRAMEINDEX) / 10.0, 0.0, 1.0);
}"#,
        )
        .expect("write time probe");

        let registry = Arc::new(ModuleRegistry::build(Some(&dir)));
        let mut compositor = isf_compositor(engine, registry);
        let frame_at = |seconds: f32| FrameInfo {
            time_seconds: seconds,
            ..frame_info()
        };
        let center = |compositor: &mut Compositor| {
            let pixels = compositor.read_main_rgba8().expect("main reads back");
            let index = ((SIZE as usize / 2) * SIZE as usize + SIZE as usize / 2) * 4;
            [
                pixels[index],
                pixels[index + 1],
                pixels[index + 2],
                pixels[index + 3],
            ]
        };

        let state_a = isf_state(&[("module-a", "Time Probe", json!({}))]);
        compositor
            .render_frame(&state_a, &frame_at(100.0))
            .expect("first frame renders");
        let first = center(&mut compositor);
        assert!(
            first[0] <= 2,
            "the first draw's TIME should be 0, got {first:?}"
        );
        assert!(
            (i32::from(first[1]) - 26).abs() <= 3,
            "the first draw's FRAMEINDEX should be 1, got {first:?}"
        );

        compositor
            .render_frame(&state_a, &frame_at(100.0 + 1.0 / 60.0))
            .expect("second frame renders");
        let second = center(&mut compositor);
        assert!(
            second[0] <= 2,
            "the second draw's TIME should advance by one virtual tick, got {second:?}"
        );
        assert!(
            (i32::from(second[1]) - 51).abs() <= 3,
            "the second draw's FRAMEINDEX should be 2, got {second:?}"
        );

        // A new module id is the re-add/Scene-reload path: a fresh renderer
        // starts at TIME 0 and FRAMEINDEX 1 again.
        let state_b = isf_state(&[("module-b", "Time Probe", json!({}))]);
        compositor
            .render_frame(&state_b, &frame_at(110.0))
            .expect("re-added module frame renders");
        let reset = center(&mut compositor);
        assert!(
            reset[0] <= 2,
            "a re-added module's TIME should reset to 0, got {reset:?}"
        );
        assert!(
            (i32::from(reset[1]) - 26).abs() <= 3,
            "a re-added module's FRAMEINDEX should reset to 1, got {reset:?}"
        );

        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn isf_multi_pass_filter_renders_through_the_runtime() {
        let Some(engine) = try_engine() else {
            return;
        };
        let Some(registry) = corpus_registry() else {
            return;
        };
        let mut compositor = isf_compositor(engine, registry);

        // Bloom is a 7-pass filter: every pass renders into its own buffer and
        // the last one blits into the module target.
        let state = isf_state(&[
            ("module-a", "Checkerboard", json!({})),
            (
                "module-b",
                "Bloom",
                json!({"blurAmount": 6.0, "intensity": 1.0}),
            ),
        ]);
        compositor
            .render_frame(&state, &frame_info())
            .expect("frame renders");

        let pixels = compositor.read_main_rgba8().expect("main reads back");
        assert!(lit_pixels(&pixels) > 0, "Bloom produced an empty frame");
        let bloom = compositor.isf.get("module-b").expect("Bloom instance");
        let compiled = bloom.compiled.as_ref().expect("Bloom compiled");
        assert!(
            compiled.passes.len() >= 7,
            "Bloom should keep its multi-pass graph"
        );
    }

    #[test]
    fn interim_audio_payload_forwards_the_real_analyser_grid() {
        let mut audio = AudioFrame {
            bass: 0.5,
            mid: 0.25,
            treble: 0.75,
            beat: 0.4,
            sample_rate: 48_000.0,
            ..AudioFrame::default()
        };
        // Distinct values prove the payload is a conversion, not a band
        // replication: every lane/cell keeps its own analyser value.
        for (index, lane) in audio.lanes.iter_mut().enumerate() {
            *lane = index as f32 / 100.0;
        }
        for (index, cell) in audio.cells.iter_mut().enumerate() {
            *cell = 0.5 + index as f32 / 100.0;
        }
        for (index, lane) in audio.raw_lanes.iter_mut().enumerate() {
            *lane = 1.0 + index as f32 / 100.0;
        }
        for (index, cell) in audio.raw_cells.iter_mut().enumerate() {
            *cell = 2.0 + index as f32 / 100.0;
        }
        for (index, bin) in audio.freq_mag.iter_mut().enumerate() {
            *bin = index as f32;
        }
        audio.wave[0] = -0.5;
        audio.wave[1023] = 0.5;
        audio.byte_frequency_data[0] = 200;

        let payload = interim_band_payload(&audio, 7.25);

        assert_eq!(payload.sample_rate, 48_000.0);
        assert_eq!(payload.beat_phase, 7.25);
        assert_eq!(payload.lanes[0], 0.0);
        assert_eq!(payload.lanes[11], 0.11);
        assert_eq!(payload.cells[0], 0.5);
        assert_eq!(payload.cells[15], 0.65);
        assert_eq!(payload.raw.lanes[0], 1.0);
        assert_eq!(payload.raw.cells[15], 2.15);
        assert_eq!(payload.beat, 0.4);
        assert_eq!(payload.wave[0], -0.5);
        assert_eq!(payload.wave[1023], 0.5);
        assert_eq!(payload.freq_mag[0], 0.0);
        assert_eq!(payload.freq_mag[1023], 1023.0);
        assert_eq!(payload.byte_frequency_data[0], 200);
        assert!(
            payload.byte_frequency_data[1023..]
                .iter()
                .all(|byte| *byte == 0)
        );
    }

    #[test]
    fn silent_audio_payload_is_all_zeroes() {
        let payload = interim_band_payload(&AudioFrame::default(), 0.0);
        assert_eq!(payload.beat_phase, 0.0);
        assert!(payload.lanes.iter().all(|value| *value == 0.0));
        assert!(payload.cells.iter().all(|value| *value == 0.0));
        assert!(payload.wave.iter().all(|value| *value == 0.0));
        assert!(payload.freq_mag.iter().all(|value| *value == 0.0));
        assert_eq!(payload.sample_rate, 44_100.0);
    }

    // ————————————————— media inputs (WS-10) —————————————————

    /// A `Webcam` module over the shipped test patterns.
    fn webcam_state(camera: i64, scale: f64) -> EngineState {
        let mut state = EngineState::new();
        state.groups.push(group_with(
            "group-a",
            "Effects",
            &["module-a"],
            GROUP_ENABLED,
            1.0,
            true,
            true,
            json!(-1),
        ));
        state.modules.insert(
            "module-a".to_string(),
            two_d_module(
                "module-a",
                "Webcam",
                json!({
                    "scale": scale,
                    "position": [0.5, 0.5],
                    "imageSmoothing": false,
                    "camera": camera,
                }),
            ),
        );
        state
    }

    /// Start a test-pattern source, or `None` when the host cannot run one.
    fn start_test_source(
        media: &mut crate::media::MediaHub,
        source_id: &str,
        pattern: modv_media::video::TestPattern,
        width: u32,
        height: u32,
    ) -> Option<usize> {
        let config = modv_media::video::VideoSourceConfig::test_pattern(pattern)
            .with_mode(width, height, 30);
        match media.start(source_id, config) {
            Ok(index) => Some(index),
            Err(error) => {
                eprintln!("skipping media compositor test: {error}");
                None
            }
        }
    }

    /// Pump `sync_media` until the source has an uploaded texture.
    fn sync_until_uploaded(
        compositor: &mut Compositor,
        media: &mut crate::media::MediaHub,
        source_id: &str,
    ) {
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
        while std::time::Instant::now() < deadline {
            compositor.sync_media(media);
            if compositor
                .media_textures
                .get(source_id)
                .is_some_and(|texture| texture.view.is_some())
            {
                return;
            }
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        panic!("no frame uploaded for {source_id:?}");
    }

    fn media_texture_size(compositor: &Compositor, source_id: &str) -> Option<(u32, u32)> {
        compositor
            .media_textures
            .get(source_id)
            .filter(|texture| texture.view.is_some())
            .map(|texture| texture.size)
    }

    #[test]
    fn webcam_module_draws_the_running_media_source() {
        let Some(engine) = try_engine() else {
            return;
        };
        let mut media = crate::media::MediaHub::new();
        if !media.is_available() {
            eprintln!("skipping media compositor test: no GStreamer");
            return;
        }
        if start_test_source(
            &mut media,
            "cam-a",
            modv_media::video::TestPattern::White,
            SIZE,
            SIZE,
        )
        .is_none()
        {
            return;
        }

        let mut compositor = Compositor::new(&engine.device, &engine.queue);
        compositor.resize(SIZE, SIZE);
        sync_until_uploaded(&mut compositor, &mut media, "cam-a");
        assert_eq!(media_texture_size(&compositor, "cam-a"), Some((SIZE, SIZE)));

        compositor
            .render_frame(&webcam_state(1, 1.0), &frame_info())
            .expect("frame renders");
        let pixels = compositor.read_main_rgba8().expect("main reads back");

        // The white test pattern fills the module (scale 1 at 1:1 source and
        // canvas sizes), so every pixel is opaque white.
        assert_eq!(lit_pixels(&pixels), (SIZE * SIZE) as usize);
        assert_pixels_close(&pixels, [255, 255, 255, 255], 2, "white test pattern");
    }

    #[test]
    fn webcam_camera_prop_picks_the_indexed_source() {
        let Some(engine) = try_engine() else {
            return;
        };
        let mut media = crate::media::MediaHub::new();
        if !media.is_available() {
            return;
        }
        if start_test_source(
            &mut media,
            "cam-a",
            modv_media::video::TestPattern::Black,
            SIZE,
            SIZE,
        )
        .is_none()
        {
            return;
        }
        start_test_source(
            &mut media,
            "cam-b",
            modv_media::video::TestPattern::White,
            SIZE,
            SIZE,
        )
        .expect("second test source");

        let mut compositor = Compositor::new(&engine.device, &engine.queue);
        compositor.resize(SIZE, SIZE);
        sync_until_uploaded(&mut compositor, &mut media, "cam-a");
        sync_until_uploaded(&mut compositor, &mut media, "cam-b");

        // `camera: 1` is the first started source (black) …
        compositor
            .render_frame(&webcam_state(1, 1.0), &frame_info())
            .expect("camera 1 renders");
        let pixels = compositor.read_main_rgba8().expect("main reads back");
        assert_pixels_close(&pixels, [0, 0, 0, 255], 2, "camera 1 (black pattern)");

        // … `camera: 2` the second (white) …
        compositor
            .render_frame(&webcam_state(2, 1.0), &frame_info())
            .expect("camera 2 renders");
        let pixels = compositor.read_main_rgba8().expect("main reads back");
        assert_pixels_close(&pixels, [255, 255, 255, 255], 2, "camera 2 (white pattern)");

        // … and an out-of-range index falls back to the first source, exactly
        // like `selectWebcamSource`.
        compositor
            .render_frame(&webcam_state(9, 1.0), &frame_info())
            .expect("camera 9 renders");
        let pixels = compositor.read_main_rgba8().expect("main reads back");
        assert_pixels_close(&pixels, [0, 0, 0, 255], 2, "out-of-range camera");
    }

    #[test]
    fn stopping_a_media_source_disposes_its_texture() {
        let Some(engine) = try_engine() else {
            return;
        };
        let mut media = crate::media::MediaHub::new();
        if !media.is_available() {
            return;
        }
        if start_test_source(
            &mut media,
            "cam-a",
            modv_media::video::TestPattern::White,
            SIZE,
            SIZE,
        )
        .is_none()
        {
            return;
        }

        let mut compositor = Compositor::new(&engine.device, &engine.queue);
        compositor.resize(SIZE, SIZE);
        sync_until_uploaded(&mut compositor, &mut media, "cam-a");
        assert_eq!(media_texture_size(&compositor, "cam-a"), Some((SIZE, SIZE)));

        assert!(media.stop("cam-a"));
        compositor.sync_media(&mut media);

        assert!(
            compositor.media_textures.is_empty(),
            "a stopped source's uploaded texture is released"
        );
        compositor
            .render_frame(&webcam_state(1, 1.0), &frame_info())
            .expect("frame renders without a source");
        let pixels = compositor.read_main_rgba8().expect("main reads back");
        assert_eq!(
            lit_pixels(&pixels),
            0,
            "Webcam draws nothing without a source"
        );
    }

    #[test]
    fn restarting_a_source_at_a_new_size_recreates_the_texture() {
        let Some(engine) = try_engine() else {
            return;
        };
        let mut media = crate::media::MediaHub::new();
        if !media.is_available() {
            return;
        }
        let small = SIZE / 2;
        if start_test_source(
            &mut media,
            "cam-a",
            modv_media::video::TestPattern::White,
            small,
            small,
        )
        .is_none()
        {
            return;
        }

        let mut compositor = Compositor::new(&engine.device, &engine.queue);
        compositor.resize(SIZE, SIZE);
        sync_until_uploaded(&mut compositor, &mut media, "cam-a");
        assert_eq!(
            media_texture_size(&compositor, "cam-a"),
            Some((small, small))
        );

        media.stop("cam-a");
        compositor.sync_media(&mut media);
        assert!(compositor.media_textures.is_empty());

        start_test_source(
            &mut media,
            "cam-a",
            modv_media::video::TestPattern::Black,
            SIZE,
            SIZE,
        )
        .expect("the source restarts at the output size");
        sync_until_uploaded(&mut compositor, &mut media, "cam-a");
        assert_eq!(
            media_texture_size(&compositor, "cam-a"),
            Some((SIZE, SIZE)),
            "the restarted source's texture is rebuilt at its new size"
        );
    }

    #[test]
    fn an_unaligned_frame_width_uploads_without_dropping_pixels() {
        let Some(engine) = try_engine() else {
            return;
        };
        let mut media = crate::media::MediaHub::new();
        if !media.is_available() {
            return;
        }
        // 322 * 4 = 1288 bytes per row: not a 256-byte multiple, so the upload
        // takes the padded path.
        let (width, height) = (322, 242);
        if start_test_source(
            &mut media,
            "cam-a",
            modv_media::video::TestPattern::White,
            width,
            height,
        )
        .is_none()
        {
            return;
        }

        let mut compositor = Compositor::new(&engine.device, &engine.queue);
        compositor.resize(width, height);
        sync_until_uploaded(&mut compositor, &mut media, "cam-a");
        assert_eq!(
            media_texture_size(&compositor, "cam-a"),
            Some((width, height))
        );

        compositor
            .render_frame(&webcam_state(1, 1.0), &frame_info())
            .expect("frame renders");
        let pixels = compositor.read_main_rgba8().expect("main reads back");
        assert_eq!(
            lit_pixels(&pixels),
            (width * height) as usize,
            "the unaligned upload covers every pixel"
        );
        for (index, pixel) in pixels.as_chunks::<4>().0.iter().enumerate() {
            assert_eq!(
                &pixel[0..4],
                &[255, 255, 255, 255],
                "unaligned upload pixel {index}"
            );
        }
    }

    // ————————————————— NDI receivers (WS-11) —————————————————

    /// A receiver registered and connected without libndi, holding one frame.
    fn ndi_with_frame(width: u32, height: u32, value: u8) -> crate::ndi_runtime::NdiRuntime {
        let mut ndi = crate::ndi_runtime::NdiRuntime::new();
        ndi.test_install_receiver_frame(
            "receiver-1",
            width,
            height,
            vec![value; width as usize * height as usize * 4],
        );
        ndi
    }

    #[test]
    fn ndi_receiver_frames_resolve_as_texture_sources() {
        let Some(engine) = try_engine() else {
            return;
        };
        let mut compositor = Compositor::new(&engine.device, &engine.queue);
        compositor.resize(SIZE, SIZE);
        let ndi = ndi_with_frame(4, 4, 255);

        compositor.sync_ndi(&ndi);

        assert_eq!(compositor.ndi_order, vec!["receiver-1".to_string()]);
        assert!(
            compositor
                .ndi_textures
                .get("ndi:receiver-1")
                .is_some_and(|texture| texture.view.is_some()),
            "the receiver frame was uploaded under ndi:<id>"
        );
        assert!(compositor.surface_view("ndi:receiver-1").is_some());
        assert!(compositor.surface_view("receiver-1").is_some());

        // A saved canvas prop (the legacy aux-canvas shape) resolves too.
        let request = TextureRequest::from_value(Some(&json!({
            "type": "canvas",
            "location": "outputs/auxillaryCanvas",
            "options": { "id": "ndi:receiver-1" },
        })))
        .expect("texture request");
        assert!(compositor.media_view_for(&request).is_some());
    }

    #[test]
    fn texture_2d_draws_an_ndi_receiver_texture() {
        let Some(engine) = try_engine() else {
            return;
        };
        let mut compositor = Compositor::new(&engine.device, &engine.queue);
        compositor.resize(SIZE, SIZE);
        let ndi = ndi_with_frame(4, 4, 255);
        compositor.sync_ndi(&ndi);

        let mut state = EngineState::new();
        state.groups.push(group_with(
            "group-a",
            "Effects",
            &["module-a"],
            GROUP_ENABLED,
            1.0,
            true,
            true,
            json!(-1),
        ));
        state.modules.insert(
            "module-a".to_string(),
            two_d_module(
                "module-a",
                "Texture 2D",
                json!({
                    "scale": 1.0,
                    "texture": {
                        "type": "canvas",
                        "location": "outputs/auxillaryCanvas",
                        "options": { "id": "ndi:receiver-1" },
                    },
                }),
            ),
        );

        compositor
            .render_frame(&state, &frame_info())
            .expect("frame renders");
        let pixels = compositor.read_main_rgba8().expect("main reads back");
        assert!(
            lit_pixels(&pixels) > 0,
            "Texture 2D samples the receiver's frame"
        );
    }

    #[test]
    fn webcam_selects_an_ndi_receiver_after_the_cameras() {
        let Some(engine) = try_engine() else {
            return;
        };
        let mut compositor = Compositor::new(&engine.device, &engine.queue);
        compositor.resize(SIZE, SIZE);
        let ndi = ndi_with_frame(4, 4, 255);
        compositor.sync_ndi(&ndi);

        // No cameras are running, so camera `1` is the first NDI receiver.
        compositor
            .render_frame(&webcam_state(1, 1.0), &frame_info())
            .expect("frame renders");
        let pixels = compositor.read_main_rgba8().expect("main reads back");
        assert!(lit_pixels(&pixels) > 0, "Webcam draws the NDI frame");
    }

    #[test]
    fn a_disabled_ndi_receiver_drops_its_texture() {
        let Some(engine) = try_engine() else {
            return;
        };
        let mut compositor = Compositor::new(&engine.device, &engine.queue);
        compositor.resize(SIZE, SIZE);
        let mut ndi = ndi_with_frame(4, 4, 255);
        compositor.sync_ndi(&ndi);
        assert!(!compositor.ndi_textures.is_empty());

        ndi.disable_receiver("receiver-1").expect("receiver exists");
        compositor.sync_ndi(&ndi);

        assert!(compositor.ndi_textures.is_empty());
        assert!(compositor.ndi_order.is_empty());
        assert!(compositor.surface_view("ndi:receiver-1").is_none());
    }

    #[test]
    fn texture_2d_does_not_use_the_camera_sources() {
        let Some(engine) = try_engine() else {
            return;
        };
        let mut media = crate::media::MediaHub::new();
        if !media.is_available() {
            return;
        }
        if start_test_source(
            &mut media,
            "cam-a",
            modv_media::video::TestPattern::White,
            SIZE,
            SIZE,
        )
        .is_none()
        {
            return;
        }

        let mut compositor = Compositor::new(&engine.device, &engine.queue);
        compositor.resize(SIZE, SIZE);
        sync_until_uploaded(&mut compositor, &mut media, "cam-a");

        let mut state = EngineState::new();
        state.groups.push(group_with(
            "group-a",
            "Effects",
            &["module-a"],
            GROUP_ENABLED,
            1.0,
            true,
            true,
            json!(-1),
        ));
        state.modules.insert(
            "module-a".to_string(),
            two_d_module("module-a", "Texture 2D", json!({ "scale": 1.0 })),
        );

        compositor
            .render_frame(&state, &frame_info())
            .expect("frame renders");
        let pixels = compositor.read_main_rgba8().expect("main reads back");
        assert_eq!(
            lit_pixels(&pixels),
            0,
            "Texture 2D resolves its `texture` prop, not a camera source"
        );
    }

    // ————————————————— MilkDrop `.mlk` compositor path —————————————————

    /// A `.mlk` preset that parses into warp/comp shaders known to translate
    /// cleanly (the same bodies the runtime's compile tests use). The module
    /// name is the file stem, exactly like the ISF path.
    const MILK_VALID_PRESET: &str = "[preset00]\n\
        title=Valid Preset - Test Author\n\
        warp_1=shader_body {\n\
        warp_2=float2 uv = uv_orig + float2(roam_cos, roam_sin) * 0.01;\n\
        warp_3=float3 ret = tex2D(sampler_main, uv).rgb;\n\
        warp_4=}\n\
        comp_1=shader_body {\n\
        comp_2=float3 ret = GetMain(uv_orig).rgb;\n\
        comp_3=}\n";

    /// A registry that discovers one valid `.mlk` preset, plus its temp dir
    /// (kept alive for the test — a GREEN may re-read the preset from disk).
    fn milkdrop_registry() -> Option<(Arc<ModuleRegistry>, std::path::PathBuf)> {
        let dir = std::env::temp_dir().join(format!(
            "modv-app-milk-compositor-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir_all(&dir).expect("MilkDrop temp dir");
        std::fs::write(dir.join("Valid Preset.mlk"), MILK_VALID_PRESET)
            .expect("write test .mlk preset");
        let registry = Arc::new(ModuleRegistry::build_with_milkdrop(
            None,
            &[],
            std::slice::from_ref(&dir),
        ));
        if registry.milkdrop_definition("Valid Preset").is_none() {
            eprintln!("skipping MilkDrop compositor test: preset was not registered");
            let _ = std::fs::remove_dir_all(&dir);
            return None;
        }
        Some((registry, dir))
    }

    /// A `.mlk` preset whose composite output is a flat red frame, so a Gallery
    /// thumbnail can assert that the isolated preview rendered the preset.
    const MILK_PREVIEW_PRESET: &str = "[preset00]\n\
        title=Preview Red - Test Author\n\
        warp_1=shader_body {\n\
        warp_2=float3 ret = tex2D(sampler_main, uv_orig).rgb;\n\
        warp_3=}\n\
        comp_1=shader_body {\n\
        comp_2=float3 ret = float3(1.0, 0.0, 0.0);\n\
        comp_3=}\n";

    /// A registry that discovers the flat-red preview preset.
    fn milkdrop_preview_registry() -> Option<(Arc<ModuleRegistry>, std::path::PathBuf)> {
        let dir = std::env::temp_dir().join(format!(
            "modv-app-milk-preview-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir_all(&dir).expect("MilkDrop preview temp dir");
        std::fs::write(dir.join("Preview Red.mlk"), MILK_PREVIEW_PRESET)
            .expect("write preview .mlk preset");
        let registry = Arc::new(ModuleRegistry::build_with_milkdrop(
            None,
            &[],
            std::slice::from_ref(&dir),
        ));
        if registry.milkdrop_definition("Preview Red").is_none() {
            eprintln!("skipping MilkDrop preview test: preset was not registered");
            let _ = std::fs::remove_dir_all(&dir);
            return None;
        }
        Some((registry, dir))
    }

    /// A module record with `meta.type == "milkdrop"` — what `meta_fields`
    /// emits for a registered `.mlk` preset.
    fn milkdrop_module(module_id: &str, name: &str) -> ModuleInstance {
        serde_json::from_value(json!({
            "$id": module_id,
            "$moduleName": name,
            "meta": {
                "name": name,
                "type": "milkdrop",
                "enabled": true,
                "alpha": 1.0,
                "compositeOperation": "normal"
            },
            "props": {},
            "data": {}
        }))
        .expect("MilkDrop module decodes")
    }

    /// One clearing `Effects` group holding the given MilkDrop modules.
    fn milkdrop_state(modules: &[(&str, &str)]) -> EngineState {
        let ids: Vec<&str> = modules.iter().map(|(id, _)| *id).collect();
        let mut state = EngineState::new();
        state.groups.push(group_with(
            "group-a",
            "Effects",
            &ids,
            GROUP_ENABLED,
            1.0,
            true,
            true,
            json!(-1),
        ));
        for (id, name) in modules {
            state
                .modules
                .insert(id.to_string(), milkdrop_module(id, name));
        }
        state
    }

    fn isf_document(inputs: &[(&str, &str)]) -> IsfDocument {
        IsfDocument {
            version: 2.0,
            declared_version: Some(2.0),
            metadata: json!({}),
            inputs: inputs
                .iter()
                .map(|(name, type_)| IsfInput {
                    name: (*name).to_string(),
                    type_: (*type_).to_string(),
                    default: Value::Null,
                    min: None,
                    max: None,
                    values: Vec::new(),
                    labels: Vec::new(),
                    label: None,
                })
                .collect(),
            passes: Vec::new(),
            fragment_source: String::new(),
            vertex_source: None,
            upgraded: false,
        }
    }

    #[test]
    fn isf_values_coerce_every_uniform_input_type() {
        let document = isf_document(&[
            ("gain", "float"),
            ("count", "long"),
            ("enabled", "bool"),
            ("center", "point2D"),
            ("tint", "color"),
            ("inputImage", "image"),
        ]);
        let props = json!({
            "gain": 0.25,
            "count": 3.9,
            "enabled": 1,
            "center": [0.5, -0.5],
            "tint": [0.1, 0.2, 0.3, 0.4],
            "inputImage": "ignored"
        });

        let values = isf_values(&document, &props);
        assert_eq!(values["gain"], IsfValue::Float(0.25));
        assert_eq!(values["count"], IsfValue::Int(3));
        assert_eq!(values["enabled"], IsfValue::Bool(true));
        assert_eq!(values["center"], IsfValue::Vec2([0.5, -0.5]));
        assert_eq!(values["tint"], IsfValue::Vec4([0.1, 0.2, 0.3, 0.4]));
        assert!(
            !values.contains_key("inputImage"),
            "texture inputs are not uniform members"
        );
    }

    #[test]
    fn isf_values_skip_missing_or_wrongly_shaped_floats_and_vectors() {
        let document = isf_document(&[("gain", "float"), ("center", "point2D"), ("tint", "color")]);
        let props = json!({
            "gain": "0.5",       // numeric strings are not float props
            "center": [0.5],     // needs both components
            "tint": [0.1, 0.2],  // needs all four
        });

        let values = isf_values(&document, &props);
        assert!(values.is_empty(), "{values:?}");
    }

    #[test]
    fn isf_int_tolerates_numbers_strings_and_bools() {
        assert_eq!(isf_int(&json!(-7.9)), -7);
        assert_eq!(isf_int(&json!(" 42 ")), 42);
        assert_eq!(isf_int(&json!(true)), 1);
        assert_eq!(isf_int(&json!(false)), 0);
        assert_eq!(isf_int(&json!("nope")), 0);
        assert_eq!(isf_int(&json!(null)), 0);
        assert_eq!(isf_int(&json!([1])), 0);
    }

    #[test]
    fn isf_bool_inputs_follow_javascript_truthiness() {
        let document = isf_document(&[
            ("zero", "bool"),
            ("one", "bool"),
            ("text", "bool"),
            ("empty", "bool"),
            ("array", "bool"),
            ("object", "bool"),
            ("missing", "bool"),
        ]);
        let props = json!({
            "zero": 0,
            "one": 1,
            "text": "false",
            "empty": "",
            "array": [],
            "object": {}
        });

        let values = isf_values(&document, &props);
        assert_eq!(values["zero"], IsfValue::Bool(false));
        assert_eq!(values["one"], IsfValue::Bool(true));
        assert_eq!(values["text"], IsfValue::Bool(true), "JS `!!'false'`");
        assert_eq!(values["empty"], IsfValue::Bool(false));
        assert_eq!(values["array"], IsfValue::Bool(true));
        assert_eq!(values["object"], IsfValue::Bool(true));
        assert_eq!(values["missing"], IsfValue::Bool(false));
    }

    #[test]
    fn milkdrop_texture_id_is_distinct_from_other_module_targets() {
        let id = "module-a";
        let milk = milkdrop_texture_id(id);
        assert_ne!(milk, isf_texture_id(id), "collides with the ISF target id");
        assert_ne!(
            milk,
            point10_texture_id(id),
            "collides with the Point10 target id"
        );
        assert_ne!(milk, two_d_texture_id(id), "collides with the 2D canvas id");
        assert_eq!(
            milk.as_str(),
            "milkdrop:module-a",
            "the id is stable per module"
        );
        assert_ne!(milk, milkdrop_texture_id("module-b"), "one id per module");
    }

    #[test]
    fn milkdrop_module_renders_through_the_compositor() {
        let Some(engine) = try_engine() else {
            return;
        };
        let Some((registry, dir)) = milkdrop_registry() else {
            return;
        };
        let mut compositor = Compositor::with_registry(&engine.device, &engine.queue, registry);
        compositor.resize(SIZE, SIZE);

        let state = milkdrop_state(&[("module-a", "Valid Preset")]);
        compositor
            .render_frame(&state, &frame_info())
            .expect("MilkDrop frame renders");

        assert!(
            compositor
                .surfaces
                .contains_key(&milkdrop_texture_id("module-a")),
            "a meta.type=\"milkdrop\" module did not register its MilkDrop target surface \
             (it was skipped as an unknown type)"
        );
        assert!(
            !compositor.failed_milkdrop.contains("module-a"),
            "a valid .mlk preset was disabled"
        );
        let _ = std::fs::remove_dir_all(dir);
    }

    /// MilkDrop's warp pass must resample the preset's own previous output, not
    /// the (initially black) group canvas. Two ping-pong output textures make
    /// that possible; without the swap the feedback loop never accumulates.
    #[test]
    fn milkdrop_feedback_uses_the_previous_own_output() {
        let Some(engine) = try_engine() else {
            return;
        };
        let Some((registry, dir)) = milkdrop_registry() else {
            return;
        };
        let mut compositor = Compositor::with_registry(&engine.device, &engine.queue, registry);
        compositor.resize(SIZE, SIZE);
        let state = milkdrop_state(&[("module-a", "Valid Preset")]);

        compositor
            .render_frame(&state, &frame_info())
            .expect("first MilkDrop frame renders");
        let first = format!(
            "{:?}",
            compositor.milkdrop["module-a"]
                .target
                .as_ref()
                .unwrap()
                .texture
        );
        compositor
            .render_frame(&state, &frame_info())
            .expect("second MilkDrop frame renders");
        let second = format!(
            "{:?}",
            compositor.milkdrop["module-a"]
                .target
                .as_ref()
                .unwrap()
                .texture
        );

        assert_ne!(
            first, second,
            "the MilkDrop output must ping-pong so the previous frame can feed the warp pass"
        );
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn set_registry_clears_failed_milkdrop() {
        let Some(engine) = try_engine() else {
            return;
        };
        let registry = Arc::new(ModuleRegistry::builtin());
        let mut compositor =
            Compositor::with_registry(&engine.device, &engine.queue, Arc::clone(&registry));

        // Seed a failure the way a bad compile/draw would.
        compositor.failed_milkdrop.insert("module-a".to_string());
        assert!(compositor.failed_milkdrop.contains("module-a"));

        compositor.set_registry(registry);

        assert!(
            !compositor.failed_milkdrop.contains("module-a"),
            "a registry swap must clear failed MilkDrop modules so they can be retried"
        );
    }

    #[test]
    fn malformed_milkdrop_module_is_failed_and_skipped() {
        let Some(engine) = try_engine() else {
            return;
        };
        let Some((registry, dir)) = milkdrop_registry() else {
            return;
        };
        let mut compositor = Compositor::with_registry(&engine.device, &engine.queue, registry);
        compositor.resize(SIZE, SIZE);

        // A module claiming `meta.type == "milkdrop"` whose name has no
        // registered `.mlk` definition (the MilkDrop analogue of ISF's
        // unregistered-shader path) must be cached as failed, not panic.
        let state = milkdrop_state(&[("module-a", "Not In The Registry")]);
        compositor
            .render_frame(&state, &frame_info())
            .expect("first frame renders");
        assert!(
            compositor.failed_milkdrop.contains("module-a"),
            "a broken/unregistered .mlk module must be added to failed_milkdrop"
        );

        // The failure cache must make the next frame a no-op, not a panic.
        compositor
            .render_frame(&state, &frame_info())
            .expect("second frame skips the failed module without panicking");
        let _ = std::fs::remove_dir_all(dir);
    }
}
