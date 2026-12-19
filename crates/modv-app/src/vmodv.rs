//! The VmodV single-process shell (`modv` binary): winit + egui + the
//! in-process engine.
//!
//! One egui UI window and one compositor-owned output window sharing a single
//! `wgpu::Device`/`Queue`. The compositor's main texture is registered with
//! `egui-wgpu` as a native texture, so the live output preview has no readback
//! and no IPC. The UI reads an [`EngineSnapshot`] built from the authoritative
//! [`Store`] and emits [`UiAction`]s that are dispatched before the next render.

use std::collections::{HashMap, VecDeque};
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::Arc;
use std::time::{Duration, Instant};

use egui_wgpu::{Renderer as EguiRenderer, RendererOptions, ScreenDescriptor};
use egui_winit::State as EguiWinitState;
use modv_media::audio::engine::AudioFeed;
use modv_media::osc::{DEFAULT_OSC_HOST, DEFAULT_OSC_PORT};
use modv_render::Engine;
use modv_render::surface::{SurfaceTarget, create_surface, create_surface_with_present_mode};
use modv_render::wgpu;
use modv_renderers::two_d::AudioFrame;
use modv_ui::model::{
    ExpressionView, InheritTarget, NdiOutputView, NdiReceiverView, NdiSenderView, NdiSnapshot,
    NdiSourceView, OscServerView, OscSnapshot, osc_addresses,
};
use modv_ui::model::{ScreenCaptureView, ScreenShareKindView, ScreenSourceView};
use modv_ui::{
    AudioDeviceView, AudioSelectionView, AudioView, CameraModeView, CameraView, EngineHealth,
    EngineSnapshot, FileDialogAction, GroupView, InputLinkView, MediaAction, MediaLibraryView,
    MediaSnapshot, MediaSourceView, MidiDeviceView, MidiSnapshot, ModuleMetaView, ModuleView,
    PerformanceView, PlaylistsView, PluginInfoView, PluginPropView, PluginView, PreviewRequest,
    PreviewTexture, ProjectView, PropComponentView, PropEnumMember, PropView, RowMonitorView,
    SceneCellGroupView, SceneLayerView, SceneView, SidePanelTab, TextureSourceView, TweenView,
    UiAction, UiCommand, UiState, VideoSourceProblemView, VideoTransportAction, VideoTransportView,
    gallery_preview_key, scene_preview_key,
};
use serde_json::Value;
use winit::application::ApplicationHandler;
use winit::dpi::{LogicalPosition, LogicalSize, PhysicalSize};
use winit::event::{ElementState, MouseButton, WindowEvent};
use winit::event_loop::{ActiveEventLoop, ControlFlow, EventLoop};
use winit::keyboard::ModifiersState;
use winit::window::{Fullscreen, Window, WindowAttributes, WindowId};

use crate::cli::{AudioSourceSelection, Cli};
use crate::compositor::{Compositor, FrameInfo, PendingReadback, RowFadeInfo};
use crate::control_socket::{Command, ControlServer, QueuedRequest};
use crate::media::MediaHub;
use crate::media_dialogs::{self, DocumentKind, FilePicker};
use crate::media_probe::{MediaProbeResult, MediaProbeWorker};
use crate::media_profiles::{self, DEFAULT_PROFILE, PROJECT_SETTINGS_FILENAME, ProjectSettings};
use crate::media_settings::{CameraMode, MediaSettings, plan_restore, resolve_mode};
use crate::media_watch::{MediaFolder, MediaWatcher};
use crate::midi::MidiClient;
use crate::ndi_readback::NdiReadback;
use crate::pacing::{BeatPhase, FramePacer, ShaderClock};
use crate::plugin_runtime::{self, PluginRuntime, VmodvStateReader};
use crate::report::AdapterSummary;
use crate::scene_transition::SceneTransitionInfo;
use crate::screen_share::{
    SCREEN_SOURCE_ID, ScreenAnswer, ScreenRequest, ScreenShare, ScreenShareError, ScreenShareKind,
    ScreenStream, spawn_portal_request,
};
use crate::store_ops::Store;
use crate::ui_layout::{LAYOUT_SETTINGS_FILENAME, LayoutSettings};
use crate::video_sources::VideoSources;
use crate::window::{
    DoubleClickTracker, OutputPressAction, is_fullscreen_exit_key, is_fullscreen_toggle_key,
    output_press_action,
};
use crate::window_state::{SavedWindow, WINDOW_STATE_FILENAME, WindowState, user_data_dir};
use modv_engine::engine_state::{
    GALLERY_GROUP_NAME, GROUP_ENABLED, Group, ModuleInstance, js_truthy,
};
use modv_engine::scene_transition_pick::{
    FADE_TRANSITION, NATIVE_TRANSITION_NAMES, NONE_TRANSITION,
};
use modv_engine::tweens::TweenDescriptor;
use modv_media::video::{PortalError, PortalStream, ScreenSupport, TestPattern, VideoSourceConfig};

/// The VmodV shell's run loop.
pub fn run(cli: Cli, engine: Engine, adapter: AdapterSummary) -> Result<(), String> {
    let event_loop =
        EventLoop::new().map_err(|error| format!("failed to create event loop: {error}"))?;
    // The control socket is opt-in and bound before the shell starts, so a
    // harness can connect (and queue requests) while the (expensive) media
    // library / plugin / GPU initialisation is still running.
    let control = match cli.socket.as_deref() {
        Some(path) => {
            let server = ControlServer::bind(path).map_err(|error| {
                format!("failed to bind control socket {}: {error}", path.display())
            })?;
            eprintln!(
                "ui: INFO control socket listening on {}",
                server.path().display()
            );
            Some(server)
        }
        None => None,
    };
    let mut app = VmodvApp::new(cli, engine, adapter, control);
    event_loop
        .run_app(&mut app)
        .map_err(|error| format!("VmodV event loop failed: {error}"))?;
    app.shutdown();
    Ok(())
}

/// The output window's default geometry (logical pixels).
const OUTPUT_WIDTH: u32 = 960;
const OUTPUT_HEIGHT: u32 = 540;

/// How often the NDI and OSC panels re-read the engine while their tab is
/// visible. The engine runtime is cheap to read, but the panels only need to
/// show sender/receiver/address changes at a human cadence; hidden tabs do not
/// poll at all.
const PANEL_POLL_INTERVAL: Duration = Duration::from_secs(1);

/// Minimum interval between hover-preview renders.
///
/// A preview is a read-back, so it must never compete with the live output
/// frame. Requests are held (and a newer hover replaces them) until the main
/// GPU queue is idle and this interval has elapsed; a thumbnail arriving a
/// fraction of a second late is preferable to dropping output frames.
const PREVIEW_INTERVAL: Duration = Duration::from_millis(250);

/// A request older than this is stale (the pointer left the tile before the
/// preview could be rendered).
const PREVIEW_REQUEST_TTL: Duration = Duration::from_secs(2);

/// Gallery thumbnails are 108×76; 128×72 is enough detail for the tile and a
/// quarter of the pixels of the old 256×144 preview.
const MODULE_PREVIEW_SIZE: (u32, u32) = (128, 72);

/// Scene-grid hover cells; half the old 320×180 preview.
const SCENE_PREVIEW_SIZE: (u32, u32) = (160, 90);

/// Portal answers kept around after their request was cancelled, so a late
/// answer is recognised as stale instead of starting a source. The one pending
/// request is always the newest; older channels are abandoned dialogs the user
/// has not answered yet.
const MAX_SCREEN_ANSWERS: usize = 8;

/// One compositor-owned output window.
struct OutputWindow {
    window: Arc<Window>,
    surface: SurfaceTarget,
}

/// One uploaded egui preview texture and its pixel size.
struct PreviewEntry {
    handle: egui::TextureHandle,
    width: u32,
    height: u32,
}

/// One performance row's layer monitor: the live Group rendering the row and
/// the egui native texture holding its slow-cadence GPU snapshot.
///
/// The texture is registered after the row's first monitored refresh; the
/// entry (and the compositor-side snapshot) is dropped as soon as the row's
/// Group changes or disappears — a Scene apply rebuilds Groups with fresh ids,
/// so the old snapshot must never be sampled as if it were current.
struct RowMonitorEntry {
    group_id: String,
    texture: Option<egui::TextureId>,
    width: u32,
    height: u32,
}

/// A tessellated egui frame waiting for the present pass.
struct PendingUiFrame {
    clipped: Vec<egui::ClippedPrimitive>,
    pixels_per_point: f32,
    free: Vec<egui::TextureId>,
}

/// The negotiated analysis rate of the running VmodV capture feed.
///
/// Every rate readout in the shell — the Audio panel's active banner and
/// picker, the status bar, the Tempo window and the Info panel — reads this
/// cache, so it reports the rate capture actually negotiated
/// ([`AudioFeed::sample_rate`]) instead of cpal's 44.1 kHz
/// `default_input_config()` heuristic. It is `None` whenever no feed is
/// running (a failed pump, a stopped capture, or a startup without a device),
/// which is exactly when the UI omits the rate.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
struct AudioCaptureRate(Option<u32>);

impl AudioCaptureRate {
    /// Adopt the rate of a newly opened feed. A non-finite/zero rate is
    /// reported as unknown rather than rendered as `0 Hz`.
    fn opened(&mut self, feed_rate: f32) {
        self.0 = negotiated_sample_rate(feed_rate);
    }

    /// Forget the rate once the feed stops; the UI then omits it.
    fn stopped(&mut self) {
        self.0 = None;
    }

    fn get(self) -> Option<u32> {
        self.0
    }
}

/// `AudioFeed::sample_rate()` is an `f32`; the UI renders whole hertz.
fn negotiated_sample_rate(feed_rate: f32) -> Option<u32> {
    let rate = feed_rate.round();
    (rate.is_finite() && rate > 0.0).then_some(rate as u32)
}

/// Bind the default OSC listener and return its view.
///
/// Electron creates the same `0.0.0.0:3333` server at startup
/// (`application/index.js:471`); without it OSC Input Links never receive in
/// VmodV mode. A failure (port in use, no network) is logged once and is not
/// fatal — the rest of the shell keeps working.
fn start_default_osc_listener(store: &mut Store) -> Vec<OscServerView> {
    match start_osc_listener(store, DEFAULT_OSC_HOST, DEFAULT_OSC_PORT) {
        Ok(server) => {
            eprintln!(
                "ui: INFO OSC listener on {} (default)",
                server.address_label()
            );
            vec![server]
        }
        Err(error) => {
            eprintln!(
                "ui: WARN could not start the default OSC listener on \
                 {DEFAULT_OSC_HOST}:{DEFAULT_OSC_PORT}: {error}"
            );
            Vec::new()
        }
    }
}

/// Bind one OSC listener through the engine's `osc/createServer` action.
fn start_osc_listener(store: &mut Store, host: &str, port: u16) -> Result<OscServerView, String> {
    let reply = store
        .dispatch(
            "osc/createServer",
            serde_json::json!({ "host": host, "port": port }),
        )
        .map_err(|error| error.to_string())?;
    OscServerView::from_create_reply(&reply)
        .ok_or_else(|| format!("unexpected osc/createServer reply: {reply}"))
}

/// Read the engine's NDI runtime into the panel view.
fn ndi_snapshot(store: &Store) -> NdiSnapshot {
    let runtime = store.ndi();
    let config = runtime.config();
    let sender = runtime.sender_status();

    NdiSnapshot {
        available: runtime.available(),
        library_path: runtime.library_path(),
        output: NdiOutputView {
            enabled: config.output_enabled,
            name: config.output_name.clone(),
            width: config.output_width,
            height: config.output_height,
            follow_output_size: config.follow_modv_output_size,
            follow_fps: config.follow_modv_fps,
            target_fps: config.output_target_fps,
        },
        sender: NdiSenderView {
            running: sender.running,
            unavailable: sender.unavailable,
            error: sender.error,
            frames_sent: sender.frames_sent,
        },
        discovering: runtime.discovering(),
        show_local_sources: runtime.show_local_sources(),
        sources: runtime
            .sources()
            .iter()
            .map(|source| NdiSourceView {
                name: source.name.clone(),
                url_address: source.url_address.clone(),
            })
            .collect(),
        receivers: runtime
            .receivers()
            .iter()
            .map(|receiver| NdiReceiverView {
                id: receiver.id.clone(),
                source_name: receiver.source_name.clone(),
                url_address: receiver.url_address.clone(),
                enabled: receiver.enabled,
                state: receiver.state.as_str().to_string(),
                source: receiver.source.clone(),
                error: receiver.error.clone(),
                width: receiver.width,
                height: receiver.height,
                frames: receiver.frames,
            })
            .collect(),
    }
}

/// Read the engine's OSC state into the panel view.
fn osc_snapshot(store: &Store, servers: &[OscServerView]) -> OscSnapshot {
    let state = store.state();
    let addresses = state.osc.get("data").map(osc_addresses).unwrap_or_default();

    OscSnapshot {
        servers: servers.to_vec(),
        addresses,
    }
}

/// Build the Plugins panel read model from the authoritative runtime.
///
/// Pure and cheap: the descriptor props are already serialised values, so this
/// parses each schema into a [`PluginPropView`] without evaluating JavaScript.
/// The shell calls it at 1 Hz while the tab is visible and after every plugin
/// command, never per frame.
fn plugin_snapshot(runtime: &PluginRuntime) -> PluginView {
    let plugins = runtime
        .plugins()
        .iter()
        .map(|entry| PluginInfoView {
            path: entry.path.clone(),
            name: entry.name.clone(),
            author: entry.author.clone(),
            version: entry.version.clone(),
            enabled: entry.enabled,
            active: entry.active,
            loaded: entry.loaded,
            failed: entry.failed,
            error: entry.error.clone(),
            source_bytes: entry.source_bytes,
            capture: entry.capture.map(|capture| [capture.width, capture.height]),
            props: entry
                .props
                .as_object()
                .map(|props| {
                    props
                        .iter()
                        .filter_map(|(name, schema)| PluginPropView::from_schema(name, schema))
                        .collect()
                })
                .unwrap_or_default(),
        })
        .collect();
    PluginView {
        enabled: runtime.settings().enabled,
        consented: runtime.consented(),
        loaded_count: runtime.loaded_count(),
        plugins,
        logs: runtime.logs().to_vec(),
        capture: runtime
            .capture_config()
            .map(|capture| [capture.width, capture.height]),
    }
}

/// A portal request's worker-thread receiver.
///
/// The request id travels with the receiver: the state machine only applies an
/// answer while that id is still pending, so a cancelled request's late answer
/// is dropped (and its portal session closed) instead of starting a source.
struct PendingScreenAnswer {
    request_id: u64,
    rx: std::sync::mpsc::Receiver<Result<PortalStream, PortalError>>,
}

/// The VmodV application state.
pub struct VmodvApp {
    cli: Cli,
    engine: Option<Engine>,
    adapter: AdapterSummary,
    store: Store,
    /// Opt-in JSON-lines control socket (`--socket`), served by a dedicated
    /// thread and drained once per frame in [`VmodvApp::draw_frame`].
    control: Option<ControlServer>,
    /// `<userData>` and the shared media tree it owns.
    user_data: PathBuf,
    media_root: PathBuf,
    /// The media root the compositor was last pointed at (image resolution).
    applied_media_root: Option<PathBuf>,
    /// The persisted active profile and extra user ISF folders.
    project_settings: ProjectSettings,
    project_settings_path: PathBuf,
    active_profile: String,
    profiles: Vec<String>,
    extra_isf_dirs: Vec<PathBuf>,
    /// Set after a failed project-settings write so a broken disk logs once.
    project_settings_error_logged: bool,
    last_profile_scan: Instant,
    /// The last Save preset target (CLI `--preset`, then Save As/Open Preset).
    preset_path: Option<PathBuf>,
    compositor: Option<Compositor>,
    egui_ctx: egui::Context,
    egui_state: Option<EguiWinitState>,
    egui_renderer: Option<EguiRenderer>,
    pending_ui: Option<PendingUiFrame>,
    ui_state: UiState,
    ui_window: Option<Arc<Window>>,
    ui_surface: Option<SurfaceTarget>,
    output: Option<OutputWindow>,
    preview_id: Option<egui::TextureId>,
    preview_size: (u32, u32),
    /// The viewer source the registered egui texture currently shows
    /// (`main` when the pick fell back), and the pick last evaluated.
    preview_source_applied: String,
    preview_source_requested: String,
    /// Gallery/Scene hover textures owned by the UI context.
    preview_textures: HashMap<String, PreviewEntry>,
    preview_order: VecDeque<String>,
    preview_error_counts: HashMap<String, u32>,
    /// The newest hover preview waiting for the throttle/worker, with its
    /// arrival time (older requests are stale).
    pending_preview: Option<(PreviewRequest, Instant)>,
    /// Off-thread renderer for the cold preview work.
    preview_worker: Option<crate::preview_worker::PreviewWorker>,
    /// Key of the preview currently rendering on the worker.
    preview_job: Option<String>,
    last_preview_at: Instant,
    /// Layer monitors keyed by performance row (the Scenes grid's per-row
    /// thumbnails).
    row_monitors: HashMap<usize, RowMonitorEntry>,
    window_state: WindowState,
    window_state_path: PathBuf,
    window_state_dirty: bool,
    last_window_state_save: Instant,
    window_state_error_logged: bool,
    /// The persisted resizable layout (panels, sections, tab placements, windows).
    layout_settings: LayoutSettings,
    layout_settings_path: PathBuf,
    layout_dirty: bool,
    last_layout_save: Instant,
    layout_error_logged: bool,
    /// The engine snapshot the shell restores from and saves back to.
    state_path: PathBuf,
    last_state_save: Instant,
    state_save_error_logged: bool,
    /// Off-thread camera/screen/profile probing. Declared before `media_hub` so
    /// its thread joins before the GStreamer-owned hub is dropped.
    media_probe: Option<MediaProbeWorker>,
    /// Set while the worker owns a camera probe, so the 1 s cadence never
    /// queues duplicates.
    camera_probe_pending: bool,
    /// Set while the worker owns a profile listing, so the 2 s cadence never
    /// queues duplicates.
    profile_probe_pending: bool,
    media_hub: MediaHub,
    last_media_health: Instant,
    /// Video-file sources started from `video` texture props (one per unique
    /// absolute path, reference-counted by module/prop).
    video_sources: VideoSources,
    /// Cached V4L2 enumeration; rescanning every frame is 50–500 µs per camera.
    media_cameras: Vec<modv_media::video::CameraInfo>,
    last_camera_scan: Instant,
    /// The persisted Webcam selection (ordered ids + per-camera modes).
    media_settings: MediaSettings,
    media_settings_path: PathBuf,
    /// Selected cameras that were not enumerated yet; retried once a second.
    media_restore_pending: Vec<String>,
    /// Set after a failed settings write so a broken disk logs once.
    media_settings_error_logged: bool,
    /// The XDG-portal screen capture: one pending request and one live
    /// [`PortalStream`] (the session that keeps its PipeWire node alive).
    screen_share: ScreenShare<PortalStream>,
    /// Portal requests whose worker thread is still waiting for the dialog.
    /// Kept after a cancel so a late answer can be recognised as stale.
    screen_answers: Vec<PendingScreenAnswer>,
    /// Whether the host can capture a PipeWire screen node (`pipewiresrc` +
    /// a PipeWire socket), refreshed with the camera scan.
    screen_support: ScreenSupport,
    audio_feed: Option<AudioFeed>,
    audio_error_logged: bool,
    /// The running feed's negotiated rate, the only rate the UI renders.
    audio_capture_rate: AudioCaptureRate,
    /// The live capture selection (the Audio panel's active choice).
    audio_selection: AudioSourceSelection,
    audio_device: Option<String>,
    audio_devices: Vec<AudioDeviceView>,
    /// The last failed live switch, shown in the Audio panel.
    audio_switch_error: Option<String>,
    audio_settings_path: PathBuf,
    /// The internal rendering resolution scale (persisted in
    /// `<userData>/vmodv-render.json`, applied to the compositor at startup
    /// and on every Preferences change).
    render_scale: f32,
    render_settings_path: PathBuf,
    midi_client: MidiClient,
    /// The opt-in sandboxed Boa plugin runtime (settings, discovery, hooks).
    plugin_runtime: PluginRuntime,
    /// The Plugins panel view, rebuilt at 1 Hz while the tab is visible (and
    /// immediately after a plugin command).
    plugin_view: PluginView,
    last_plugin_poll: Instant,
    /// Whether the Plugins tab was visible on the previous frame (the panel
    /// clears its retained log window on reopen).
    plugins_visible: bool,
    /// Whether the Plugins tab has been on screen at all.
    plugins_seen: bool,
    /// Set after the first failed plugin capture read-back so a broken GPU
    /// path logs once instead of every capture interval.
    plugin_capture_error_logged: bool,
    /// Set after a failed NDI frame read-back so a broken GPU path logs once.
    ndi_error_logged: bool,
    /// The in-flight NDI output read-back, polled once per frame so the sender
    /// never blocks the presented frame on a GPU map.
    ndi_readback: NdiReadback<PendingReadback>,
    /// NDI panel view, refreshed at 1 Hz while the tab is visible.
    ndi_view: NdiSnapshot,
    last_ndi_poll: Instant,
    /// OSC listeners created through this shell (the startup default plus any
    /// the user adds). `Store` keeps its `OscServer` list private, so the shell
    /// records the `osc/createServer` replies and drops ids on removal.
    osc_servers: Vec<OscServerView>,
    /// OSC panel view (listeners + the latest `osc.data` leaves).
    osc_view: OscSnapshot,
    last_osc_poll: Instant,
    isf_dir: Option<PathBuf>,
    user_isf_dirs: Vec<PathBuf>,
    /// Every MilkDrop preset folder to scan: the bundled read-only corpus plus
    /// the user's own folders (mirrors `user_isf_dirs`). Resolved in
    /// [`VmodvApp::new`], refreshed with the watcher in
    /// [`VmodvApp::rebuild_user_isf_dirs`], and handed to the store so the
    /// module registry can pick up `.mlk`/`.milk` presets on startup and on
    /// rescan.
    milkdrop_dirs: Vec<PathBuf>,
    /// The user-authored WGSL + JSON module folders to scan (mirrors
    /// `user_isf_dirs`). Resolved in [`VmodvApp::new`], refreshed with the
    /// watcher in [`VmodvApp::rebuild_user_isf_dirs`], and applied to the
    /// registry on startup and every rescan via
    /// [`build_module_registry_with_user_modules`].
    user_module_dirs: Vec<PathBuf>,
    /// Off-thread rebuild of the module registry after a user ISF/MilkDrop
    /// change.
    registry_rescan: crate::registry_worker::RegistryRescan,
    media_watcher: Option<MediaWatcher>,
    /// The active profile's recursive image/video/palette index.
    media_library: crate::media_library::MediaLibrary,
    /// Coalesced rescan requests from the watcher and the Rescan button.
    library_refresh: crate::media_library::LibraryRefresh,
    /// The Library tab's read model (rebuilt after a scan/thumbnail decode).
    ///
    /// Shared with [`EngineSnapshot`] behind an [`Arc`] so the per-frame
    /// snapshot clone is O(1) instead of copying every media asset.
    library_view: Arc<MediaLibraryView>,
    /// Uploaded Library thumbnails keyed by media-root-relative path.
    library_textures: HashMap<String, PreviewEntry>,
    library_view_dirty: bool,
    /// The Library index revision `library_view` was last built from.
    library_revision: u64,
    modifiers: HashMap<WindowId, ModifiersState>,
    double_click: HashMap<WindowId, DoubleClickTracker>,
    frames: u64,
    start: Instant,
    last_frame: Instant,
    /// Redraw cadence, paced to the engine's configured FPS.
    pacer: FramePacer,
    /// Virtual shader clock, paced to the engine's configured shader FPS.
    shader_clock: ShaderClock,
    /// Musical beat phase accumulated from the live tempo, for beat-synced
    /// modules.
    beat_phase: BeatPhase,
    last_metric: Instant,
    metric_frames: u32,
    fps: f32,
    frame_ms: f32,
    bench_deadline: Option<Duration>,
    done: bool,
    failed: bool,
    last_error: Option<String>,
}

impl VmodvApp {
    /// The opt-in JavaScript plugin runtime (the future Plugins panel model).
    pub fn plugins(&self) -> &PluginRuntime {
        &self.plugin_runtime
    }

    /// Mutable access for the Plugins panel's enable/consent/reload actions.
    pub fn plugins_mut(&mut self) -> &mut PluginRuntime {
        &mut self.plugin_runtime
    }

    fn new(
        cli: Cli,
        engine: Engine,
        adapter: AdapterSummary,
        control: Option<ControlServer>,
    ) -> Self {
        let start = Instant::now();
        let mut media_hub = MediaHub::new();
        // One host query at startup so the Media panel can explain a missing
        // pipewiresrc/PipeWire before the user asks for a screen.
        let screen_support = media_hub.screen_support();

        let isf_dir = resolve_isf_dir(&cli);
        let user_data = user_data_dir();
        // Install the structured daily log before anything else in the shell
        // does work, so the startup line exists by the time the harness sees
        // the control socket answer.
        crate::logging::init(&user_data);
        let media_root = user_data.join("media");
        let project_settings_path = user_data.join(PROJECT_SETTINGS_FILENAME);
        let mut project_settings = match ProjectSettings::read_from(&project_settings_path) {
            Ok(settings) => settings.unwrap_or_default(),
            Err(error) => {
                eprintln!("ui: WARN ignoring the saved project choice: {error}");
                ProjectSettings::default()
            }
        };
        let prepared = match media_profiles::prepare_profiles(
            &media_root,
            project_settings.active_profile(),
        ) {
            Ok(prepared) => prepared,
            Err(error) => {
                eprintln!("ui: WARN could not prepare the media profiles: {error}");
                media_profiles::PreparedProfiles {
                    active: DEFAULT_PROFILE.to_string(),
                    profiles: Vec::new(),
                }
            }
        };
        if prepared.active != project_settings.active_profile() {
            eprintln!(
                "ui: WARN project profile {:?} is missing; using {:?}",
                project_settings.active_profile(),
                prepared.active
            );
        }
        let active_profile = prepared.active;
        let profiles = prepared.profiles;
        let extra_isf_dirs = project_settings.isf_dirs.clone();
        // Resolve the user's module source folders for the active profile, then
        // seed the store's registry with all of them. The paths are mirrored
        // below in `user_*_dirs` (plus the bundled MilkDrop corpus) so a
        // profile switch or watcher burst can rebuild it.
        let user_isf_dirs = user_isf_dirs(&media_root, &active_profile, &extra_isf_dirs);
        // `milkdrop_dirs` already includes the bundled corpus, so the very
        // first registry gets the shipped presets.
        let milkdrop_dirs = milkdrop_scan_dirs(&media_root, &active_profile, &extra_isf_dirs);
        let user_module_dirs = user_module_dirs(&media_root, &active_profile);
        let VmodvStoreBootstrap {
            mut store,
            restored_snapshot,
        } = build_vmodv_store_with_dirs(
            cli.state.as_deref(),
            &user_data,
            isf_dir.as_deref(),
            &user_isf_dirs,
            &milkdrop_dirs,
        );
        // Apply the user module folders to the store registry before the
        // compositor is built from `registry_arc()` in `init`, so a dropped
        // `.json`/`.wgsl` pair is visible in the Gallery from the first frame.
        store.reload_modules_with_user_modules(
            isf_dir.as_deref(),
            &user_isf_dirs,
            &milkdrop_dirs,
            &user_module_dirs,
        );
        // The VmodV shell has no renderer to forward the media manager's
        // path, so it dispatches `media/setMediaDirectoryPath` itself; the
        // compositor resolves texture props and library images under it.
        dispatch_media_root(&mut store, &media_root);
        // Loose Scene documents saved by earlier installs (and by Electron's
        // Scene editor) become part of the authoritative list once per
        // profile; `<userData>/scenes.json` still wins on every id/name.
        crate::media_import::import_profile_documents_once(
            &mut store,
            &media_root,
            &active_profile,
            &mut project_settings,
            &project_settings_path,
        );
        eprintln!(
            "ui: INFO VmodV shell ready ({} groups, {} modules, {} scenes, {} registered)",
            store.state().groups.len(),
            store.state().modules.len(),
            store.scenes_state().scenes.len(),
            store
                .registry_arc()
                .registered_modules()
                .as_object()
                .map_or(0, serde_json::Map::len)
        );

        // Electron binds the default OSC listener at startup
        // (`application/index.js:186-189`); VmodV mode must do the same or
        // OSC Input Links can never receive. A bind failure is reported and
        // the shell keeps running without that listener.
        let osc_servers = start_default_osc_listener(&mut store);
        let ndi_view = ndi_snapshot(&store);
        let osc_view = osc_snapshot(&store, &osc_servers);

        let mut preset_path = cli.preset.clone();
        let mut startup_live_stack_replaced = false;
        if let Some(path) = crate::cli::startup_document_path(
            cli.preset.as_deref(),
            cli.scene.as_deref(),
            cli.playlist.as_deref(),
        ) {
            match media_dialogs::open_document(&mut store, path) {
                Ok(kind) => {
                    // A preset/Scene supplies the live Groups (possibly none,
                    // like Electron's swap); a playlist only imports Scenes,
                    // so the boot Group still belongs there.
                    startup_live_stack_replaced = kind != DocumentKind::Playlist;
                    if kind != DocumentKind::Preset {
                        // A Scene/playlist is not a preset document: saving a
                        // preset over it would drop its metadata.
                        preset_path = None;
                    }
                    eprintln!(
                        "ui: INFO opened startup {} {}",
                        kind.label(),
                        path.display()
                    );
                }
                Err(error) => eprintln!(
                    "ui: WARN could not open startup document {}: {error}",
                    path.display()
                ),
            }
        }
        let startup_scene_applied = apply_startup_scene(&mut store, cli.apply_scene.as_deref());
        // The legacy renderer creates one enabled user Group at boot, after a
        // restored engine state and before it signals ready
        // (`application/index.js:446-456`, `groups/createsADefaultGroup`). The
        // VmodV shell owns the store instead, so it seeds the same Group only
        // when the startup flow left the live stack untouched and empty.
        if !restored_snapshot && !startup_live_stack_replaced && !startup_scene_applied {
            seed_default_group(&mut store);
        }
        start_cli_performance(&mut store, cli.start_performance);

        // Audio capture selection: explicit `--audio-source`/`--audio-device`
        // (or their MODV_* environment fallbacks) wins, then the choice saved
        // by the Audio panel, then the system-audio monitor → default input
        // fallback the VmodV shell has always used.
        let audio_settings_path = user_data.join(crate::audio_settings::AUDIO_SETTINGS_FILENAME);
        let audio_explicit = crate::audio_settings::audio_cli_explicit(
            &std::env::args().collect::<Vec<_>>(),
            std::env::var("MODV_AUDIO_SOURCE").ok().as_deref(),
            std::env::var("MODV_AUDIO_DEVICE").ok().as_deref(),
        );
        let persisted_audio =
            match crate::audio_settings::AudioSettings::read_from(&audio_settings_path) {
                Ok(settings) => settings,
                Err(error) => {
                    eprintln!("ui: WARN ignoring the saved audio selection: {error}");
                    None
                }
            };
        if let Some(settings) = &persisted_audio {
            eprintln!(
                "ui: INFO saved audio selection: {}{}",
                settings.describe(),
                if audio_explicit {
                    " (overridden by --audio-source/--audio-device or the environment)"
                } else {
                    ""
                }
            );
        }
        let audio_plan = crate::audio_settings::initial_plan(
            cli.audio_source,
            cli.audio_device.as_deref(),
            audio_explicit,
            persisted_audio.as_ref(),
        );
        let (audio_feed, audio_selection, audio_device) = match open_vmodv_audio(&audio_plan) {
            Some((feed, selection, device)) => (Some(feed), selection, device),
            None => (
                None,
                audio_plan
                    .first()
                    .map(|(selection, _)| *selection)
                    .unwrap_or(AudioSourceSelection::System),
                audio_plan.first().and_then(|(_, device)| device.clone()),
            ),
        };
        let mut audio_capture_rate = AudioCaptureRate::default();
        if let Some(feed) = &audio_feed {
            audio_capture_rate.opened(feed.sample_rate());
        }
        let audio_devices = audio_device_views();

        // Internal rendering resolution: the persisted choice (Full by
        // default). Missing/invalid documents fall back to full resolution;
        // explicit userData paths keep the shell reproducible on test hosts.
        let render_settings_path = user_data.join(crate::render_settings::RENDER_SETTINGS_FILENAME);
        let (render_scale, saved_target_fps, saved_shader_fps) =
            match crate::render_settings::RenderSettings::read_from(&render_settings_path) {
                Ok(Some(settings)) => (settings.scale, settings.target_fps, settings.shader_fps),
                Ok(None) => (1.0, 60.0, 60.0),
                Err(error) => {
                    eprintln!("ui: WARN ignoring the saved render settings: {error}");
                    (1.0, 60.0, 60.0)
                }
            };
        if render_scale != 1.0 {
            eprintln!(
                "ui: INFO internal rendering resolution: {:.0}% of the output size",
                render_scale * 100.0
            );
        }

        // Webcam selection: Electron persists `mediaStream` (ordered
        // `selectedVideoSources` + per-device `videoSettings`). The VmodV
        // shell stores the same thing in `<userData>/vmodv-media.json` and
        // restores the saved order/modes once a camera enumeration sees the
        // device, including cameras that are (re)plugged in later.
        let media_settings_path = user_data.join(crate::media_settings::MEDIA_SETTINGS_FILENAME);
        let media_settings = match MediaSettings::read_from(&media_settings_path) {
            Ok(settings) => settings.unwrap_or_default(),
            Err(error) => {
                eprintln!("ui: WARN ignoring the saved webcam selection: {error}");
                MediaSettings::default()
            }
        };
        if !media_settings.cameras.is_empty() {
            eprintln!(
                "ui: INFO restoring {} saved webcam(s) when they appear: {}",
                media_settings.cameras.len(),
                media_settings.cameras.join(", ")
            );
        }
        let media_restore_pending = media_settings.cameras.clone();

        // The resizable layout (panel/section sizes, tab placements and
        // floating-window bounds). Malformed documents are ignored with a
        // warning; the defaults keep the shell usable.
        let layout_settings_path = user_data.join(LAYOUT_SETTINGS_FILENAME);
        let layout_settings = match LayoutSettings::read_from(&layout_settings_path) {
            Ok(settings) => settings.unwrap_or_default(),
            Err(error) => {
                eprintln!("ui: WARN ignoring the saved layout: {error}");
                LayoutSettings::default()
            }
        };
        let midi_client = MidiClient::new();
        let media_watcher =
            MediaWatcher::for_profile(&media_root, &active_profile, &extra_isf_dirs);
        if media_watcher.is_some() {
            eprintln!(
                "ui: INFO watching the {active_profile:?} media tree for ISF/image/video/palette changes"
            );
        }
        let mut media_library =
            crate::media_library::MediaLibrary::new(media_root.clone(), active_profile.clone());
        // Startup may block: the window does not exist yet.
        media_library.rescan_blocking();
        eprintln!(
            "ui: INFO media library indexed {} asset(s) in the {active_profile:?} profile",
            media_library.total_count()
        );
        let library_view = Arc::new(media_library.view(&HashMap::new()));
        let library_revision = media_library.revision();
        if midi_client.available() {
            eprintln!("ui: INFO MIDI input available (hot-plug polled at 1 Hz)");
        } else if let Some(error) = midi_client.error() {
            eprintln!("ui: WARN MIDI unavailable: {error}");
        }

        // Opt-in JavaScript plugins: discovery reads the active profile's
        // `plugin/` folder and `<userData>/plugins`, but the host only loads a
        // context when both the saved master switch and consent are on.
        let mut plugin_runtime = PluginRuntime::load(
            user_data.join(plugin_runtime::PLUGIN_SETTINGS_FILENAME),
            vec![
                media_profiles::profile_folder(&media_root, &active_profile, "plugin"),
                user_data.join("plugins"),
            ],
        );
        plugin_runtime.set_frame_inputs(
            plugin_runtime::features_from_store(&store),
            Rc::new(VmodvStateReader::from_store(&store)),
        );
        plugin_runtime.start();
        let discovered_plugins = plugin_runtime.plugins().len();
        if plugin_runtime.enabled() {
            eprintln!(
                "ui: INFO JavaScript plugins enabled ({} of {discovered_plugins} loaded)",
                plugin_runtime.loaded_count()
            );
        } else if discovered_plugins > 0 {
            eprintln!(
                "ui: INFO {discovered_plugins} JavaScript plugin(s) discovered; plugins are disabled"
            );
        }
        let plugin_view = plugin_snapshot(&plugin_runtime);

        let egui_ctx = egui::Context::default();
        modv_ui::theme::apply(&egui_ctx);
        let target_fps = store.target_fps();
        let shader_fps = store.shader_fps();
        let state_path = crate::cli::vmodv_state_path(cli.state.as_deref(), &user_data);
        // Boot seeding (the default Group, restored Scenes) is not a user edit:
        // start the undo history clean once startup has finished mutating the
        // store.
        store.clear_history();
        // Cold previews compile shaders/initialise modules. Keep all of that off
        // the output thread; the worker shares the engine's device/queue.
        let preview_worker = match crate::preview_worker::PreviewWorker::new(
            engine.device.clone(),
            engine.queue.clone(),
            engine.submission_gate().clone(),
        ) {
            Ok(worker) => {
                worker.set_media_root(media_root.clone());
                Some(worker)
            }
            Err(error) => {
                eprintln!("ui: WARN preview worker unavailable: {error}");
                None
            }
        };
        // Camera enumeration, the PipeWire screen check and the profile listing
        // are host queries that must not stall a frame.
        let media_probe = match MediaProbeWorker::new() {
            Ok(worker) => Some(worker),
            Err(error) => {
                eprintln!("ui: WARN media probe worker unavailable: {error}");
                None
            }
        };

        // Apply persisted FPS settings.
        store.fps = crate::render_settings::RenderSettings::clamp_fps(saved_target_fps);
        store.shader_fps = crate::render_settings::RenderSettings::clamp_fps(saved_shader_fps);
        store.ndi.set_engine_fps(store.fps);

        let mut app = Self {
            bench_deadline: cli.bench_deadline(),
            preset_path,
            cli,
            engine: Some(engine),
            adapter,
            store,
            control,
            media_root,
            applied_media_root: None,
            project_settings,
            project_settings_path,
            active_profile,
            profiles,
            extra_isf_dirs,
            project_settings_error_logged: false,
            last_profile_scan: start,
            compositor: None,
            egui_ctx,
            egui_state: None,
            egui_renderer: None,
            pending_ui: None,
            ui_state: {
                let mut ui = UiState::new();
                ui.render_scale = render_scale;
                ui.target_fps = saved_target_fps;
                ui.shader_fps = saved_shader_fps;
                ui
            },
            ui_window: None,
            ui_surface: None,
            output: None,
            preview_id: None,
            preview_size: (0, 0),
            preview_source_applied: String::new(),
            preview_source_requested: String::new(),
            preview_textures: HashMap::new(),
            preview_order: VecDeque::new(),
            preview_error_counts: HashMap::new(),
            pending_preview: None,
            preview_worker,
            preview_job: None,
            last_preview_at: start,
            row_monitors: HashMap::new(),
            window_state: WindowState::read(&user_data.join(WINDOW_STATE_FILENAME)),
            window_state_path: user_data.join(WINDOW_STATE_FILENAME),
            user_data,
            window_state_dirty: false,
            last_window_state_save: start,
            window_state_error_logged: false,
            layout_settings,
            layout_settings_path,
            layout_dirty: false,
            last_layout_save: start,
            layout_error_logged: false,
            state_path,
            last_state_save: start,
            state_save_error_logged: false,
            media_probe,
            camera_probe_pending: false,
            profile_probe_pending: false,
            media_hub,
            last_media_health: start,
            video_sources: VideoSources::new(),
            media_cameras: Vec::new(),
            last_camera_scan: start.checked_sub(Duration::from_secs(10)).unwrap_or(start),
            media_settings,
            media_settings_path,
            media_restore_pending,
            media_settings_error_logged: false,
            screen_share: ScreenShare::new(),
            screen_answers: Vec::new(),
            screen_support,
            audio_feed,
            audio_error_logged: false,
            audio_capture_rate,
            audio_selection,
            audio_device,
            audio_devices,
            audio_switch_error: None,
            audio_settings_path,
            render_scale,
            render_settings_path,
            midi_client,
            plugin_runtime,
            plugin_view,
            last_plugin_poll: start,
            plugins_visible: false,
            plugins_seen: false,
            plugin_capture_error_logged: false,
            ndi_error_logged: false,
            ndi_readback: NdiReadback::new(),
            ndi_view,
            last_ndi_poll: start,
            osc_servers,
            osc_view,
            last_osc_poll: start,
            isf_dir,
            user_isf_dirs,
            milkdrop_dirs,
            user_module_dirs,
            registry_rescan: crate::registry_worker::RegistryRescan::new(),
            media_watcher,
            media_library,
            library_refresh: crate::media_library::LibraryRefresh::default(),
            library_view,
            library_textures: HashMap::new(),
            library_view_dirty: false,
            library_revision,
            modifiers: HashMap::new(),
            double_click: HashMap::new(),
            frames: 0,
            start,
            last_frame: start,
            pacer: FramePacer::new(start, target_fps),
            shader_clock: ShaderClock::new(shader_fps),
            beat_phase: BeatPhase::default(),
            last_metric: start,
            metric_frames: 0,
            fps: 0.0,
            frame_ms: 0.0,
            done: false,
            failed: false,
            last_error: None,
        };
        // Open the one-shot startup splash: just the logo, fading out on its
        // own. `UiState::new()` still starts with no splash for the harnesses.
        app.ui_state.show_splash();
        app
    }

    fn init(&mut self, event_loop: &ActiveEventLoop) {
        let Some(engine) = self.engine.as_ref() else {
            eprintln!("ui: ERROR engine missing during initialisation");
            self.failed = true;
            event_loop.exit();
            return;
        };

        let mut attributes = WindowAttributes::default()
            .with_title("VmodV")
            .with_inner_size(PhysicalSize::new(
                self.cli.width.max(480),
                self.cli.height.max(320),
            ))
            .with_min_inner_size(PhysicalSize::new(480, 320));
        if let Some(saved) = self
            .window_state
            .main_window
            .map(|saved| clamp_saved_to_monitor(saved, event_loop))
        {
            attributes = attributes
                .with_inner_size(LogicalSize::new(saved.width, saved.height))
                .with_position(LogicalPosition::new(saved.x, saved.y))
                .with_maximized(saved.maximized);
            if saved.fullscreen {
                attributes = attributes.with_fullscreen(Some(Fullscreen::Borderless(None)));
            }
        }
        if self.cli.fullscreen {
            attributes = attributes.with_fullscreen(Some(Fullscreen::Borderless(None)));
        }
        let ui_window = match event_loop.create_window(attributes) {
            Ok(window) => Arc::new(window),
            Err(error) => {
                eprintln!("ui: ERROR failed to create the UI window: {error}");
                self.failed = true;
                event_loop.exit();
                return;
            }
        };

        // Apply the saved layout to the real window size before the first frame.
        // `clamp_to` protects a layout saved on a larger display, and the shell
        // applies the same minimums while drawing.
        let inner = ui_window
            .inner_size()
            .to_logical::<f32>(ui_window.scale_factor());
        let applied = self
            .layout_settings
            .clone()
            .clamp_to(inner.width, inner.height);
        applied.apply_to_ui(&mut self.ui_state.layout);
        self.layout_settings = applied;

        let ui_surface = match create_surface(engine, Arc::clone(&ui_window)) {
            Ok(surface) => surface,
            Err(error) => {
                eprintln!("ui: ERROR failed to create the UI surface: {error}");
                self.failed = true;
                event_loop.exit();
                return;
            }
        };

        let egui_state = EguiWinitState::new(
            self.egui_ctx.clone(),
            egui::ViewportId::ROOT,
            &ui_window,
            Some(ui_window.scale_factor() as f32),
            None,
            Some(2048),
        );
        let egui_renderer = EguiRenderer::new(
            &engine.device,
            ui_surface.format(),
            RendererOptions::default(),
        );

        let mut compositor =
            Compositor::with_registry(&engine.device, &engine.queue, self.store.registry_arc());
        compositor.resize(OUTPUT_WIDTH, OUTPUT_HEIGHT);
        compositor.set_render_scale(self.render_scale);
        self.ui_state.render_scale = self.render_scale;

        self.ui_window = Some(ui_window);
        self.ui_surface = Some(ui_surface);
        self.egui_state = Some(egui_state);
        self.egui_renderer = Some(egui_renderer);
        self.compositor = Some(compositor);
        // Image props resolve under `<userData>/media` from the first frame.
        self.sync_media_root();

        self.ui_state.p0.range_control_ok = true;
        self.ui_state.p0.scene_cell_ok = true;

        // Render one frame so the main texture exists before registering it
        // with egui-wgpu. The output window opens on the next command/frame.
        self.render_engine(None);
        self.update_preview_texture();

        if let Err(error) = self.open_output(event_loop) {
            eprintln!("ui: WARN could not open the output window: {error}");
        }

        event_loop.set_control_flow(ControlFlow::WaitUntil(self.pacer.deadline()));
        if let Some(window) = &self.ui_window {
            window.request_redraw();
        }
    }

    /// Create the output window (idempotent).
    fn open_output(&mut self, event_loop: &ActiveEventLoop) -> Result<(), String> {
        if self.output.is_some() {
            return Ok(());
        }
        let Some(engine) = self.engine.as_ref() else {
            return Err("engine is not ready".to_string());
        };

        let saved = self
            .window_state
            .output()
            .cloned()
            .map(|saved| clamp_saved_to_monitor(saved, event_loop));
        let window = event_loop
            .create_window(output_window_attributes(saved.as_ref()))
            .map_err(|error| error.to_string())?;
        let window = Arc::new(window);
        let surface = create_surface_with_present_mode(
            engine,
            Arc::clone(&window),
            wgpu::PresentMode::AutoNoVsync,
        )
        .map_err(|error| error.to_string())?;

        let (width, height) = surface.dimensions();
        self.output = Some(OutputWindow { window, surface });
        self.ui_state.output_open = true;
        self.ui_state.p0.output_window_ok = true;

        // Resize the compositor to the new output and render one frame so the
        // registered preview texture is valid immediately.
        if let Some(compositor) = &mut self.compositor {
            compositor.resize(width, height);
        }
        self.render_engine(None);
        self.update_preview_texture();
        eprintln!("ui: INFO output window opened ({width}x{height})");
        Ok(())
    }

    fn close_output(&mut self) {
        if self.output.take().is_some() {
            self.ui_state.output_open = false;
            self.ui_state.p0.output_window_ok = false;
            eprintln!("ui: INFO output window closed");
        }
    }

    /// Set the output window to the requested logical size (clamped to the
    /// compositor's supported range). A fullscreen window is taken out of
    /// fullscreen first, since a fullscreen window ignores requested
    /// sizes. The window resize is requested best-effort (Wayland compositors
    /// may ignore it); the compositor is resized directly so the render/output
    /// resolution takes effect even when no `Resized` event follows. The
    /// surface keeps tracking the actual window size and `present` scales the
    /// compositor output to it.
    fn set_output_size(&mut self, width: u32, height: u32) {
        let width = width.clamp(64, 7680);
        let height = height.clamp(64, 7680);
        let Some(output) = &self.output else {
            eprintln!("ui: WARN set_output_size with no output window open");
            return;
        };
        if output.window.fullscreen().is_some() {
            output.window.set_fullscreen(None);
        }
        let _ = output
            .window
            .request_inner_size(LogicalSize::new(f64::from(width), f64::from(height)));
        let changed = self
            .compositor
            .as_ref()
            .map(|compositor| compositor.size() != (width, height))
            .unwrap_or(false);
        if changed && let Some(compositor) = &mut self.compositor {
            compositor.resize(width, height);
            self.render_engine(None);
            self.update_preview_texture();
        }
        self.remember_output_window();
        eprintln!("ui: INFO output size set to {width}x{height}");
    }

    /// Set the output window's fullscreen state absolutely (the `F` key and
    /// the menu button toggle instead).
    fn set_output_fullscreen(&mut self, on: bool) {
        let Some(output) = &self.output else {
            eprintln!("ui: WARN set_output_fullscreen with no output window open");
            return;
        };
        let is_fullscreen = output.window.fullscreen().is_some();
        if is_fullscreen == on {
            return;
        }
        output.window.set_fullscreen(if on {
            Some(Fullscreen::Borderless(None))
        } else {
            None
        });
        self.remember_output_window();
        eprintln!(
            "ui: INFO output fullscreen {}",
            if on { "on" } else { "off" }
        );
    }

    fn toggle_output_fullscreen(&mut self) {
        let Some(output) = &self.output else {
            return;
        };
        let leaving = output.window.fullscreen().is_some();
        output.window.set_fullscreen(if leaving {
            None
        } else {
            Some(Fullscreen::Borderless(None))
        });
        eprintln!(
            "ui: INFO output fullscreen {}",
            if leaving { "off" } else { "on" }
        );
    }

    fn tick_engine(&mut self, dt: Duration) {
        let range = self.store.bpm_range();
        if let Some(feed) = self.audio_feed.as_mut() {
            let analyser = feed.analyser_mut();
            if analyser.tempo_range() != range {
                analyser.set_tempo_range(range.0, range.1);
            }
        }
        let phrase_flipped = self.pump_audio(dt);
        self.store.drain_osc();
        // Complete any NDI discovery run / receiver status change on the UI
        // thread; the finder and receivers run on their own threads, so this
        // only drains a finished result and never blocks the frame.
        self.store.poll_ndi();
        // VmodV has no Vuex mirror: the delta stream only exists for the IPC
        // bridge, which this shell does not run. Drop the records instead of
        // letting OSC traffic and meter updates grow the queue for the whole
        // session.
        let _ = self.store.drain_deltas();
        self.midi_client.pump(&mut self.store);
        if self.store.scenes_tick_due() {
            let delta = dt.as_secs_f64() * 1000.0;
            if let Err(error) = self.store.dispatch(
                "scenes/tick",
                serde_json::json!({
                    "delta": delta,
                    "phraseFlipped": phrase_flipped,
                }),
            ) {
                self.record_error(format!("scenes/tick failed: {error}"));
            }
        }
        // Predictive warm: the mid-dwell pick queues the incoming Scene's heavy
        // modules. Warming this frame is cheap compared with the crossfade's
        // first incoming frame, which is where the stall used to land.
        self.prewarm_pending_scene();
        let audio = self.store.audio().clone();
        self.store.update_input_links(&audio, self.start.elapsed());
    }

    /// Pump the VmodV engine-owned audio feed and publish it into the store.
    ///
    /// The Electron path defaults to the renderer's WebAudio pump; VmodV has
    /// no renderer, so it opens PipeWire's default monitor (the system-audio
    /// loopback) and falls back to the default input. A capture failure logs
    /// once, stops the feed and leaves the engine silent instead of killing
    /// the frame loop.
    ///
    /// Returns the frame's phrase-detector pulse so `scenes/tick` can use it
    /// for bar-window Scene changes (one frame only).
    fn pump_audio(&mut self, dt: Duration) -> bool {
        let Some(feed) = self.audio_feed.as_mut() else {
            return false;
        };
        let snapshot = feed.frame(dt.as_secs_f32());
        let kick = feed.analyser().kick();
        let phrase_flipped = snapshot.phrase_drop;
        let error = feed.take_error();
        self.store
            .set_engine_audio(&snapshot, kick, self.start.elapsed());
        let Some(error) = error else {
            return phrase_flipped;
        };
        if !self.audio_error_logged {
            self.audio_error_logged = true;
            eprintln!("ui: WARN VmodV audio capture stopped ({error}); engine is silent");
        }
        self.audio_feed = None;
        self.audio_capture_rate.stopped();
        self.store.disable_engine_audio();
        phrase_flipped
    }

    /// Build this frame's plugin IO and run `preProcessFrame` hooks.
    ///
    /// The state/feature snapshot is only built while plugins are enabled; a
    /// disabled runtime (or one without consent) does no work and allocates no
    /// Boa context.
    fn plugin_pre_frame(&mut self) {
        if !self.plugin_runtime.enabled() {
            return;
        }
        self.plugin_runtime.set_frame_inputs(
            plugin_runtime::features_from_store(&self.store),
            Rc::new(VmodvStateReader::from_store(&self.store)),
        );
        self.plugin_runtime.pre_frame();
    }

    /// Read a throttled capture (only when a plugin asked for one) and run
    /// `postProcessFrame` hooks after the frame is presented.
    fn plugin_post_frame(&mut self, now: Instant) {
        if !self.plugin_runtime.enabled() {
            return;
        }
        let mut read_error = None;
        {
            let runtime = &mut self.plugin_runtime;
            let compositor = &mut self.compositor;
            runtime.capture_frame(now, |width, height| {
                let compositor = compositor.as_mut()?;
                match compositor.read_frame_at(width, height) {
                    Ok(frame) => frame,
                    Err(error) => {
                        read_error = Some(error.to_string());
                        None
                    }
                }
            });
        }
        if let Some(error) = read_error
            && !self.plugin_capture_error_logged
        {
            self.plugin_capture_error_logged = true;
            eprintln!("ui: WARN plugin capture read-back failed: {error}");
        }
        self.plugin_runtime.post_frame();
    }

    fn frame_info(&self, scene_transition: Option<SceneTransitionInfo>) -> FrameInfo {
        let runtime = self.store.performance_runtime();
        FrameInfo {
            // Virtualized shader clock: advances at `shader_fps` so shaders keep
            // stable timing even when render FPS limit is changed.
            time_seconds: self.shader_clock.time_seconds(),
            frame_index: self.shader_clock.frame_index(),
            // Real wall-clock date for ISF DATE / shader iDate.
            date: crate::window::wall_clock_date(self.start.elapsed().as_secs_f32()),
            audio: self.store.audio().clone(),
            shader_fps: self.shader_clock.fps() as f32,
            row_fades: runtime
                .row_transitions
                .values()
                .map(|transition| RowFadeInfo {
                    row: transition.row,
                    group_ids: transition.group_ids.clone(),
                    ghost_group_ids: transition.ghost_group_ids.clone(),
                    from_alphas: transition.from_alphas.clone(),
                    target_alphas: transition.target_alphas.clone(),
                    progress: transition.progress(),
                })
                .collect(),
            scene_transition,
            beat_phase: self.beat_phase.beats() as f32,
        }
    }

    fn render_engine(&mut self, scene_transition: Option<SceneTransitionInfo>) {
        let info = self.frame_info(scene_transition);
        let state = self.store.state();
        if let Some(compositor) = &mut self.compositor
            && let Err(error) = compositor.render_frame(state, &info)
        {
            self.record_error(format!("compositor frame failed: {error}"));
        }
    }

    /// Whether the viewer's registered texture no longer shows the picked
    /// source at its current size: the pick changed, the picked texture
    /// appeared (or vanished, falling back to main), or it resized.
    fn preview_needs_update(&self) -> bool {
        let Some(compositor) = &self.compositor else {
            return false;
        };
        let requested = &self.ui_state.preview_source_id;
        match compositor.texture_view_for_source(requested) {
            Some((resolved, _view, size)) => {
                requested != &self.preview_source_requested
                    || resolved != self.preview_source_applied
                    || size != self.preview_size
            }
            None => self.preview_id.is_some(),
        }
    }

    fn update_preview_texture(&mut self) {
        let requested = self.ui_state.preview_source_id.clone();
        let Some(compositor) = &self.compositor else {
            return;
        };
        let Some((resolved, view, size)) = compositor.texture_view_for_source(&requested) else {
            return;
        };
        if size.0 == 0 || size.1 == 0 {
            return;
        }
        let Some(engine) = &self.engine else {
            return;
        };
        let Some(renderer) = &mut self.egui_renderer else {
            return;
        };
        match self.preview_id {
            Some(id) => renderer.update_egui_texture_from_wgpu_texture(
                &engine.device,
                &view,
                wgpu::FilterMode::Linear,
                id,
            ),
            None => {
                let id = renderer.register_native_texture(
                    &engine.device,
                    &view,
                    wgpu::FilterMode::Linear,
                );
                self.preview_id = Some(id);
                self.ui_state.preview_texture = Some(id);
            }
        }
        self.preview_size = size;
        self.preview_source_applied = resolved;
        self.preview_source_requested = requested;
        self.ui_state.preview_size = [size.0 as usize, size.1 as usize];
        self.ui_state.p0.shared_texture_ok = true;
    }

    fn draw_frame(&mut self, event_loop: &ActiveEventLoop) {
        if self.done || self.failed {
            return;
        }
        // Requests from `--socket` are answered at the frame boundary. The
        // socket thread never touches the store or GPU; a dispatch/render/
        // read-back happens here, on the thread that owns both.
        self.drain_control_requests(event_loop);
        if self.done {
            return;
        }
        self.apply_finished_registry_rescan();
        // Apply any host probe the worker finished since the last frame, then
        // let the snapshot/UI see the fresh cameras, screen support and
        // profiles.
        self.drain_media_probe();
        let now = Instant::now();
        // Pace the whole shell to the engine's configured FPS. The worker
        // renders at `fps/SET_FPS` (60 by default) and advances tween frames,
        // audio smoothing and canvas feedback once per paced frame; rendering
        // as fast as the GPU allows made those systems run several times too
        // fast, so visuals changed speed with the host frame rate.
        let target_fps = self.store.target_fps();
        self.pacer.set_fps(target_fps);
        if !self.pacer.due(now) {
            event_loop.set_control_flow(ControlFlow::WaitUntil(self.pacer.deadline()));
            return;
        }
        self.pacer.advance(now);
        let dt = if self.frames == 0 {
            Duration::from_secs_f64(1.0 / target_fps.clamp(1.0, 1000.0))
        } else {
            now.saturating_duration_since(self.last_frame)
        };
        self.last_frame = now;
        // Advance the virtual shader clock at the configured shader FPS.
        // Shaders see this clock (TIME/FRAMEINDEX/TIMEDELTA) instead of real
        // render cadence, so render FPS can be changed without changing shader
        // behaviour when shader FPS is kept stable.
        self.shader_clock.set_fps(self.store.shader_fps());
        self.shader_clock.advance(dt.as_secs_f64());
        // Integrate the beat phase from the live tempo. Integrating (rather
        // than `time * bpm`) keeps it continuous when the detector refines
        // the BPM, so beat-synced modules never jump.
        self.beat_phase.advance(dt.as_secs_f64(), self.store.bpm());

        self.tick_engine(dt);
        self.drain_media_actions();
        self.poll_screen_answers();
        if now.saturating_duration_since(self.last_media_health) >= Duration::from_secs(1) {
            self.media_hub.poll_health();
            self.last_media_health = now;
        }
        if now.saturating_duration_since(self.last_profile_scan) >= Duration::from_secs(2) {
            self.refresh_profiles();
            self.last_profile_scan = now;
        }
        if now.saturating_duration_since(self.last_camera_scan) >= Duration::from_secs(1) {
            self.request_camera_probe();
            self.last_camera_scan = now;
        }
        if let Some(burst) = self.media_watcher.as_mut().and_then(MediaWatcher::pump) {
            self.library_refresh.note_burst(&burst);
            // ISF and MilkDrop both feed the module registry, so either burst
            // rebuilds it; image/video/palette changes only touch the Library.
            if burst.registers_modules() {
                self.rescan_modules();
            }
            if burst.has(MediaFolder::Video) {
                // A clip may have appeared/changed under a path a prop already
                // names: retry missing files and a failed decode now.
                self.video_sources.note_media_change();
            }
            let others = burst.other_folders();
            if !others.is_empty() {
                let labels: Vec<&str> = others.iter().map(|folder| folder.label()).collect();
                eprintln!(
                    "ui: INFO media folders changed: {} ({} event(s)); no engine re-registration needed",
                    labels.join(", "),
                    burst.events
                );
            }
        }
        self.drain_ui_commands(event_loop);
        if self.done {
            return;
        }
        self.poll_panel_views(now);

        let snapshot = self.build_snapshot();
        self.ui_state.sync_status(&snapshot);
        self.run_ui(&snapshot);
        self.drain_ui_actions();
        // Texture-prop writes from this frame have landed: reconcile the video
        // file sources before the compositor samples their textures.
        self.reconcile_video_sources(now);
        // Plugin `preProcessFrame` sees this frame's audio plus the state after
        // the UI actions, and runs before the composition is rendered.
        self.plugin_pre_frame();
        self.capture_pending_transition();
        self.sync_media_root();
        if let Some(compositor) = &mut self.compositor {
            compositor.sync_media(&mut self.media_hub);
            // Upload newer frames for every enabled NDI receiver to its
            // `ndi:<receiverId>` texture, like the media sources above.
            compositor.sync_ndi(self.store.ndi());
        }
        let scene_transition = self.prepare_scene_transition();
        self.render_engine(scene_transition);
        if self.preview_needs_update() {
            self.update_preview_texture();
        }
        self.present();
        // `postProcessFrame` runs after present; it only pays for a capture
        // read-back when a running plugin requested one (≤20 Hz).
        self.plugin_post_frame(now);
        // The NDI sender reads the presented framebuffer back only when the
        // configured rate is due and the output is enabled.
        self.submit_ndi_frame();
        // Previews are submitted after the output frame has been presented;
        // their read-back completes on a later frame without blocking this one.
        self.answer_preview_requests();
        self.refresh_row_monitors();

        self.frames += 1;
        self.metric_frames += 1;
        let metric_elapsed = now.saturating_duration_since(self.last_metric);
        if metric_elapsed >= Duration::from_secs(1) {
            self.fps = self.metric_frames as f32 / metric_elapsed.as_secs_f32();
            self.frame_ms = 1000.0 / self.fps.max(0.001);
            // The NDI sender follows/advertises the measured render rate when
            // `followModVFps` is on.
            self.store.ndi_mut().set_engine_fps(f64::from(self.fps));
            self.metric_frames = 0;
            self.last_metric = now;
        }

        if self.window_state_dirty
            && now.saturating_duration_since(self.last_window_state_save) >= Duration::from_secs(1)
        {
            self.save_window_state();
        }
        if self.layout_dirty
            && now.saturating_duration_since(self.last_layout_save) >= Duration::from_secs(1)
        {
            self.save_layout();
        }
        // Crash resilience: a snapshot every 30 s, plus the exit save below.
        if now.saturating_duration_since(self.last_state_save) >= Duration::from_secs(30) {
            self.save_state_snapshot(false);
        }

        let reached_frames = self
            .cli
            .frames
            .map(|limit| self.frames >= limit)
            .unwrap_or(false);
        let reached_deadline = self
            .bench_deadline
            .map(|limit| self.start.elapsed() >= limit)
            .unwrap_or(false);
        if reached_frames || reached_deadline {
            self.finish_and_exit(event_loop);
        } else {
            // `about_to_wait` requests the redraw when the next deadline is
            // due, instead of spinning at the display's maximum rate.
            event_loop.set_control_flow(ControlFlow::WaitUntil(self.pacer.deadline()));
        }
    }

    /// Submit the just-presented frame to the NDI sender when it is due.
    ///
    /// The read-back is started without waiting for the GPU and finished on a
    /// later frame, so the sender never blocks the presented frame on the map.
    fn submit_ndi_frame(&mut self) {
        if let Some(frame) = self.ndi_readback.poll()
            && !frame.pixels.is_empty()
        {
            self.store
                .ndi_mut()
                .submit_frame(frame.size.0, frame.size.1, &frame.pixels);
        }
        if self.ndi_readback.busy() {
            return;
        }
        if !self.store.ndi_mut().frame_due(Instant::now()) {
            return;
        }
        let Some(compositor) = &mut self.compositor else {
            return;
        };
        let size = compositor.main_texture_size();
        if size.0 == 0 || size.1 == 0 {
            return;
        }
        match compositor.begin_read_main_rgba8() {
            Ok(Some(pending)) => {
                self.ndi_readback.start(pending, size);
            }
            Ok(None) => {}
            Err(error) => {
                if !self.ndi_error_logged {
                    self.ndi_error_logged = true;
                    eprintln!("ui: WARN NDI frame read-back failed: {error}");
                }
            }
        }
    }

    fn run_ui(&mut self, snapshot: &EngineSnapshot) {
        let Some(window) = self.ui_window.clone() else {
            return;
        };
        let Some(state) = &mut self.egui_state else {
            return;
        };
        let raw_input = state.take_egui_input(&window);
        let ctx = self.egui_ctx.clone();
        let full_output = ctx.run_ui(raw_input, |ui| {
            modv_ui::shell::draw(ui, snapshot, &mut self.ui_state);
        });
        if let Some(state) = &mut self.egui_state {
            state.handle_platform_output(&window, full_output.platform_output);
        }

        let egui::FullOutput {
            mut textures_delta,
            shapes,
            pixels_per_point,
            ..
        } = full_output;
        let clipped = ctx.tessellate(shapes, pixels_per_point);
        if let Some(engine) = &self.engine
            && let Some(renderer) = &mut self.egui_renderer
        {
            for (id, deltas) in &textures_delta.set {
                for delta in deltas {
                    renderer.update_texture(&engine.device, &engine.queue, *id, delta);
                }
            }
        }
        let free = textures_delta.free.iter().copied().collect();
        // `TexturesDelta` panics on drop when deltas were not acknowledged;
        // the set deltas were uploaded above and the free list is kept in the
        // pending frame, so clear the epaint bookkeeping.
        textures_delta.clear();
        self.sync_layout();
        self.pending_ui = Some(PendingUiFrame {
            clipped,
            pixels_per_point,
            free,
        });
    }

    fn present(&mut self) {
        let Some(frame) = self.pending_ui.take() else {
            return;
        };
        let (Some(engine), Some(ui_surface), Some(renderer)) =
            (&self.engine, &mut self.ui_surface, &mut self.egui_renderer)
        else {
            return;
        };

        let ui_frame = acquire_surface(ui_surface, &engine.device);
        let output_frame = self
            .output
            .as_mut()
            .and_then(|output| acquire_surface(&mut output.surface, &engine.device));

        if ui_frame.is_none() && output_frame.is_none() {
            for id in frame.free {
                renderer.free_texture(&id);
            }
            return;
        }

        let mut encoder = engine
            .device
            .create_command_encoder(&wgpu::CommandEncoderDescriptor {
                label: Some("modv-vmodv-frame"),
            });

        if let Some((output_frame, _)) = &output_frame
            && let Some(compositor) = &mut self.compositor
        {
            let view = output_frame
                .texture
                .create_view(&wgpu::TextureViewDescriptor::default());
            let format = self
                .output
                .as_ref()
                .map(|output| output.surface.format())
                .unwrap_or(wgpu::TextureFormat::Bgra8UnormSrgb);
            compositor.present(&mut encoder, &view, format);
        }

        let mut user_commands = Vec::new();
        if let Some((ui_frame, suboptimal)) = &ui_frame {
            let (width, height) = ui_surface.dimensions();
            let screen_descriptor = ScreenDescriptor {
                size_in_pixels: [width, height],
                pixels_per_point: frame.pixels_per_point,
            };
            user_commands = renderer.update_buffers(
                &engine.device,
                &engine.queue,
                &mut encoder,
                &frame.clipped,
                &screen_descriptor,
            );
            let view = ui_frame
                .texture
                .create_view(&wgpu::TextureViewDescriptor::default());
            {
                let pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                    label: Some("modv-vmodv-ui"),
                    color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                        view: &view,
                        depth_slice: None,
                        resolve_target: None,
                        ops: wgpu::Operations {
                            load: wgpu::LoadOp::Clear(wgpu::Color {
                                r: 0.066,
                                g: 0.066,
                                b: 0.066,
                                a: 1.0,
                            }),
                            store: wgpu::StoreOp::Store,
                        },
                    })],
                    depth_stencil_attachment: None,
                    timestamp_writes: None,
                    occlusion_query_set: None,
                    multiview_mask: None,
                });
                renderer.render(
                    &mut pass.forget_lifetime(),
                    &frame.clipped,
                    &screen_descriptor,
                );
            }
            if *suboptimal {
                ui_surface.reconfigure(&engine.device);
            }
        }

        engine.queue.submit(
            user_commands
                .into_iter()
                .chain(std::iter::once(encoder.finish())),
        );
        if let Some((frame, _)) = ui_frame {
            engine.queue.present(frame);
        }
        if let Some((frame, suboptimal)) = output_frame {
            engine.queue.present(frame);
            if suboptimal && let Some(output) = &mut self.output {
                output.surface.reconfigure(&engine.device);
            }
        }
        for id in frame.free {
            renderer.free_texture(&id);
        }
    }

    fn drain_media_actions(&mut self) {
        for action in self.ui_state.take_media_actions() {
            match action {
                MediaAction::StartCamera {
                    id,
                    width,
                    height,
                    fps,
                } => self.start_camera(&id, Some(CameraMode { width, height, fps })),
                MediaAction::MoveCamera { id, delta } => {
                    if self.media_settings.move_camera(&id, delta) {
                        self.sync_camera_order();
                        self.save_media_settings();
                        eprintln!(
                            "ui: INFO webcam order: {}",
                            self.media_settings.cameras.join(", ")
                        );
                    }
                }
                MediaAction::StartTestPattern => {
                    let config = VideoSourceConfig::test_pattern(TestPattern::Smpte)
                        .with_mode(1280, 720, 30);
                    if let Err(error) = self.media_hub.start("test-pattern:smpte", config) {
                        self.record_error(format!("test pattern failed: {error}"));
                    }
                }
                MediaAction::Stop { source_id } => {
                    // A video-file source is owned by its texture prop; an
                    // explicit stop holds it down until the prop changes.
                    if self
                        .video_sources
                        .stop_source(&mut self.media_hub, &source_id)
                    {
                        eprintln!("ui: INFO video texture source {source_id:?} stopped");
                    }
                    // An explicit stop deselects a webcam: forgetting the id is
                    // what stops the restore pass from re-opening it later.
                    if let Some(camera_id) = source_id.strip_prefix("camera:") {
                        self.media_restore_pending.retain(|id| id != camera_id);
                        if self.media_settings.remove(camera_id) {
                            self.save_media_settings();
                        }
                    }
                    self.media_hub.stop(&source_id);
                    if source_id == SCREEN_SOURCE_ID {
                        // The portal session outlives the pipeline; closing it
                        // releases the PipeWire node and the desktop's sharing
                        // indicator. A stop can also land on a pending dialog
                        // (the UI has no Stop for one, but a scripted stop
                        // should still cancel it).
                        if let Some(handle) = self.screen_share.stop() {
                            close_screen_stream(handle);
                        } else if let Some(request_id) = self.screen_share.cancel() {
                            eprintln!(
                                "ui: INFO screen share request {request_id} cancelled by a stop"
                            );
                        }
                    }
                }
                MediaAction::VideoTransport { source, action } => {
                    self.handle_video_transport(&source, action);
                }
                MediaAction::ShareScreen { window } => {
                    self.share_screen(ScreenShareKind::for_window(window));
                }
                MediaAction::CancelScreenShare => {
                    if let Some(request_id) = self.screen_share.cancel() {
                        eprintln!(
                            "ui: INFO screen share request {request_id} cancelled; the portal \
                             session closes when the dialog is answered"
                        );
                    }
                }
            }
        }
    }

    /// Reconcile the video-file sources with the live texture props.
    fn reconcile_video_sources(&mut self, now: Instant) {
        let requests = crate::video_sources::collect_video_props(self.store.state());
        let media_root = self
            .store
            .media_root()
            .map(Path::to_path_buf)
            .unwrap_or_else(|| self.media_root.clone());
        self.video_sources.reconcile(
            &mut self.media_hub,
            Some(media_root.as_path()),
            &requests,
            now,
        );

        // Collect owned maps before touching the hub/sources so the store
        // borrow ends first; only Video modules carrying start/finish trims
        // take part in trim wrapping.
        let start_by_module: std::collections::BTreeMap<String, f64> = self
            .store
            .state()
            .modules
            .values()
            .filter(|module| module.module_name == "Video")
            .filter_map(|module| {
                let value = module.props.get("start")?.as_f64()?;
                Some((module.id.clone(), value))
            })
            .collect();
        let finish_by_module: std::collections::BTreeMap<String, f64> = self
            .store
            .state()
            .modules
            .values()
            .filter(|module| module.module_name == "Video")
            .filter_map(|module| {
                let value = module.props.get("finish")?.as_f64()?;
                Some((module.id.clone(), value))
            })
            .collect();
        self.video_sources
            .sync_trim(&mut self.media_hub, &start_by_module, &finish_by_module);
    }

    /// Apply one UI transport command and persist its option on every prop
    /// that references the source (pause/loop/speed survive presets/Scenes).
    fn handle_video_transport(&mut self, source: &str, action: VideoTransportAction) {
        let transport = match self
            .video_sources
            .transport(&mut self.media_hub, source, action)
        {
            Ok(transport) => transport,
            Err(error) => {
                eprintln!("ui: WARN video transport {action:?} for {source:?} failed: {error}");
                return;
            }
        };

        let (key, value) = match action {
            VideoTransportAction::Pause
            | VideoTransportAction::Resume
            | VideoTransportAction::TogglePause => ("paused", serde_json::json!(transport.paused)),
            VideoTransportAction::SetLooping { .. } => {
                ("loop", serde_json::json!(transport.looping))
            }
            VideoTransportAction::SetPlaybackRate { .. } => {
                ("playbackrate", serde_json::json!(transport.playback_rate))
            }
            // Restart/seek move the playhead; there is nothing to persist.
            VideoTransportAction::Restart | VideoTransportAction::Seek { .. } => return,
        };

        self.persist_video_option(source, key, value);
    }

    /// Write `options.<key>` back into every prop that references `source`.
    fn persist_video_option(&mut self, source: &str, key: &str, value: Value) {
        let references = self.video_sources.references(source);
        if references.is_empty() {
            return;
        }

        let mut updates = Vec::new();
        for reference in references {
            let Some(module) = self.store.state().modules.get(&reference.module_id) else {
                continue;
            };
            let Some(current) = module.props.get(&reference.prop).cloned() else {
                continue;
            };
            let mut updated = current.clone();
            crate::video_sources::set_prop_option(&mut updated, key, value.clone());
            if updated != current {
                updates.push((reference, updated));
            }
        }

        for (reference, updated) in updates {
            let payload = serde_json::json!({
                "moduleId": reference.module_id,
                "prop": reference.prop,
                "data": { "value": updated },
            });
            if let Err(error) = self.store.dispatch("modules/updateProp", payload) {
                eprintln!(
                    "ui: WARN could not persist video option {key:?} on {}/{}: {error}",
                    reference.module_id, reference.prop
                );
            }
        }
    }

    /// Queue the portal's own picker for a monitor or window.
    ///
    /// The blocking `request_screencast` call runs on a worker thread; its
    /// answer is drained by [`Self::poll_screen_answers`]. One request and one
    /// live capture at a time, so a second Share is refused while the dialog is
    /// open or [`SCREEN_SOURCE_ID`] runs.
    fn share_screen(&mut self, kind: ScreenShareKind) {
        if self.screen_share.is_busy() {
            eprintln!(
                "ui: WARN screen share ({kind}) ignored: a screen request or capture is already \
                 active"
            );
            return;
        }
        // The portal can hand out a node, but without `pipewiresrc` (or a
        // PipeWire socket) nothing could capture it; say why instead of
        // opening a dialog that cannot work.
        if let Some(reason) = self.screen_support.reason.clone() {
            eprintln!("ui: WARN screen share ({kind}) unavailable: {reason}");
            self.screen_share
                .refuse(ScreenShareError::Unsupported(reason));
            return;
        }

        let Some(request) = self.screen_share.request(kind) else {
            return;
        };
        match spawn_portal_request(kind) {
            Ok(rx) => {
                eprintln!(
                    "ui: INFO screen share ({kind}) requested as request {}; waiting for the \
                     portal dialog",
                    request.id
                );
                self.screen_answers.push(PendingScreenAnswer {
                    request_id: request.id,
                    rx,
                });
                if self.screen_answers.len() > MAX_SCREEN_ANSWERS {
                    // The oldest channel belongs to a cancelled dialog (the
                    // pending request was just pushed). Dropping it makes that
                    // thread close its session as soon as it is answered.
                    let dropped = self.screen_answers.remove(0);
                    eprintln!(
                        "ui: WARN stopped waiting for abandoned screen share request {}",
                        dropped.request_id
                    );
                }
            }
            Err(error) => {
                eprintln!("ui: WARN screen share ({kind}) could not start: {error}");
                self.screen_share.cancel();
                self.screen_share.refuse(error);
            }
        }
    }

    /// Apply finished portal requests (non-blocking; one per frame at most is
    /// enough because at most one request is outstanding).
    fn poll_screen_answers(&mut self) {
        let mut index = 0;
        while index < self.screen_answers.len() {
            let answer = match self.screen_answers[index].rx.try_recv() {
                Ok(answer) => Some(answer),
                Err(std::sync::mpsc::TryRecvError::Empty) => None,
                Err(std::sync::mpsc::TryRecvError::Disconnected) => {
                    Some(Err(PortalError::Runtime(
                        "the screen share thread stopped without an answer".to_string(),
                    )))
                }
            };
            let Some(result) = answer else {
                index += 1;
                continue;
            };

            let pending = self.screen_answers.remove(index);
            match self.screen_share.complete(pending.request_id, result) {
                ScreenAnswer::Stale => {
                    // Cancelled (or already answered): `complete` dropped the
                    // handle, which closes its portal session in the
                    // background.
                    eprintln!(
                        "ui: INFO discarded a screen share answer for stale request {}",
                        pending.request_id
                    );
                }
                ScreenAnswer::Failed { request, error } => {
                    eprintln!("ui: WARN screen share ({}) failed: {error}", request.kind);
                    if error != ScreenShareError::Cancelled {
                        self.record_error(format!("screen capture failed: {error}"));
                    }
                }
                ScreenAnswer::Start {
                    request,
                    config,
                    handle,
                } => self.start_screen_stream(request, config, handle),
            }
        }
    }

    /// Start the picked node and keep its portal session alive for the capture.
    fn start_screen_stream(
        &mut self,
        request: ScreenRequest,
        config: VideoSourceConfig,
        handle: PortalStream,
    ) {
        let node_id = handle.node_id();
        match self.media_hub.start(SCREEN_SOURCE_ID, config) {
            Ok(index) => {
                eprintln!(
                    "ui: INFO screen share ({}) started as {SCREEN_SOURCE_ID:?} (PipeWire node \
                     {node_id}, Webcam index {index})",
                    request.kind
                );
                // The `PortalStream` owns the D-Bus session, and the session
                // owns the PipeWire node: it must outlive the capture.
                self.screen_share.started(request.kind, node_id, handle);
            }
            Err(error) => {
                eprintln!(
                    "ui: WARN screen share ({}) could not start PipeWire node {node_id}: {error}",
                    request.kind
                );
                self.screen_share
                    .start_failed(ScreenShareError::StartFailed(error.to_string()));
                close_screen_stream(handle);
            }
        }
    }

    /// The Media panel's screen capture read model.
    fn screen_view(&self) -> ScreenCaptureView {
        ScreenCaptureView {
            unavailable: self.screen_support.reason.clone(),
            pending: self
                .screen_share
                .pending()
                .map(|request| request.kind.into()),
            running: self
                .screen_share
                .running()
                .map(|(source_id, kind, node_id)| ScreenSourceView {
                    source_id: source_id.to_string(),
                    node_id,
                    kind: kind.into(),
                }),
            error: self.screen_share.error().map(ToString::to_string),
        }
    }

    /// Start (or restart with a new mode) a camera, remembering the choice.
    ///
    /// `requested` is the mode the panel asked for (all zero means "use the
    /// saved mode"). It is validated against the advertised caps through
    /// [`resolve_mode`], so an unadvertised mode never reaches the pipeline.
    fn start_camera(&mut self, camera_id: &str, requested: Option<CameraMode>) {
        let caps = self
            .media_cameras
            .iter()
            .find(|camera| camera.id == camera_id)
            .map_or(&[][..], |camera| camera.caps.as_slice());
        let mode = match requested.filter(|mode| !mode.is_unset()) {
            Some(requested) => resolve_mode(Some(requested), caps),
            None => resolve_mode(self.media_settings.mode_for(camera_id), caps),
        };

        let mut changed = self.media_settings.add(camera_id);
        changed |= self.media_settings.set_mode(camera_id, mode);
        self.media_restore_pending.retain(|id| id != camera_id);

        self.start_camera_source(camera_id, mode);
        self.sync_camera_order();
        if changed {
            self.save_media_settings();
        }
    }

    /// Start a camera pipeline at `mode`; restart it when it already runs in a
    /// different mode.
    fn start_camera_source(&mut self, camera_id: &str, mode: CameraMode) -> bool {
        let source_id = format!("camera:{camera_id}");
        let running = self.media_hub.source_mode(&source_id);
        if running == Some((mode.width, mode.height, mode.fps)) {
            return true;
        }
        if running.is_some() {
            // A V4L2 device can only be opened once; release it before the
            // mode change. `sync_camera_order` restores the Webcam slot after
            // the start.
            self.media_hub.stop(&source_id);
        }

        let config =
            VideoSourceConfig::camera(camera_id).with_mode(mode.width, mode.height, mode.fps);
        match self.media_hub.start(&source_id, config) {
            Ok(_) => {
                eprintln!(
                    "ui: INFO webcam {camera_id} started at {}x{}@{}",
                    mode.width, mode.height, mode.fps
                );
                true
            }
            Err(error) => {
                self.record_error(format!("camera {camera_id} failed: {error}"));
                false
            }
        }
    }

    /// Start the saved cameras that are enumerated now, keeping the rest
    /// pending for a later scan.
    ///
    /// A saved mode that the camera no longer advertises is normalised by
    /// [`plan_restore`] and rewritten, so the next launch starts directly in
    /// the nearest still-valid mode.
    fn restore_pending_cameras(&mut self) {
        if self.media_restore_pending.is_empty() {
            return;
        }
        let plan = plan_restore(
            &self.media_restore_pending,
            &self.media_settings.modes,
            &self.media_cameras,
        );
        self.media_restore_pending = plan.pending;
        if plan.starts.is_empty() {
            return;
        }

        let mut normalised = false;
        for start in plan.starts {
            if self.media_settings.mode_for(&start.camera_id) != Some(start.mode) {
                normalised |= self.media_settings.set_mode(&start.camera_id, start.mode);
            }
            self.start_camera_source(&start.camera_id, start.mode);
        }
        self.sync_camera_order();
        if normalised {
            self.save_media_settings();
        }
    }

    /// Make the hub's camera order match the persisted selection.
    ///
    /// Only camera-like sources move (files keep their slots) and no pipeline
    /// restarts, so the Webcam module's `camera` prop follows immediately.
    fn sync_camera_order(&mut self) {
        let ids = self
            .media_settings
            .cameras
            .iter()
            .map(|camera_id| format!("camera:{camera_id}"))
            .collect::<Vec<_>>();
        self.media_hub.set_camera_order(&ids);
    }

    /// Persist the webcam selection; a write failure is reported, never fatal.
    fn save_media_settings(&mut self) {
        match self.media_settings.write_to(&self.media_settings_path) {
            Ok(()) => self.media_settings_error_logged = false,
            Err(error) => {
                if !self.media_settings_error_logged {
                    self.media_settings_error_logged = true;
                    self.record_error(format!("could not save the webcam selection: {error}"));
                }
            }
        }
    }

    fn drain_ui_actions(&mut self) {
        let mut refresh_ndi = false;
        let mut refresh_osc = false;
        for action in self.ui_state.take_actions() {
            if action.action == "ui/addModuleToGroup" {
                self.add_module_to_group(&action);
                continue;
            }
            // One-shot MIDI Learn targets one input and lives on the MIDI
            // client (the pump resolves it), so it never reaches the store.
            if action.action == "midi/learn" {
                match action.payload.get("inputId").and_then(Value::as_str) {
                    Some(input_id) => {
                        self.midi_client.arm_learn(input_id);
                    }
                    None => {
                        eprintln!("ui: WARN midi/learn without an inputId was ignored");
                    }
                }
                continue;
            }
            if action.action == "midi/cancelLearn" {
                self.midi_client.cancel_learn();
                continue;
            }
            let action_name = action.action.as_str();
            refresh_ndi |= action_name.starts_with("ndi/");
            refresh_osc |= action_name.starts_with("osc/");
            let removed_server_id = if action_name == "osc/removeServer" {
                action
                    .payload
                    .get("id")
                    .and_then(Value::as_str)
                    .map(str::to_string)
            } else {
                None
            };
            match self.store.dispatch(action_name, action.payload) {
                Ok(reply) => {
                    if action_name == "osc/createServer" {
                        match OscServerView::from_create_reply(&reply) {
                            Some(server) => {
                                eprintln!(
                                    "ui: INFO OSC listener {} on {}",
                                    server.title(),
                                    server.address_label()
                                );
                                self.osc_servers.push(server);
                            }
                            None => self.record_error(format!(
                                "osc/createServer returned an unexpected reply: {reply}"
                            )),
                        }
                    } else if let Some(id) = removed_server_id {
                        self.osc_servers.retain(|server| server.id != id);
                    }
                    if action_name == "fps/SET_FPS" || action_name == "fps/SET_SHADER_FPS" {
                        let settings = crate::render_settings::RenderSettings::new(
                            self.render_scale,
                            self.store.target_fps(),
                            self.store.shader_fps(),
                        );
                        if let Err(error) = settings.write_to(&self.render_settings_path) {
                            self.record_error(format!("could not save render settings: {error}"));
                        }
                        self.ui_state.target_fps = self.store.target_fps();
                        self.ui_state.shader_fps = self.store.shader_fps();
                    }
                }
                Err(error) => self.record_error(format!("{action_name} failed: {error}")),
            }
        }
        // The panels read a cached view; reflect a user gesture immediately
        // instead of leaving the control stale until the next 1 Hz poll.
        if refresh_ndi {
            self.refresh_ndi_view();
        }
        if refresh_osc {
            self.refresh_osc_view();
        }
    }

    /// Rebuild the NDI panel view and restart its 1 Hz poll window.
    fn refresh_ndi_view(&mut self) {
        self.ndi_view = ndi_snapshot(&self.store);
        self.last_ndi_poll = Instant::now();
    }

    /// Rebuild the OSC panel view and restart its 1 Hz poll window.
    fn refresh_osc_view(&mut self) {
        self.osc_view = osc_snapshot(&self.store, &self.osc_servers);
        self.last_osc_poll = Instant::now();
    }

    /// Refresh the NDI/OSC/Plugins panel views at 1 Hz, only while their tab is
    /// visible (active in the strip, or docked/floating).
    fn poll_panel_views(&mut self, now: Instant) {
        self.refresh_media_library();
        if self.ui_state.is_tab_visible(SidePanelTab::Ndi)
            && now.saturating_duration_since(self.last_ndi_poll) >= PANEL_POLL_INTERVAL
        {
            self.refresh_ndi_view();
        }
        if self.ui_state.is_tab_visible(SidePanelTab::Osc)
            && now.saturating_duration_since(self.last_osc_poll) >= PANEL_POLL_INTERVAL
        {
            self.refresh_osc_view();
        }

        // The plugin runtime mutates outside the UI (hooks run and prop values
        // move every frame), so the panel reads a cached view. Reopening the
        // tab starts a fresh log window; a command refreshes immediately in
        // `drain_ui_commands`, so the 1 Hz poll only covers background churn.
        let visible = self.ui_state.is_tab_visible(SidePanelTab::Plugins);
        if visible {
            if !self.plugins_visible && self.plugins_seen {
                self.plugin_runtime.clear_logs();
            }
            self.plugins_seen = true;
            if !self.plugins_visible
                || now.saturating_duration_since(self.last_plugin_poll) >= PANEL_POLL_INTERVAL
            {
                self.refresh_plugin_view();
            }
        }
        self.plugins_visible = visible;
    }

    /// Rebuild the Plugins panel view and restart its 1 Hz poll window.
    fn refresh_plugin_view(&mut self) {
        self.plugin_view = plugin_snapshot(&self.plugin_runtime);
        self.last_plugin_poll = Instant::now();
    }

    /// Re-scan the media library when a watcher burst or the Rescan button
    /// asked, then decode a few missing thumbnails for the visible folder.
    ///
    /// The scan itself only runs on a coalesced request, never per frame; the
    /// thumbnail decode is capped per frame and cached, so scrolling a large
    /// folder does not touch the disk again.
    fn refresh_media_library(&mut self) {
        let mut dirty = self.library_view_dirty;
        // The scan runs on its worker; rebuild the read model when its index
        // revision changes rather than polling the folder count every frame.
        let revision = self.media_library.revision();
        if revision != self.library_revision {
            self.library_revision = revision;
            dirty = true;
        }
        if self.library_refresh.take().is_some() {
            self.drop_library_textures();
            self.media_library.rescan();
            dirty = true;
            eprintln!(
                "ui: INFO media library rescan: {} asset(s) in the {:?} profile",
                self.media_library.total_count(),
                self.media_library.profile()
            );
        }

        if self.ui_state.is_tab_visible(SidePanelTab::Library) {
            let kind = self.ui_state.library_kind;
            let folder = self.ui_state.library_folder.clone();
            let decoded = self.media_library.decode_thumbnails(kind, &folder, 4);
            if !decoded.is_empty() {
                dirty = true;
            }
            for (path, thumbnail) in decoded {
                let image = egui::ColorImage::from_rgba_unmultiplied(
                    [thumbnail.width as usize, thumbnail.height as usize],
                    &thumbnail.rgba,
                );
                let handle = self.egui_ctx.load_texture(
                    format!("library:{path}"),
                    image,
                    egui::TextureOptions::LINEAR,
                );
                if let Some(previous) = self.library_textures.insert(
                    path,
                    PreviewEntry {
                        handle,
                        width: thumbnail.width,
                        height: thumbnail.height,
                    },
                ) {
                    self.egui_ctx
                        .tex_manager()
                        .write()
                        .free(previous.handle.id());
                }
            }
        }

        if dirty {
            let textures: HashMap<String, PreviewTexture> = self
                .library_textures
                .iter()
                .map(|(path, entry)| {
                    (
                        path.clone(),
                        PreviewTexture {
                            id: entry.handle.id(),
                            width: entry.width,
                            height: entry.height,
                        },
                    )
                })
                .collect();
            self.library_view = Arc::new(self.media_library.view(&textures));
            self.library_view_dirty = false;
        }
    }

    /// Drop every uploaded Library thumbnail (a rescan/profile switch).
    fn drop_library_textures(&mut self) {
        let texture_ids: Vec<egui::TextureId> = self
            .library_textures
            .drain()
            .map(|(_, entry)| entry.handle.id())
            .collect();
        for id in texture_ids {
            self.egui_ctx.tex_manager().write().free(id);
        }
        self.library_view_dirty = true;
    }

    fn add_module_to_group(&mut self, action: &UiAction) {
        let Some(module_name) = action.payload.get("moduleName").and_then(Value::as_str) else {
            return;
        };
        let Some(group_id) = action.payload.get("groupId").and_then(Value::as_str) else {
            return;
        };
        let position = action.payload.get("position").and_then(Value::as_u64);
        match self.store.dispatch(
            "modules/makeActiveModule",
            serde_json::json!({ "moduleName": module_name }),
        ) {
            Ok(module) => {
                let module_id = module
                    .get("$id")
                    .and_then(Value::as_str)
                    .unwrap_or_default()
                    .to_string();
                if module_id.is_empty() {
                    self.record_error(format!("module {module_name} has no id"));
                    return;
                }
                let mut params = serde_json::json!({ "groupId": group_id, "moduleId": module_id });
                if let Some(position) = position {
                    params["position"] = Value::from(position);
                }
                if let Err(error) = self.store.dispatch("groups/ADD_MODULE_TO_GROUP", params) {
                    self.record_error(format!("addModuleToGroup failed: {error}"));
                } else {
                    self.ui_state.selected_module = Some(module_id);
                }
            }
            Err(error) => self.record_error(format!("makeActiveModule failed: {error}")),
        }
    }

    fn drain_ui_commands(&mut self, event_loop: &ActiveEventLoop) {
        for command in self.ui_state.take_commands() {
            match command {
                UiCommand::Quit => self.finish_and_exit(event_loop),
                UiCommand::OpenOutputWindow => {
                    if let Err(error) = self.open_output(event_loop) {
                        self.record_error(format!("open output window failed: {error}"));
                    }
                }
                UiCommand::CloseOutputWindow => self.close_output(),
                UiCommand::ToggleOutputFullscreen => self.toggle_output_fullscreen(),
                UiCommand::SetOutputSize { width, height } => {
                    self.set_output_size(width, height);
                }
                UiCommand::SetOutputFullscreen(on) => {
                    self.set_output_fullscreen(on);
                }
                UiCommand::SaveSnapshot => self.save_snapshot(),
                UiCommand::SavePreset => self.save_preset(),
                UiCommand::FlushLogs => crate::logging::flush(),
                UiCommand::SetRenderScale(scale) => {
                    let scale = crate::render_settings::RenderSettings::clamp_scale(scale);
                    let settings = crate::render_settings::RenderSettings::new(
                        scale,
                        self.store.target_fps(),
                        self.store.shader_fps(),
                    );
                    if let Err(error) = settings.write_to(&self.render_settings_path) {
                        self.record_error(format!("could not save render settings: {error}"));
                    }
                    if let Some(compositor) = &mut self.compositor {
                        compositor.set_render_scale(scale);
                    }
                    self.render_scale = scale;
                    self.ui_state.render_scale = scale;
                    // Rebuild the main texture at the new size immediately so
                    // the panel (and the present path) picks it up this frame.
                    self.render_engine(None);
                    self.update_preview_texture();
                }
                UiCommand::ShowFileDialog(action) => self.open_file_dialog(action),
                UiCommand::FileChosen { action, path } => {
                    self.apply_file_choice(action, &path);
                }
                UiCommand::CreateProfile(name) => self.create_project_profile(&name),
                UiCommand::SwitchProfile(name) => self.switch_project_profile(&name),
                UiCommand::RescanLibrary => self.library_refresh.request(),
                UiCommand::OpenLibraryFolder { folder, relative } => {
                    self.open_library_folder(&folder, &relative);
                }
                UiCommand::OpenMediaFolder => {
                    let media_root = self.media_root.clone();
                    self.open_folder(&media_root);
                }
                UiCommand::OpenLogsFolder => {
                    let logs = media_dialogs::logs_dir(&self.user_data);
                    if let Err(error) = std::fs::create_dir_all(&logs) {
                        self.record_error(format!(
                            "could not create the logs folder {}: {error}",
                            logs.display()
                        ));
                    } else {
                        self.open_folder(&logs);
                    }
                }
                UiCommand::SetAudioSource { source, device } => {
                    self.set_audio_source(&source, device.as_deref());
                }
                UiCommand::RefreshAudioDevices => self.refresh_audio_devices(),
                UiCommand::SetPluginsEnabled(enabled) => {
                    if let Err(error) = self.plugin_runtime.set_enabled(enabled) {
                        self.record_error(format!("plugin master switch failed: {error}"));
                    }
                    self.refresh_plugin_view();
                }
                UiCommand::SetPluginConsent(consented) => {
                    if let Err(error) = self.plugin_runtime.set_consented(consented) {
                        self.record_error(format!("plugin consent failed: {error}"));
                    }
                    self.refresh_plugin_view();
                }
                UiCommand::SetPluginEnabled { path, enabled } => {
                    if let Err(error) = self.plugin_runtime.set_plugin_enabled(&path, enabled) {
                        self.record_error(format!("plugin switch failed: {error}"));
                    }
                    self.refresh_plugin_view();
                }
                UiCommand::RescanPlugins => {
                    self.plugin_runtime.rescan();
                    self.refresh_plugin_view();
                }
                UiCommand::ReloadPlugins => {
                    self.plugin_runtime.reload();
                    self.refresh_plugin_view();
                }
                UiCommand::SetPluginProp { path, prop, value } => {
                    if let Err(error) = self.plugin_runtime.set_prop(&path, &prop, value) {
                        self.record_error(format!("plugin prop {prop} failed: {error}"));
                    }
                    self.refresh_plugin_view();
                }
                UiCommand::ClearPluginLogs => {
                    self.plugin_runtime.clear_logs();
                    self.refresh_plugin_view();
                }
            }
        }
    }

    /// Open the in-app picker at the active profile's folder for `action`.
    ///
    /// The dialog itself lives in `modv-ui` and is only state, so nothing here
    /// blocks the frame loop; the chosen path arrives as a
    /// [`UiCommand::FileChosen`] after the user confirms.
    fn open_file_dialog(&mut self, action: FileDialogAction) {
        let start = action
            .start_folder()
            .map(|folder| {
                media_profiles::profile_folder(&self.media_root, &self.active_profile, folder)
            })
            .unwrap_or_else(|| media_profiles::profile_dir(&self.media_root, &self.active_profile));
        let start = if start.is_dir() {
            start
        } else if self.media_root.is_dir() {
            self.media_root.clone()
        } else {
            self.user_data.clone()
        };
        self.ui_state.open_file_dialog(action, start);
    }

    /// Apply a confirmed picker path through the [`FilePicker`] seam.
    fn apply_file_choice(&mut self, action: FileDialogAction, path: &Path) {
        match media_dialogs::apply_file_action(self, action, path) {
            Ok(()) => eprintln!("ui: INFO {} {}", action.title(), path.display()),
            Err(error) => self.record_error(format!("{} failed: {error}", action.title())),
        }
    }

    /// Queue a camera/screen probe unless one is already in flight.
    ///
    /// When the worker could not start (or its thread panicked) the probe runs
    /// synchronously so the Media panel still gets an answer.
    fn request_camera_probe(&mut self) {
        if self.camera_probe_pending {
            return;
        }
        match &self.media_probe {
            Some(worker) if worker.request_cameras() => {
                self.camera_probe_pending = true;
            }
            _ => {
                let cameras = modv_media::video::list_cameras();
                let screen = modv_media::video::screen_support();
                self.apply_camera_probe(cameras, screen);
            }
        }
    }

    /// Queue a profile listing unless one is already in flight.
    fn request_profile_probe(&mut self) {
        if self.profile_probe_pending {
            return;
        }
        match &self.media_probe {
            Some(worker) if worker.request_profiles(self.media_root.clone()) => {
                self.profile_probe_pending = true;
            }
            _ => {
                let profiles = media_profiles::list_profiles(&self.media_root);
                self.apply_profiles(profiles);
            }
        }
    }

    /// Apply every finished probe result, in completion order.
    fn drain_media_probe(&mut self) {
        let Some(worker) = self.media_probe.as_ref() else {
            return;
        };
        let mut results = Vec::new();
        while let Some(result) = worker.try_result() {
            results.push(result);
        }
        // A worker that stopped after accepting a request (e.g. a host query
        // panicked) can never answer it. Clear the in-flight flags so the next
        // cadence takes the synchronous fallback instead of waiting forever.
        let worker_stopped = worker.is_finished();
        for result in results {
            match result {
                MediaProbeResult::Cameras { cameras, screen } => {
                    self.camera_probe_pending = false;
                    self.apply_camera_probe(cameras, screen);
                }
                MediaProbeResult::Profiles(profiles) => {
                    self.profile_probe_pending = false;
                    self.apply_profiles(profiles);
                }
            }
        }
        if worker_stopped {
            self.camera_probe_pending = false;
            self.profile_probe_pending = false;
        }
    }

    /// Cache new camera/screen answers and start saved cameras that appeared.
    fn apply_camera_probe(
        &mut self,
        cameras: Vec<modv_media::video::CameraInfo>,
        screen: ScreenSupport,
    ) {
        self.media_cameras = cameras;
        // PipeWire/`pipewiresrc` can appear (or disappear) while the shell
        // runs, so the screen buttons follow the host's current support.
        self.screen_support = screen;
        self.restore_pending_cameras();
    }

    /// Replace the profile list, keeping the active profile visible until the
    /// next listing sees its folder.
    fn apply_profiles(&mut self, profiles: Vec<String>) {
        self.profiles = profiles;
        if !self
            .profiles
            .iter()
            .any(|name| name == &self.active_profile)
        {
            self.profiles.push(self.active_profile.clone());
            self.profiles.sort_by_key(|name| name.to_lowercase());
        }
    }

    /// Re-read the profile folders shown by the File menu.
    ///
    /// The walk runs on the probe worker; [`Self::drain_media_probe`] applies
    /// the result on a later frame.
    fn refresh_profiles(&mut self) {
        self.request_profile_probe();
    }

    /// Persist the active profile and extra ISF folders.
    fn persist_project_settings(&mut self) -> Result<(), String> {
        self.project_settings.profile = self.active_profile.clone();
        self.project_settings.isf_dirs = self.extra_isf_dirs.clone();
        match self.project_settings.write_to(&self.project_settings_path) {
            Ok(()) => {
                self.project_settings_error_logged = false;
                Ok(())
            }
            Err(error) => {
                if !self.project_settings_error_logged {
                    self.project_settings_error_logged = true;
                    eprintln!(
                        "ui: WARN could not write {}: {error}",
                        self.project_settings_path.display()
                    );
                }
                Err(error)
            }
        }
    }

    /// Recompute the user ISF and MilkDrop search folders after a profile or
    /// extra-directory change, then restart the watcher over the new tree so a
    /// later `.fs`/`.mlk` save is attributed to the right module source.
    fn rebuild_user_isf_dirs(&mut self) {
        self.user_isf_dirs =
            user_isf_dirs(&self.media_root, &self.active_profile, &self.extra_isf_dirs);
        self.milkdrop_dirs =
            milkdrop_scan_dirs(&self.media_root, &self.active_profile, &self.extra_isf_dirs);
        self.user_module_dirs = user_module_dirs(&self.media_root, &self.active_profile);
        self.media_watcher =
            MediaWatcher::for_profile(&self.media_root, &self.active_profile, &self.extra_isf_dirs);
    }

    /// Keep the compositor's image resolution on the shell's media root.
    ///
    /// The store holds the root (`media/setMediaDirectoryPath`); the compositor
    /// owns the actual `ImageTextures`, so it follows the store once at startup
    /// and whenever the root changes (a future media-directory picker).
    fn sync_media_root(&mut self) {
        let root = self.store.media_root().map(Path::to_path_buf);
        if root == self.applied_media_root {
            return;
        }
        if let (Some(compositor), Some(root)) = (self.compositor.as_mut(), root.as_deref()) {
            compositor.set_media_root(root);
        }
        if let (Some(worker), Some(root)) = (&self.preview_worker, root.as_deref()) {
            worker.set_media_root(root);
        }
        self.applied_media_root = root;
    }

    /// Create `<userData>/media/<name>` with the Electron folder set and switch
    /// to it. A bad name reopens the modal with an inline error.
    fn create_project_profile(&mut self, name: &str) {
        match media_profiles::create_profile(&self.media_root, name) {
            Ok(root) => {
                eprintln!("ui: INFO created project profile {}", root.display());
                self.refresh_profiles();
                let profile = media_profiles::normalize_profile_name(name)
                    .unwrap_or_else(|_| DEFAULT_PROFILE.to_string());
                self.switch_project_profile(&profile);
            }
            Err(error) => {
                self.ui_state.profile_name = name.to_string();
                self.ui_state.profile_error = Some(error.clone());
                self.ui_state.show_profile_dialog = true;
                self.record_error(format!("could not create profile {name:?}: {error}"));
            }
        }
    }

    /// Switch the active media profile: persist it, rescan the user ISF
    /// modules and restart the media watcher.
    ///
    /// `<userData>/scenes.json` is deliberately not touched: Scenes are shared
    /// by both front ends and stay authoritative across profile switches.
    fn switch_project_profile(&mut self, name: &str) {
        let name = match media_profiles::normalize_profile_name(name) {
            Ok(name) => name,
            Err(error) => {
                self.record_error(format!("could not switch profile: {error}"));
                return;
            }
        };
        if !media_profiles::profile_dir(&self.media_root, &name).is_dir() {
            self.record_error(format!("project profile {name:?} does not exist"));
            return;
        }
        self.active_profile = name.clone();
        if let Err(error) = self.persist_project_settings() {
            self.record_error(format!("could not save the project choice: {error}"));
        }
        // Every profile imports its loose Scene documents once; a profile first
        // selected after launch imports now. The media root itself is shared,
        // so re-dispatching it is a no-op unless the tree moved.
        dispatch_media_root(&mut self.store, &self.media_root);
        // Video-file pipelines belong to the old profile's tree: release them
        // before the media root/asset index changes. The next reconcile starts
        // the clips the new profile can resolve.
        self.video_sources.stop_all(&mut self.media_hub);
        crate::media_import::import_profile_documents_once(
            &mut self.store,
            &self.media_root,
            &self.active_profile,
            &mut self.project_settings,
            &self.project_settings_path,
        );
        self.refresh_profiles();
        self.rebuild_user_isf_dirs();
        // The Library index belongs to the active profile: drop the old scan
        // and thumbnails, then index the new folders on the next frame.
        self.media_library.set_profile(self.active_profile.clone());
        self.drop_library_textures();
        self.library_refresh.request();
        // The active profile also owns a `plugin/` folder; point discovery at
        // the new profile (a rescan keeps loaded scripts whose paths survive).
        self.plugin_runtime.set_roots(vec![
            media_profiles::profile_folder(&self.media_root, &self.active_profile, "plugin"),
            self.user_data.join("plugins"),
        ]);
        self.rescan_modules();
        eprintln!(
            "ui: INFO switched project profile to {name:?} ({} user ISF folder(s))",
            self.user_isf_dirs.len()
        );
    }

    fn open_folder(&mut self, path: &Path) {
        if let Err(error) = media_dialogs::open_external(path) {
            self.record_error(error);
        }
    }

    /// Open the Library's current folder in the file manager.
    ///
    /// Only the three library folders are addressable; a missing/traversed
    /// subfolder falls back to the kind root, then the profile and media root,
    /// so the button always does something sensible.
    fn open_library_folder(&mut self, folder: &str, relative: &str) {
        let folder = match folder {
            "image" | "video" | "palette" => folder,
            _ => {
                let media_root = self.media_root.clone();
                self.open_folder(&media_root);
                return;
            }
        };
        let kind_root =
            media_profiles::profile_folder(&self.media_root, &self.active_profile, folder);
        let path = resolve_library_folder(&kind_root, relative)
            .filter(|path| path.is_dir())
            .or_else(|| kind_root.is_dir().then_some(kind_root))
            .or_else(|| {
                let profile = media_profiles::profile_dir(&self.media_root, &self.active_profile);
                profile.is_dir().then_some(profile)
            })
            .unwrap_or_else(|| self.media_root.clone());
        self.open_folder(&path);
    }

    /// Switch VmodV audio capture live.
    ///
    /// The replacement feed opens before the current one stops, so a bad
    /// selection (unplugged device, busy PipeWire node) leaves the running
    /// capture untouched and only reports the error. A successful choice is
    /// persisted to `<userData>/vmodv-audio.json` for the next launch.
    fn set_audio_source(&mut self, source: &str, device: Option<&str>) {
        let selection = match source {
            // `pipewire` is the legacy spelling accepted from older persisted
            // documents and control clients.
            "system" | "pipewire" => AudioSourceSelection::System,
            "input" => AudioSourceSelection::Input,
            other => {
                let error = format!("unknown audio source {other:?} (expected system or input)");
                self.audio_switch_error = Some(error.clone());
                self.record_error(error);
                return;
            }
        };
        let requested_device = device.map(str::to_string);
        let opened = crate::audio::open_feed(selection, requested_device.as_deref());
        let device_note = requested_device
            .as_deref()
            .map(|device| format!(" (device {device})"))
            .unwrap_or_default();
        match crate::audio_settings::decide_switch(self.audio_feed.is_some(), opened) {
            crate::audio_settings::SwitchDecision::Replace(feed) => {
                let sample_rate = feed.sample_rate();
                if let Some(mut previous) = self.audio_feed.replace(feed) {
                    previous.stop();
                }
                self.audio_capture_rate.opened(sample_rate);
                self.audio_selection = selection;
                self.audio_device = requested_device;
                self.audio_switch_error = None;
                self.audio_error_logged = false;
                if let Err(error) = crate::audio_settings::AudioSettings::from_selection(
                    selection,
                    self.audio_device.clone(),
                )
                .write_to(&self.audio_settings_path)
                {
                    self.record_error(format!("could not save the audio selection: {error}"));
                }
                eprintln!(
                    "ui: INFO audio source {} owns capture{} at {sample_rate} Hz",
                    selection.as_str(),
                    device_note
                );
            }
            crate::audio_settings::SwitchDecision::Keep { error }
            | crate::audio_settings::SwitchDecision::Silent { error } => {
                let message = format!(
                    "audio source {}{device_note} could not start: {error}",
                    selection.as_str()
                );
                eprintln!(
                    "ui: WARN {message}{}",
                    if self.audio_feed.is_some() {
                        "; keeping the previous source"
                    } else {
                        "; engine stays silent"
                    }
                );
                self.audio_switch_error = Some(message.clone());
                self.record_error(message);
            }
        }
    }

    /// Re-enumerate the audio inputs for the Audio panel.
    ///
    /// (Rows are built by [`audio_device_views`]; PipeWire sources first.)
    /// Enumeration probes every ALSA/JACK/OSS backend and is both slow and
    /// noisy on hosts without a configured server, so it runs on demand (the
    /// panel's Refresh button) rather than once a second. A periodic poll
    /// flooded stderr with backend errors and exhausted pthread keys.
    fn refresh_audio_devices(&mut self) {
        self.audio_devices = audio_device_views();
    }

    /// Answer at most one queued Gallery/Scene hover preview.
    ///
    /// Previews are deliberately off the output hot path: the isolated render
    /// runs on [`crate::preview_worker::PreviewWorker`], the window loop only
    /// starts one job at the throttled cadence and uploads the result when it
    /// arrives. That keeps even a cell's first (cold) preview from stalling the
    /// output frame. Performance mode does not veto previews: the Gallery stays
    /// hoverable during a show, and the worker and throttle keep them off the
    /// output hot path.
    fn answer_preview_requests(&mut self) {
        let now = Instant::now();
        // Drain any finished worker job first. This is a channel try_recv; the
        // output frame never waits for a preview.
        let mut results = Vec::new();
        if let Some(worker) = &self.preview_worker {
            while let Some(result) = worker.try_result() {
                results.push(result);
            }
        }
        for result in results {
            if self.preview_job.as_deref() == Some(result.key.as_str()) {
                self.preview_job = None;
            }
            match result.result {
                Ok(pixels) => self.upload_preview(result.key, pixels, result.width, result.height),
                Err(error) => self.record_preview_error(&result.key, error),
            }
        }

        // Keep only the newest hover. New previews are throttled, and at most
        // one is rendering, so a burst of scroll hovers cannot pile up.
        if let Some(request) = self
            .ui_state
            .take_preview_requests()
            .into_iter()
            .next_back()
        {
            self.pending_preview = Some((request, now));
        }
        let Some((_, requested_at)) = self.pending_preview.as_ref() else {
            return;
        };
        if now.duration_since(*requested_at) > PREVIEW_REQUEST_TTL {
            self.pending_preview = None;
            return;
        }
        if !preview_ready(now, self.last_preview_at)
            || self.preview_job.is_some()
            || self.preview_worker.is_none()
            || self.compositor.is_none()
        {
            return;
        }

        let (request, _) = self.pending_preview.take().expect("pending preview");
        let key = match &request {
            PreviewRequest::Module { module_name, .. } => gallery_preview_key(module_name),
            PreviewRequest::Scene {
                scene_id,
                row_index,
            } => scene_preview_key(scene_id, *row_index),
        };
        let frame = self.frame_info(None);
        let job = match request {
            PreviewRequest::Module {
                module_name,
                with_output,
            } => {
                let (width, height) = MODULE_PREVIEW_SIZE;
                let base = with_output
                    .then(|| {
                        self.compositor
                            .as_ref()
                            .and_then(|compositor| compositor.main_texture_view())
                    })
                    .flatten();
                crate::preview_worker::PreviewJob {
                    key: key.clone(),
                    kind: crate::preview_worker::PreviewJobKind::Module {
                        registry: self.store.registry_arc(),
                        module_name,
                        width,
                        height,
                        frame,
                        base,
                    },
                }
            }
            PreviewRequest::Scene {
                scene_id,
                row_index,
            } => {
                let Some(scene) = self.store.scene_preview_document(&scene_id) else {
                    self.record_preview_error(&key, "the Scene is no longer in the store");
                    return;
                };
                let (width, height) = SCENE_PREVIEW_SIZE;
                crate::preview_worker::PreviewJob {
                    key: key.clone(),
                    kind: crate::preview_worker::PreviewJobKind::Scene {
                        registry: self.store.registry_arc(),
                        scene,
                        scene_id,
                        row_index,
                        width,
                        height,
                        revision: self.store.scene_list_revision(),
                        frame,
                    },
                }
            }
        };

        let Some(worker) = self.preview_worker.as_ref() else {
            return;
        };
        if worker.submit(job) {
            self.preview_job = Some(key);
            self.last_preview_at = now;
        } else {
            self.preview_worker = None;
            self.record_preview_error(&key, "the preview worker stopped");
        }
    }

    fn record_preview_error(&mut self, key: &str, error: impl std::fmt::Display) {
        let count = self
            .preview_error_counts
            .entry(key.to_string())
            .or_insert(0);
        *count += 1;
        if *count == 1 || count.is_multiple_of(10) {
            eprintln!("ui: WARN preview {key} failed (attempt {count}): {error}");
        }
    }

    /// Sync the Scenes grid's row layer monitors.
    ///
    /// Each row with a live (non-ghost, non-Gallery) Group gets a monitor
    /// entry; an entry whose Group changed or vanished frees its egui
    /// texture immediately (Scene applies mint fresh Group ids, so the old
    /// snapshot must never be sampled as if current). The compositor drops
    /// the GPU-side snapshot with the Group on prune/resize/reset, and no
    /// renderer instance is ever disposed here — the monitor only copies
    /// compositor-owned textures, so the shared ISF/2D/Point10 state is
    /// untouched.
    ///
    /// One row's snapshot refreshes per frame, chosen by
    /// [`modv_ui::panels::row_monitor::row_monitor_refresh_row`]: every row
    /// stays inside a slow ~3 fps band, so 6+ rows never cost real render
    /// time (the copy is a GPU-GPU blit at output size, no readback).
    fn refresh_row_monitors(&mut self) {
        let live = live_row_groups(self.store.state());
        if live.is_empty() {
            if !self.row_monitors.is_empty() {
                self.free_all_row_monitors();
            }
            return;
        }

        // Sync the row map first: rows whose Group went away or changed drop
        // their entry (and egui texture) right away.
        self.row_monitors.retain(|row, entry| {
            let keep = live
                .iter()
                .any(|(live_row, group)| live_row == row && entry.group_id == *group);
            if !keep
                && let Some(renderer) = &mut self.egui_renderer
                && let Some(texture) = entry.texture
            {
                renderer.free_texture(&texture);
            }
            keep
        });

        let Some(compositor) = &mut self.compositor else {
            return;
        };
        let (width, height) = compositor.main_texture_size();
        if width == 0 || height == 0 {
            return;
        }
        for (row, group_id) in &live {
            match self.row_monitors.get_mut(row) {
                Some(entry) if entry.group_id == *group_id => {
                    if entry.width != width || entry.height != height {
                        // The compositor was resized: the old snapshot is a
                        // different size and its native texture must be
                        // re-registered from the new view.
                        if let Some(renderer) = &mut self.egui_renderer
                            && let Some(texture) = entry.texture
                        {
                            renderer.free_texture(&texture);
                        }
                        entry.texture = None;
                        entry.width = width;
                        entry.height = height;
                    }
                }
                Some(entry) => {
                    if let Some(renderer) = &mut self.egui_renderer
                        && let Some(texture) = entry.texture
                    {
                        renderer.free_texture(&texture);
                    }
                    *entry = RowMonitorEntry {
                        group_id: group_id.clone(),
                        texture: None,
                        width,
                        height,
                    };
                }
                None => {
                    self.row_monitors.insert(
                        *row,
                        RowMonitorEntry {
                            group_id: group_id.clone(),
                            texture: None,
                            width,
                            height,
                        },
                    );
                }
            }
        }

        // At most one row's monitor refreshes on this frame.
        let Some(index) = modv_ui::panels::row_monitor_refresh_row(self.frames, live.len()) else {
            return;
        };
        let Some((row, group_id)) = live.get(index) else {
            return;
        };
        if !compositor.refresh_row_monitor(group_id) {
            return;
        }
        let Some(view) = compositor.row_monitor_view(group_id) else {
            return;
        };
        let Some(engine) = &self.engine else {
            return;
        };
        let Some(renderer) = &mut self.egui_renderer else {
            return;
        };
        if let Some(entry) = self.row_monitors.get_mut(row) {
            entry.texture = match entry.texture {
                Some(id) => {
                    renderer.update_egui_texture_from_wgpu_texture(
                        &engine.device,
                        &view,
                        wgpu::FilterMode::Linear,
                        id,
                    );
                    Some(id)
                }
                None => Some(renderer.register_native_texture(
                    &engine.device,
                    &view,
                    wgpu::FilterMode::Linear,
                )),
            };
        }
    }

    /// Drop every row monitor, freeing the egui textures.
    fn free_all_row_monitors(&mut self) {
        self.row_monitors.retain(|_, entry| {
            if let Some(renderer) = &mut self.egui_renderer
                && let Some(texture) = entry.texture
            {
                renderer.free_texture(&texture);
            }
            false
        });
        self.row_monitors.clear();
    }

    fn upload_preview(&mut self, key: String, mut pixels: Vec<u8>, width: u32, height: u32) {
        if pixels.len() != (width as usize) * (height as usize) * 4 {
            let count = self.preview_error_counts.entry(key.clone()).or_insert(0);
            *count += 1;
            if *count == 1 || count.is_multiple_of(10) {
                eprintln!(
                    "ui: WARN preview {key} returned {} bytes (attempt {count})",
                    pixels.len()
                );
            }
            return;
        }
        // The engine's preview readbacks are premultiplied RGBA; egui CPU
        // textures take straight alpha (`ColorImage::from_rgba_unmultiplied`
        // premultiplies on upload). Undo the multiplication instead of the
        // old flatten-to-opaque, which kept the scaled RGB with alpha forced
        // to 255 and turned transparent halos into dark fringes over light
        // panel backgrounds. GPU-side previews (the main output and the row
        // monitors) skip this entirely: they are registered as native wgpu
        // textures and egui-wgpu blends premultiplied content directly.
        modv_ui::un_premultiply_rgba(&mut pixels);
        let image =
            egui::ColorImage::from_rgba_unmultiplied([width as usize, height as usize], &pixels);
        if let Some(entry) = self.preview_textures.get_mut(&key) {
            entry.handle.set(image, egui::TextureOptions::LINEAR);
        } else {
            let handle =
                self.egui_ctx
                    .load_texture(key.clone(), image, egui::TextureOptions::LINEAR);
            self.preview_textures.insert(
                key.clone(),
                PreviewEntry {
                    handle,
                    width,
                    height,
                },
            );
            self.preview_order.push_back(key);
        }
        while self.preview_order.len() > 32 {
            if let Some(old) = self.preview_order.pop_front() {
                self.preview_textures.remove(&old);
            }
        }
    }

    /// Rebuild the module registry after a user ISF or MilkDrop change.
    ///
    /// The scan parses the whole corpus, so it runs on
    /// [`crate::registry_worker::RegistryRescan`]; the finished registry is
    /// swapped in by [`Self::apply_finished_registry_rescan`].
    fn rescan_modules(&mut self) {
        self.registry_rescan
            .request(crate::registry_worker::RegistrySpec {
                isf_dir: self.isf_dir.clone(),
                extra_isf_dirs: self.user_isf_dirs.clone(),
                milkdrop_dirs: self.milkdrop_dirs.clone(),
                user_module_dirs: self.user_module_dirs.clone(),
            });
        eprintln!("ui: INFO module registry rescan started in the background");
    }

    /// Adopt a background registry rebuild when it finishes.
    fn apply_finished_registry_rescan(&mut self) {
        let Some(registry) = self.registry_rescan.try_result() else {
            return;
        };
        self.store.set_registry(Arc::clone(&registry));
        if let Some(compositor) = &mut self.compositor {
            compositor.set_registry(Arc::clone(&registry));
        }
        // Count the definitions directly: building the full registered JSON
        // here would put the corpus-sized document back on the frame thread.
        let count = registry.shader_modules().len()
            + registry.two_d_definitions().len()
            + registry.point10_definitions().len()
            + registry.isf_definitions().len()
            + registry.milkdrop_definitions().len();
        eprintln!("ui: INFO user ISF rescan registered {count} module definitions");
    }

    /// Warm the incoming Scene's heavy modules from the Store's mid-dwell
    /// queue, after `scenes/tick` picked it and before the first incoming draw.
    fn prewarm_pending_scene(&mut self) {
        let Some(compositor) = self.compositor.as_mut() else {
            return;
        };
        compositor.set_scene_prewarm_epoch(self.store.scene_prewarm_epoch());
        let requests = self.store.take_pending_scene_prewarms();
        for request in &requests {
            compositor.prewarm_scene_request(request);
        }
    }

    /// Capture the outgoing frame for a starting whole-scene transition.
    fn capture_pending_transition(&mut self) {
        if self.store.take_pending_transition_capture().is_none() {
            return;
        }
        let captured = self
            .compositor
            .as_mut()
            .is_some_and(Compositor::capture_transition_source);
        if !captured && self.store.fall_back_scene_transition_to_fade() {
            eprintln!("ui: WARN no outgoing frame to capture; Scene transition falls back to Fade");
        }
    }

    /// Resolve the whole-scene shader transition for this frame.
    fn prepare_scene_transition(&mut self) -> Option<SceneTransitionInfo> {
        let transition = self.store.performance_runtime().transition.clone()?;
        let effect = transition.shader_effect()?;
        let captured = self
            .compositor
            .as_ref()
            .is_some_and(Compositor::has_transition_capture);
        if !captured {
            if self.store.fall_back_scene_transition_to_fade() {
                eprintln!(
                    "ui: WARN lost the captured outgoing frame; Scene transition falls back to Fade"
                );
            }
            if let Some(compositor) = &mut self.compositor {
                compositor.clear_transition_capture();
            }
            return None;
        }
        let prepared = self
            .compositor
            .as_mut()
            .is_some_and(|compositor| compositor.prepare_scene_transition(&effect));
        if !prepared {
            if self.store.fall_back_scene_transition_to_fade() {
                eprintln!(
                    "ui: WARN the shader transition pipeline failed to build; Scene transition falls back to Fade"
                );
            }
            if let Some(compositor) = &mut self.compositor {
                compositor.clear_transition_capture();
            }
            return None;
        }
        Some(SceneTransitionInfo {
            effect,
            progress: transition.progress(),
            from_groups: transition
                .from
                .iter()
                .map(|(group_id, _)| group_id.clone())
                .collect(),
        })
    }

    fn build_snapshot(&self) -> EngineSnapshot {
        let state = self.store.state();
        let registry = self.store.registry_arc();
        let (width, height) = self
            .compositor
            .as_ref()
            .map(Compositor::main_texture_size)
            .unwrap_or((self.cli.width, self.cli.height));

        let tween_by_id: HashMap<String, TweenView> = state
            .tweens
            .as_array()
            .map(|tweens| {
                let bpm = self.store.bpm();
                tweens
                    .iter()
                    .filter_map(|tween| tween_view_from_json(tween, bpm))
                    .map(|view| (view.id.clone(), view))
                    .collect()
            })
            .unwrap_or_default();
        let modules: Vec<ModuleView> = state
            .modules
            .values()
            .map(|module| {
                let group_id = state
                    .groups
                    .iter()
                    .find(|group| group.modules.iter().any(|id| id == &module.id))
                    .map(|group| group.id.clone())
                    .unwrap_or_default();
                module_view(module, group_id, &registry, &tween_by_id, state)
            })
            .collect();

        let registered = registered_modules(&registry, self.store.module_tag_overrides());
        let scenes_state = self.store.scenes_state();
        // A hand-built (un-stamped) Group has no Layer; clamp its positional
        // fallback to the Layers the Scenes actually define so the UI never
        // invents a Layer that no Scene has.
        let scene_layers = scenes_state
            .scenes
            .iter()
            .map(modv_engine::scene_rows::scene_layer_count)
            .max()
            .unwrap_or(1)
            .max(1);
        // Emit groups in the flattened visual order (effective Layer,
        // then Vec order) — the same order the compositor renders and
        // Previous inheritance resolves — so the pane's top-to-bottom
        // list is the inheritance chain by construction.
        let groups = state
            .group_index_render_order()
            .iter()
            .map(|&index| {
                let group = &state.groups[index];
                // Unstamped groups display at their engine effective
                // layer, clamped to the Scene grid like stamped ones.
                let mut view = group_view(group, group.scene_row.unwrap_or(index));
                if group.scene_row.is_none()
                    && let Some(layer) = state.effective_layer(index)
                {
                    view.layer = layer;
                }
                view.layer = view.layer.min(scene_layers.saturating_sub(1));
                view
            })
            .collect();
        let row_names = self.store.row_names();
        let disabled_cells = modv_engine::scene_rows::normalize_disabled_cells_for_scenes(
            scenes_state.performance.get("disabledCells"),
            &scenes_state.scenes,
        );
        let mut performance = performance_view(
            &scenes_state.performance,
            self.store.performance_runtime().enabled,
            &row_names,
        );
        performance.available_transitions = {
            let mut names = vec![FADE_TRANSITION.to_string(), NONE_TRANSITION.to_string()];
            names.extend(NATIVE_TRANSITION_NAMES.iter().map(|name| name.to_string()));
            names.extend(
                registry
                    .isf_definitions()
                    .iter()
                    .filter(|definition| definition.document.filter_type() == "transition")
                    .map(|definition| definition.name.clone()),
            );
            names
        };
        let timing_fallback = (performance.min_value, performance.max_value);
        let scenes = scenes_state
            .scenes
            .iter()
            .enumerate()
            .map(|(index, scene)| {
                scene_view(scene, index, &row_names, &disabled_cells, timing_fallback)
            })
            .collect::<Vec<_>>();
        let applied_scene_id = performance.current_scene_id.clone();
        // The per-row live Scene ids come from the same live Group stamps that
        // feed `scenes/SET_ACTIVE_ROWS`; transition ghosts and bare Groups are
        // excluded by the accessor. The UI needs the Scene ids (not the JSON
        // delta) to mark each row's live cell while performance mode advances
        // rows independently.
        let active_scene_rows = self
            .store
            .live_scene_rows_by_row()
            .into_iter()
            .map(|(row, (scene_id, _group_id))| (row, scene_id))
            .collect();

        let (bpm_min, bpm_max) = self.store.bpm_range();
        let audio = AudioView {
            bpm_min,
            bpm_max,
            ..audio_view(
                self.store.bpm(),
                self.store.kick(),
                self.store.audio(),
                self.audio_capture_rate.get(),
            )
        };
        // Both the Inspector's texture picker and the live viewer's source
        // picker draw from this catalogue, and the viewer is always on
        // screen, so it is built every frame (the lists are small; the
        // media poll below is shared either way). The internal Gallery
        // Group is a preview render target, not a viewable canvas.
        let mut texture_sources: Vec<TextureSourceView> = state
            .groups
            .iter()
            .filter(|group| group.name != modv_engine::engine_state::GALLERY_GROUP_NAME)
            .map(|group| TextureSourceView {
                id: format!("group:{}", group.id),
                label: group.name.clone(),
                kind: "group".to_string(),
            })
            .collect();
        // One GStreamer poll for the whole snapshot: `statuses()` queries every
        // open clip, and this used to run twice per frame (textures + media
        // panel).
        let media_statuses = self.media_hub.statuses();
        texture_sources.extend(media_statuses.iter().map(|source| {
            let kind = match source.kind {
                "camera" => "camera",
                "file" => "video",
                other => other,
            };
            TextureSourceView {
                id: source.source_id.clone(),
                label: format!("{} ({})", source.source_id, source.state),
                kind: kind.to_string(),
            }
        }));
        // NDI receivers are textures the compositor uploads as `ndi:<id>`
        // (the legacy `outputs/ADD_AUXILLARY` group); list them so the
        // Inspector's texture picker can bind one.
        texture_sources.extend(
            self.ndi_view
                .receivers
                .iter()
                .map(|receiver| TextureSourceView {
                    id: format!("ndi:{}", receiver.id),
                    label: format!("{} (NDI)", receiver.source_name),
                    kind: "ndi".to_string(),
                }),
        );
        texture_sources.extend(state.modules.values().map(|module| {
            let kind = match module
                .meta
                .get("type")
                .and_then(Value::as_str)
                .unwrap_or_default()
            {
                "isf" => "isf",
                "2d" => "two-d",
                "3d" | "point10" => "point10",
                _ => "isf",
            };
            TextureSourceView {
                id: format!("{kind}:{}", module.id),
                label: module.module_name.clone(),
                kind: kind.to_string(),
            }
        }));
        let input_links = state
            .input_links
            .values()
            .map(|link| {
                (
                    link.id.clone(),
                    InputLinkView {
                        input_id: link.id.clone(),
                        kind: link.kind.as_str().to_string(),
                        location: link.location.clone(),
                        args: link.args.clone().map(serde_json::Value::Array),
                        source: link.source.clone(),
                        min: link.min,
                        max: link.max,
                        matcher: link.matcher.clone(),
                    },
                )
            })
            .collect::<HashMap<_, _>>();
        let media = MediaSnapshot {
            available: self.media_hub.is_available(),
            error: self.media_hub.init_error().map(str::to_string),
            screen: self.screen_view(),
            video_problems: self
                .video_sources
                .problems()
                .into_iter()
                .map(|problem| VideoSourceProblemView {
                    path: problem.path,
                    message: problem.message,
                })
                .collect(),
            cameras: self
                .media_cameras
                .iter()
                .cloned()
                .map(|camera| {
                    let mode = camera.max_mode();
                    // The picker shows the resolved selection: the saved mode
                    // when the device still advertises it, else the nearest one.
                    let selected = crate::media_settings::resolve_mode(
                        self.media_settings.mode_for(&camera.id),
                        &camera.caps,
                    );
                    let mut modes = camera
                        .caps
                        .iter()
                        .map(|mode| CameraModeView {
                            width: mode.width,
                            height: mode.height,
                            fps: mode.fps,
                        })
                        .collect::<Vec<_>>();
                    modes.sort_by_key(|mode| (mode.width, mode.height, mode.fps));
                    modes.dedup();

                    CameraView {
                        id: camera.id,
                        name: camera.name,
                        max_width: mode.map_or(0, |mode| mode.width),
                        max_height: mode.map_or(0, |mode| mode.height),
                        max_fps: mode.map_or(0, |mode| mode.fps),
                        modes,
                        selected: CameraModeView {
                            width: selected.width,
                            height: selected.height,
                            fps: selected.fps,
                        },
                    }
                })
                .collect(),
            sources: media_statuses
                .iter()
                .map(|source| MediaSourceView {
                    source_id: source.source_id.clone(),
                    kind: source.kind.to_string(),
                    index: source.index,
                    state: source.state.to_string(),
                    width: source.width,
                    height: source.height,
                    frames: source.frames,
                    dropped: source.dropped,
                    last_error: source.last_error.clone(),
                    // Only files have a user-facing transport (a camera has no
                    // timeline and Restart/Speed would be rejected).
                    transport: (source.kind == "file")
                        .then_some(source.transport)
                        .flatten()
                        .map(|transport| VideoTransportView {
                            paused: transport.paused,
                            playing: transport.playing,
                            position_ms: transport.position_ms,
                            duration_ms: transport.duration_ms,
                            looping: transport.looping,
                            eos: transport.eos,
                            seekable: transport.seekable,
                            playback_rate: transport.playback_rate,
                        }),
                })
                .collect(),
        };
        let mut gallery_previews = HashMap::new();
        let mut scene_previews = HashMap::new();
        for (key, entry) in &self.preview_textures {
            let texture = PreviewTexture {
                id: entry.handle.id(),
                width: entry.width,
                height: entry.height,
            };
            if key.starts_with("module:") {
                gallery_previews.insert(key.clone(), texture);
            } else {
                scene_previews.insert(key.clone(), texture);
            }
        }
        let row_monitors = self
            .row_monitors
            .iter()
            .map(|(row, entry)| {
                (
                    *row,
                    RowMonitorView {
                        group_id: entry.group_id.clone(),
                        texture: entry.texture.map(|id| PreviewTexture {
                            id,
                            width: entry.width,
                            height: entry.height,
                        }),
                    },
                )
            })
            .collect();
        let midi = MidiSnapshot {
            available: self.midi_client.available(),
            error: self.midi_client.error().map(str::to_string),
            learning: self.midi_client.learning(),
            last_learn: self.midi_client.last_learn(),
            devices: {
                let state_devices = state.midi.get("devices").and_then(Value::as_object);
                self.midi_client
                    .devices()
                    .iter()
                    .map(|device| {
                        let record = state_devices
                            .and_then(|devices| devices.get(&device.key))
                            .and_then(Value::as_object);
                        MidiDeviceView {
                            key: device.key.clone(),
                            name: device.name.clone(),
                            connected: device.connected,
                            listen_for_input: record
                                .and_then(|record| record.get("listenForInput"))
                                .and_then(Value::as_bool)
                                .unwrap_or(true),
                            listen_for_clock: record
                                .and_then(|record| record.get("listenForClock"))
                                .and_then(Value::as_bool)
                                .unwrap_or(false),
                            cc_latch: record
                                .and_then(|record| record.get("ccLatch"))
                                .and_then(Value::as_bool)
                                .unwrap_or(false),
                            note_on_latch: record
                                .and_then(|record| record.get("noteOnLatch"))
                                .and_then(Value::as_bool)
                                .unwrap_or(false),
                        }
                    })
                    .collect()
            },
        };
        let health = EngineHealth {
            adapter: format!("{} ({})", self.adapter.name, self.adapter.device_type),
            backend: self.adapter.backend.clone(),
            last_error: self.last_error.clone(),
            frames_presented: self.frames,
            output_open: self.output.is_some(),
            output_fullscreen: self
                .output
                .as_ref()
                .is_some_and(|output| output.window.fullscreen().is_some()),
            audio_active: self.store.engine_audio_active(),
        };
        let audio_selection = audio_selection_view(
            self.audio_selection,
            self.audio_device.clone(),
            self.audio_switch_error.clone(),
            self.audio_capture_rate.get(),
        );

        EngineSnapshot {
            groups,
            modules,
            scenes,
            registered,
            performance,
            playlists: PlaylistsView {
                active: self.store.active_playlist_name().to_string(),
                names: self.store.playlist_names(),
            },
            audio,
            resolution: [width, height],
            fps: self.fps,
            frame_ms: self.frame_ms,
            scene_rows: self.store.row_names(),
            applied_scene_id,
            active_scene_rows,
            health,
            gallery_previews,
            scene_previews,
            row_monitors,
            texture_sources,
            input_links,
            tweens: tween_by_id,
            expressions: expression_views(state),
            media,
            library: Arc::clone(&self.library_view),
            midi,
            plugins: self.plugin_view.clone(),
            ndi: self.ndi_view.clone(),
            osc: self.osc_view.clone(),
            audio_devices: self.audio_devices.clone(),
            audio_selection,
            project: ProjectView {
                active_profile: self.active_profile.clone(),
                profiles: self.profiles.clone(),
            },
        }
    }

    /// Remember the main window's current logical placement.
    fn remember_main_window(&mut self) {
        let Some(window) = &self.ui_window else {
            return;
        };
        let scale = window.scale_factor();
        let size = window.inner_size();
        let previous = self.window_state.main_window.unwrap_or_default();
        let position = window
            .outer_position()
            .ok()
            .map(|position| (f64::from(position.x) / scale, f64::from(position.y) / scale));
        let saved = SavedWindow {
            x: position.map(|value| value.0).unwrap_or(previous.x),
            y: position.map(|value| value.1).unwrap_or(previous.y),
            width: f64::from(size.width) / scale,
            height: f64::from(size.height) / scale,
            display_id: None,
            maximized: window.is_maximized(),
            fullscreen: window.fullscreen().is_some(),
        };
        if saved.is_usable() {
            self.window_state.main_window = Some(saved);
            self.window_state_dirty = true;
        }
    }

    /// Remember an output window's current logical placement.
    fn remember_output_window(&mut self) {
        let Some(output) = &self.output else {
            return;
        };
        let scale = output.window.scale_factor();
        let size = output.window.inner_size();
        let previous = self.window_state.output().copied().unwrap_or_default();
        let position = output
            .window
            .outer_position()
            .ok()
            .map(|position| (f64::from(position.x) / scale, f64::from(position.y) / scale));
        let saved = SavedWindow {
            x: position.map(|value| value.0).unwrap_or(previous.x),
            y: position.map(|value| value.1).unwrap_or(previous.y),
            width: f64::from(size.width) / scale,
            height: f64::from(size.height) / scale,
            display_id: None,
            maximized: output.window.is_maximized(),
            fullscreen: output.window.fullscreen().is_some(),
        };
        if saved.is_usable() {
            self.window_state.set_output(saved);
            self.window_state_dirty = true;
        }
    }

    fn save_window_state(&mut self) {
        self.remember_main_window();
        self.remember_output_window();
        match self.window_state.write(&self.window_state_path) {
            Ok(()) => {
                self.window_state_dirty = false;
                self.last_window_state_save = Instant::now();
            }
            Err(error) => {
                if !self.window_state_error_logged {
                    self.window_state_error_logged = true;
                    eprintln!(
                        "ui: WARN could not write {}: {error}",
                        self.window_state_path.display()
                    );
                }
            }
        }
    }

    fn sync_layout(&mut self) {
        let current = LayoutSettings::from_ui(&self.ui_state.layout);
        if current != self.layout_settings {
            self.layout_settings = current;
            self.layout_dirty = true;
        }
    }

    /// Flush the layout if the shell changed it.
    ///
    /// Best-effort like the window state: a read-only userData directory logs
    /// once and never blocks the frame loop or quit.
    fn save_layout(&mut self) {
        // `sync_layout` already ran after the UI pass this frame; repeating it
        // here re-serialised the whole layout document a second time.
        if !self.layout_dirty {
            return;
        }
        match self.layout_settings.write_to(&self.layout_settings_path) {
            Ok(()) => {
                self.layout_dirty = false;
                self.last_layout_save = Instant::now();
            }
            Err(error) => {
                self.layout_dirty = false;
                if !self.layout_error_logged {
                    self.layout_error_logged = true;
                    eprintln!(
                        "ui: WARN could not write {}: {error}",
                        self.layout_settings_path.display()
                    );
                }
            }
        }
    }

    /// Answer every queued `--socket` request for this frame.
    ///
    /// The socket thread forwards requests over an mpsc channel; the winit
    /// loop (the only owner of the store and compositor) answers them here.
    /// At most one frame of latency is added, and a request that takes a GPU
    /// read-back (screenshot) can only delay this frame, never the socket
    /// thread or a subsequent client connection.
    fn drain_control_requests(&mut self, event_loop: &ActiveEventLoop) {
        loop {
            let Some(request) = self.control.as_ref().and_then(ControlServer::try_recv) else {
                break;
            };
            self.handle_control_request(request, event_loop);
            if self.done {
                break;
            }
        }
    }

    fn handle_control_request(&mut self, request: QueuedRequest, event_loop: &ActiveEventLoop) {
        // `Command` is small (one string plus a JSON payload); cloning it lets
        // `request.respond` consume the request in every arm, including quit.
        let command = request.command.clone();
        match command {
            Command::Ping => {
                request.respond(Ok(serde_json::json!({
                    "pong": true,
                    "pid": std::process::id(),
                })));
            }
            Command::Version => {
                request.respond(Ok(serde_json::json!({
                    "binary": "modv",
                    "version": env!("CARGO_PKG_VERSION"),
                    "protocol": crate::control_socket::PROTOCOL_VERSION,
                })));
            }
            Command::State => {
                let state = self.control_state();
                request.respond(Ok(state));
            }
            Command::Dispatch { action, payload } => {
                let result = self
                    .store
                    .dispatch(&action, payload)
                    .map_err(|error| error.to_string());
                request.respond(result);
            }
            Command::Screenshot {
                path,
                width,
                height,
            } => {
                let result = self.control_screenshot(&path, width, height);
                request.respond(result);
            }
            Command::Save => {
                let path = self.state_path.clone();
                let result = match self.store.save_snapshot_blocking(&path, self.frames) {
                    Ok(()) => {
                        self.last_state_save = Instant::now();
                        Ok(serde_json::json!({
                            "path": path.to_string_lossy(),
                            "framesPresented": self.frames,
                        }))
                    }
                    Err(error) => Err(format!("could not save {}: {error}", path.display())),
                };
                request.respond(result);
            }
            Command::Quit => {
                request.respond(Ok(serde_json::json!({ "quitting": true })));
                // The acknowledgement is on the wire before the process
                // starts saving state and tearing down (Drop unlinks the
                // socket after the event loop returns).
                if let Some(control) = &self.control
                    && !control.flush(Duration::from_secs(2))
                {
                    eprintln!("ui: WARN control socket quit acknowledgement was not flushed");
                }
                self.finish_and_exit(event_loop);
            }
        }
    }

    /// The `state` command: [`Store::sync_state`] plus the runtime pieces that
    /// are owned by the shell rather than the store.
    fn control_state(&self) -> Value {
        let mut state = self.store.sync_state();
        let audio = self.store.audio();
        let (compositor_width, compositor_height) = self
            .compositor
            .as_ref()
            .map(Compositor::main_texture_size)
            .unwrap_or((self.cli.width, self.cli.height));
        // The main window's live logical size. After the first run,
        // `window-state.json` overrides `--width`/`--height`, so reporting the
        // CLI values would hide whether the saved placement was honoured.
        let (window_width, window_height) = self
            .ui_window
            .as_ref()
            .map(|window| {
                let size = window.inner_size();
                let scale = window.scale_factor();
                (
                    (f64::from(size.width) / scale).round() as u32,
                    (f64::from(size.height) / scale).round() as u32,
                )
            })
            .filter(|(width, height)| *width > 0 && *height > 0)
            .unwrap_or((self.cli.width, self.cli.height));

        if let Value::Object(map) = &mut state {
            // `sync_state` is built from the preset document, which drops
            // `transitionGhost` Groups so they are never saved. The control
            // protocol reports the *live* state, so include the in-flight
            // ghosts (with their `transitionGhost: true` stamp) for e2e
            // diagnostics and real-binary transition assertions.
            if let Some(Value::Array(groups)) = map.get_mut("groups") {
                groups.extend(
                    self.store
                        .state()
                        .groups
                        .iter()
                        .filter(|group| group.transition_ghost == Some(true))
                        .map(|group| group.for_preset_save()),
                );
            }
            map.insert(
                "audio".to_string(),
                serde_json::json!({
                    "bpm": self.store.bpm(),
                    "kick": self.store.kick(),
                    "engineOwned": self.store.engine_audio_active(),
                    "captureRate": self.audio_capture_rate.get(),
                    "selection": self.audio_selection.as_str(),
                    "device": self.audio_device.as_deref(),
                    "bands": {
                        "bass": audio.bass,
                        "mid": audio.mid,
                        "treble": audio.treble,
                        "beat": audio.beat,
                    },
                    "lanes": audio.lanes,
                    "cells": audio.cells,
                    "sampleRate": audio.sample_rate,
                }),
            );
            map.insert(
                "midiRuntime".to_string(),
                serde_json::json!({
                    "available": self.midi_client.available(),
                    "error": self.midi_client.error(),
                    "learning": self.midi_client.learning().is_some(),
                }),
            );
            map.insert(
                "runtime".to_string(),
                serde_json::json!({
                    "frames": self.frames,
                    "fps": self.fps,
                    "frameMs": self.frame_ms,
                    "resolution": [compositor_width, compositor_height],
                    "window": [window_width, window_height],
                    "outputOpen": self.output.is_some(),
                    "userData": self.user_data.to_string_lossy(),
                    "statePath": self.state_path.to_string_lossy(),
                    "profile": self.active_profile,
                    "socket": self.control.as_ref().map(|control| {
                        control.path().to_string_lossy().into_owned()
                    }),
                }),
            );
            map.insert(
                "_engine".to_string(),
                serde_json::json!({ "framesPresented": self.frames }),
            );
        }
        state
    }

    /// The `screenshot` command: render the current store state and write the
    /// compositor's main texture as a PNG.
    fn control_screenshot(
        &mut self,
        path: &Path,
        width: Option<u32>,
        height: Option<u32>,
    ) -> Result<Value, String> {
        // The UI renders once per frame; a dispatch earlier in this drain
        // batch has not reached the compositor yet. Render explicitly so the
        // screenshot reflects the store the caller just mutated.
        self.render_engine(None);
        let Some(compositor) = self.compositor.as_mut() else {
            return Err("compositor is not ready".to_string());
        };
        let (source_width, source_height) = compositor.main_texture_size();
        if source_width == 0 || source_height == 0 {
            return Err("compositor has no output size".to_string());
        }
        let width = width.unwrap_or(source_width);
        let height = height.unwrap_or(source_height);
        let Some(frame) = compositor
            .read_frame_at(width, height)
            .map_err(|error| error.to_string())?
        else {
            return Err("compositor has not rendered a frame yet".to_string());
        };
        let bytes = crate::control_socket::write_png(path, width, height, &frame)?;
        Ok(serde_json::json!({
            "path": path.to_string_lossy(),
            "width": width,
            "height": height,
            "bytes": bytes,
        }))
    }

    fn record_error(&mut self, message: String) {
        eprintln!("ui: ERROR {message}");
        self.last_error = Some(message);
    }

    fn save_preset(&mut self) {
        let path = self
            .preset_path
            .clone()
            .unwrap_or_else(|| self.user_data.join("vmodv-preset.json"));
        match media_dialogs::save_preset_file(&path, &self.store) {
            Ok(()) => eprintln!("ui: INFO preset saved to {}", path.display()),
            Err(error) => {
                self.record_error(format!("could not save preset {}: {error}", path.display()))
            }
        }
    }

    fn save_snapshot(&mut self) {
        self.save_state_snapshot(true);
    }

    /// Write the engine snapshot to the resolved state path.
    ///
    /// `explicit` saves (manual Save, quit) announce the successful write and
    /// block until the file is on disk; the periodic 30 s crash-resilience
    /// save stays quiet and queues the work so the output frame never
    /// serialises the state. Failures are reported once per shell.
    fn save_state_snapshot(&mut self, explicit: bool) {
        let path = self.state_path.clone();
        let result = if explicit {
            self.store.save_snapshot_blocking(&path, self.frames)
        } else {
            self.store.save_snapshot(&path, self.frames)
        };
        match result {
            Ok(()) => {
                self.last_state_save = Instant::now();
                self.state_save_error_logged = false;
                if explicit {
                    eprintln!("ui: INFO state snapshot saved to {}", path.display());
                }
            }
            Err(error) => {
                if !self.state_save_error_logged {
                    self.state_save_error_logged = true;
                    self.record_error(format!(
                        "could not save state snapshot {}: {error}",
                        path.display()
                    ));
                }
            }
        }
    }

    fn finish_and_exit(&mut self, event_loop: &ActiveEventLoop) {
        if self.done {
            event_loop.exit();
            return;
        }
        self.done = true;
        let elapsed = self.start.elapsed().as_secs_f64().max(1e-6);
        let fps = self.frames as f64 / elapsed;
        self.fps = fps as f32;
        eprintln!(
            "vmodv: frames={} fps={fps:.2} resolution={}x{} output={}",
            self.frames,
            self.preview_size.0,
            self.preview_size.1,
            if self.output.is_some() {
                "open"
            } else {
                "closed"
            }
        );
        self.save_snapshot();
        self.save_window_state();
        self.save_layout();
        event_loop.exit();
    }

    fn shutdown(&mut self) {
        if !self.done {
            self.save_snapshot();
        }
        self.save_window_state();
        self.save_layout();
        self.store.flush_link_deltas();
        self.store.shutdown_ndi();
        self.video_sources.stop_all(&mut self.media_hub);
        self.media_hub.stop_all();
        // Release the portal session (its PipeWire node dies with the D-Bus
        // connection) and stop waiting for a dialog nobody can answer.
        self.screen_answers.clear();
        if let Some(handle) = self.screen_share.stop() {
            close_screen_stream(handle);
        }
        self.midi_client.stop();
        self.plugin_runtime.shutdown();
        if let Some(mut feed) = self.audio_feed.take() {
            feed.stop();
        }
        self.audio_capture_rate.stopped();
        self.close_output();
    }
}

/// Close a portal session off the UI/render thread.
///
/// `PortalStream::close` waits (bounded by the portal's close timeout) for the
/// node to vanish, which must never hitch a frame; a plain `drop` closes the
/// session in the background without waiting. The short-lived thread only owns
/// the handle.
fn close_screen_stream<H: ScreenStream>(handle: H) {
    let spawned = std::thread::Builder::new()
        .name("modv-portal-close".to_string())
        .spawn(move || Box::new(handle).close());

    if let Err(error) = spawned {
        // The failed spawn dropped the closure, and with it the handle:
        // `PortalStream`'s `Drop` still tears the session down in the
        // background.
        eprintln!("ui: WARN could not close the portal session on a worker thread: {error}");
    }
}

impl From<ScreenShareKind> for ScreenShareKindView {
    fn from(kind: ScreenShareKind) -> Self {
        match kind {
            ScreenShareKind::Monitor => Self::Monitor,
            ScreenShareKind::Window => Self::Window,
        }
    }
}

/// The Audio panel/status-bar read model for one frame.
///
/// `capture_rate` is [`AudioCaptureRate::get`]: the live feed's negotiated
/// rate, or `None` when the engine is silent. It is the same value the Audio
/// panel banner and the BPM readouts render, so the tempo indicator can never
/// disagree with the picker about what rate analysis is running at.
fn audio_view(bpm: f64, kick: bool, audio: &AudioFrame, capture_rate: Option<u32>) -> AudioView {
    AudioView {
        bpm,
        kick,
        bass: audio.bass,
        mid: audio.mid,
        treble: audio.treble,
        sample_rate: capture_rate,
        ..AudioView::default()
    }
}

/// The picker rows for the Audio panel: PipeWire `Audio/Source` rows first
/// (on hosts where the daemon owns the hardware they are the rows that can
/// actually open the card), then the cpal/ALSA devices. On hosts without a
/// PipeWire daemon the source scan yields nothing and the order is cpal's.
#[cfg(target_os = "linux")]
fn audio_device_views() -> Vec<AudioDeviceView> {
    let mut devices =
        crate::audio_settings::pipewire_views(&modv_media::audio::pipewire::sources());
    devices.extend(crate::audio_settings::device_views(
        &modv_media::audio::capture::input_devices(),
    ));
    devices
}

/// The picker rows for the Audio panel: the host's cpal/ALSA devices.
#[cfg(not(target_os = "linux"))]
fn audio_device_views() -> Vec<AudioDeviceView> {
    crate::audio_settings::device_views(&modv_media::audio::capture::input_devices())
}

/// The Audio panel's live selection, including the running feed's rate.
fn audio_selection_view(
    selection: AudioSourceSelection,
    device: Option<String>,
    error: Option<String>,
    capture_rate: Option<u32>,
) -> AudioSelectionView {
    AudioSelectionView {
        source: selection.as_str().to_string(),
        device,
        capture_sample_rate: capture_rate,
        error,
    }
}

/// The UI view of one `state.tweens` descriptor at the live tempo.
///
/// Decoding through [`TweenDescriptor`] keeps the engine's validation: an
/// invalid `keyframeTimes` list is dropped (sampling falls back to anime's even
/// spacing), and every field shares the descriptor's `createTween` defaults.
/// `cycle_seconds` comes from `effective_duration(bpm)`, the exact length the
/// engine pre-renders, so the curve editor's beat/seconds axis matches
/// playback.
fn tween_view_from_json(tween: &Value, bpm: f64) -> Option<TweenView> {
    let id = tween.get("id").and_then(Value::as_str)?.to_string();
    let descriptor: Option<TweenDescriptor> = serde_json::from_value(tween.clone()).ok();
    let field = |key: &str| tween.get(key);

    let data = descriptor
        .as_ref()
        .map(|descriptor| descriptor.data.clone())
        .unwrap_or_default();
    let keyframe_times = descriptor
        .as_ref()
        .and_then(TweenDescriptor::effective_keyframe_times)
        .map(<[f64]>::to_vec);
    let use_bpm = descriptor
        .as_ref()
        .map(|descriptor| descriptor.use_bpm)
        .or_else(|| field("useBpm").and_then(Value::as_bool))
        .unwrap_or(true);
    let cycle_seconds = descriptor
        .as_ref()
        .map(|descriptor| descriptor.effective_duration(bpm) / 1000.0)
        .unwrap_or_default();

    Some(TweenView {
        id,
        data,
        keyframe_times,
        duration: descriptor
            .as_ref()
            .map(|descriptor| descriptor.duration)
            .or_else(|| field("duration").and_then(Value::as_f64))
            .unwrap_or(1000.0),
        direction: descriptor
            .as_ref()
            .map(|descriptor| descriptor.direction.clone())
            .or_else(|| {
                field("direction")
                    .and_then(Value::as_str)
                    .map(str::to_string)
            })
            .unwrap_or_else(|| "alternate".to_string()),
        easing: descriptor
            .as_ref()
            .map(|descriptor| descriptor.easing.clone())
            .or_else(|| field("easing").and_then(Value::as_str).map(str::to_string))
            .unwrap_or_else(|| "linear".to_string()),
        looping: descriptor
            .as_ref()
            .map(|descriptor| descriptor.looping)
            .or_else(|| field("loop").and_then(Value::as_bool))
            .unwrap_or(true),
        loop_mode: descriptor
            .as_ref()
            .and_then(|descriptor| descriptor.loop_mode.clone())
            .or_else(|| {
                field("loopMode")
                    .and_then(Value::as_str)
                    .map(str::to_string)
            }),
        use_bpm,
        bpm_division: descriptor
            .as_ref()
            .map(|descriptor| descriptor.bpm_division)
            .or_else(|| field("bpmDivision").and_then(Value::as_f64))
            .unwrap_or(16.0),
        duration_as_total_time: descriptor
            .as_ref()
            .map(|descriptor| descriptor.duration_as_total_time)
            .or_else(|| field("durationAsTotalTime").and_then(Value::as_bool))
            .unwrap_or(false),
        steps: descriptor
            .as_ref()
            .map(|descriptor| descriptor.steps)
            .or_else(|| field("steps").and_then(Value::as_f64))
            .unwrap_or(0.0),
        frames: field("frames")
            .and_then(Value::as_array)
            .map_or(0, |frames| frames.len() as u64),
        cycle_seconds,
    })
}

fn module_view(
    module: &ModuleInstance,
    group_id: String,
    registry: &crate::module_registry::ModuleRegistry,
    tween_by_id: &HashMap<String, TweenView>,
    state: &modv_engine::engine_state::EngineState,
) -> ModuleView {
    let meta = module.meta.as_object();
    let module_type = registry
        .module_type(&module.module_name)
        .map(str::to_string)
        .or_else(|| {
            module
                .meta
                .get("type")
                .and_then(Value::as_str)
                .map(str::to_string)
        })
        .unwrap_or_else(|| "unknown".to_string());
    let meta_string = |key: &str| {
        meta.and_then(|meta| meta.get(key))
            .and_then(Value::as_str)
            .map(str::to_string)
    };
    let props = module
        .props
        .as_object()
        .map(|props| {
            props
                .iter()
                .map(|(name, value)| {
                    let schema = registry.prop_schema(&module.module_name, name);
                    let prop_type = schema
                        .as_ref()
                        .map(|schema| schema.type_.clone())
                        .unwrap_or_else(|| "text".to_string());
                    let input_id = module
                        .dollar_props
                        .as_object()
                        .and_then(|props| props.get(name))
                        .and_then(|entry| entry.get("id"))
                        .and_then(Value::as_str)
                        .map(str::to_string);
                    // The data-type component sub-inputs (`${parent}-${key}`,
                    // `modules.js:91-113`) are exposed only when the engine
                    // actually minted them, so a preset-loaded module without
                    // its inputs shows no dangling rows.
                    let components = input_id
                        .as_deref()
                        .map(|parent| {
                            modv_engine::inputs::data_type_input_keys(&prop_type)
                                .iter()
                                .filter_map(|key| {
                                    let input_id = format!("{parent}-{key}");
                                    state.inputs.get(&input_id).is_some().then(|| {
                                        PropComponentView {
                                            key: (*key).to_string(),
                                            input_id,
                                        }
                                    })
                                })
                                .collect()
                        })
                        .unwrap_or_default();
                    PropView {
                        name: name.clone(),
                        step: if prop_type == "int" {
                            Some(1.0)
                        } else {
                            Some(0.001)
                        },
                        prop_type,
                        value: value.clone(),
                        min: schema.as_ref().and_then(|schema| schema.min),
                        max: schema.as_ref().and_then(|schema| schema.max),
                        default: schema.as_ref().and_then(|schema| schema.default.clone()),
                        input_id: input_id.clone(),
                        components,
                        tween: input_id
                            .as_ref()
                            .and_then(|id| tween_by_id.get(id))
                            .cloned(),
                        enum_members: schema
                            .as_ref()
                            .and_then(|schema| schema.enum_members.as_ref())
                            .map(|members| {
                                members
                                    .iter()
                                    .map(|member| PropEnumMember {
                                        label: member.label.clone(),
                                        value: member.value.clone(),
                                    })
                                    .collect()
                            })
                            .unwrap_or_default(),
                    }
                })
                .collect()
        })
        .unwrap_or_default();
    ModuleView {
        id: module.id.clone(),
        module_name: module.module_name.clone(),
        group_id,
        enabled: meta
            .and_then(|meta| meta.get("enabled"))
            .map(js_truthy)
            .unwrap_or(true),
        alpha: meta
            .and_then(|meta| meta.get("alpha"))
            .and_then(Value::as_f64)
            .unwrap_or(1.0) as f32,
        alpha_input_id: meta_string("alphaInputId"),
        composite_operation: meta_string("compositeOperation")
            .unwrap_or_else(|| "normal".to_string()),
        composite_operation_input_id: meta_string("compositeOperationInputId"),
        module_type,
        props,
    }
}

/// The live Scene-row mapping for the row monitors: `(row, group id)` for
/// every row that a live (non-ghost, non-Gallery) Group renders, rows in
/// ascending order and at most one Group per row (the first in store order
/// wins, matching how the row-name remap stamps `sceneRow`).
///
/// Groups reach this list with `sceneRow` stamped either by a Scene apply or
/// by `scenes/setRowNames`'s remap; a Group with no row stamp is not tied to
/// a performance row and stays unmonitored.
fn live_row_groups(state: &modv_engine::engine_state::EngineState) -> Vec<(usize, String)> {
    let mut rows: Vec<(usize, String)> = state
        .groups
        .iter()
        .filter(|group| group.transition_ghost != Some(true) && group.name != GALLERY_GROUP_NAME)
        .filter_map(|group| group.scene_row.map(|row| (row, group.id.clone())))
        .collect();
    rows.sort_by_key(|(row, _)| *row);
    rows.dedup_by_key(|(row, _)| *row);
    rows
}

fn group_view(group: &Group, layer: usize) -> GroupView {
    GroupView {
        id: group.id.clone(),
        name: group.name.clone(),
        layer: group.scene_row.unwrap_or(layer),
        // Keep the raw tri-state: 0 off, 1 drawn, 2 drawn but not to the
        // output canvas. The UI decides how to render 2.
        enabled: group.enabled,
        hidden: group.hidden,
        alpha: group.alpha as f32,
        alpha_input_id: group.alpha_input_id.clone(),
        composite_operation: group.composite_operation.clone(),
        composite_operation_input_id: group.composite_operation_input_id.clone(),
        inherit: group.inherit,
        inherit_from: match &group.inherit_from {
            modv_engine::engine_state::InheritFrom::Previous(_) => InheritTarget::Previous,
            modv_engine::engine_state::InheritFrom::Group(id) => InheritTarget::Group(id.clone()),
            modv_engine::engine_state::InheritFrom::Composition => InheritTarget::Composition,
        },
        clearing: group.clearing,
        pipeline: group.pipeline,
        module_ids: group.modules.clone(),
    }
}

fn expression_views(state: &modv_engine::engine_state::EngineState) -> Vec<ExpressionView> {
    state
        .expressions
        .values()
        .map(|assignment| ExpressionView {
            id: assignment.id.clone(),
            input_id: assignment.input_id.clone(),
            expression: assignment.expression.clone(),
            evaluate_every_frame: assignment.evaluate_every_frame,
        })
        .collect()
}

fn registered_modules(
    registry: &crate::module_registry::ModuleRegistry,
    overrides: &crate::module_tags::ModuleTagOverrides,
) -> Vec<ModuleMetaView> {
    let Value::Object(map) = registry.registered_modules_ref() else {
        return Vec::new();
    };
    map.iter()
        .filter_map(|(name, entry)| {
            let meta = entry.get("meta").and_then(Value::as_object)?;
            // The twelve Plane9 preset ports share the Point10 renderer
            // internally, but the Gallery exposes them as their own kind
            // (`plane9`). The renderer helper owns the roster so the
            // desktop and wasm snapshot builders cannot diverge.
            let kind = modv_renderers::point10::gallery_kind(
                name,
                registry
                    .kind(name)
                    .map(|kind| kind.as_str())
                    .unwrap_or_default(),
            );
            let mut view = ModuleMetaView::from_registry_meta(name, meta, &kind);
            if let Some(tags) = overrides.get(name) {
                view.tags = tags.clone();
            }
            Some(view)
        })
        .collect()
}

fn scene_view(
    scene: &Value,
    index: usize,
    _row_names: &[String],
    disabled_cells: &std::collections::BTreeMap<String, Vec<usize>>,
    timing_fallback: (f64, f64),
) -> SceneView {
    let id = scene
        .get("id")
        .and_then(Value::as_str)
        .map(str::to_string)
        .unwrap_or_else(|| format!("scene-{index}"));
    let name = scene
        .get("name")
        .and_then(Value::as_str)
        .map(str::to_string)
        .unwrap_or_else(|| format!("Scene {}", index + 1));
    let enabled = scene.get("enabled").map(js_truthy).unwrap_or(true);
    let timing = if scene
        .get("timingOverride")
        .and_then(Value::as_bool)
        .unwrap_or(false)
    {
        let min = scene
            .get("minSeconds")
            .and_then(Value::as_f64)
            .unwrap_or(timing_fallback.0);
        let max = scene
            .get("maxSeconds")
            .and_then(Value::as_f64)
            .unwrap_or(timing_fallback.1);
        Some((min, max))
    } else {
        None
    };

    let module_names = scene.get("modules").and_then(Value::as_object);
    let layers = scene
        .get("layers")
        .and_then(Value::as_array)
        .map(|layers| {
            layers
                .iter()
                .enumerate()
                .map(|(row, layer)| {
                    let groups = layer
                        .get("groups")
                        .and_then(Value::as_array)
                        .map(|groups| {
                            groups
                                .iter()
                                .map(|group| {
                                    let names = group
                                        .get("modules")
                                        .and_then(Value::as_array)
                                        .map(|ids| {
                                            ids.iter()
                                                .filter_map(|id| {
                                                    let id = id.as_str()?;
                                                    module_names?
                                                        .get(id)?
                                                        .get("$moduleName")?
                                                        .as_str()
                                                        .map(str::to_string)
                                                })
                                                .collect()
                                        })
                                        .unwrap_or_default();
                                    SceneCellGroupView {
                                        name: group
                                            .get("name")
                                            .and_then(Value::as_str)
                                            .unwrap_or_default()
                                            .to_string(),
                                        module_names: names,
                                    }
                                })
                                .collect()
                        })
                        .unwrap_or_default();
                    SceneLayerView {
                        row,
                        groups,
                        disabled: modv_engine::scene_rows::is_scene_cell_disabled(
                            disabled_cells,
                            &id,
                            row,
                        ),
                    }
                })
                .collect()
        })
        .unwrap_or_default();

    SceneView {
        id,
        name,
        enabled,
        standalone: modv_engine::scene_rows::is_scene_standalone(scene),
        timing,
        layers,
    }
}

fn performance_view(config: &Value, enabled: bool, row_names: &[String]) -> PerformanceView {
    let number =
        |key: &str, fallback: f64| config.get(key).and_then(Value::as_f64).unwrap_or(fallback);
    let timing_unit = modv_ui::TimingUnit::parse(
        config
            .get("timingUnit")
            .and_then(Value::as_str)
            .unwrap_or("seconds"),
    );
    let (default_min, default_max) = modv_ui::default_timing_values(timing_unit);
    PerformanceView {
        enabled,
        current_scene_id: config
            .get("currentSceneId")
            .and_then(Value::as_str)
            .map(str::to_string),
        row_names: row_names.to_vec(),
        timing_unit,
        min_value: number("minSeconds", default_min),
        max_value: number("maxSeconds", default_max),
        transition_seconds: number("transitionSeconds", 2.0),
        allowed_transitions: config
            .get("allowedTransitions")
            .and_then(Value::as_array)
            .map(|items| {
                items
                    .iter()
                    .filter_map(|item| item.as_str().map(str::to_string))
                    .collect()
            })
            .unwrap_or_default(),
        // `sceneOrder`: the JS computed falls back to "in-order"; the engine
        // treats every value other than "random" as in order, so the view
        // normalises unknown values to what will actually happen.
        order: modv_ui::model::normalize_performance_order(
            config
                .get("order")
                .and_then(Value::as_str)
                .unwrap_or("in-order"),
        )
        .to_string(),
        available_transitions: Vec::new(),
    }
}

/// Whether a queued hover preview may start now.
///
/// Previews run off-thread on the `PreviewWorker`, one job in flight, so the
/// throttle interval is the only limit: a hover can never queue work faster
/// than it completes. Performance mode does not veto them — the Gallery stays
/// visible and hoverable during a show.
fn preview_ready(now: Instant, last_preview_at: Instant) -> bool {
    now.saturating_duration_since(last_preview_at) >= PREVIEW_INTERVAL
}

/// Acquire a surface texture, reconfiguring a stale surface and skipping an
/// occluded one.
fn acquire_surface(
    surface: &mut SurfaceTarget,
    device: &wgpu::Device,
) -> Option<(wgpu::SurfaceTexture, bool)> {
    match surface.current_texture() {
        wgpu::CurrentSurfaceTexture::Success(frame) => Some((frame, false)),
        wgpu::CurrentSurfaceTexture::Suboptimal(frame) => Some((frame, true)),
        wgpu::CurrentSurfaceTexture::Outdated | wgpu::CurrentSurfaceTexture::Lost => {
            surface.reconfigure(device);
            None
        }
        wgpu::CurrentSurfaceTexture::Occluded
        | wgpu::CurrentSurfaceTexture::Timeout
        | wgpu::CurrentSurfaceTexture::Validation => None,
    }
}

/// Apply a Scene by exact name or id after the store has seeded its defaults.
///
/// Used by `modv --apply-scene <name>` for reproducible performance demos and
/// P0 frame traces; returns `false` (a no-op) when the query is absent or the
/// Scene cannot be applied.
fn apply_startup_scene(store: &mut Store, query: Option<&str>) -> bool {
    let Some(query) = query.map(str::trim).filter(|query| !query.is_empty()) else {
        return false;
    };
    let Some(scene) = store
        .scenes_state()
        .scenes
        .iter()
        .find(|scene| {
            scene.get("id").and_then(Value::as_str) == Some(query)
                || scene.get("name").and_then(Value::as_str) == Some(query)
        })
        .cloned()
    else {
        eprintln!("ui: WARN --apply-scene: no Scene named or id {query:?}");
        return false;
    };
    let Some(scene_id) = scene.get("id").and_then(Value::as_str) else {
        return false;
    };
    match store.dispatch(
        "scenes/applyScene",
        serde_json::json!({ "sceneId": scene_id }),
    ) {
        Ok(_) => {
            eprintln!(
                "ui: INFO applied Scene {:?} ({} groups)",
                scene
                    .get("name")
                    .and_then(Value::as_str)
                    .unwrap_or(scene_id),
                store.state().groups.len()
            );
            true
        }
        Err(error) => {
            eprintln!("ui: WARN --apply-scene failed: {error}");
            false
        }
    }
}

/// Create Electron's default user Group on a fresh VmodV start.
///
/// Mirrors the renderer's boot dispatch (`application/index.js:446-456`):
/// `groups/createGroup` with only `enabled: GROUP_ENABLED`, so the name falls
/// back to `"New Group"` and the six control inputs are minted by the normal
/// path. A live stack with any Group already wins, so a restored snapshot or
/// an applied Scene never gains an extra Group; repeated calls are no-ops.
fn seed_default_group(store: &mut Store) {
    if !store.state().groups.is_empty() {
        return;
    }
    match store.dispatch(
        "groups/createGroup",
        serde_json::json!({ "enabled": GROUP_ENABLED }),
    ) {
        Ok(group) => eprintln!(
            "ui: INFO created the default Group {:?}",
            group
                .get("name")
                .and_then(Value::as_str)
                .unwrap_or_default()
        ),
        Err(error) => eprintln!("ui: WARN could not create the default Group: {error}"),
    }
}

/// Start performance mode when the CLI asked for it (`--start-performance`).
fn start_cli_performance(store: &mut Store, requested: bool) {
    if !requested {
        return;
    }
    match store.dispatch("scenes/startPerformance", serde_json::json!({})) {
        Ok(value) => {
            eprintln!("ui: INFO performance mode started from the command line: {value}")
        }
        Err(error) => eprintln!("ui: WARN could not start performance mode: {error}"),
    }
}

/// The VmodV shell's store plus what the startup flow needs to know about it.
struct VmodvStoreBootstrap {
    store: Store,
    /// A saved `engine-state.json` was restored, so the live stack belongs to
    /// the user and must not gain a default Group.
    restored_snapshot: bool,
}

/// Build the VmodV shell's store: restore the shared engine snapshot, then
/// hydrate/seed the Scene list beside it.
///
/// The VmodV shell has no Electron supervisor, so an absent `--state` must
/// resolve to the supervisor's `<userData>/engine-state.json`
/// ([`crate::cli::vmodv_state_path`]); otherwise the store has no Scene path
/// and `<userData>/scenes.json` — the authoritative list shared with
/// Electron — is never read, leaving only the seeded defaults.
#[cfg(test)] // The shell uses `build_vmodv_store_with_dirs`; tests keep this 4-arg form.
fn build_vmodv_store(
    explicit_state: Option<&Path>,
    user_data: &Path,
    isf_dir: Option<&Path>,
    user_isf_dirs: &[PathBuf],
) -> VmodvStoreBootstrap {
    build_vmodv_store_with_dirs(explicit_state, user_data, isf_dir, user_isf_dirs, &[])
}

/// The shell's store builder plus user MilkDrop folders for the module registry.
fn build_vmodv_store_with_dirs(
    explicit_state: Option<&Path>,
    user_data: &Path,
    isf_dir: Option<&Path>,
    user_isf_dirs: &[PathBuf],
    user_milkdrop_dirs: &[PathBuf],
) -> VmodvStoreBootstrap {
    let state_path = crate::cli::vmodv_state_path(explicit_state, user_data);
    let mut store = Store::with_state_path_and_dirs(
        Some(&state_path),
        isf_dir,
        user_isf_dirs,
        user_milkdrop_dirs,
    );
    let mut restored_snapshot = false;
    match store.restore_from_file(&state_path) {
        Ok(true) => {
            restored_snapshot = true;
            eprintln!(
                "ui: INFO restored engine state from {} ({} groups, {} modules)",
                state_path.display(),
                store.state().groups.len(),
                store.state().modules.len()
            );
        }
        Ok(false) => eprintln!(
            "ui: INFO no state snapshot at {}; starting empty",
            state_path.display()
        ),
        Err(error) => {
            eprintln!(
                "ui: WARN could not load state snapshot {}: {error}",
                state_path.display()
            );
        }
    }

    if let Err(error) = store.dispatch("scenes/hydrateScenes", serde_json::json!({})) {
        eprintln!("ui: WARN could not hydrate Scenes: {error}");
    }
    if let Err(error) = store.dispatch("scenes/ensureDefaultScenes", serde_json::json!({})) {
        eprintln!("ui: WARN could not seed default Scenes: {error}");
    }
    VmodvStoreBootstrap {
        store,
        restored_snapshot,
    }
}

/// Point the store's media root at the shell's `<userData>/media` tree.
///
/// Electron's renderer forwards the media manager path as
/// `media/setMediaDirectoryPath`; the VmodV shell has no renderer, so it must
/// dispatch the action itself, or [`crate::texture_sources::ImageTextures`]
/// falls back to `$MODV_MEDIA_DIR` and Electron's default userData (the wrong
/// tree under `MODV_USER_DATA`).
fn dispatch_media_root(store: &mut Store, media_root: &Path) {
    if let Err(error) = store.dispatch(
        "media/setMediaDirectoryPath",
        serde_json::json!({ "path": media_root.to_string_lossy() }),
    ) {
        eprintln!(
            "ui: WARN could not point image resolution at {}: {error}",
            media_root.display()
        );
    }
}

/// User ISF folders under `<userData>/media`.
///
/// The legacy media manager keeps third-party shaders in
/// `<media>/<profile>/isf`; the active profile plus explicit extra folders
/// form the user corpus. The flat `<media>/isf` folder is kept for installs
/// created by older VmodV builds. `MODV_USER_ISF_DIR` overrides all of it.
fn user_isf_dirs(media_root: &Path, profile: &str, extra: &[PathBuf]) -> Vec<PathBuf> {
    if let Some(dir) = std::env::var_os("MODV_USER_ISF_DIR").map(PathBuf::from) {
        return vec![dir];
    }
    media_profiles::user_isf_dirs(media_root, profile, extra)
}

/// User MilkDrop preset folders under `<userData>/media`.
///
/// Mirrors [`user_isf_dirs`]: resolved in `VmodvApp::new`, passed into the
/// store builder so the registry scans them, rebuilt with the watcher on
/// profile/extra-dir changes, and reloaded when a watcher burst contains a
/// `Milkdrop` change.
fn user_milkdrop_dirs(media_root: &Path, profile: &str, extra: &[PathBuf]) -> Vec<PathBuf> {
    media_profiles::user_milkdrop_dirs(media_root, profile, extra)
}

/// Every MilkDrop preset folder the module registry scans.
///
/// The read-only corpus that ships with VmodV (`resources/milkdrop` in a
/// checkout, `usr/share/vmodv/milkdrop` in the installers) plus the user's own
/// folders. The bundled corpus is data, not a user folder: it is never written
/// to and never merged into `<userData>`. The registry sorts and dedupes the
/// roots, so a user preset that shares a file name with a bundled one keeps its
/// own file and the bundled copy is logged and skipped.
fn milkdrop_scan_dirs(media_root: &Path, profile: &str, extra: &[PathBuf]) -> Vec<PathBuf> {
    let mut dirs = Vec::new();
    if let Some(bundled) = crate::cli::resolve_bundled_milkdrop_dir() {
        dirs.push(bundled);
    }
    dirs.extend(user_milkdrop_dirs(media_root, profile, extra));
    dirs
}

/// User-authored WGSL + JSON module folders under `<userData>/media`.
///
/// Mirrors [`user_isf_dirs`]: resolved in [`VmodvApp::new`], refreshed with the
/// watcher on profile changes, and handed to the store so a `.json`/`.wgsl`
/// pair dropped into `<media>/<profile>/module/` reaches the Gallery on startup
/// and on rescan. `MODV_USER_MODULE_DIR` overrides all of it.
fn user_module_dirs(media_root: &Path, profile: &str) -> Vec<PathBuf> {
    if let Some(dir) = std::env::var_os("MODV_USER_MODULE_DIR").map(PathBuf::from) {
        return vec![dir];
    }
    media_profiles::user_module_dirs(media_root, profile)
}

/// Build the module registry for the shell, adding user-authored WGSL modules.
///
/// This is the single builder used both at startup and by
/// [`VmodvApp::rescan_modules`], so a `.json`/`.wgsl` pair under a user module
/// folder survives a registry rebuild instead of being dropped.
pub(crate) fn build_module_registry_with_user_modules(
    isf_dir: Option<&Path>,
    extra_isf_dirs: &[PathBuf],
    milkdrop_dirs: &[PathBuf],
    user_module_dirs: &[PathBuf],
) -> Arc<crate::module_registry::ModuleRegistry> {
    Arc::new(
        crate::module_registry::ModuleRegistry::build_with_milkdrop(
            isf_dir,
            extra_isf_dirs,
            milkdrop_dirs,
        )
        .with_user_modules(user_module_dirs),
    )
}

/// Resolve a Library-relative folder under one kind root.
///
/// Returns `None` for anything that could escape the profile: absolute paths,
/// `..` segments, NUL bytes, or an unknown library folder.
fn resolve_library_folder(kind_root: &Path, relative: &str) -> Option<PathBuf> {
    let relative = relative.trim().replace('\\', "/");
    if relative.contains('\0') || relative.starts_with('/') || Path::new(&relative).is_absolute() {
        return None;
    }
    let mut path = kind_root.to_path_buf();
    for segment in relative.split('/') {
        if segment.is_empty() || segment == "." {
            continue;
        }
        // Reject traversal, drive letters and other absolute components.
        if segment == ".." || segment.contains(':') || Path::new(segment).is_absolute() {
            return None;
        }
        path.push(segment);
    }
    Some(path)
}

/// Build the attributes for the VmodV shell's single output window.
///
/// The output window is undecorated/borderless while windowed so the visual
/// runs edge to edge without a title bar, and it stays borderless in
/// fullscreen (borderless fullscreen is the only mode the shell uses).
///
/// Kept separate from [`VmodvApp::open_output`] so the window plan is unit-testable
/// without a display; the saved placement is clamped to the monitor by the
/// caller before it reaches here.
fn output_window_attributes(saved: Option<&SavedWindow>) -> WindowAttributes {
    let mut attributes = WindowAttributes::default()
        .with_title("VmodV Output  (F = fullscreen)")
        .with_inner_size(LogicalSize::new(
            f64::from(OUTPUT_WIDTH),
            f64::from(OUTPUT_HEIGHT),
        ))
        .with_position(LogicalPosition::new(120.0, 120.0))
        .with_resizable(true)
        .with_decorations(false);
    if let Some(saved) = saved {
        attributes = attributes
            .with_inner_size(LogicalSize::new(saved.width, saved.height))
            .with_position(LogicalPosition::new(saved.x, saved.y));
        if saved.fullscreen {
            attributes = attributes.with_fullscreen(Some(Fullscreen::Borderless(None)));
        }
    }
    attributes
}

/// Clamp a saved placement onto the primary monitor.
///
/// The legacy `resolveWindowBounds` does this at show time; without it a window
/// saved on a 4K display can sit off-screen on a smaller laptop.
fn clamp_saved_to_monitor(saved: SavedWindow, event_loop: &ActiveEventLoop) -> SavedWindow {
    let Some(monitor) = event_loop.primary_monitor() else {
        return saved;
    };
    let scale = monitor.scale_factor();
    let position = monitor.position();
    let size = monitor.size();
    let area = SavedWindow {
        x: f64::from(position.x) / scale,
        y: f64::from(position.y) / scale,
        width: f64::from(size.width) / scale,
        height: f64::from(size.height) / scale,
        ..Default::default()
    };
    if area.is_usable() {
        crate::window_state::clamp_bounds_to_area(saved, area)
    } else {
        saved
    }
}

/// The audio capture sources to try for a requested selection.
///
/// An explicit engine-owned `--audio-source` wins; the renderer default is
/// translated to the system monitor, then the default input. Startup order
/// (including a persisted Audio-panel choice) is
/// [`crate::audio_settings::initial_plan`].
#[cfg(test)]
fn vmodv_audio_sources(selection: AudioSourceSelection) -> Vec<AudioSourceSelection> {
    crate::audio_settings::default_sources(selection)
}

/// Open the first working feed from the startup plan.
///
/// Returns the feed together with the selection that actually started, so the
/// Audio panel marks the live source even when a persisted device was
/// unplugged and a fallback took over.
fn open_vmodv_audio(
    plan: &[(AudioSourceSelection, Option<String>)],
) -> Option<(AudioFeed, AudioSourceSelection, Option<String>)> {
    for (selection, device) in plan {
        match crate::audio::open_feed(*selection, device.as_deref()) {
            Ok(feed) => {
                let device_note = device
                    .as_deref()
                    .map(|device| format!(" (device {device})"))
                    .unwrap_or_default();
                eprintln!(
                    "ui: INFO audio source {} owns capture{} at {} Hz",
                    selection.as_str(),
                    device_note,
                    feed.sample_rate()
                );
                // The first `pump_audio` frame publishes the feed state; until
                // then the store reports silence (`audio_active == false`).
                return Some((feed, *selection, device.clone()));
            }
            Err(error) => {
                eprintln!(
                    "ui: WARN audio source {} unavailable: {error}",
                    selection.as_str()
                );
            }
        }
    }
    eprintln!("ui: WARN no VmodV audio source started; engine runs silent");
    None
}

fn resolve_isf_dir(cli: &Cli) -> Option<PathBuf> {
    resolve_isf_dir_from(cli.isf_dir.as_deref())
}

fn resolve_isf_dir_from(explicit: Option<&Path>) -> Option<PathBuf> {
    if let Some(path) = explicit {
        return Some(path.to_path_buf());
    }
    if let Some(path) = std::env::var_os("MODV_ISF_DIR").map(PathBuf::from) {
        return Some(path);
    }
    let manifest = Path::new(env!("CARGO_MANIFEST_DIR"));
    let candidates = [
        PathBuf::from("resources/isf"),
        PathBuf::from("../resources/isf"),
        PathBuf::from("../../resources/isf"),
        manifest.join("../../resources/isf"),
    ];
    candidates.into_iter().find(|path| path.is_dir())
}

impl FilePicker for VmodvApp {
    fn open_document(&mut self, path: &Path) -> Result<DocumentKind, String> {
        let kind = media_dialogs::open_document(&mut self.store, path)?;
        // Electron remembers the opened preset as the Save target. A Scene or
        // playlist is not a preset document, so saving over it would lose its
        // metadata; only a plain preset becomes the target.
        if kind == DocumentKind::Preset {
            self.preset_path = Some(path.to_path_buf());
        }
        Ok(kind)
    }

    fn save_preset_as(&mut self, path: &Path) -> Result<(), String> {
        media_dialogs::save_preset_file(path, &self.store)?;
        self.preset_path = Some(path.to_path_buf());
        Ok(())
    }

    fn export_playlist(&mut self, path: &Path) -> Result<(), String> {
        media_dialogs::export_playlist_file(path, &mut self.store)
    }

    fn import_playlist(&mut self, path: &Path) -> Result<(), String> {
        media_dialogs::import_playlist_file(path, &mut self.store)
    }

    fn add_isf_folder(&mut self, path: &Path) -> Result<(), String> {
        let path = path
            .canonicalize()
            .map_err(|error| format!("could not open {}: {error}", path.display()))?;
        if !path.is_dir() {
            return Err(format!("{} is not a folder", path.display()));
        }
        if !self.extra_isf_dirs.iter().any(|dir| dir == &path) {
            self.extra_isf_dirs.push(path);
            self.extra_isf_dirs.sort();
        }
        self.persist_project_settings()?;
        self.rebuild_user_isf_dirs();
        self.rescan_modules();
        Ok(())
    }
}

impl ApplicationHandler for VmodvApp {
    fn resumed(&mut self, event_loop: &ActiveEventLoop) {
        if self.ui_window.is_some() || self.failed {
            return;
        }
        self.init(event_loop);
    }

    fn window_event(
        &mut self,
        event_loop: &ActiveEventLoop,
        window_id: WindowId,
        event: WindowEvent,
    ) {
        let is_ui = self
            .ui_window
            .as_ref()
            .is_some_and(|window| window.id() == window_id);
        let is_output = self
            .output
            .as_ref()
            .is_some_and(|output| output.window.id() == window_id);
        if !is_ui && !is_output {
            return;
        }

        let is_redraw_requested = matches!(event, WindowEvent::RedrawRequested);
        if is_ui
            && let Some(window) = self.ui_window.clone()
            && let Some(state) = &mut self.egui_state
        {
            let response = state.on_window_event(&window, &event);
            if should_request_redraw(is_redraw_requested, response.repaint) {
                window.request_redraw();
            }
        }

        match event {
            WindowEvent::CloseRequested => {
                if is_ui {
                    self.remember_main_window();
                    self.finish_and_exit(event_loop);
                } else {
                    self.remember_output_window();
                    self.close_output();
                }
            }
            WindowEvent::Destroyed => {
                if is_output {
                    self.close_output();
                }
            }
            WindowEvent::Resized(size) => {
                if size.width == 0 || size.height == 0 {
                    return;
                }
                if is_ui {
                    self.remember_main_window();
                } else {
                    self.remember_output_window();
                }
                if is_ui {
                    if let Some(engine) = &self.engine
                        && let Some(surface) = &mut self.ui_surface
                    {
                        surface.resize(&engine.device, size.width, size.height);
                    }
                } else if let Some(engine) = &self.engine {
                    if let Some(output) = &mut self.output {
                        output
                            .surface
                            .resize(&engine.device, size.width, size.height);
                    }
                    if let Some(compositor) = &mut self.compositor {
                        compositor.resize(size.width, size.height);
                    }
                    self.render_engine(None);
                    self.update_preview_texture();
                }
            }
            WindowEvent::RedrawRequested => {
                if is_ui {
                    self.draw_frame(event_loop);
                }
            }
            WindowEvent::Moved(_) => {
                if is_ui {
                    self.remember_main_window();
                } else {
                    self.remember_output_window();
                }
            }
            WindowEvent::ModifiersChanged(modifiers) => {
                self.modifiers.insert(window_id, modifiers.state());
            }
            WindowEvent::KeyboardInput { event, .. } => {
                if event.state != ElementState::Pressed || event.repeat || is_ui {
                    return;
                }
                let modifiers = self.modifiers.get(&window_id).copied().unwrap_or_default();
                let leaving = self
                    .output
                    .as_ref()
                    .is_some_and(|output| output.window.fullscreen().is_some());
                if is_fullscreen_toggle_key(&event.logical_key, modifiers)
                    || (leaving && is_fullscreen_exit_key(&event.logical_key))
                {
                    self.toggle_output_fullscreen();
                }
            }
            WindowEvent::MouseInput { state, button, .. } => {
                if is_ui {
                    return;
                }
                let double = state == ElementState::Pressed
                    && button == MouseButton::Left
                    && self
                        .double_click
                        .entry(window_id)
                        .or_default()
                        .register(Instant::now(), button);
                let fullscreen = self
                    .output
                    .as_ref()
                    .is_some_and(|output| output.window.fullscreen().is_some());
                match output_press_action(button, state, double, fullscreen) {
                    OutputPressAction::ToggleFullscreen => self.toggle_output_fullscreen(),
                    OutputPressAction::Drag => {
                        if let Some(output) = &self.output {
                            let _ = output.window.drag_window();
                        }
                    }
                    OutputPressAction::None => {}
                }
            }
            WindowEvent::Occluded(false) => {
                if let Some(window) = &self.ui_window {
                    window.request_redraw();
                }
            }
            _ => {}
        }
    }

    fn about_to_wait(&mut self, event_loop: &ActiveEventLoop) {
        if self.done || self.failed {
            return;
        }
        self.pacer.set_fps(self.store.target_fps());
        let now = Instant::now();
        if self.pacer.due(now) {
            if let Some(window) = &self.ui_window {
                window.request_redraw();
            }
        } else {
            event_loop.set_control_flow(ControlFlow::WaitUntil(self.pacer.deadline()));
        }
    }
}

/// Whether an egui-winit `EventResponse::repaint` should request another
/// winit redraw.
///
/// `egui_winit::State::on_window_event` marks `RedrawRequested` itself as a
/// repaint event. Forwarding that flag unconditionally makes every redraw
/// request another one, so the event loop never sleeps.
fn should_request_redraw(is_redraw_requested: bool, repaint: bool) -> bool {
    repaint && !is_redraw_requested
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn output_window_is_borderless_when_windowed() {
        let default_attributes = output_window_attributes(None);
        assert!(
            !default_attributes.decorations,
            "the default output window must be borderless (decorations={})",
            default_attributes.decorations
        );
        assert_eq!(
            default_attributes.fullscreen, None,
            "the default output window must not start fullscreen"
        );

        let saved_fullscreen = SavedWindow {
            x: 10.0,
            y: 20.0,
            width: 640.0,
            height: 360.0,
            fullscreen: true,
            ..Default::default()
        };
        let fullscreen_attributes = output_window_attributes(Some(&saved_fullscreen));
        assert!(
            !fullscreen_attributes.decorations,
            "the fullscreen output window must be borderless (decorations={})",
            fullscreen_attributes.decorations
        );
        assert_eq!(
            fullscreen_attributes.fullscreen,
            Some(Fullscreen::Borderless(None)),
            "a saved fullscreen output window must use borderless fullscreen"
        );

        let saved_windowed = SavedWindow {
            x: 10.0,
            y: 20.0,
            width: 640.0,
            height: 360.0,
            fullscreen: false,
            ..Default::default()
        };
        let windowed_attributes = output_window_attributes(Some(&saved_windowed));
        assert!(
            !windowed_attributes.decorations,
            "a saved windowed output window must be borderless (decorations={})",
            windowed_attributes.decorations
        );
        assert_eq!(
            windowed_attributes.fullscreen, None,
            "a saved windowed output window must not start fullscreen"
        );
        assert_eq!(
            windowed_attributes.inner_size,
            Some(winit::dpi::Size::Logical(LogicalSize::new(640.0, 360.0))),
            "a saved windowed output window must preserve its size"
        );
    }

    #[test]
    fn a_redraw_request_must_not_ask_for_another_redraw() {
        // egui-winit reports repaint=true for RedrawRequested itself; doing
        // what it says creates a self-sustaining redraw loop that pegs a core.
        assert!(!should_request_redraw(true, true));
    }

    #[test]
    fn ordinary_events_still_request_a_redraw() {
        assert!(should_request_redraw(false, true));
        assert!(!should_request_redraw(false, false));
    }

    #[test]
    fn previews_wait_for_the_interval() {
        // Hover previews are rendered on the off-thread PreviewWorker with at
        // most one job in flight; the throttle keeps a hover from queuing work
        // faster than it completes. That guarantee applies in both modes:
        // `answer_preview_requests` has no performance-mode gate, so the
        // Gallery stays hoverable during a show.
        let now = Instant::now();
        let ready_last = now - PREVIEW_INTERVAL;

        assert!(preview_ready(now, ready_last));
        assert!(
            !preview_ready(now, now),
            "a second preview must wait for the throttle interval"
        );
    }

    #[test]
    fn preview_constants_fit_the_thumbnail_budget() {
        assert!(MODULE_PREVIEW_SIZE.0 <= 128 && MODULE_PREVIEW_SIZE.1 <= 72);
        assert!(SCENE_PREVIEW_SIZE.0 <= 160 && SCENE_PREVIEW_SIZE.1 <= 90);
    }

    fn plugin_temp_dir(prefix: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "modv-vmodv-{prefix}-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map_or(0, |duration| duration.as_nanos())
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("plugins")).expect("plugin temp dir");
        dir
    }

    fn inline_isf_dir(source: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "modv-vmodv-inline-isf-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map_or(0, |duration| duration.as_nanos())
        ));
        std::fs::create_dir_all(&dir).expect("inline isf dir");
        std::fs::write(dir.join("Quality Test.fs"), source).expect("inline shader written");
        dir
    }

    const INLINE_ISF: &str = r#"/*{
        "CREDIT": "by test",
        "VSN": "1.0.0",
        "ISFVSN": "2",
        "INPUTS": [
            { "NAME": "mode", "TYPE": "long", "DEFAULT": 1,
              "VALUES": [0, 1], "LABELS": ["a", "b"] }
        ]
    }*/
    void main() { gl_FragColor = vec4(1.0); }
    "#;

    #[test]
    fn the_module_view_carries_the_enum_members_for_every_enum_prop() {
        // Regression for the Quality prop (and every other enum prop): the
        // Inspector builds PropViews from the registry schemas, and without
        // the members the Quality dropdown would be empty.
        let dir = inline_isf_dir(INLINE_ISF);
        let mut store = Store::with_state_path_and_isf(None, Some(&dir));
        let module = store
            .dispatch(
                "modules/makeActiveModule",
                serde_json::json!({"moduleName": "Quality Test"}),
            )
            .expect("makeActiveModule dispatches");
        let module_id = module["$id"].as_str().expect("id").to_string();

        let registry = crate::module_registry::ModuleRegistry::build(Some(&dir));
        let engine_module = store.state().modules.get(&module_id).expect("module");
        let view = module_view(
            engine_module,
            String::new(),
            &registry,
            &HashMap::new(),
            store.state(),
        );

        let quality = view
            .props
            .iter()
            .find(|prop| prop.name == "quality")
            .expect("quality prop view");
        assert_eq!(quality.prop_type, "enum");
        assert_eq!(
            quality
                .enum_members
                .iter()
                .map(|m| m.value.as_str().unwrap())
                .collect::<Vec<_>>(),
            vec!["global", "full", "balanced", "performance"]
        );
        let labels: std::collections::HashSet<&str> = quality
            .enum_members
            .iter()
            .map(|member| member.label.as_str())
            .collect();
        assert_eq!(labels.len(), quality.enum_members.len());
        assert!(labels.iter().all(|label| !label.is_empty()));

        let mode = view
            .props
            .iter()
            .find(|prop| prop.name == "mode")
            .expect("mode prop view");
        assert_eq!(mode.prop_type, "enum");
        assert_eq!(
            mode.enum_members
                .iter()
                .map(|m| m.value.as_i64())
                .collect::<Vec<_>>(),
            vec![Some(0), Some(1)],
            "an ISF long enum keeps its numeric values"
        );
        assert_eq!(mode.default, Some(serde_json::json!(1)));
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn plugin_snapshot_extracts_props_status_errors_and_capture() {
        use crate::plugin_runtime::PLUGIN_SETTINGS_FILENAME;
        use modv_ui::{PluginPropKindView, PluginStatus};

        let dir = plugin_temp_dir("plugin-snapshot");
        let plugins = dir.join("plugins");
        std::fs::write(plugins.join("a-broken.js"), "module.exports = {").expect("broken plugin");
        let probe = plugins.join("b-probe.js");
        std::fs::write(
            &probe,
            r#"
module.exports = {
  name: "Probe",
  author: "modV tests",
  version: "2.0.0",
  captureWidth: 4,
  captureHeight: 3,
  props: {
    gain: { type: "float", default: 0.25, min: 0, max: 1, step: 0.01 },
    mode: {
      type: "select",
      default: "a",
      options: [
        { label: "A", value: "a" },
        { label: "B", value: "b" },
      ],
    },
  },
  init({ log }) { log("info", "init"); },
  postProcessFrame() {},
};
"#,
        )
        .expect("probe plugin");

        let mut runtime =
            PluginRuntime::load(dir.join(PLUGIN_SETTINGS_FILENAME), vec![plugins.clone()]);
        runtime.start();

        // Gated: the scripts are listed, nothing is evaluated.
        let view = plugin_snapshot(&runtime);
        assert!(!view.enabled && !view.consented);
        assert!(!view.is_running());
        assert_eq!(view.summary(), "Not running");
        assert_eq!(view.plugins.len(), 2);
        assert!(view.plugins.iter().all(|plugin| !plugin.loaded));
        assert!(view.plugins.iter().all(|plugin| plugin.props.is_empty()));
        assert_eq!(view.loaded_count, 0);

        runtime.set_consented(true).expect("consent");
        runtime.set_enabled(true).expect("enable");
        let view = plugin_snapshot(&runtime);
        assert!(view.enabled && view.consented && view.is_running());
        assert_eq!(view.loaded_count, 1);
        assert_eq!(view.summary(), "1 of 2 plugins loaded");

        let broken = &view.plugins[0];
        assert_eq!(broken.title(), "a-broken");
        assert_eq!(broken.status(), PluginStatus::Error);
        assert!(broken.error.is_some(), "{:?}", broken.error);

        let info = &view.plugins[1];
        assert_eq!(info.name, "Probe");
        assert_eq!(info.author, "modV tests");
        assert_eq!(info.version, "2.0.0");
        assert_eq!(info.credit(), "modV tests · v2.0.0");
        assert_eq!(info.status(), PluginStatus::Loaded);
        assert_eq!(info.capture, Some([4, 3]));
        assert_eq!(info.capture_label().as_deref(), Some("capture 4×3"));
        assert_eq!(view.capture, Some([4, 3]));
        assert_eq!(view.capture_label().as_deref(), Some("capture 4×3"));

        let gain = info
            .props
            .iter()
            .find(|prop| prop.name == "gain")
            .expect("float prop");
        assert_eq!(gain.kind, PluginPropKindView::Float);
        assert_eq!(gain.value, serde_json::json!(0.25));
        assert_eq!(
            (gain.min, gain.max, gain.step),
            (Some(0.0), Some(1.0), Some(0.01))
        );

        let mode = info
            .props
            .iter()
            .find(|prop| prop.name == "mode")
            .expect("select prop");
        assert_eq!(mode.kind, PluginPropKindView::Select);
        assert_eq!(mode.selected_label(), Some("A"));

        assert!(
            view.logs
                .iter()
                .any(|line| line.contains("Probe") && line.contains("init")),
            "{:?}",
            view.logs
        );

        // A prop write is reflected by the next snapshot.
        runtime
            .set_prop(&probe.to_string_lossy(), "gain", serde_json::json!(0.75))
            .expect("set gain");
        let view = plugin_snapshot(&runtime);
        let gain = view.plugins[1]
            .props
            .iter()
            .find(|prop| prop.name == "gain")
            .expect("float prop");
        assert_eq!(gain.value, serde_json::json!(0.75));

        runtime.set_enabled(false).expect("disable");
        let view = plugin_snapshot(&runtime);
        assert!(!view.enabled);
        assert_eq!(view.plugins[1].status(), PluginStatus::Disabled);
        assert_eq!(view.loaded_count, 0);
        assert_eq!(view.capture, None);

        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn an_osc_listener_receives_into_the_panel_state_and_view() {
        use std::net::UdpSocket;

        let mut store = Store::new();
        let listener = start_osc_listener(&mut store, "127.0.0.1", 0).expect("listener");
        let servers = [listener.clone()];
        assert!(
            listener.port > 0,
            "port 0 binds an ephemeral port and the reply carries it"
        );

        // A minimal OSC message: "/modv/bass" + ",f" + the f32 argument.
        let socket = UdpSocket::bind("127.0.0.1:0").expect("client socket");
        let mut packet = Vec::new();
        packet.extend_from_slice(b"/modv/bass\0\0");
        packet.extend_from_slice(b",f\0\0");
        packet.extend_from_slice(&0.5_f32.to_be_bytes());
        socket
            .send_to(&packet, ("127.0.0.1", listener.port))
            .expect("send datagram");

        let deadline = Instant::now() + Duration::from_secs(2);
        loop {
            store.drain_osc();
            let view = osc_snapshot(&store, &servers);
            if let Some(row) = view.addresses.iter().find(|row| row.path == "modv.bass") {
                assert_eq!(row.state_path, "osc.data.modv.bass");
                assert_eq!(row.value_label(), "0.5");
                break;
            }
            assert!(Instant::now() < deadline, "the OSC datagram never arrived");
            std::thread::sleep(Duration::from_millis(10));
        }

        store
            .dispatch("osc/removeServer", serde_json::json!({ "id": listener.id }))
            .expect("remove listener");
    }

    #[test]
    fn scene_views_expose_layers_with_group_names_and_empty_layers() {
        let scene = serde_json::json!({
            "id": "s1",
            "name": "Test Scene",
            "enabled": 1,
            "timingOverride": true,
            "minSeconds": 4,
            "maxSeconds": 12,
            "layers": [
                {"groups": [{"name": "Top", "modules": ["m1", "m2"]}]},
                {"groups": []},
                {"groups": [{"name": "Empty", "modules": []}]}
            ],
            "modules": {
                "m1": {"$moduleName": "Bands"},
                "m2": {"$moduleName": "Bars"}
            }
        });
        let view = scene_view(
            &scene,
            0,
            &[],
            &std::collections::BTreeMap::new(),
            (8.0, 24.0),
        );
        assert_eq!(view.id, "s1");
        assert_eq!(view.name, "Test Scene");
        assert!(view.enabled);
        assert_eq!(
            view.timing,
            Some((4.0, 12.0)),
            "the override exposes its own minimum, not the maximum twice"
        );
        assert_eq!(view.layers.len(), 3);
        assert_eq!(view.layers[0].groups.len(), 1);
        assert_eq!(view.layers[0].groups[0].module_names, vec!["Bands", "Bars"]);
        assert_eq!(view.layers[0].label(), "Top");
        assert!(view.layers[1].is_empty());
        assert!(view.layers[2].is_empty());
        assert_eq!(view.layers[2].label(), "Empty");
    }

    #[test]
    fn scene_view_exposes_multi_group_layer_labels_and_disabled_cells() {
        let scene = serde_json::json!({
            "id": "s1",
            "name": "Mycelium Bloom",
            "enabled": 1,
            "layers": [
                {"groups": [{"name": "Background", "modules": ["m-bg"]}]},
                {"groups": []},
                {"groups": [
                    {"name": "Foreground", "modules": []},
                    {"name": "Glow", "modules": ["m-fx"]}
                ]}
            ],
            "modules": {
                "m-bg": {"$moduleName": "Bands"},
                "m-fx": {"$moduleName": "Ball"}
            }
        });

        let mut disabled = std::collections::BTreeMap::new();
        disabled.insert("s1".to_string(), vec![2]);
        let view = scene_view(&scene, 0, &[], &disabled, (8.0, 24.0));

        assert_eq!(view.layers.len(), 3);
        assert_eq!(view.layers[0].label(), "Background");
        assert!(view.layers[1].is_empty());
        assert_eq!(view.layers[2].label(), "Foreground +1");
        assert_eq!(view.layers[2].groups.len(), 2);
        assert_eq!(view.layers[2].groups[1].module_names, vec!["Ball"]);
        assert_eq!(view.layers[2].module_count(), 1);
        assert!(
            view.layers[2].disabled,
            "the saved per-cell flag is exposed"
        );
    }

    #[test]
    fn performance_view_reads_global_timing_and_row_names() {
        let config = serde_json::json!({
            "enabled": true,
            "currentSceneId": "s1",
            "minSeconds": 4,
            "maxSeconds": 10,
            "transitionSeconds": 1.5,
            "allowedTransitions": ["Fade", "Wipe"]
        });
        let view = performance_view(&config, true, &["Background".to_string()]);
        assert!(view.enabled);
        assert_eq!(view.current_scene_id.as_deref(), Some("s1"));
        assert_eq!(view.row_names, vec!["Background"]);
        assert_eq!(view.timing_unit, modv_ui::TimingUnit::Seconds);
        assert_eq!(view.min_value, 4.0);
        assert_eq!(view.max_value, 10.0);
        assert_eq!(view.transition_seconds, 1.5);
        assert_eq!(view.allowed_transitions, vec!["Fade", "Wipe"]);
    }

    #[test]
    fn performance_view_reads_bar_timing_without_converting_the_edit_values() {
        let config = serde_json::json!({
            "timingUnit": "bars",
            "minSeconds": 4,
            "maxSeconds": 12,
        });
        let view = performance_view(&config, false, &[]);
        assert_eq!(view.timing_unit, modv_ui::TimingUnit::Bars);
        assert_eq!(view.min_value, 4.0);
        assert_eq!(view.max_value, 12.0);

        // Defaults follow the unit instead of carrying the seconds pair over.
        let defaults = performance_view(&serde_json::json!({"timingUnit": "bars"}), false, &[]);
        assert_eq!(
            (defaults.min_value, defaults.max_value),
            (4.0, 12.0),
            "bar defaults are 4/12 bars (8/24 s at 120 BPM)"
        );
    }

    #[test]
    fn performance_view_maps_the_scene_order() {
        // The JS `sceneOrder` computed falls back to "in-order" when the
        // saved config has no order.
        assert_eq!(
            performance_view(&serde_json::json!({}), false, &[]).order,
            "in-order"
        );
        assert_eq!(
            performance_view(&serde_json::json!({ "order": "random" }), false, &[]).order,
            "random"
        );
        // The engine treats anything but "random" as in order, so the view
        // must show the behaviour that will actually happen.
        assert_eq!(
            performance_view(&serde_json::json!({ "order": "shuffle" }), false, &[]).order,
            "in-order"
        );
    }

    #[test]
    fn vmodv_audio_defaults_to_the_system_monitor_then_input() {
        assert_eq!(
            vmodv_audio_sources(AudioSourceSelection::Renderer),
            vec![AudioSourceSelection::System, AudioSourceSelection::Input]
        );
        assert_eq!(
            vmodv_audio_sources(AudioSourceSelection::Input),
            vec![AudioSourceSelection::Input]
        );
        assert_eq!(
            vmodv_audio_sources(AudioSourceSelection::System),
            vec![AudioSourceSelection::System]
        );
    }

    #[test]
    fn an_empty_audio_plan_starts_no_feed() {
        assert!(
            open_vmodv_audio(&[]).is_none(),
            "no plan entry means no capture attempt"
        );
    }

    #[test]
    fn the_live_capture_rate_follows_the_feed_and_clears_when_it_stops() {
        let mut rate = AudioCaptureRate::default();
        assert_eq!(rate.get(), None, "no feed, no rate");

        // `AudioFeed::new` is the device-free seam: it carries the negotiated
        // rate the capture-backed constructors get from cpal/PipeWire.
        let feed = AudioFeed::new(48_000.0);
        rate.opened(feed.sample_rate());
        assert_eq!(rate.get(), Some(48_000));

        rate.opened(44_100.0);
        assert_eq!(
            rate.get(),
            Some(44_100),
            "a device that genuinely negotiates 44.1 kHz is reported as such"
        );

        rate.stopped();
        assert_eq!(rate.get(), None, "a stopped feed has no negotiated rate");

        rate.opened(f32::NAN);
        assert_eq!(rate.get(), None, "a broken rate is unknown, not 0 Hz");
        rate.opened(0.0);
        assert_eq!(rate.get(), None);
        rate.opened(48_000.4);
        assert_eq!(rate.get(), Some(48_000), "f32 feed rates round to hertz");
    }

    #[test]
    fn the_snapshot_publishes_the_live_rate_to_the_audio_views_and_clears_it() {
        let feed = AudioFeed::new(48_000.0);
        let mut rate = AudioCaptureRate::default();
        rate.opened(feed.sample_rate());
        let frame = AudioFrame::default();

        let audio = audio_view(128.0, false, &frame, rate.get());
        assert_eq!(
            audio.sample_rate,
            Some(48_000),
            "the BPM indicator reads the feed's negotiated rate"
        );

        let selection = audio_selection_view(AudioSourceSelection::System, None, None, rate.get());
        assert_eq!(
            selection.capture_sample_rate,
            Some(48_000),
            "the active banner reads the same live rate for the monitor"
        );
        assert_eq!(selection.active_detail(&[]), "Loopback · 48 kHz · system");

        // `pump_audio` stops a failed feed and the cache clears with it: every
        // surface must drop the rate rather than keep showing the last one.
        rate.stopped();
        let silent = audio_view(128.0, false, &frame, rate.get());
        assert_eq!(silent.sample_rate, None);
        let silent_selection =
            audio_selection_view(AudioSourceSelection::System, None, None, rate.get());
        assert_eq!(silent_selection.capture_sample_rate, None);
        assert_eq!(silent_selection.active_detail(&[]), "Loopback · system");
    }

    #[test]
    fn preset_round_trip_restores_groups_and_modules() {
        let mut store = Store::new();
        let group = store
            .dispatch(
                "groups/createGroup",
                serde_json::json!({"name": "Round Trip"}),
            )
            .expect("create group");
        let group_id = group["id"].as_str().expect("group id").to_string();
        let module = store
            .dispatch(
                "modules/makeActiveModule",
                serde_json::json!({"moduleName": "Bands"}),
            )
            .expect("create module");
        let module_id = module["$id"].as_str().expect("module id").to_string();
        store
            .dispatch(
                "groups/ADD_MODULE_TO_GROUP",
                serde_json::json!({"groupId": group_id, "moduleId": module_id}),
            )
            .expect("add module");

        let path = std::env::temp_dir().join(format!(
            "modv-vmodv-preset-{}-{}.json",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map_or(0, |duration| duration.as_nanos())
        ));
        media_dialogs::save_preset_file(&path, &store).expect("save preset");
        let mut restored = Store::new();
        media_dialogs::open_document(&mut restored, &path).expect("load preset");
        assert_eq!(restored.state().groups.len(), 1);
        assert_eq!(restored.state().modules.len(), 1);
        assert_eq!(restored.state().groups[0].name, "Round Trip");
        let _ = std::fs::remove_file(path);
    }

    #[test]
    fn apply_startup_scene_resolves_names_and_ids() {
        let mut store = Store::new();
        store
            .dispatch("scenes/ensureDefaultScenes", serde_json::json!({}))
            .expect("seed defaults");
        let scene = store
            .scenes_state()
            .scenes
            .first()
            .cloned()
            .expect("at least one default Scene");
        let name = scene.get("name").and_then(Value::as_str).unwrap();
        apply_startup_scene(&mut store, Some(name));
        assert!(!store.state().groups.is_empty(), "Scene applied by name");
        let id = scene.get("id").and_then(Value::as_str).unwrap();
        apply_startup_scene(&mut store, Some(id));
        assert!(!store.state().groups.is_empty(), "Scene applied by id");
    }

    #[test]
    fn seed_default_group_creates_electrons_group_once() {
        // `application/index.js:446-456` dispatches `groups/createGroup` with
        // `enabled: GROUP_ENABLED` on every renderer boot; only the name is
        // defaulted ("New Group"), matching `groups/createsADefaultGroup`.
        let mut store = Store::new();
        seed_default_group(&mut store);
        assert_eq!(store.state().groups.len(), 1);
        assert_eq!(store.state().groups[0].name, "New Group");
        assert_eq!(store.state().groups[0].enabled, GROUP_ENABLED);

        // A second startup over a restored snapshot must not duplicate it.
        seed_default_group(&mut store);
        assert_eq!(store.state().groups.len(), 1, "seeding is idempotent");

        // Any live Group (restored state, Scene, preset) wins.
        let mut store = Store::new();
        store
            .dispatch("groups/createGroup", serde_json::json!({ "name": "User" }))
            .expect("create group");
        seed_default_group(&mut store);
        assert_eq!(store.state().groups.len(), 1);
        assert_eq!(store.state().groups[0].name, "User");
    }

    #[test]
    fn user_isf_dirs_follow_the_active_profile_and_extras() {
        let root = temp_dir("modv-user-isf");
        std::fs::create_dir_all(root.join("media/isf")).expect("flat isf");
        std::fs::create_dir_all(root.join("media/default/isf")).expect("default isf");
        std::fs::create_dir_all(root.join("media/live/isf")).expect("live isf");
        std::fs::create_dir_all(root.join("media/live/video")).expect("other folder");
        let extra = root.join("third-party");
        std::fs::create_dir_all(&extra).expect("extra isf");

        let dirs = user_isf_dirs(&root.join("media"), "live", std::slice::from_ref(&extra));

        assert!(dirs.contains(&root.join("media/isf")), "legacy flat folder");
        assert!(
            dirs.contains(&root.join("media/live/isf")),
            "active profile"
        );
        assert!(dirs.contains(&extra), "explicit extra folder");
        assert!(
            !dirs.contains(&root.join("media/default/isf")),
            "a switch must not keep scanning the previous profile"
        );
        assert!(!dirs.contains(&root.join("media/live/video")));
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn user_module_dirs_follow_the_active_profile() {
        let root = temp_dir("modv-user-modules");
        std::fs::create_dir_all(root.join("media/module")).expect("flat module");
        std::fs::create_dir_all(root.join("media/default/module")).expect("default module");
        std::fs::create_dir_all(root.join("media/live/module")).expect("live module");
        std::fs::create_dir_all(root.join("media/live/video")).expect("other folder");

        let dirs = user_module_dirs(&root.join("media"), "live");

        assert!(
            dirs.contains(&root.join("media/module")),
            "legacy flat folder"
        );
        assert!(
            dirs.contains(&root.join("media/live/module")),
            "active profile"
        );
        assert!(
            !dirs.contains(&root.join("media/default/module")),
            "a profile switch must not keep scanning the previous profile"
        );
        assert!(!dirs.contains(&root.join("media/live/video")));
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn user_module_pair_from_the_media_folder_is_registered_by_the_registry_builder() {
        use crate::module_registry::ModuleKind;

        let root = temp_dir("modv-user-module-wiring");
        let module_dir = root.join("media/live/module");
        std::fs::create_dir_all(&module_dir).expect("module folder");
        std::fs::write(
            module_dir.join("00_gallery_sentinel.json"),
            r#"{
                "name": "Gallery Sentinel",
                "author": "Ada",
                "version": "1.0.0",
                "wgsl": "sentinel.wgsl",
                "props": [{"name":"u_amount","label":"Amount","type":"float","default":0.5}]
            }"#,
        )
        .expect("descriptor");
        std::fs::write(
            module_dir.join("sentinel.wgsl"),
            "@fragment fn fs_main() -> @location(0) vec4<f32> { return vec4<f32>(0.25); } // GALLERY_SENTINEL_SOURCE",
        )
        .expect("wgsl");

        // This is the builder startup/rescan must use: the media-folder paths
        // are resolved by `user_module_dirs` and handed to it unchanged.
        let registry = build_module_registry_with_user_modules(
            None,
            &[],
            &[],
            std::slice::from_ref(&module_dir),
        );

        assert_eq!(
            registry.kind("Gallery Sentinel"),
            Some(ModuleKind::Shader),
            "the user module from the media folder must reach the Gallery"
        );
        assert!(
            registry
                .shader_module("Gallery Sentinel")
                .is_some_and(|module| module.fragment_wgsl.contains("GALLERY_SENTINEL_SOURCE")),
            "the sibling WGSL from the media folder must be registered"
        );
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn user_milkdrop_dirs_follow_the_active_profile_and_extras() {
        let root = temp_dir("modv-user-milkdrop");
        std::fs::create_dir_all(root.join("media/milkdrop")).expect("flat milkdrop");
        std::fs::create_dir_all(root.join("media/default/milkdrop")).expect("default milkdrop");
        std::fs::create_dir_all(root.join("media/live/milkdrop")).expect("live milkdrop");
        let extra = root.join("third-party-presets");
        std::fs::create_dir_all(&extra).expect("extra");

        let dirs = user_milkdrop_dirs(&root.join("media"), "live", std::slice::from_ref(&extra));

        assert!(
            dirs.contains(&root.join("media/milkdrop")),
            "legacy flat folder"
        );
        assert!(
            dirs.contains(&root.join("media/live/milkdrop")),
            "active profile"
        );
        assert!(dirs.contains(&extra), "explicit extra folder");
        assert!(
            !dirs.contains(&root.join("media/default/milkdrop")),
            "a switch must not keep scanning the previous profile"
        );
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn milkdrop_scan_dirs_add_the_bundled_corpus_to_the_user_folders() {
        let root = temp_dir("modv-milkdrop-scan");
        std::fs::create_dir_all(root.join("media/live/milkdrop")).expect("live milkdrop");

        let dirs = milkdrop_scan_dirs(&root.join("media"), "live", &[]);

        assert!(
            dirs.contains(&root.join("media/live/milkdrop")),
            "the user's active-profile folder must still be scanned, got {dirs:?}"
        );
        let bundled = crate::cli::resolve_bundled_milkdrop_dir()
            .expect("the development checkout resolves resources/milkdrop");
        assert!(
            dirs.contains(&bundled),
            "the bundled read-only corpus must always be scanned, got {dirs:?}"
        );
        assert!(
            dirs.len() >= 2,
            "user folders and the bundled corpus are both present, got {dirs:?}"
        );
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn isf_dir_resolution_prefers_explicit_paths() {
        let explicit = Path::new("/tmp/isf-test");
        assert_eq!(
            resolve_isf_dir_from(Some(explicit)),
            Some(PathBuf::from(explicit))
        );
    }

    #[test]
    fn vmodv_media_root_resolves_library_images_under_the_shell_tree() {
        // Regression: the VmodV shell never dispatched
        // `media/setMediaDirectoryPath`, so `ImageTextures` fell back to
        // `$MODV_MEDIA_DIR`/Electron's default `<userData>/media` and a
        // `MODV_USER_DATA` profile's images failed to resolve.
        let root = temp_dir("modv-vmodv-media-root");
        let user_data = root.join("user-data");
        let media_root = user_data.join("media");
        std::fs::create_dir_all(media_root.join("default/image")).expect("image folder");
        let image = media_root.join("default/image/poster.png");
        std::fs::write(&image, b"not decoded, only resolved").expect("image");

        let mut store = Store::new();
        dispatch_media_root(&mut store, &media_root);

        assert_eq!(store.media_root(), Some(media_root.as_path()));
        let mut images = crate::texture_sources::ImageTextures::new();
        images.set_media_root(store.media_root().expect("dispatched root"));
        assert_eq!(
            images.resolve_path("default/image/poster.png"),
            Some(image),
            "library-relative image paths resolve under <userData>/media"
        );
        assert!(
            images.resolve_path("default/image/missing.png").is_none(),
            "the shell root is not widened into a fallback search"
        );

        let _ = std::fs::remove_dir_all(root);
    }

    fn temp_dir(prefix: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "{prefix}-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map_or(0, |duration| duration.as_nanos())
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("temp dir");
        dir
    }

    fn simple_scene(id: &str, name: &str) -> Value {
        serde_json::json!({
            "id": id,
            "name": name,
            "enabled": true,
            "minSeconds": 6,
            "maxSeconds": 12,
            "groups": [],
            "modules": {},
            "inputs": { "inputs": {}, "inputLinks": {} },
            "expressions": { "assignments": {} },
            "tweens": [],
        })
    }

    fn write_scenes(dir: &Path, scenes: Vec<Value>) {
        let document = serde_json::json!({
            "version": 1,
            "defaultsSeeded": true,
            "defaultsVersion": modv_engine::default_scenes::DEFAULTS_VERSION,
            "seededDefaultScenes": [],
            "scenes": scenes,
            "performance": {},
        });
        std::fs::write(
            dir.join("scenes.json"),
            serde_json::to_vec(&document).expect("scenes json"),
        )
        .expect("write scenes.json");
    }

    fn scene_names(store: &Store) -> Vec<&str> {
        store
            .scenes_state()
            .scenes
            .iter()
            .filter_map(|scene| scene.get("name").and_then(Value::as_str))
            .collect()
    }

    #[test]
    fn vmodv_store_reads_scenes_json_beside_the_default_state_path() {
        // Regression: the VmodV shell used to pass `cli.state` straight
        // through, so without `--state` the store had no Scene path and only
        // the 62 seeded defaults appeared — the user's own Scenes were lost.
        let user_data = temp_dir("modv-vmodv-scenes");
        write_scenes(
            &user_data,
            vec![
                simple_scene("scene-webcam", "WEBCAM"),
                simple_scene("scene-earth", "Earth"),
            ],
        );

        let store = build_vmodv_store(None, &user_data, None, &[]).store;

        assert_eq!(
            scene_names(&store),
            ["WEBCAM", "Earth"],
            "the shared Scene list loads instead of defaults-only"
        );
        let _ = std::fs::remove_dir_all(&user_data);
    }

    #[test]
    fn vmodv_store_restores_the_saved_row_names() {
        // The real install's `scenes.json` carries
        // `performance.rowNames: ["WEBCAM","Background","Foreground","Effects",""]`.
        // Building the VmodV store must keep those names through hydration and
        // the default-seeding pass (and write them back unchanged).
        let user_data = temp_dir("modv-vmodv-row-names");
        let names = serde_json::json!(["WEBCAM", "Background", "Foreground", "Effects", ""]);
        let document = serde_json::json!({
            "version": 1,
            "defaultsSeeded": true,
            "defaultsVersion": modv_engine::default_scenes::DEFAULTS_VERSION,
            "seededDefaultScenes": [],
            "scenes": [simple_scene("scene-webcam", "WEBCAM")],
            "performance": { "rowNames": names },
        });
        std::fs::write(
            user_data.join("scenes.json"),
            serde_json::to_vec(&document).expect("scenes json"),
        )
        .expect("write scenes.json");

        let store = build_vmodv_store(None, &user_data, None, &[]).store;

        assert_eq!(
            store.row_names(),
            vec!["WEBCAM", "Background", "Foreground", "Effects", ""],
            "the VmodV grid labels the saved rows"
        );
        let saved: serde_json::Value = serde_json::from_slice(
            &std::fs::read(user_data.join("scenes.json")).expect("scenes.json"),
        )
        .expect("json");
        assert_eq!(
            saved["performance"]["rowNames"], names,
            "the startup seed pass must not drop the row names"
        );

        let _ = std::fs::remove_dir_all(&user_data);
    }

    #[test]
    fn vmodv_store_keeps_an_explicit_state_path() {
        let root = temp_dir("modv-vmodv-explicit");
        let explicit_dir = root.join("explicit");
        let user_data = root.join("user-data");
        std::fs::create_dir_all(&explicit_dir).expect("explicit dir");
        std::fs::create_dir_all(&user_data).expect("user data dir");
        write_scenes(&explicit_dir, vec![simple_scene("scene-a", "Explicit")]);
        write_scenes(&user_data, vec![simple_scene("scene-b", "UserData")]);

        let store = build_vmodv_store(
            Some(&explicit_dir.join("engine-state.json")),
            &user_data,
            None,
            &[],
        )
        .store;

        assert_eq!(
            scene_names(&store),
            ["Explicit"],
            "--state wins over the userData default"
        );
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn alpha_and_blend_input_ids_populate_module_and_group_views() {
        let module: ModuleInstance = serde_json::from_value(serde_json::json!({
            "$id": "module-1",
            "$moduleName": "Bands",
            "meta": {
                "alpha": 0.5,
                "enabled": true,
                "compositeOperation": "screen",
                "alphaInputId": "input-alpha",
                "compositeOperationInputId": "input-blend"
            },
            "props": { "u_bass": 0.3 },
            "$props": { "u_bass": { "id": "input-bass", "type": "float" } }
        }))
        .expect("module JSON");
        let registry = crate::module_registry::ModuleRegistry::builtin();
        let state = modv_engine::engine_state::EngineState::new();
        let view = module_view(
            &module,
            "group-1".to_string(),
            &registry,
            &HashMap::new(),
            &state,
        );
        assert_eq!(view.alpha_input_id.as_deref(), Some("input-alpha"));
        assert_eq!(
            view.composite_operation_input_id.as_deref(),
            Some("input-blend")
        );
        assert_eq!(view.composite_operation, "screen");

        let group: Group = serde_json::from_value(serde_json::json!({
            "id": "group-1",
            "name": "Effects",
            "hidden": false,
            "modules": [],
            "enabled": 1,
            "alpha": 1.0,
            "inherit": true,
            "inheritFrom": -1,
            "pipeline": false,
            "clearing": false,
            "compositeOperation": "normal",
            "alphaInputId": "group-alpha",
            "compositeOperationInputId": "group-blend"
        }))
        .expect("group JSON");
        let view = group_view(&group, 0);
        assert_eq!(view.alpha_input_id.as_deref(), Some("group-alpha"));
        assert_eq!(
            view.composite_operation_input_id.as_deref(),
            Some("group-blend")
        );
    }

    #[test]
    fn group_view_does_not_invent_a_layer_past_the_scene_grid() {
        let group: Group = serde_json::from_value(serde_json::json!({
            "id": "g",
            "name": "New Group",
            "hidden": false,
            "modules": [],
            "enabled": 1,
            "alpha": 1.0,
            "inherit": true,
            "inheritFrom": -1,
            "pipeline": false,
            "clearing": false,
            "compositeOperation": "normal",
        }))
        .expect("group");

        // The snapshot clamps every layer (stamped or effective-fallback)
        // to the Scene grid; exercise the pure view builder the same way.
        let clamp = |view: GroupView| view.layer.min(3_usize.saturating_sub(1));
        assert_eq!(
            clamp(group_view(&group, 3)),
            2,
            "a free Group clamps to the last real Layer"
        );

        let mut stamped = group.clone();
        stamped.scene_row = Some(1);
        assert_eq!(clamp(group_view(&stamped, 3)), 1);

        let mut stale = group;
        stale.scene_row = Some(9);
        assert_eq!(
            clamp(group_view(&stale, 0)),
            2,
            "a stale sceneRow cannot create a phantom Layer"
        );
    }

    #[test]
    fn group_view_keeps_the_tri_state_and_named_inherit_target() {
        // The UI needs the raw `enabled` value: 2 draws to an intermediate
        // target and skips the output canvas, so collapsing it to a bool
        // would silently change what the Group does.
        let partial: Group = serde_json::from_value(serde_json::json!({
            "id": "group-fx",
            "name": "Effects",
            "hidden": false,
            "modules": [],
            "enabled": 2,
            "alpha": 1.0,
            "inherit": true,
            "inheritFrom": "group-bg",
            "pipeline": false,
            "clearing": false,
            "compositeOperation": "normal",
        }))
        .expect("group JSON");
        let view = group_view(&partial, 0);
        assert_eq!(view.enabled, 2);
        assert!(view.is_drawn());
        assert!(!view.draws_to_output());
        assert_eq!(
            view.inherit_from,
            InheritTarget::Group("group-bg".to_string())
        );

        let previous: Group = serde_json::from_value(serde_json::json!({
            "id": "group-bg",
            "name": "Background",
            "hidden": false,
            "modules": [],
            "enabled": 1,
            "alpha": 1.0,
            "inherit": true,
            "inheritFrom": -1,
            "pipeline": false,
            "clearing": false,
            "compositeOperation": "normal",
        }))
        .expect("group JSON");
        let view = group_view(&previous, 0);
        assert_eq!(view.enabled, 1);
        assert!(view.draws_to_output());
        assert_eq!(view.inherit_from, InheritTarget::Previous);
    }

    #[test]
    fn composed_output_sentinel_is_shared_and_maps_to_the_ui_target() {
        // `modv-app` is the only crate that sees both definitions: keep the
        // engine's wire sentinel and the UI's copy in lockstep, and check the
        // engine -> UI view mapping that the real shell relies on.
        assert_eq!(
            modv_engine::engine_state::INHERIT_COMPOSITION,
            modv_ui::model::INHERIT_COMPOSITION
        );

        let composed: Group = serde_json::from_value(serde_json::json!({
            "id": "group-fx",
            "name": "Effects",
            "hidden": false,
            "modules": [],
            "enabled": 1,
            "alpha": 1.0,
            "inherit": true,
            "inheritFrom": "vmodv:composition",
            "pipeline": false,
            "clearing": false,
            "compositeOperation": "normal",
        }))
        .expect("group JSON");
        assert_eq!(
            group_view(&composed, 0).inherit_from,
            InheritTarget::Composition
        );
    }

    #[test]
    fn live_row_groups_skip_ghosts_and_the_gallery_and_dedup_rows() {
        // The row monitors must follow exactly the Groups the composition
        // treats as live rows: a fading transition ghost and the Gallery
        // group are never a row's "current" layer, a Group without a row
        // stamp is not tied to a performance row, and when two live Groups
        // claim one row the first in store order wins.
        let group = |id: &str, name: &str, body: serde_json::Value| -> Group {
            let mut value = serde_json::json!({
                "id": id,
                "name": name,
                "hidden": false,
                "modules": [],
                "enabled": 1,
                "alpha": 1.0,
                "inherit": true,
                "inheritFrom": -1,
                "pipeline": false,
                "clearing": true,
                "compositeOperation": "normal",
            });
            if let (Some(object), Some(extra)) = (value.as_object_mut(), body.as_object()) {
                for (key, entry) in extra {
                    object.insert(key.clone(), entry.clone());
                }
            }
            serde_json::from_value(value).expect("group JSON")
        };
        let mut state = modv_engine::engine_state::EngineState::new();
        state.groups.push(group(
            "gallery",
            GALLERY_GROUP_NAME,
            serde_json::json!({ "sceneRow": 0 }),
        ));
        state.groups.push(group(
            "ghost",
            "Foreground",
            serde_json::json!({ "sceneRow": 1, "transitionGhost": true }),
        ));
        state
            .groups
            .push(group("unstamped", "Foreground", serde_json::json!({})));
        state.groups.push(group(
            "row-2-a",
            "Foreground",
            serde_json::json!({ "sceneRow": 2 }),
        ));
        state.groups.push(group(
            "row-2-b",
            "Foreground",
            serde_json::json!({ "sceneRow": 2 }),
        ));
        state.groups.push(group(
            "row-0",
            "Background",
            serde_json::json!({ "sceneRow": 0 }),
        ));

        assert_eq!(
            live_row_groups(&state),
            vec![(0, "row-0".to_string()), (2, "row-2-a".to_string())],
            "rows ascend; ghosts, the Gallery group and unstamped groups are \
             skipped; the first store-order group per row wins"
        );
    }

    #[test]
    fn a_freshly_created_group_view_carries_its_control_input_ids() {
        // `groups/createGroup` mints the six control inputs
        // (`groups.js:174-197`), so a fresh Group's view immediately exposes
        // the Alpha/Blend link rows in the Inspector.
        let mut store = Store::new();
        let group = store
            .dispatch(
                "groups/createGroup",
                serde_json::json!({ "name": "Effects" }),
            )
            .expect("createGroup dispatches");
        let group_id = group["id"].as_str().expect("id").to_string();

        let state_group = store.state().find_group(&group_id).expect("group");
        let view = group_view(state_group, 0);
        let alpha = view.alpha_input_id.expect("alpha input id stamped");
        let blend = view
            .composite_operation_input_id
            .expect("compositeOperation input id stamped");
        assert_ne!(alpha, blend);
        assert!(store.state().inputs.contains_key(&alpha));
        assert!(store.state().inputs.contains_key(&blend));
    }

    #[test]
    fn component_inputs_populate_the_prop_views() {
        // makeActiveModule mints the data-type component sub-inputs
        // (`modules.js:91-113`); the Inspector lists each component as a
        // linkable row under its parent prop, like the JS ColorControl's
        // focused inputs.
        let mut store = Store::new();
        let module = store
            .dispatch(
                "modules/makeActiveModule",
                serde_json::json!({"moduleName": "Text"}),
            )
            .expect("makeActiveModule dispatches");
        let module_id = module["$id"].as_str().expect("id").to_string();

        let registry = crate::module_registry::ModuleRegistry::builtin();
        let engine_module = store.state().modules.get(&module_id).expect("module");
        let view = module_view(
            engine_module,
            String::new(),
            &registry,
            &HashMap::new(),
            store.state(),
        );

        let fill = view
            .props
            .iter()
            .find(|prop| prop.name == "fillColor")
            .expect("fillColor prop view");
        let parent = fill.input_id.clone().expect("parent input id");
        assert_eq!(
            fill.components,
            vec![
                PropComponentView {
                    key: "r".to_string(),
                    input_id: format!("{parent}-r"),
                },
                PropComponentView {
                    key: "g".to_string(),
                    input_id: format!("{parent}-g"),
                },
                PropComponentView {
                    key: "b".to_string(),
                    input_id: format!("{parent}-b"),
                },
                PropComponentView {
                    key: "a".to_string(),
                    input_id: format!("{parent}-a"),
                },
            ]
        );

        // A scalar prop owns no component rows.
        let size = view
            .props
            .iter()
            .find(|prop| prop.name == "size")
            .expect("size prop view");
        assert!(size.components.is_empty());

        // Every exposed component id resolves to a registered input, so the
        // link editor writes through the existing link path.
        for component in &fill.components {
            assert!(
                store.state().inputs.contains_key(&component.input_id),
                "{} is registered",
                component.input_id
            );
        }
    }

    #[test]
    fn expression_views_mirror_the_engine_assignments_in_store_order() {
        let mut store = Store::new();
        store
            .dispatch(
                "expressions/create",
                serde_json::json!({
                    "inputId": "input-alpha",
                    "expression": "value * 2",
                    "evaluateEveryFrame": true
                }),
            )
            .expect("create expression");
        store
            .dispatch(
                "expressions/create",
                serde_json::json!({
                    "inputId": "input-blend",
                    "expression": "value / 2"
                }),
            )
            .expect("create expression");

        let views = expression_views(store.state());
        assert_eq!(views.len(), 2);
        assert_eq!(views[0].input_id, "input-alpha");
        assert_eq!(views[0].expression, "value * 2");
        assert!(views[0].evaluate_every_frame);
        assert_eq!(views[1].input_id, "input-blend");
        assert_eq!(views[1].expression, "value / 2");
        assert!(!views[1].evaluate_every_frame);
        assert!(!views[0].id.is_empty());
    }

    #[test]
    fn tween_views_carry_keyframes_and_the_engine_cycle_length() {
        let view = tween_view_from_json(
            &serde_json::json!({
                "id": "input-gain",
                "data": [[0], [0.5], [1]],
                "duration": 1000,
                "useBpm": false,
                "direction": "normal",
                "easing": "easeOutQuad",
                "loop": false,
                "steps": 2,
                "frames": [[0], [0], [0], [1], [1], [1]],
            }),
            120.0,
        )
        .expect("view");

        assert_eq!(view.id, "input-gain");
        assert_eq!(view.data, vec![vec![0.0], vec![0.5], vec![1.0]]);
        assert_eq!(view.keyframe_times, None);
        assert!(!view.use_bpm);
        assert!(!view.duration_as_total_time);
        assert_eq!(view.easing, "easeOutQuad");
        assert_eq!(view.direction, "normal");
        assert!(!view.looping);
        assert_eq!(view.steps, 2.0);
        assert_eq!(view.frames, 6);
        // 3+ rows divide the 1000 ms duration into one leg per row.
        assert!((view.cycle_seconds - 1.0 / 3.0).abs() < 1e-12);
    }

    #[test]
    fn tween_view_from_json_preserves_loop_mode_and_legacy_pingpong() {
        let legacy = tween_view_from_json(
            &serde_json::json!({
                "id": "legacy",
                "data": [[0], [1]],
                "loop": true,
                "useBpm": false,
            }),
            120.0,
        )
        .expect("legacy view");
        assert_eq!(
            legacy.loop_mode, None,
            "a legacy looping descriptor has no restart opt-in and must display as ping-pong"
        );
        assert!(legacy.looping, "the legacy loop checkbox stays ticked");

        for mode in ["restart", "pingpong"] {
            let view = tween_view_from_json(
                &serde_json::json!({
                    "id": mode,
                    "data": [[0], [1]],
                    "loop": true,
                    "loopMode": mode,
                    "useBpm": false,
                }),
                120.0,
            )
            .expect("view");
            assert_eq!(view.loop_mode.as_deref(), Some(mode));
        }

        // A malformed descriptor still exposes the raw mode to the compact UI.
        let raw = tween_view_from_json(
            &serde_json::json!({
                "id": "broken",
                "data": [["nope"]],
                "loopMode": "pingpong",
            }),
            120.0,
        )
        .expect("raw view");
        assert_eq!(raw.loop_mode.as_deref(), Some("pingpong"));
    }

    #[test]
    fn tween_view_cycle_length_uses_the_live_bpm() {
        let document = serde_json::json!({
            "id": "input-gain",
            "data": [[0], [1]],
            "bpmDivision": 16,
        });

        // A BPM tween's cycle is (60 * 60 / bpm) * division / rows.
        let at_120 = tween_view_from_json(&document, 120.0).expect("view");
        assert!(at_120.use_bpm);
        assert!((at_120.cycle_seconds - 0.24).abs() < 1e-12);

        let at_60 = tween_view_from_json(&document, 60.0).expect("view");
        assert!((at_60.cycle_seconds - 0.48).abs() < 1e-12);

        // A falsy tempo falls back to 120 like the engine.
        let at_zero = tween_view_from_json(&document, 0.0).expect("view");
        assert!((at_zero.cycle_seconds - 0.24).abs() < 1e-12);
    }

    #[test]
    fn tween_view_keeps_valid_keyframe_times_and_drops_invalid_ones() {
        let valid = tween_view_from_json(
            &serde_json::json!({
                "id": "free",
                "data": [[0], [0.4], [1]],
                "keyframeTimes": [0, 0.35, 1],
                "useBpm": false,
                "duration": 1000,
            }),
            120.0,
        )
        .expect("view");
        assert_eq!(valid.keyframe_times, Some(vec![0.0, 0.35, 1.0]));

        for times in [
            serde_json::json!([0, 1]),
            serde_json::json!([0, 0.5, 0.5]),
            serde_json::json!([0.1, 0.5, 1]),
            serde_json::json!(null),
        ] {
            let view = tween_view_from_json(
                &serde_json::json!({
                    "id": "bad",
                    "data": [[0], [0.5], [1]],
                    "keyframeTimes": times,
                }),
                120.0,
            )
            .expect("view");
            assert_eq!(view.keyframe_times, None, "invalid times are dropped");
        }
    }

    #[test]
    fn tween_view_survives_a_decode_failure_and_needs_an_id() {
        assert!(tween_view_from_json(&serde_json::json!({"data": [[0], [1]]}), 120.0).is_none());

        // `data` that does not decode keeps the descriptor row for the UI's
        // compact controls rather than dropping the tween entirely.
        let view = tween_view_from_json(
            &serde_json::json!({
                "id": "broken",
                "data": [["nope"]],
                "duration": 500,
                "easing": "linear",
            }),
            120.0,
        )
        .expect("view");
        assert_eq!(view.id, "broken");
        assert!(view.data.is_empty());
        assert_eq!(view.duration, 500.0);
        assert_eq!(view.easing, "linear");
        assert_eq!(view.cycle_seconds, 0.0);
    }

    #[test]
    fn screen_share_kinds_map_to_the_media_panel_view() {
        assert_eq!(
            ScreenShareKindView::from(ScreenShareKind::Monitor),
            ScreenShareKindView::Monitor
        );
        assert_eq!(
            ScreenShareKindView::from(ScreenShareKind::Window),
            ScreenShareKindView::Window
        );
        assert_eq!(ScreenShareKindView::Monitor.label(), "monitor");
        assert_eq!(ScreenShareKindView::Window.label(), "window");
        assert_eq!(ScreenShareKindView::Monitor.as_str(), "monitor");
        assert_eq!(
            ScreenShareKind::for_window(true).as_str(),
            ScreenShareKindView::Window.as_str(),
            "the panel and the shell use the same spelling"
        );
    }

    #[test]
    fn library_folders_resolve_only_inside_the_kind_root() {
        let root = Path::new("/tmp/profile/image");
        assert_eq!(
            resolve_library_folder(root, "artist/pack"),
            Some(root.join("artist/pack"))
        );
        assert_eq!(resolve_library_folder(root, ""), Some(root.to_path_buf()));
        assert_eq!(
            resolve_library_folder(root, "./artist"),
            Some(root.join("artist"))
        );
        for escaped in ["../secret", "artist/../../etc", "/etc", "C:/Windows", "a:b"] {
            assert_eq!(
                resolve_library_folder(root, escaped),
                None,
                "{escaped:?} must not escape the library root"
            );
        }
    }

    #[test]
    fn the_default_state_path_round_trips_live_groups() {
        let dir = temp_dir("modv-vmodv-state");
        let path = crate::cli::vmodv_state_path(None, &dir);
        let mut store = Store::with_state_path(Some(&path));
        store
            .dispatch(
                "groups/createGroup",
                serde_json::json!({ "name": "Persisted", "id": "persisted-group" }),
            )
            .expect("create group");
        store
            .save_snapshot_blocking(&path, 0)
            .expect("save snapshot");

        let mut reloaded = Store::with_state_path(Some(&path));
        assert!(reloaded.restore_from_file(&path).expect("restore"));
        assert!(
            reloaded
                .state()
                .groups
                .iter()
                .any(|group| group.name == "Persisted"),
            "the default userData state path must restore the live groups"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn the_start_performance_flag_initialises_the_runtime() {
        let mut store = Store::new();
        start_cli_performance(&mut store, false);
        assert!(!store.performance_enabled());
        start_cli_performance(&mut store, true);
        assert!(store.performance_enabled());
    }

    #[test]
    fn persisted_tag_overrides_replace_registry_tags_in_the_snapshot() {
        let registry = crate::module_registry::ModuleRegistry::builtin();
        let mut overrides = crate::module_tags::ModuleTagOverrides::new();
        overrides.insert(
            "Spore Grove".to_string(),
            vec!["fungus".to_string(), "spore".to_string()],
        );

        let modules = registered_modules(&registry, &overrides);
        let spore = modules
            .iter()
            .find(|module| module.name == "Spore Grove")
            .expect("Spore Grove is registered");
        assert_eq!(spore.tags, vec!["fungus", "spore"]);

        // Modules without an override keep their registry tags.
        let ball = modules
            .iter()
            .find(|module| module.name == "Ball")
            .expect("Ball is registered");
        assert!(ball.tags.iter().any(|tag| tag == "2d"), "{:?}", ball.tags);
        assert!(
            ball.tags.iter().any(|tag| tag == "circle"),
            "{:?}",
            ball.tags
        );
    }
}
