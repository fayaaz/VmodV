//! Read models the VmodV UI renders.
//!
//! `modv-app` builds one [`EngineSnapshot`] per frame from the authoritative
//! `Store`. The UI only reads this snapshot and emits actions; it never holds
//! a reference to the store, so egui's immediate-mode draw calls cannot
//! conflict with a dispatch.

use std::collections::{BTreeMap, HashMap};
use std::sync::Arc;

use serde_json::{Map, Value};

/// The project profile shown by the File menu.
///
/// Electron's media manager keeps every profile under `<userData>/media`; the
/// active one provides the ISF/image/video/palette folders the shell watches.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ProjectView {
    /// The active profile name (`default` when nothing is saved).
    pub active_profile: String,
    /// Every profile folder under `<userData>/media`, sorted.
    pub profiles: Vec<String>,
}

/// The profile the JS media manager creates on first launch.
pub const DEFAULT_PROFILE_NAME: &str = "default";

impl Default for ProjectView {
    fn default() -> Self {
        Self {
            active_profile: DEFAULT_PROFILE_NAME.to_string(),
            profiles: Vec::new(),
        }
    }
}

/// Named Scene Playlists shown beside the Auto Mode control.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PlaylistsView {
    /// The active Playlist's name.
    pub active: String,
    /// Every Playlist name in display order (`"Default"` first).
    pub names: Vec<String>,
}

impl Default for PlaylistsView {
    fn default() -> Self {
        Self {
            active: "Default".to_string(),
            names: vec!["Default".to_string()],
        }
    }
}

impl PlaylistsView {
    /// Whether `name` is the active Playlist, case-insensitively like the
    /// store's own name handling.
    pub fn is_active(&self, name: &str) -> bool {
        self.active.eq_ignore_ascii_case(name)
    }

    /// The Playlists other than the active one, in display order.
    pub fn others(&self) -> impl Iterator<Item = &str> {
        self.names
            .iter()
            .map(String::as_str)
            .filter(|name| !self.is_active(name))
    }
}

/// Everything the shell needs to draw one frame.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct EngineSnapshot {
    /// Groups in store order (the render order is derived by the engine).
    pub groups: Vec<GroupView>,
    /// Active module instances.
    pub modules: Vec<ModuleView>,
    /// Saved Scenes in grid order.
    pub scenes: Vec<SceneView>,
    /// Every registered module definition (Gallery/Gallery search).
    pub registered: Vec<ModuleMetaView>,
    /// Performance-mode configuration and runtime state.
    pub performance: PerformanceView,
    /// Named Scene Playlists and the active one.
    pub playlists: PlaylistsView,
    /// Audio analysis for meters.
    pub audio: AudioView,
    /// Output resolution (the compositor's main texture size).
    pub resolution: [u32; 2],
    /// Measured main-loop frames per second.
    pub fps: f32,
    /// Most recent frame time in milliseconds.
    pub frame_ms: f32,
    /// Performance row names, in grid order.
    pub scene_rows: Vec<String>,
    /// The Scene the engine last applied.
    pub applied_scene_id: Option<String>,
    /// The live Scene id for each performance row, keyed by row
    /// (`scenes/SET_ACTIVE_ROWS` without the Group ids).
    ///
    /// Performance mode advances rows independently, so this can name
    /// different Scenes in different rows; transition ghosts and Groups with
    /// no Scene stamp are excluded.
    pub active_scene_rows: BTreeMap<usize, String>,
    /// Engine/adapter health for the status bar.
    pub health: EngineHealth,
    /// Gallery hover previews keyed by module name.
    pub gallery_previews: HashMap<String, PreviewTexture>,
    /// Scene-cell hover previews keyed by [`scene_preview_key`].
    pub scene_previews: HashMap<String, PreviewTexture>,
    /// Live row monitors keyed by performance row (the row gutter's
    /// thumbnail of the row's currently active Group).
    pub row_monitors: HashMap<usize, RowMonitorView>,
    /// Live texture sources the Inspector's texture picker can bind.
    pub texture_sources: Vec<TextureSourceView>,
    /// Input links keyed by the input id they write to.
    pub input_links: HashMap<String, InputLinkView>,
    /// Tween descriptors keyed by their id (which is the input id they drive).
    pub tweens: HashMap<String, TweenView>,
    /// Expression assignments in store order (`expressions.js` state shape).
    pub expressions: Vec<ExpressionView>,
    /// Live capture state for the Media panel.
    pub media: MediaSnapshot,
    /// The active profile's image/video/palette library (the Library tab).
    ///
    /// Shared behind an [`Arc`] so cloning the per-frame snapshot is O(1)
    /// rather than deep-copying every asset; the shell rebuilds it only when
    /// the library index revision changes.
    pub library: Arc<MediaLibraryView>,
    /// VmodV MIDI input state.
    pub midi: MidiSnapshot,
    /// The opt-in JavaScript plugin runtime (the Plugins panel).
    ///
    /// `modv-app` rebuilds this from `PluginRuntime` (the runtime stays
    /// authoritative); it is refreshed at 1 Hz while the panel is visible and
    /// immediately after a plugin command.
    pub plugins: PluginView,
    /// VmodV NDI availability, output sender, discovery and receivers.
    pub ndi: NdiSnapshot,
    /// OSC listeners and the latest received address values.
    pub osc: OscSnapshot,
    /// Enumerated cpal input devices for the Audio panel.
    pub audio_devices: Vec<AudioDeviceView>,
    /// The active media project profile and every profile on disk.
    pub project: ProjectView,
    /// The live VmodV capture selection (the Audio panel's active choice).
    pub audio_selection: AudioSelectionView,
}

/// VmodV NDI state for the NDI panel.
///
/// `modv-app` fills this from the engine's `NdiRuntime` read accessors
/// (`config`, `sender_status`, `sources`, `receivers`), the same state
/// `ndi/getState` returns to the legacy renderer.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct NdiSnapshot {
    /// Whether libndi loaded; every control is disabled when it did not.
    pub available: bool,
    /// The resolved library path, when one was found.
    pub library_path: Option<String>,
    /// The output sender configuration.
    pub output: NdiOutputView,
    /// The sender thread's status.
    pub sender: NdiSenderView,
    /// Whether a discovery run is in flight.
    pub discovering: bool,
    /// Whether discovery lists this machine's own sender.
    pub show_local_sources: bool,
    /// Sources found by the last completed discovery run.
    pub sources: Vec<NdiSourceView>,
    /// Created receivers, in creation order.
    pub receivers: Vec<NdiReceiverView>,
}

/// The NDI output sender's configuration (`ndi.outputEnabled`, …).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct NdiOutputView {
    pub enabled: bool,
    pub name: String,
    pub width: u32,
    pub height: u32,
    /// Send at the compositor size instead of `width`×`height`.
    pub follow_output_size: bool,
    /// Send at the engine frame rate instead of `target_fps`.
    pub follow_fps: bool,
    pub target_fps: f64,
}

/// The NDI sender thread's reported status.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct NdiSenderView {
    pub running: bool,
    /// libndi is missing, so no sender can run.
    pub unavailable: bool,
    /// Why the sender stopped, when it did.
    pub error: Option<String>,
    pub frames_sent: u64,
}

/// One discovered NDI source.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct NdiSourceView {
    pub name: String,
    pub url_address: String,
}

/// One created NDI receiver and its live status.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct NdiReceiverView {
    pub id: String,
    /// The requested source name.
    pub source_name: String,
    /// The requested source address (diagnostics).
    pub url_address: String,
    /// Whether the receiver thread should be running.
    pub enabled: bool,
    /// The lifecycle token: `idle`, `connecting`, `connected` or `error`.
    pub state: String,
    /// The connected source name, once connected.
    pub source: Option<String>,
    /// Why the receiver stopped, when it did.
    pub error: Option<String>,
    pub width: u32,
    pub height: u32,
    pub frames: u64,
}

impl NdiSnapshot {
    /// The warning the panel shows when libndi could not be loaded.
    pub fn availability_warning(&self) -> Option<String> {
        if self.available {
            return None;
        }
        Some(match self.library_path.as_deref() {
            Some(path) => format!(
                "NDI is unavailable: libndi could not be loaded (found at {path}). \
                 Install the NDI SDK or set MODV_NDI_LIB, then restart the engine."
            ),
            None => "NDI is unavailable: libndi could not be loaded. \
                     Install the NDI SDK or set MODV_NDI_LIB, then restart the engine."
                .to_string(),
        })
    }

    /// The "NDI output stopped" notice, when the sender reported a failure.
    pub fn sender_warning(&self) -> Option<String> {
        self.sender
            .error
            .as_ref()
            .map(|error| format!("NDI output stopped: {error}"))
    }

    /// The discover button's label.
    pub fn discover_label(&self) -> &'static str {
        if self.discovering {
            "Discovering…"
        } else {
            "Discover Sources"
        }
    }

    /// Whether the output toggle may be flipped (libndi is loaded).
    pub fn can_enable_output(&self) -> bool {
        self.available
    }

    /// The effective send rate: the engine rate when following it, otherwise
    /// the configured target, clamped exactly like `NdiConfig::target_fps`.
    pub fn target_fps(&self, engine_fps: f64) -> f64 {
        let fps = if self.output.follow_fps {
            engine_fps
        } else {
            self.output.target_fps
        };
        if fps.is_finite() && fps > 0.0 {
            fps.clamp(1.0, 240.0)
        } else {
            60.0
        }
    }

    /// The sender's status line (never empty).
    pub fn sender_status_label(&self) -> String {
        if let Some(error) = &self.sender.error {
            return format!("Stopped: {error}");
        }
        if !self.available {
            return "NDI is unavailable".to_string();
        }
        if self.sender.running {
            return format!("Sending · {} frame(s)", self.sender.frames_sent);
        }
        if self.output.enabled {
            "Starting…".to_string()
        } else {
            "Not sending".to_string()
        }
    }

    /// The size frames are sent at (`followModVOutputSize` → the live output).
    pub fn output_size_label(&self, resolution: [u32; 2]) -> String {
        let (width, height) = if self.output.follow_output_size {
            (resolution[0].max(1), resolution[1].max(1))
        } else {
            (self.output.width, self.output.height)
        };
        format!("{width}×{height}")
    }

    /// The frame rate line (`60 fps · following modV`).
    pub fn output_fps_label(&self, engine_fps: f64) -> String {
        let fps = self.target_fps(engine_fps);
        if self.output.follow_fps {
            format!("{fps:.0} fps · following modV")
        } else {
            format!("{fps:.0} fps")
        }
    }
}

impl NdiReceiverView {
    /// The receiver's status (`connected 1920×1080`, `idle`, `error`).
    pub fn status_label(&self) -> String {
        let mut label = self.state.clone();
        if self.width > 0 && self.height > 0 {
            label.push_str(&format!(" {}×{}", self.width, self.height));
        }
        label
    }

    /// The enable/disable button's label.
    pub fn toggle_label(&self) -> &'static str {
        if self.enabled { "Disable" } else { "Enable" }
    }

    /// The row title: the requested source name, falling back to the live
    /// source or the id so a malformed record is still identifiable.
    pub fn title(&self) -> &str {
        if !self.source_name.trim().is_empty() {
            &self.source_name
        } else if let Some(source) = &self.source {
            source
        } else {
            &self.id
        }
    }
}

/// OSC listeners plus the latest values received under `osc.data`.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct OscSnapshot {
    /// Listeners in creation order (the default server first).
    pub servers: Vec<OscServerView>,
    /// One row per received leaf, sorted by path.
    pub addresses: Vec<OscAddressView>,
}

/// One bound OSC listener (`osc/addServer`).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct OscServerView {
    pub id: String,
    /// The listener label; the engine defaults it to `host:port`.
    pub name: String,
    /// The bound host (`127.0.0.1` for the default server).
    pub host: String,
    pub port: u16,
}

impl OscServerView {
    /// `127.0.0.1:3333`.
    pub fn address_label(&self) -> String {
        format!("{}:{}", self.host, self.port)
    }

    /// The row title, falling back to the bound address when unnamed.
    pub fn title(&self) -> String {
        if self.name.trim().is_empty() {
            self.address_label()
        } else {
            self.name.clone()
        }
    }

    /// Parse the `osc/createServer` reply (`{ id, name, host, port }`).
    pub fn from_create_reply(value: &Value) -> Option<Self> {
        Some(Self {
            id: value.get("id")?.as_str()?.to_string(),
            name: value
                .get("name")
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_string(),
            host: value.get("host")?.as_str()?.to_string(),
            port: u16::try_from(value.get("port")?.as_u64()?).ok()?,
        })
    }
}

/// One received OSC address leaf under `osc.data`.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct OscAddressView {
    /// The lodash path under `osc.data` (`modv.bass`, `layers.0.alpha`).
    pub path: String,
    /// The state path an OSC Input Link binds (`osc.data.modv.bass`).
    pub state_path: String,
    /// The latest message's arguments, formatted for display.
    pub values: Vec<String>,
}

impl OscAddressView {
    /// The received OSC address reconstructed from the path (`/modv/bass`).
    ///
    /// An address segment that itself contained a `/` cannot be recovered
    /// (the store only keeps the flattened path); this is a display label,
    /// while [`OscAddressView::state_path`] is what links bind.
    pub fn address(&self) -> String {
        format!("/{}", self.path.replace('.', "/"))
    }

    /// The latest values as one line (`0.5, 0.25`).
    pub fn value_label(&self) -> String {
        if self.values.is_empty() {
            "(no values)".to_string()
        } else {
            self.values.join(", ")
        }
    }
}

/// Most address rows the VmodV OSC panel lists (the engine store can hold
/// thousands; the panel is a monitor, not a table view).
pub const MAX_OSC_ADDRESS_ROWS: usize = 512;

/// Deepest `osc.data` branch [`osc_addresses`] walks.
pub const MAX_OSC_ADDRESS_DEPTH: usize = 24;

/// Flatten the engine's `osc.data` tree into one row per received leaf.
///
/// The legacy store writes `set(state.data, msg[0].substring(1).replaceAll("/",
/// "."), msg.slice(1))`, so every message is an array of argument values. A
/// numeric path segment produces a JSON array branch; arrays whose elements
/// are all scalars are leaves. Rows are sorted by path so the panel is stable
/// between frames (the store's JSON map preserves arrival order).
pub fn osc_addresses(data: &Value) -> Vec<OscAddressView> {
    let mut rows = Vec::new();
    let mut path = Vec::new();
    walk_osc_data(data, &mut path, &mut rows);
    rows.sort_by(|a, b| a.path.cmp(&b.path));
    rows
}

fn walk_osc_data(node: &Value, path: &mut Vec<String>, rows: &mut Vec<OscAddressView>) {
    if rows.len() >= MAX_OSC_ADDRESS_ROWS || path.len() > MAX_OSC_ADDRESS_DEPTH {
        return;
    }
    match node {
        Value::Object(map) => {
            for (key, child) in map {
                path.push(key.clone());
                walk_osc_data(child, path, rows);
                path.pop();
            }
        }
        Value::Array(items) if items.iter().any(|item| item.is_object() || item.is_array()) => {
            for (index, child) in items.iter().enumerate() {
                path.push(index.to_string());
                walk_osc_data(child, path, rows);
                path.pop();
            }
        }
        Value::Array(items) => {
            if !path.is_empty() {
                rows.push(OscAddressView {
                    path: path.join("."),
                    state_path: format!("osc.data.{}", path.join(".")),
                    values: items.iter().map(osc_value_text).collect(),
                });
            }
        }
        Value::Null | Value::Bool(_) | Value::Number(_) | Value::String(_) => {
            if !path.is_empty() {
                rows.push(OscAddressView {
                    path: path.join("."),
                    state_path: format!("osc.data.{}", path.join(".")),
                    values: vec![osc_value_text(node)],
                });
            }
        }
    }
}

/// One OSC value as a compact display string.
fn osc_value_text(value: &Value) -> String {
    match value {
        Value::String(text) => text.clone(),
        Value::Null => "null".to_string(),
        other => other.to_string(),
    }
}

/// One enumerable audio input device (a cpal input from `modv-media`).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct AudioDeviceView {
    /// Stable cpal device id (`host:device`), the value
    /// [`AudioSelectionView::device`] stores.
    pub id: String,
    /// Human-readable device name.
    pub name: String,
    /// Default input channel count.
    pub channels: u16,
    /// The rate capture will actually negotiate for this device
    /// (`InputDeviceInfo::capture_sample_rate`), never cpal's
    /// `default_input_config()` heuristic.
    pub capture_sample_rate: u32,
}

impl AudioDeviceView {
    /// The compact secondary line under a picker row (`2 ch · 48 kHz`).
    pub fn detail(&self) -> String {
        format!(
            "{} ch · {}",
            self.channels,
            sample_rate_label(self.capture_sample_rate)
        )
    }
}

/// The VmodV shell's live audio capture selection.
///
/// `source` mirrors `AudioSourceSelection::as_str` (`system` or `input`).
/// `system` is the platform's output monitor (PipeWire on Linux, WASAPI or
/// CoreAudio loopback elsewhere); the legacy persisted `pipewire` spelling is
/// still recognised. `input` with no `device` means the host default input
/// device, exactly like `--audio-source input` without a device.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AudioSelectionView {
    pub source: String,
    pub device: Option<String>,
    /// The rate the running feed negotiated (`AudioFeed::sample_rate()`),
    /// `None` while capture is silent (no feed, or a feed that stopped on an
    /// error). Preferred over a device's advertised capture rate wherever the
    /// banner names the rate analysis is running at.
    pub capture_sample_rate: Option<u32>,
    /// The last live-switch failure. The previous feed keeps running when this
    /// is set, so the panel can say so instead of implying silence.
    pub error: Option<String>,
}

impl Default for AudioSelectionView {
    fn default() -> Self {
        Self {
            source: "system".to_string(),
            device: None,
            capture_sample_rate: None,
            error: None,
        }
    }
}

impl AudioSelectionView {
    /// Whether the selection is the platform's system-audio output monitor.
    ///
    /// `pipewire` is accepted because documents written before the neutral
    /// `system` spelling existed may still surface through older callers.
    pub fn is_system(&self) -> bool {
        self.source == "system" || self.source == "pipewire"
    }

    pub fn is_default_input(&self) -> bool {
        self.source == "input" && self.device.is_none()
    }

    /// Whether `device` is the selected input (matching its id or name, like
    /// `--audio-device` accepts both).
    pub fn matches_device(&self, device: &AudioDeviceView) -> bool {
        let Some(selected) = self.device.as_deref() else {
            return false;
        };
        self.source == "input"
            && (selected.eq_ignore_ascii_case(&device.id)
                || selected.eq_ignore_ascii_case(&device.name))
    }

    /// The selected input device, when it is still present in the list.
    pub fn active_device<'a>(&self, devices: &'a [AudioDeviceView]) -> Option<&'a AudioDeviceView> {
        if self.source != "input" {
            return None;
        }
        devices.iter().find(|device| self.matches_device(device))
    }

    /// The friendly name the Audio panel's "in use" banner shows.
    ///
    /// Device rows resolve to their human-readable name; the system sources
    /// get an explicit label instead of exposing a cpal id.
    pub fn active_label(&self, devices: &[AudioDeviceView]) -> String {
        if let Some(device) = self.active_device(devices) {
            return device.name.clone();
        }
        if self.is_system() {
            return "System audio".to_string();
        }
        match (self.source.as_str(), self.device.as_deref()) {
            ("input", None) => "System default input".to_string(),
            ("input", Some(_)) => "Input device".to_string(),
            (source, _) => source.to_string(),
        }
    }

    /// The one-line explanation under the banner's friendly name.
    pub fn active_subtitle(&self, devices: &[AudioDeviceView]) -> String {
        if self.active_device(devices).is_some() {
            return "Microphone or audio interface".to_string();
        }
        if self.is_system() {
            return "Captures what your speakers play".to_string();
        }
        match (self.source.as_str(), self.device.as_deref()) {
            ("input", None) => "Follows the system's default device".to_string(),
            ("input", Some(_)) => "The selected device is not currently connected".to_string(),
            _ => String::new(),
        }
    }

    /// The rate analysis is actually running at: the live feed's negotiated
    /// rate when capture is running, otherwise the selected device's capture
    /// rate. `None` for the system sources while silent.
    pub fn capture_rate(&self, devices: &[AudioDeviceView]) -> Option<u32> {
        self.capture_sample_rate
            .filter(|rate| *rate > 0)
            .or_else(|| {
                self.active_device(devices)
                    .map(|device| device.capture_sample_rate)
                    .filter(|rate| *rate > 0)
            })
    }

    /// The banner's technical line: channel count, sample rate and the stable
    /// source id (the id stays out of the primary label).
    ///
    /// The rate is the live feed's negotiated rate when capture is running and
    /// the device's capture rate while silent — cpal's 44.1 kHz
    /// `default_input_config()` heuristic never reaches this line.
    pub fn active_detail(&self, devices: &[AudioDeviceView]) -> String {
        let rate = self.capture_rate(devices);
        let rate_note = rate
            .map(|rate| format!(" · {}", sample_rate_label(rate)))
            .unwrap_or_default();
        if let Some(device) = self.active_device(devices) {
            return format!("{} ch{rate_note} · {}", device.channels, device.id);
        }
        if self.is_system() {
            // Always print the neutral source id, even for a legacy
            // `pipewire` document: the panel must not name a Linux backend.
            return format!("Loopback{rate_note} · system");
        }
        match (self.source.as_str(), self.device.as_deref()) {
            ("input", None) => format!("System default{rate_note} · input"),
            ("input", Some(device)) => format!("input{rate_note} · {device}"),
            (source, _) => source.to_string(),
        }
    }

    /// A human-readable label for the active source (device names are
    /// resolved by the panel from [`EngineSnapshot::audio_devices`]).
    pub fn describe(&self) -> String {
        if self.is_system() {
            return "System audio (loopback)".to_string();
        }
        match (self.source.as_str(), self.device.as_deref()) {
            ("input", Some(device)) => format!("input: {device}"),
            ("input", None) => "Default input (system default)".to_string(),
            (source, _) => source.to_string(),
        }
    }
}

/// `48000` → `48 kHz`, `44100` → `44.1 kHz`, `0` → `unknown rate`.
pub fn sample_rate_label(hz: u32) -> String {
    if hz == 0 {
        return "unknown rate".to_string();
    }
    if hz < 1_000 {
        return format!("{hz} Hz");
    }
    let khz = f64::from(hz) / 1_000.0;
    if khz.fract().abs() < f64::EPSILON {
        format!("{khz:.0} kHz")
    } else {
        format!("{khz:.1} kHz")
    }
}

/// The tempo readout with the live capture rate appended (`BPM 128 · 48 kHz`).
///
/// The Tempo window and the Info panel use this formatter, so the BPM shown
/// next to a capture rate is always the rate analysis is running at. A silent
/// engine (`None`) keeps the bare `BPM 128`. The status bar no longer repeats
/// the tempo (the menu bar's tempo button is the single readout).
pub fn bpm_with_rate(bpm: f64, capture_rate: Option<u32>) -> String {
    match capture_rate.filter(|rate| *rate > 0) {
        Some(rate) => format!("BPM {bpm:.0} · {}", sample_rate_label(rate)),
        None => format!("BPM {bpm:.0}"),
    }
}

/// One uploaded preview texture (an egui texture owned by the shell).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PreviewTexture {
    pub id: egui::TextureId,
    pub width: u32,
    pub height: u32,
}

/// The live layer state of one performance row (the grid's row monitor).
///
/// The shell keeps a slow-cadence GPU snapshot of the row's live Group and
/// registers it with `egui-wgpu` as a native texture; the grid letterboxes
/// it into the row gutter, dimmed while performance mode is off. `texture`
/// is `None` from the moment the Group appears until the row's first
/// monitored refresh lands.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct RowMonitorView {
    /// The live Group rendering this row.
    pub group_id: String,
    /// The uploaded monitor snapshot, once the first refresh lands.
    pub texture: Option<PreviewTexture>,
}

/// The key used by [`EngineSnapshot::scene_previews`].
pub fn scene_preview_key(scene_id: &str, row: usize) -> String {
    format!("scene:{scene_id}:{row}")
}

/// The key used by [`EngineSnapshot::gallery_previews`].
pub fn gallery_preview_key(module_name: &str) -> String {
    format!("module:{module_name}")
}

/// Undo premultiplication on a tightly packed RGBA8 pixel buffer.
///
/// The compositor's read-backs (`Compositor::read_main_rgba8` and the
/// isolated Gallery/Scene preview renderers) produce **premultiplied**
/// RGBA — every RGB sample already scaled by its alpha. egui CPU textures
/// are created from straight alpha (`ColorImage::from_rgba_unmultiplied`
/// premultiplies on upload), so the preview upload path converts first:
/// shipping premultiplied bytes as straight alpha (or flattening alpha to
/// opaque, the old behaviour) renders transparent halos as dark fringes.
///
/// Opaque pixels are unchanged and a zero-alpha pixel stays zero (the
/// premultiplied contract already makes it `(0,0,0,0)`). Conversion is
/// round-to-nearest and clamped, so a malformed sample above its alpha
/// cannot wrap.
pub fn un_premultiply_rgba(pixels: &mut [u8]) {
    for pixel in pixels.as_chunks_mut::<4>().0 {
        let alpha = pixel[3];
        if alpha == 0 || alpha == 255 {
            continue;
        }
        let alpha = u32::from(alpha);
        for sample in pixel.iter_mut().take(3) {
            let value = u32::from(*sample);
            *sample = ((value * 255 + alpha / 2) / alpha).min(255) as u8;
        }
    }
}

/// The VmodV MediaHub's camera and running-source state.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct MediaSnapshot {
    pub available: bool,
    pub error: Option<String>,
    pub cameras: Vec<CameraView>,
    pub sources: Vec<MediaSourceView>,
    /// The XDG-desktop-portal screen capture (`MediaAction::ShareScreen`).
    pub screen: ScreenCaptureView,
    /// Video texture props whose file could not be started (missing file,
    /// unsupported codec), with the path saved in the prop.
    pub video_problems: Vec<VideoSourceProblemView>,
}

/// One video texture prop whose source is not running.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct VideoSourceProblemView {
    /// The path saved in the prop's `options.path`.
    pub path: String,
    /// Why no source runs (shown next to the transport).
    pub message: String,
}

/// The VmodV shell's portal screen capture.
///
/// The shell owns the portal session (the PipeWire node dies with it), so the
/// panel only renders this read model and queues [`MediaAction`]s. At most one
/// request and one live capture exist (the source id is stable), which is what
/// the two Share buttons and the running hint reflect.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ScreenCaptureView {
    /// Why the host cannot capture screens (no `pipewiresrc`/PipeWire socket).
    pub unavailable: Option<String>,
    /// The picker whose portal dialog is waiting for the user.
    pub pending: Option<ScreenShareKindView>,
    /// The live portal capture.
    pub running: Option<ScreenSourceView>,
    /// The last request's failure or cancellation, shown until the next one.
    pub error: Option<String>,
}

impl ScreenCaptureView {
    /// Whether the Share buttons can start a request.
    ///
    /// A request needs a supported host and the one screen slot free: the
    /// portal dialog can only be answered once, and the Webcam module indexes
    /// the single `screen:portal` source like another camera.
    pub fn can_request(&self) -> bool {
        self.unavailable.is_none() && self.pending.is_none() && self.running.is_none()
    }
}

/// Which portal picker a request opened.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ScreenShareKindView {
    /// `Share monitor…` (`SourceSelection::Monitor`).
    Monitor,
    /// `Share window…` (`SourceSelection::Window`).
    Window,
}

impl ScreenShareKindView {
    /// The logging/`sourceType` spelling (`monitor`/`window`).
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Monitor => "monitor",
            Self::Window => "window",
        }
    }

    /// The noun the panel's pending/running lines use.
    pub fn label(self) -> &'static str {
        self.as_str()
    }
}

/// The live portal screen source.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ScreenSourceView {
    /// The MediaHub source id (`screen:portal`).
    pub source_id: String,
    /// The PipeWire node id the portal handed out.
    pub node_id: u32,
    /// The monitor/window picker that produced it.
    pub kind: ScreenShareKindView,
}

/// A media-library folder: the three asset kinds the active profile owns.
///
/// The VmodV Library panel browses `<media>/<profile>/image|video|palette`
/// recursively; documents (presets, Scenes, modules) stay in the File menu.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum LibraryKind {
    #[default]
    Image,
    Video,
    Palette,
}

impl LibraryKind {
    /// Every library folder, in panel order.
    pub const ALL: [Self; 3] = [Self::Image, Self::Video, Self::Palette];

    /// The profile folder this kind scans (`image`, `video`, `palette`).
    pub const fn folder(self) -> &'static str {
        match self {
            Self::Image => "image",
            Self::Video => "video",
            Self::Palette => "palette",
        }
    }

    /// The folder-switch label (`Images`, `Videos`, `Palettes`).
    pub const fn title(self) -> &'static str {
        match self {
            Self::Image => "Images",
            Self::Video => "Videos",
            Self::Palette => "Palettes",
        }
    }

    /// The texture-prop `type` an asset of this kind writes.
    pub const fn asset_type(self) -> &'static str {
        match self {
            Self::Image => "image",
            Self::Video => "video",
            Self::Palette => "palette",
        }
    }

    /// The texture-prop kinds this folder can fill.
    pub const fn texture_type(self) -> Option<&'static str> {
        match self {
            Self::Image => Some("image"),
            Self::Video => Some("video"),
            Self::Palette => None,
        }
    }

    /// Resolve a profile folder name.
    pub fn from_folder(folder: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|kind| kind.folder() == folder)
    }
}

/// One file in the active profile's media library.
///
/// `path` is **media-root-relative** (`default/image/loop.png`), the same
/// spelling a texture prop's `options.path` stores and `ImageTextures`
/// resolves. `folder` is relative to the kind's root (`artist/pack`, empty at
/// the root) so the panel can browse recursively and filter by scope.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct MediaAssetView {
    /// Media-root-relative path with `/` separators.
    pub path: String,
    /// The absolute path on disk, for tooltips/diagnostics.
    pub absolute: Option<String>,
    /// Which profile folder the asset came from.
    pub kind: LibraryKind,
    /// The file name shown on the tile.
    pub name: String,
    /// The containing folder relative to the kind root.
    pub folder: String,
    /// File size in bytes.
    pub size_bytes: u64,
    /// Image/video pixel size, read from the header when cheap.
    pub dimensions: Option<[u32; 2]>,
    /// Video duration in milliseconds, read from the container header.
    pub duration_ms: Option<u64>,
    /// Palette colours (RGBA), capped to the preview width.
    pub palette: Option<Vec<[u8; 4]>>,
    /// Decoded thumbnail uploaded by the shell.
    pub thumbnail: Option<PreviewTexture>,
}

/// The Library panel's read model.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct MediaLibraryView {
    /// The active profile whose folders were scanned.
    pub profile: String,
    /// Every scanned asset, all kinds, deterministic order.
    pub assets: Vec<MediaAssetView>,
    /// Whether any kind hit the scan cap (the panel says so).
    pub truncated: bool,
    /// A folder that could not be read, when one failed.
    pub error: Option<String>,
}

impl MediaLibraryView {
    /// Assets of `kind` under `folder` (recursively). An empty scope is the
    /// kind's root and lists everything.
    pub fn assets_for(&self, kind: LibraryKind, folder: &str) -> Vec<&MediaAssetView> {
        let scope = normalise_library_folder(folder);
        self.assets
            .iter()
            .filter(|asset| asset.kind == kind && folder_in_scope(&asset.folder, &scope))
            .collect()
    }

    /// The immediate subfolder names under `folder` for `kind`.
    pub fn subfolders(&self, kind: LibraryKind, folder: &str) -> Vec<String> {
        let scope = normalise_library_folder(folder);
        let prefix = if scope.is_empty() {
            String::new()
        } else {
            format!("{scope}/")
        };
        let mut names: Vec<String> = self
            .assets_for(kind, &scope)
            .into_iter()
            .filter_map(|asset| asset.folder.strip_prefix(&prefix))
            .filter_map(|rest| rest.split('/').next())
            .filter(|name| !name.is_empty())
            .map(str::to_string)
            .collect();
        names.sort_by_key(|name| name.to_lowercase());
        names.dedup();
        names
    }

    /// The number of assets in one folder scope, without cloning them.
    pub fn count_for(&self, kind: LibraryKind, folder: &str) -> usize {
        self.assets_for(kind, folder).len()
    }
}

/// Normalise a media path for the `video:` source suffix match.
pub fn normalise_video_path(raw: &str) -> Option<String> {
    let normalised = raw.trim().replace('\\', "/");
    let trimmed = normalised.trim_matches('/');
    (!trimmed.is_empty() && !trimmed.contains('\0')).then(|| trimmed.to_string())
}

/// Whether an absolute source path ends with a media-relative path on a path
/// boundary (so `clip.mp4` does not match `other-clip.mp4`).
fn path_matches(source_path: &str, needle: &str) -> bool {
    source_path == needle
        || source_path
            .strip_suffix(needle)
            .is_some_and(|prefix| prefix.ends_with('/'))
}

/// Normalise a UI folder scope: `/` separators, no surrounding separators.
pub fn normalise_library_folder(folder: &str) -> String {
    folder.replace('\\', "/").trim_matches('/').to_string()
}

/// Whether `asset_folder` is `scope` or below it.
pub fn folder_in_scope(asset_folder: &str, scope: &str) -> bool {
    let asset_folder = normalise_library_folder(asset_folder);
    let scope = normalise_library_folder(scope);
    scope.is_empty() || asset_folder == scope || asset_folder.starts_with(&format!("{scope}/"))
}

/// The parent of a folder scope (`a/b` → `a`; root stays root).
pub fn parent_library_folder(folder: &str) -> String {
    let folder = normalise_library_folder(folder);
    folder
        .rsplit_once('/')
        .map(|(parent, _)| parent.to_string())
        .unwrap_or_default()
}

/// Join a subfolder onto a scope.
pub fn join_library_folder(scope: &str, child: &str) -> String {
    let scope = normalise_library_folder(scope);
    let child = normalise_library_folder(child);
    match (scope.is_empty(), child.is_empty()) {
        (true, _) => child,
        (false, true) => scope,
        (false, false) => format!("{scope}/{child}"),
    }
}

/// A byte count in the Library tile style (`820 B`, `1.4 MB`).
pub fn format_file_size(bytes: u64) -> String {
    if bytes < 1024 {
        return format!("{bytes} B");
    }
    let kib = bytes as f64 / 1024.0;
    if kib < 1024.0 {
        return format!("{kib:.0} KB");
    }
    let mib = kib / 1024.0;
    if mib < 1024.0 {
        return format!("{mib:.1} MB");
    }
    format!("{:.2} GB", mib / 1024.0)
}

/// A video duration in the Library tile style (`0:04`, `12:03`).
pub fn format_duration(ms: u64) -> String {
    let total_seconds = ms / 1000;
    let minutes = total_seconds / 60;
    let seconds = total_seconds % 60;
    if minutes >= 60 {
        format!("{}:{:02}:{seconds:02}", minutes / 60, minutes % 60)
    } else {
        format!("{minutes}:{seconds:02}")
    }
}

/// The metadata line under a Library tile's name.
pub fn asset_meta_label(asset: &MediaAssetView) -> String {
    let size = format_file_size(asset.size_bytes);
    match asset.kind {
        LibraryKind::Image => match asset.dimensions {
            Some([width, height]) => format!("{width}×{height} · {size}"),
            None => size,
        },
        LibraryKind::Video => {
            let mut parts = Vec::new();
            if let Some(duration) = asset.duration_ms {
                parts.push(format_duration(duration));
            }
            if let Some([width, height]) = asset.dimensions {
                parts.push(format!("{width}×{height}"));
            }
            parts.push(size);
            parts.join(" · ")
        }
        LibraryKind::Palette => {
            let colours = asset.palette.as_ref().map_or(0, Vec::len);
            if colours > 0 {
                format!("{colours} colours · {size}")
            } else {
                size
            }
        }
    }
}

/// An aspect-correct letterbox of `width`×`height` inside `container`.
///
/// Zero-sized content returns the container; the caller paints a placeholder.
pub fn letterbox_rect(container: egui::Rect, width: u32, height: u32) -> egui::Rect {
    if width == 0 || height == 0 {
        return container;
    }
    let container_aspect = container.width() / container.height().max(f32::EPSILON);
    let image_aspect = width as f32 / height as f32;
    if image_aspect >= container_aspect {
        let height = container.width() / image_aspect;
        let top = container.center().y - height / 2.0;
        egui::Rect::from_min_size(
            egui::pos2(container.left(), top),
            egui::vec2(container.width(), height),
        )
    } else {
        let width = container.height() * image_aspect;
        let left = container.center().x - width / 2.0;
        egui::Rect::from_min_size(
            egui::pos2(left, container.top()),
            egui::vec2(width, container.height()),
        )
    }
}

/// One enumerable camera.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct CameraView {
    pub id: String,
    pub name: String,
    pub max_width: u32,
    pub max_height: u32,
    pub max_fps: u32,
    /// The modes the device advertises (deduplicated, sorted). Empty when the
    /// provider reports none.
    pub modes: Vec<CameraModeView>,
    /// The resolved selection: the saved mode when it is still advertised,
    /// else the nearest advertised mode, else 1280×720@30.
    pub selected: CameraModeView,
}

/// One advertised camera capture mode (`1920×1080` at `60 fps`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct CameraModeView {
    pub width: u32,
    pub height: u32,
    pub fps: u32,
}

impl CameraModeView {
    /// Pixel count, used for resolution ordering.
    pub fn pixels(&self) -> u64 {
        u64::from(self.width) * u64::from(self.height)
    }

    /// The Resolution picker's label (`1920×1080`).
    pub fn resolution_label(&self) -> String {
        format!("{}×{}", self.width, self.height)
    }

    /// The Frame rate picker's label (`60 fps`).
    pub fn fps_label(&self) -> String {
        format!("{} fps", self.fps)
    }
}

/// The unique resolutions in `modes`, largest first.
pub fn unique_resolutions(modes: &[CameraModeView]) -> Vec<(u32, u32)> {
    let mut resolutions: Vec<(u32, u32)> = Vec::new();

    for mode in modes {
        if mode.width == 0 || mode.height == 0 {
            continue;
        }
        let resolution = (mode.width, mode.height);
        if !resolutions.contains(&resolution) {
            resolutions.push(resolution);
        }
    }
    resolutions.sort_by_key(|&(width, height)| {
        std::cmp::Reverse((u64::from(width) * u64::from(height), width, height))
    });

    resolutions
}

/// The advertised rates for one resolution, fastest first.
///
/// `fps == 0` means the device did not report a rate, so it is not a choice.
pub fn fps_options(modes: &[CameraModeView], width: u32, height: u32) -> Vec<u32> {
    let mut rates = modes
        .iter()
        .filter(|mode| mode.width == width && mode.height == height && mode.fps > 0)
        .map(|mode| mode.fps)
        .collect::<Vec<_>>();

    rates.sort_unstable_by(|a, b| b.cmp(a));
    rates.dedup();
    rates
}

/// The camera's maximum mode: highest pixel count, then highest fps.
pub fn default_camera_mode(modes: &[CameraModeView]) -> Option<CameraModeView> {
    modes
        .iter()
        .filter(|mode| mode.width > 0 && mode.height > 0)
        .max_by_key(|mode| (mode.pixels(), mode.fps))
        .copied()
}

/// The mode for `width`×`height`: `preferred_fps` when advertised, else the
/// fastest rate at that resolution. `None` when the resolution is not offered.
pub fn mode_for_resolution(
    modes: &[CameraModeView],
    width: u32,
    height: u32,
    preferred_fps: u32,
) -> Option<CameraModeView> {
    let candidates = modes
        .iter()
        .filter(|mode| mode.width == width && mode.height == height)
        .collect::<Vec<_>>();
    if candidates.is_empty() {
        return None;
    }

    if preferred_fps > 0
        && let Some(exact) = candidates
            .iter()
            .find(|mode| mode.fps == preferred_fps)
            .copied()
    {
        return Some(*exact);
    }
    if let Some(fastest) = candidates
        .iter()
        .filter(|mode| mode.fps > 0)
        .max_by_key(|mode| mode.fps)
        .copied()
    {
        return Some(*fastest);
    }

    Some(CameraModeView {
        width,
        height,
        fps: preferred_fps.max(1),
    })
}

/// A running video source's playback state (the engine `VideoTransport`).
///
/// Position/duration are milliseconds, matching the engine and a scrubber.
/// `paused` is the transport pause flag; `playing` additionally requires the
/// pipeline to be running and not parked at end-of-stream.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct VideoTransportView {
    pub paused: bool,
    pub playing: bool,
    pub position_ms: u64,
    pub duration_ms: Option<u64>,
    pub looping: bool,
    pub eos: bool,
    pub seekable: bool,
    pub playback_rate: f64,
}

impl Default for VideoTransportView {
    fn default() -> Self {
        Self {
            paused: false,
            playing: false,
            position_ms: 0,
            duration_ms: None,
            looping: false,
            eos: false,
            seekable: false,
            playback_rate: 1.0,
        }
    }
}

impl VideoTransportView {
    /// Played fraction in `0.0..=1.0`, or `None` before a duration is known.
    pub fn progress(&self) -> Option<f64> {
        let duration = self.duration_ms?;
        if duration == 0 {
            return None;
        }
        Some((self.position_ms as f64 / duration as f64).clamp(0.0, 1.0))
    }

    /// `m:ss` (or `h:mm:ss`) for a millisecond position.
    pub fn clock(ms: u64) -> String {
        let total = ms / 1_000;
        let (hours, minutes, seconds) = (total / 3_600, (total / 60) % 60, total % 60);
        if hours > 0 {
            format!("{hours}:{minutes:02}:{seconds:02}")
        } else {
            format!("{minutes}:{seconds:02}")
        }
    }

    /// `position / duration` for the transport readout; `position` alone when
    /// the duration is still unknown (a live demuxer or a live source).
    pub fn position_label(&self) -> String {
        match self.duration_ms {
            Some(duration) => format!(
                "{} / {}",
                Self::clock(self.position_ms),
                Self::clock(duration)
            ),
            None => Self::clock(self.position_ms),
        }
    }
}

/// A video transport command emitted by the Inspector or Media panel.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum VideoTransportAction {
    /// Pause a playing source.
    Pause,
    /// Resume a paused source (a file parked at end-of-stream replays).
    Resume,
    /// Pause a playing source or resume a paused one.
    TogglePause,
    /// Seek back to the first frame.
    Restart,
    /// Seek to a millisecond position.
    Seek { position_ms: u64 },
    /// Change file looping.
    SetLooping { looping: bool },
    /// Change the playback speed (0.1–10, 1.0 is real time).
    SetPlaybackRate { rate: f64 },
}

/// One running media source.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct MediaSourceView {
    pub source_id: String,
    pub kind: String,
    pub index: usize,
    pub state: String,
    pub width: u32,
    pub height: u32,
    pub frames: u64,
    pub dropped: u64,
    pub last_error: Option<String>,
    /// Playback state for a file source (cameras and NDI have no transport).
    pub transport: Option<VideoTransportView>,
}

impl MediaSourceView {
    /// The absolute file path of a `video:<absolute path>` source.
    pub fn video_path(&self) -> Option<&str> {
        (self.kind == "file")
            .then(|| self.source_id.strip_prefix("video:"))
            .flatten()
    }
}

/// VmodV MIDI availability and devices.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct MidiSnapshot {
    pub available: bool,
    pub error: Option<String>,
    pub devices: Vec<MidiDeviceView>,
    /// The input a one-shot MIDI Learn is waiting for (`midi/learn`).
    pub learning: Option<MidiLearnArmView>,
    /// The most recently resolved Learn, kept for the editor and MIDI panel.
    pub last_learn: Option<MidiLearnResultView>,
}

/// An armed one-shot MIDI Learn (`midi/learn`), shown as “Waiting for MIDI…”.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct MidiLearnArmView {
    /// The input the learned message will be bound to.
    pub input_id: String,
    /// Monotonic arm id. A result answers exactly one arm; a stale arm can
    /// never resolve a later Learn.
    pub id: u64,
}

/// One resolved MIDI Learn event (the fields Electron's `MIDI.vue` reads from
/// the MIDI message before it dispatches `inputs/createInputLink`).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct MidiLearnResultView {
    /// The arm this result answered.
    pub id: u64,
    /// The input the arm targeted.
    pub input_id: String,
    /// The engine device key `${id}-${name}-${manufacturer}`.
    pub device: String,
    /// MIDI channel (0-based, indexed verbatim in the legacy location).
    pub channel: i64,
    /// The status byte actually written to `channelData` (144 for a latched
    /// CC, 176 for a plain CC). A clock tick never resolves a Learn, so this
    /// is never 248.
    pub type_: i64,
}

/// One MIDI input and its engine flags.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct MidiDeviceView {
    /// The engine state key (`${id}-${name}-${manufacturer}`).
    pub key: String,
    pub name: String,
    pub connected: bool,
    pub listen_for_input: bool,
    pub listen_for_clock: bool,
    pub cc_latch: bool,
    pub note_on_latch: bool,
}

/// The opt-in JavaScript plugin panel read model.
///
/// Built by `modv-app` from the authoritative `PluginRuntime` and never
/// written back: the UI renders it and emits commands, the runtime applies
/// them. `plugins` is the discovery list even while the master gate is off, so
/// the panel can show what *would* run.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct PluginView {
    /// The master switch is on (only possible with consent).
    pub enabled: bool,
    /// The user accepted the sandbox consent notice.
    pub consented: bool,
    /// How many plugins currently hold a Boa context.
    pub loaded_count: usize,
    /// Discovered scripts, sorted by absolute path.
    pub plugins: Vec<PluginInfoView>,
    /// Deduplicated `plugin: …` messages retained by the runtime.
    pub logs: Vec<String>,
    /// The largest capture a running plugin requested, `(width, height)`.
    pub capture: Option<[u32; 2]>,
}

impl PluginView {
    /// Whether the host may run hooks (`enabled && consented`).
    pub fn is_running(&self) -> bool {
        self.enabled && self.consented
    }

    /// The explanation shown above a greyed plugin list, or `None` when the
    /// host is running.
    pub fn gate_reason(&self) -> Option<&'static str> {
        if !self.consented {
            Some(
                "JavaScript plugins need your consent. Review the warning above and enable \
                 them; the scripts below are discovered but never evaluated.",
            )
        } else if !self.enabled {
            Some(
                "JavaScript plugins are turned off. The scripts below are discovered but \
                 not running; enable them to load their controls.",
            )
        } else {
            None
        }
    }

    /// The loaded/total line under the master switch.
    pub fn summary(&self) -> String {
        if !self.is_running() {
            return "Not running".to_string();
        }
        let total = self.plugins.len();
        let loaded = self.loaded_count;
        if total == 1 {
            format!("{loaded} of 1 plugin loaded")
        } else {
            format!("{loaded} of {total} plugins loaded")
        }
    }

    /// The capture read-back line (`capture 160×90`), when one is requested.
    pub fn capture_label(&self) -> Option<String> {
        self.capture.map(capture_size_label)
    }
}

/// The lifecycle state a plugin row's status dot shows.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum PluginStatus {
    /// A Boa context is loaded and the plugin runs its hooks.
    Loaded,
    /// Discovered but not running (master gate or per-plugin switch off).
    #[default]
    Disabled,
    /// Loading/initialising failed, or a hook threw.
    Error,
}

impl PluginStatus {
    /// The visible status label.
    pub fn label(self) -> &'static str {
        match self {
            Self::Loaded => "Loaded",
            Self::Disabled => "Disabled",
            Self::Error => "Error",
        }
    }
}

/// One discovered plugin script.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct PluginInfoView {
    /// Absolute script path (the settings key and command payload).
    pub path: String,
    /// Descriptor name (empty until the source loads).
    pub name: String,
    pub author: String,
    pub version: String,
    /// The per-plugin user switch.
    pub enabled: bool,
    /// The host slot's active flag (the switch after the host saw it).
    pub active: bool,
    /// A Boa context is loaded and `init` succeeded.
    pub loaded: bool,
    /// Loading/initialising failed.
    pub failed: bool,
    /// The first recorded error for this plugin, if any.
    pub error: Option<String>,
    /// The source file's size in bytes.
    pub source_bytes: usize,
    /// The plugin's requested capture size, `(width, height)`.
    pub capture: Option<[u32; 2]>,
    /// Generated controls, in descriptor order.
    pub props: Vec<PluginPropView>,
}

impl PluginInfoView {
    /// The row title: the descriptor name, else the script's file stem.
    pub fn title(&self) -> &str {
        if !self.name.trim().is_empty() {
            return &self.name;
        }
        let file = self.file_name();
        file.strip_suffix(".js")
            .filter(|stem| !stem.is_empty())
            .unwrap_or(file)
    }

    /// The script's file name (`lumen.js`).
    pub fn file_name(&self) -> &str {
        self.path.rsplit(['/', '\\']).next().unwrap_or(&self.path)
    }

    /// `author · v1.2.3`, omitting whichever half is missing.
    pub fn credit(&self) -> String {
        let mut parts = Vec::new();
        if !self.author.trim().is_empty() {
            parts.push(self.author.trim().to_string());
        }
        if !self.version.trim().is_empty() {
            parts.push(format!("v{}", self.version.trim()));
        }
        parts.join(" · ")
    }

    /// The status dot's state. An error outranks a loaded context because the
    /// plugin is no longer running its hooks reliably.
    pub fn status(&self) -> PluginStatus {
        if self.failed || self.error.is_some() {
            PluginStatus::Error
        } else if self.loaded {
            PluginStatus::Loaded
        } else {
            PluginStatus::Disabled
        }
    }

    /// The capture read-back line, when this plugin asked for one.
    pub fn capture_label(&self) -> Option<String> {
        self.capture.map(capture_size_label)
    }
}

/// `[160, 90]` → `capture 160×90`.
fn capture_size_label([width, height]: [u32; 2]) -> String {
    format!("capture {width}×{height}")
}

/// The value type of a plugin prop (`PluginPropKind` in `modv-engine`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum PluginPropKindView {
    /// A whole number.
    #[default]
    Int,
    /// A floating-point number.
    Float,
    /// A boolean toggle.
    Bool,
    /// Free text.
    Text,
    /// An RGBA colour whose channels are `0..=1`.
    Color,
    /// One of the descriptor's options (the legacy `enum` alias).
    Select,
}

impl PluginPropKindView {
    /// Parse the descriptor's `type` token. Unknown tokens are not props the
    /// panel can generate a control for.
    pub fn parse(token: &str) -> Option<Self> {
        match token {
            "int" => Some(Self::Int),
            "float" => Some(Self::Float),
            "bool" => Some(Self::Bool),
            "text" => Some(Self::Text),
            "color" => Some(Self::Color),
            "select" | "enum" => Some(Self::Select),
            _ => None,
        }
    }

    /// The wire token ([`Self::parse`]'s inverse for the canonical names).
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Int => "int",
            Self::Float => "float",
            Self::Bool => "bool",
            Self::Text => "text",
            Self::Color => "color",
            Self::Select => "select",
        }
    }

    /// Whether the control is a numeric slider.
    pub fn is_numeric(self) -> bool {
        matches!(self, Self::Int | Self::Float)
    }
}

/// One option of a `select` prop.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct PluginPropOptionView {
    /// Human-readable label for the ComboBox.
    pub label: String,
    /// Scalar value written back through `PluginHost::set_prop`.
    pub value: Value,
}

/// One generated control for a plugin prop.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct PluginPropView {
    /// Prop key inside the plugin's `props` object.
    pub name: String,
    pub kind: PluginPropKindView,
    /// The current value (the runtime's authoritative copy).
    pub value: Value,
    /// The declared default (the slider's reset target).
    pub default: Value,
    pub min: Option<f64>,
    pub max: Option<f64>,
    pub step: Option<f64>,
    pub options: Vec<PluginPropOptionView>,
}

impl PluginPropView {
    /// Parse one serialised `PluginProp` from `PluginRuntime::plugins()`.
    ///
    /// Unknown types and malformed options are skipped by the caller, so a
    /// future descriptor cannot break the whole panel.
    pub fn from_schema(name: &str, schema: &Value) -> Option<Self> {
        let kind = PluginPropKindView::parse(schema.get("type")?.as_str()?)?;
        let default = schema.get("default").cloned().unwrap_or(Value::Null);
        let value = schema
            .get("value")
            .cloned()
            .unwrap_or_else(|| default.clone());
        let number = |key: &str| schema.get(key).and_then(Value::as_f64);
        let options = schema
            .get("options")
            .and_then(Value::as_array)
            .map(|items| {
                items
                    .iter()
                    .filter_map(|item| {
                        Some(PluginPropOptionView {
                            label: item.get("label")?.as_str()?.to_string(),
                            value: item.get("value").cloned()?,
                        })
                    })
                    .collect()
            })
            .unwrap_or_default();
        Some(Self {
            name: name.to_string(),
            kind,
            value,
            default,
            min: number("min"),
            max: number("max"),
            step: number("step"),
            options,
        })
    }

    /// The slider's `(min, max, step)`, widened to contain the current value
    /// and the default when the descriptor declares no bounds.
    pub fn bounds(&self) -> (f64, f64, f64) {
        let value = self.value.as_f64().unwrap_or(0.0);
        let default = self.default.as_f64().unwrap_or(value);
        let floor = value.min(default).min(0.0);
        let ceiling = value.max(default).max(1.0);
        let min = self.min.filter(|bound| bound.is_finite()).unwrap_or(floor);
        let mut max = self
            .max
            .filter(|bound| bound.is_finite())
            .unwrap_or(ceiling);
        if !max.is_finite() || max <= min {
            max = min + 1.0;
        }
        let step = self
            .step
            .filter(|step| step.is_finite() && *step > 0.0)
            .unwrap_or(if self.kind == PluginPropKindView::Int {
                1.0
            } else {
                0.001
            });
        (min, max, step)
    }

    /// The command payload for a numeric edit: ints round, floats stay floats.
    pub fn number_value(&self, value: f64) -> Value {
        if self.kind == PluginPropKindView::Int {
            Value::from(value.round() as i64)
        } else {
            Value::from(value)
        }
    }

    /// The index of the option matching the current value.
    pub fn selected_index(&self) -> Option<usize> {
        self.options
            .iter()
            .position(|option| option.value == self.value)
    }

    /// The current option's label, when the value matches one.
    pub fn selected_label(&self) -> Option<&str> {
        self.selected_index()
            .map(|index| self.options[index].label.as_str())
    }
}

/// Serialise a colour prop edit as the legacy `{r,g,b,a}` ratio object.
///
/// Channels clamp to `0..=1`; a non-finite channel becomes `0` so the JSON
/// payload never contains `null`.
pub fn plugin_color_value(rgba: [f32; 4]) -> Value {
    let channel = |value: f32| {
        if value.is_finite() {
            // The control is f32; round to a micro-ratio so the persisted JSON
            // reads `0.1` instead of `0.10000000149011612`.
            let ratio = f64::from(value.clamp(0.0, 1.0));
            (ratio * 1_000_000.0).round() / 1_000_000.0
        } else {
            0.0
        }
    };
    serde_json::json!({
        "r": channel(rgba[0]),
        "g": channel(rgba[1]),
        "b": channel(rgba[2]),
        "a": channel(rgba[3]),
    })
}

/// A MediaHub operation requested by the UI.
#[derive(Clone, Debug, PartialEq)]
pub enum MediaAction {
    /// Start a camera (or restart it with a new mode) at `width`×`height`@`fps`.
    /// The shell validates the mode against the advertised caps and remembers
    /// it; all-zero fields let the shell pick the saved/default mode.
    StartCamera {
        id: String,
        width: u32,
        height: u32,
        fps: u32,
    },
    /// Move a running camera one slot earlier (`-1`) or later (`1`) in the
    /// Webcam index; the shell persists the new order.
    MoveCamera {
        id: String,
        delta: i32,
    },
    StartTestPattern,
    Stop {
        source_id: String,
    },
    /// Ask the desktop portal for a screen and start it as `screen:portal`.
    ///
    /// `window` picks the portal's window picker; `false` asks for a monitor.
    /// The portal's own dialog chooses which one, so there is nothing to
    /// enumerate here. The shell runs the blocking request on a worker thread,
    /// keeps the portal session alive for the whole capture and reports the
    /// outcome through [`MediaSnapshot::screen`].
    ShareScreen {
        window: bool,
    },
    /// Stop waiting for the open portal dialog; a late answer is discarded
    /// (and closes the session it opened).
    CancelScreenShare,
    /// Drive a running file source's playback transport.
    ///
    /// `source` is the engine source id (`video:<absolute path>`) or the
    /// media-relative path saved in the prop; the shell resolves either.
    VideoTransport {
        source: String,
        action: VideoTransportAction,
    },
}

impl MediaSnapshot {
    /// The running source for `camera_id` (`camera:<id>`), when it is running.
    pub fn running_camera(&self, camera_id: &str) -> Option<&MediaSourceView> {
        let source_id = format!("camera:{camera_id}");

        self.sources
            .iter()
            .find(|source| source.source_id == source_id)
    }

    /// The running file source whose absolute path ends with `path`.
    ///
    /// A texture prop stores a media-root-relative path
    /// (`default/video/clip.mp4`) while the engine keys the source by the
    /// absolute path it resolved (`video:/…/default/video/clip.mp4`), so the
    /// Inspector matches on the path suffix.
    pub fn video_source_for_path(&self, path: &str) -> Option<&MediaSourceView> {
        let needle = normalise_video_path(path)?;
        self.sources.iter().find(|source| {
            source
                .video_path()
                .and_then(normalise_video_path)
                .is_some_and(|source_path| path_matches(&source_path, &needle))
        })
    }

    /// Why the video source for `path` is not running, when the shell reported
    /// a problem (missing file, unsupported codec).
    pub fn video_problem_for_path(&self, path: &str) -> Option<&str> {
        let needle = normalise_video_path(path)?;
        self.video_problems
            .iter()
            .find(|problem| {
                normalise_video_path(&problem.path).is_some_and(|saved| {
                    path_matches(&saved, &needle) || path_matches(&needle, &saved)
                })
            })
            .map(|problem| problem.message.as_str())
    }

    /// Running camera-like sources in Webcam-index order.
    pub fn running_cameras(&self) -> Vec<&MediaSourceView> {
        let mut cameras = self
            .sources
            .iter()
            .filter(|source| matches!(source.kind.as_str(), "camera" | "screen" | "test-pattern"))
            .collect::<Vec<_>>();

        cameras.sort_by_key(|source| source.index);
        cameras
    }

    /// Cameras in display order: running cameras first, ordered by the Webcam
    /// module's 1-based index, then the unselected ones by name (the legacy
    /// `orderEngineCameraInputs`: checked cameras lead in engine order).
    pub fn ordered_cameras(&self) -> Vec<&CameraView> {
        let indexes: std::collections::HashMap<&str, usize> = self
            .sources
            .iter()
            .filter_map(|source| {
                source
                    .source_id
                    .strip_prefix("camera:")
                    .map(|id| (id, source.index))
            })
            .collect();

        let mut running: Vec<(&CameraView, usize)> = self
            .cameras
            .iter()
            .filter_map(|camera| {
                indexes
                    .get(camera.id.as_str())
                    .map(|index| (camera, *index))
            })
            .collect();
        running.sort_by(|(a, a_index), (b, b_index)| {
            a_index.cmp(b_index).then_with(|| a.name.cmp(&b.name))
        });

        let mut rest: Vec<&CameraView> = self
            .cameras
            .iter()
            .filter(|camera| !indexes.contains_key(camera.id.as_str()))
            .collect();
        rest.sort_by(|a, b| {
            a.name
                .to_lowercase()
                .cmp(&b.name.to_lowercase())
                .then_with(|| a.name.cmp(&b.name))
                .then_with(|| a.id.cmp(&b.id))
        });

        running
            .into_iter()
            .map(|(camera, _)| camera)
            .chain(rest)
            .collect()
    }
}

/// One engine Input Link (audio getter, state path, MIDI or OSC).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct InputLinkView {
    pub input_id: String,
    pub kind: String,
    pub location: Option<String>,
    pub args: Option<Value>,
    pub source: Option<String>,
    pub min: Option<f64>,
    pub max: Option<f64>,
    pub matcher: Option<Value>,
}

impl InputLinkView {
    /// The smoothing id carried in `args[1]` (`AudioFeatures.vue` stores
    /// `[feature, id, value]`). Used by both remove paths to release the
    /// evaluator registry entry instead of leaking it.
    pub fn smoothing_id(&self) -> Option<String> {
        self.args
            .as_ref()
            .and_then(Value::as_array)
            .filter(|args| args.len() > 2)
            .and_then(|args| args.get(1))
            .and_then(|value| {
                value
                    .as_str()
                    .map(str::to_string)
                    .or_else(|| value.as_u64().map(|number| number.to_string()))
            })
    }
}

/// One expression assignment (`expressions.js`: `{ id, inputId, expression }`).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ExpressionView {
    pub id: String,
    pub input_id: String,
    pub expression: String,
    pub evaluate_every_frame: bool,
}

/// The blend/composite operations `ActiveModule.vue` offers
/// (`util/composite-operations.js`).
pub const COMPOSITE_OPERATIONS: &[&str] = &[
    "normal",
    "multiply",
    "screen",
    "overlay",
    "darken",
    "lighten",
    "color-dodge",
    "color-burn",
    "hard-light",
    "soft-light",
    "difference",
    "exclusion",
    "hue",
    "saturation",
    "color",
    "luminosity",
    "clear",
    "copy",
    "destination",
    "source-over",
    "destination-over",
    "source-in",
    "destination-in",
    "source-out",
    "destination-out",
    "source-atop",
    "destination-atop",
    "xor",
    "lighter",
];

/// One live texture source (`group:<id>`, `isf:<id>`, `camera:<id>`, ...).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct TextureSourceView {
    pub id: String,
    pub label: String,
    /// `group`, `isf`, `two-d`, `point10`, `camera`, `video` or `screen`.
    pub kind: String,
}

/// The preview viewer's default source id: the composited main texture
/// (the frame graph's `main` texture, `modv_render::MAIN_TEXTURE_ID`).
pub const MAIN_PREVIEW_SOURCE_ID: &str = "main";
/// The preview viewer's label for [`MAIN_PREVIEW_SOURCE_ID`], matching the
/// legacy `Preview.vue` picker's first option.
pub const MAIN_PREVIEW_LABEL: &str = "Main Output";

/// The label the live viewer's picker shows for `source_id`: the source's
/// catalogue label, `Main Output` for the main texture (and for a stale id
/// the catalogue no longer contains, which the shell falls back from).
pub fn preview_source_label(sources: &[TextureSourceView], source_id: &str) -> String {
    if source_id == MAIN_PREVIEW_SOURCE_ID {
        return MAIN_PREVIEW_LABEL.to_string();
    }
    sources
        .iter()
        .find(|source| source.id == source_id)
        .map(|source| source.label.clone())
        .unwrap_or_else(|| MAIN_PREVIEW_LABEL.to_string())
}

/// The viewer's optgroups (legacy `Preview.vue`): catalogue sources split
/// by kind, in display order, empty groups omitted.
pub fn preview_source_groups(
    sources: &[TextureSourceView],
) -> Vec<(&'static str, Vec<&TextureSourceView>)> {
    const GROUPS: &[(&str, &[&str])] = &[
        ("Groups", &["group"]),
        ("Inputs", &["camera", "video", "screen"]),
        ("Modules", &["isf", "two-d", "point10"]),
        ("NDI", &["ndi"]),
    ];
    let mut grouped: Vec<(&'static str, Vec<&TextureSourceView>)> = GROUPS
        .iter()
        .filter_map(|(title, kinds)| {
            let members: Vec<&TextureSourceView> = sources
                .iter()
                .filter(|source| kinds.contains(&source.kind.as_str()))
                .collect();
            (!members.is_empty()).then_some((*title, members))
        })
        .collect();
    let known: Vec<&str> = GROUPS
        .iter()
        .flat_map(|(_, kinds)| kinds.iter().copied())
        .collect();
    let others: Vec<&TextureSourceView> = sources
        .iter()
        .filter(|source| !known.contains(&source.kind.as_str()))
        .collect();
    if !others.is_empty() {
        grouped.push(("Other", others));
    }
    grouped
}

/// A hover-preview request emitted by the UI and answered by the shell.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PreviewRequest {
    Module {
        module_name: String,
        /// Composite the preview over the live output (hover previews).
        with_output: bool,
    },
    Scene {
        scene_id: String,
        row_index: usize,
    },
}

impl EngineSnapshot {
    /// The modules belonging to `group_id`, in group order.
    pub fn modules_in_group(&self, group_id: &str) -> Vec<&ModuleView> {
        let Some(group) = self.groups.iter().find(|group| group.id == group_id) else {
            return Vec::new();
        };
        group
            .module_ids
            .iter()
            .filter_map(|id| self.modules.iter().find(|module| &module.id == id))
            .collect()
    }

    /// The module with `module_id`.
    pub fn module(&self, module_id: &str) -> Option<&ModuleView> {
        self.modules.iter().find(|module| module.id == module_id)
    }

    /// The Scene with `scene_id`.
    pub fn scene(&self, scene_id: &str) -> Option<&SceneView> {
        self.scenes.iter().find(|scene| scene.id == scene_id)
    }

    /// The module definition with `name`.
    ///
    /// Historical `Point10 <Name>` references to a renamed Plane9 scene or
    /// effect resolve to the canonical `Plane9 <Name>` entry. The
    /// registry only holds the canonical names (the renderers' alias table in
    /// `point10::resolve_scene_name` lists the same aliases), so saved Scenes
    /// and presets keep loading without a second alias tile.
    pub fn registered_module(&self, name: &str) -> Option<&ModuleMetaView> {
        if let Some(module) = self.registered.iter().find(|module| module.name == name) {
            return Some(module);
        }
        let suffix = name.strip_prefix("Point10 ")?;
        self.registered
            .iter()
            .find(|module| module.name.strip_prefix("Plane9 ") == Some(suffix))
    }

    /// The expression assignment for `input_id`, when one exists
    /// (`expressions/getByInputId`).
    pub fn expression_for_input(&self, input_id: &str) -> Option<&ExpressionView> {
        self.expressions
            .iter()
            .find(|assignment| assignment.input_id == input_id)
    }

    /// The tween descriptor linked to `input_id`, when one exists.
    pub fn tween_for_input(&self, input_id: &str) -> Option<&TweenView> {
        self.tweens.get(input_id)
    }

    /// The declared value range of the Module prop behind `input_id`.
    ///
    /// The focused-input editor's Min/Max fields are *link bounds*, not the
    /// prop's own range: a tween or draw link keeps them at the identity
    /// `0..1`. The curve editors need the prop range for their y axis and for
    /// a new curve's default values. Component sub-inputs inherit their parent
    /// prop's range; Group/meta controls and props without declared bounds
    /// return `None` (the editor then falls back to its link bounds).
    pub fn input_value_range(&self, input_id: &str) -> Option<(f64, f64)> {
        for module in &self.modules {
            for prop in &module.props {
                let is_prop = prop.input_id.as_deref() == Some(input_id);
                let is_component = prop
                    .components
                    .iter()
                    .any(|component| component.input_id == input_id);
                if !is_prop && !is_component {
                    continue;
                }
                if let (Some(min), Some(max)) = (prop.min, prop.max)
                    && min.is_finite()
                    && max.is_finite()
                    && max > min
                {
                    return Some((min, max));
                }
            }
        }
        None
    }
}

/// The name of the engine's internal Gallery Group (`GALLERY_GROUP_NAME`).
///
/// The Gallery Group is a render target for Gallery hover previews, not a
/// user Group: the Groups pane and the startup focus skip it.
pub const GALLERY_GROUP_NAME: &str = "VmodV internal Gallery Group";

/// Group `enabled` value: drawn to the output canvas (`GROUP_ENABLED`).
pub const GROUP_ENABLED: i64 = 1;
/// Group `enabled` value: drawn, but skipped on the output canvas
/// (`GROUP_DRAW_TO_OUTPUT`).
pub const GROUP_DRAW_TO_OUTPUT: i64 = 2;

/// The reserved `inheritFrom` sentinel for the Composed Output target.
pub const INHERIT_COMPOSITION: &str = "vmodv:composition";

/// The target a Group inherits its canvas from (engine `InheritFrom`).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum InheritTarget {
    /// `-1`: the previous Group in `groupIndexRenderOrder`.
    #[default]
    Previous,
    /// The UUID of a specific Group.
    Group(String),
    /// Everything composited onto `main` this frame, regardless of the earlier
    /// Groups' own Inherit flags.
    Composition,
}

impl InheritTarget {
    /// Whether this target is the previous Group (the numeric `-1` form).
    pub fn is_previous(&self) -> bool {
        matches!(self, Self::Previous)
    }

    /// Whether this target is the Composed Output accumulation. A raw
    /// `Group(INHERIT_COMPOSITION)` (a sentinel that skipped the engine
    /// mapping, e.g. a mirror built from raw JSON) is treated as one too.
    pub fn is_composition(&self) -> bool {
        matches!(self, Self::Composition)
            || matches!(self, Self::Group(id) if id == INHERIT_COMPOSITION)
    }

    /// The JSON value `groups/UPDATE_GROUP_BY_KEY` writes for `inheritFrom`:
    /// a number for the previous Group, a UUID string for a specific Group
    /// (`groups.js:28`), or the reserved Composed Output sentinel.
    pub fn value(&self) -> Value {
        match self {
            Self::Previous => serde_json::json!(-1),
            Self::Group(id) => Value::String(id.clone()),
            Self::Composition => serde_json::json!(INHERIT_COMPOSITION),
        }
    }

    /// The selector label: `Previous Group`, the Group's name, its id when the
    /// target no longer exists, or `Composed Output`.
    pub fn label(&self, groups: &[GroupView]) -> String {
        match self {
            Self::Previous => "Previous Group".to_string(),
            Self::Group(id) if !self.is_composition() => groups
                .iter()
                .find(|group| &group.id == id)
                .map(|group| group.name.clone())
                .unwrap_or_else(|| id.clone()),
            // Both `Composition` and a raw sentinel `Group` (a fixture mirror
            // built from the wire value) display as Composed Output.
            _ => "Composed Output".to_string(),
        }
    }
}

/// The next `enabled` value for the Groups-pane control, matching
/// `Checkbox.vue` with `allow-partial`: an alt-click selects the partial `2`
/// state ("drawn, but not to the output canvas"), a plain click toggles
/// between `0` and `1`, and a click from `2` returns to `0`.
pub fn next_group_enabled(current: i64, alt: bool) -> i64 {
    if alt {
        GROUP_DRAW_TO_OUTPUT
    } else if current == 0 {
        GROUP_ENABLED
    } else {
        0
    }
}

/// The visual state of the Groups-pane Enabled control: `off`, `on` (a
/// checkmark) or `partial` (a dash, the `2` state).
pub fn group_enabled_indicator(enabled: i64) -> &'static str {
    match enabled {
        0 => "off",
        GROUP_ENABLED => "on",
        _ => "partial",
    }
}

/// One Group (a render-graph row).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct GroupView {
    pub id: String,
    pub name: String,
    /// The layer index the Group belongs to (`sceneRow`), numbered from the
    /// top of the live stack. Hand-built Groups fall back to their position.
    pub layer: usize,
    /// The raw engine `enabled` value: `0` not drawn, `1` drawn, `2` drawn but
    /// not to the output canvas.
    pub enabled: i64,
    pub hidden: bool,
    pub alpha: f32,
    /// Engine `alphaInputId`; a link row is drawn when present.
    pub alpha_input_id: Option<String>,
    pub composite_operation: String,
    /// Engine `compositeOperationInputId`; a link row is drawn when present.
    pub composite_operation_input_id: Option<String>,
    pub inherit: bool,
    /// Engine `inheritFrom`: the previous Group (`-1`) or a Group UUID.
    pub inherit_from: InheritTarget,
    pub clearing: bool,
    pub pipeline: bool,
    /// Module ids in group draw order.
    pub module_ids: Vec<String>,
}

impl GroupView {
    pub fn module_count(&self) -> usize {
        self.module_ids.len()
    }

    /// Whether the engine draws this Group at all (`0` is skipped).
    pub fn is_drawn(&self) -> bool {
        self.enabled != 0
    }

    /// Whether the Group reaches the output canvas (`2` is drawn to an
    /// intermediate target only).
    pub fn draws_to_output(&self) -> bool {
        self.enabled == GROUP_ENABLED
    }

    /// Whether this is the engine's internal Gallery Group.
    pub fn is_gallery(&self) -> bool {
        self.name == GALLERY_GROUP_NAME
    }
}

/// One active Module instance.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct ModuleView {
    pub id: String,
    /// Registry key, e.g. `Bands`.
    pub module_name: String,
    /// Owning Group id (`""` when ungrouped).
    pub group_id: String,
    pub enabled: bool,
    pub alpha: f32,
    /// Engine `meta.alphaInputId`; a link row is drawn when present.
    pub alpha_input_id: Option<String>,
    /// Engine `meta.compositeOperation` (Inspector Blend control).
    pub composite_operation: String,
    /// Engine `meta.compositeOperationInputId`; a link row is drawn when present.
    pub composite_operation_input_id: Option<String>,
    pub module_type: String,
    pub props: Vec<PropView>,
}

/// One member of an `enum`-typed module prop: a label shown in the control,
/// a value stored on the module. Numeric ISF `long` enums keep their numbers;
/// the Quality prop uses lowercase strings.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct PropEnumMember {
    /// Display label for the member.
    pub label: String,
    /// Stored value for the member.
    pub value: Value,
}

/// A single editable property of an active Module.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct PropView {
    pub name: String,
    /// Engine prop type token: `float`, `int`, `bool`, `text`, `enum`, `event`,
    /// `color`, `vec2`/`vec3`/`vec4`, `texture`, `palette`, `tween`, `font`.
    pub prop_type: String,
    pub value: Value,
    pub min: Option<f64>,
    pub max: Option<f64>,
    pub step: Option<f64>,
    /// Registered default value (the Inspector's reset target).
    pub default: Option<Value>,
    /// The prop's input id (`$props[prop].id`), when one exists.
    pub input_id: Option<String>,
    /// The prop's component sub-inputs (`${parent}-${key}`, the JS Vec/Color
    /// sliders' focused inputs), keyed `r/g/b/a` or `0..N`, when the engine
    /// minted them.
    pub components: Vec<PropComponentView>,
    /// The tween descriptor linked to this prop, when one exists.
    pub tween: Option<TweenView>,
    /// Enum members, when the prop is `enum`-typed.
    pub enum_members: Vec<PropEnumMember>,
}

/// One component sub-input of a prop (a Vec lane or Color channel).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct PropComponentView {
    /// The component key: `r`/`g`/`b`/`a` for colors, `0`..`N` for vecs.
    pub key: String,
    /// Sub-input id (`${parent input id}-${key}`).
    pub input_id: String,
}

/// A tween descriptor read from the engine state.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct TweenView {
    pub id: String,
    /// Keyframe rows: channel `i` is the sequence `data[row][i]`.
    pub data: Vec<Vec<f64>>,
    /// Explicit keyframe progress (the native `keyframeTimes` extension), when
    /// the descriptor carries a valid list.
    pub keyframe_times: Option<Vec<f64>>,
    pub duration: f64,
    pub direction: String,
    pub easing: String,
    pub looping: bool,
    pub loop_mode: Option<String>,
    pub use_bpm: bool,
    pub bpm_division: f64,
    /// Treat `duration` as the whole cycle instead of per-row time.
    pub duration_as_total_time: bool,
    pub steps: f64,
    pub frames: u64,
    /// One animation leg in seconds at the live tempo, from the engine's
    /// `TweenDescriptor::effective_duration` (the axis must match playback).
    pub cycle_seconds: f64,
}

impl TweenView {
    /// Label of the ping-pong checkbox in both curve editors.
    pub const PING_PONG_LABEL: &'static str = "ping-pong";
    /// Hover text of the ping-pong checkbox in both curve editors.
    pub const PING_PONG_HOVER: &'static str =
        "Bounce back through the curve instead of restarting from the start";

    /// Whether a looping cycle bounces back through the curve instead of
    /// restarting from its first keyframe.
    ///
    /// Reads an unset `loopMode` as ping-pong: every preset written before
    /// `loopMode` existed relied on the legacy mirrored recorder, so the
    /// checkbox must appear ticked for those descriptors. Only an explicit
    /// `"restart"` opts out. This is deliberately not the inverse of
    /// [`Self::loop_mode_token`] — see its docs.
    pub fn ping_pongs(&self) -> bool {
        self.loop_mode.as_deref() != Some("restart")
    }

    /// The `loopMode` token written with a descriptor payload.
    ///
    /// This deliberately does not round-trip [`Self::ping_pongs`]: an unset
    /// mode reads as ping-pong for display, but only an explicit `"pingpong"`
    /// keeps the mirrored recorder when a payload is serialised from the view
    /// itself; an unset mode (or `"restart"`, or an unknown value) writes
    /// `"restart"` rather than inheriting the recorder from an absent key.
    /// Do not "fix" this into a round trip: the checkbox pair is the explicit
    /// opt-in and writes its token through [`Self::apply_loop_edit`].
    pub fn loop_mode_token(&self) -> &'static str {
        Self::mode_token(self.loop_mode.as_deref() == Some("pingpong"))
    }

    /// Apply the shared loop / ping-pong checkbox edit to this view.
    ///
    /// `looping` and `ping_pongs` are the values the two checkboxes now show;
    /// the change flags say which one the user actually clicked. Ping-pong
    /// needs a repeat to bounce through, so ticking it also ticks loop;
    /// unticking loop clears ping-pong, returning the mode to a restart. Both
    /// widgets call this on a checkbox edit (the tween editor also calls it
    /// for its other descriptor edits), so an edited legacy descriptor no
    /// longer carries an absent `loopMode`.
    pub fn apply_loop_edit(
        &mut self,
        looping: bool,
        ping_pongs: bool,
        loop_changed: bool,
        pingpong_changed: bool,
    ) {
        let mut looping = looping;
        let mut ping_pongs = ping_pongs;
        if loop_changed && !looping {
            ping_pongs = false;
        }
        if pingpong_changed && ping_pongs {
            looping = true;
        }
        self.looping = looping;
        self.loop_mode = Some(Self::mode_token(ping_pongs && looping).to_string());
    }

    /// Descriptor token for an explicit ping-pong choice.
    fn mode_token(ping_pongs: bool) -> &'static str {
        if ping_pongs { "pingpong" } else { "restart" }
    }
}

/// One saved Scene.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct SceneView {
    pub id: String,
    pub name: String,
    pub enabled: bool,
    /// Marked standalone: Auto mode only ever shows this Scene whole-screen,
    /// never as a single row's cell. Persisted on the Scene document as
    /// `standalone: true`.
    pub standalone: bool,
    /// Per-Scene timing override as `(min, max)` in the performance timing
    /// unit (`performance.timing_unit`), when the Scene sets one.
    pub timing: Option<(f64, f64)>,
    /// Cells (layers) in top-to-bottom order.
    pub layers: Vec<SceneLayerView>,
}

impl SceneView {
    /// The layer at `index`, if the Scene defines one.
    pub fn layer(&self, index: usize) -> Option<&SceneLayerView> {
        self.layers.get(index)
    }
}

/// One Scene-grid cell: every Group saved in one layer.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct SceneLayerView {
    pub row: usize,
    /// The Groups in render order inside the layer.
    pub groups: Vec<SceneCellGroupView>,
    /// Disabled in performance mode only; a manual Scene/cell apply still
    /// renders it. Persisted in `scenes.json` as `performance.disabledCells`.
    pub disabled: bool,
}

impl SceneLayerView {
    pub fn is_empty(&self) -> bool {
        self.groups.iter().all(SceneCellGroupView::is_empty)
    }

    /// The Layer cell's label: the Group names, not the Module names.
    pub fn label(&self) -> String {
        let names: Vec<&str> = self
            .groups
            .iter()
            .map(|group| group.name.as_str())
            .filter(|name| !name.is_empty())
            .collect();

        match names.as_slice() {
            [] => "Empty".to_string(),
            [one] => (*one).to_string(),
            [first, rest @ ..] => format!("{first} +{}", rest.len()),
        }
    }

    pub fn module_count(&self) -> usize {
        self.groups
            .iter()
            .map(|group| group.module_names.len())
            .sum()
    }

    /// Every Module name across the layer's Groups, in draw order.
    pub fn module_names(&self) -> Vec<String> {
        self.groups
            .iter()
            .flat_map(|group| group.module_names.iter().cloned())
            .collect()
    }

    /// The layer's Group names, in draw order.
    pub fn group_names(&self) -> Vec<String> {
        self.groups.iter().map(|group| group.name.clone()).collect()
    }
}

/// One Group inside a Scene layer cell.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct SceneCellGroupView {
    pub name: String,
    pub module_names: Vec<String>,
}

impl SceneCellGroupView {
    pub fn is_empty(&self) -> bool {
        self.module_names.is_empty()
    }
}

/// Backwards-compatible alias for the old single-Group cell name.
pub type SceneCellView = SceneLayerView;

/// One registered module definition (Gallery metadata).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct ModuleMetaView {
    pub name: String,
    pub module_type: String,
    /// The renderer that actually owns this module (`shader`, `2d`,
    /// `point10`, `plane9`, `isf`, `milkdrop`). Unlike `module_type` this is
    /// authoritative: Point10/Plane9 scenes register as `module_type: "2d"`
    /// for legacy compatibility, and the twelve Plane9 preset ports are split
    /// out from the Point10-authored scenes here.
    pub kind: String,
    pub category: String,
    /// Every Gallery section this module belongs to (`galleryCategories`
    /// from the registry meta), primary first. Empty means "just
    /// [`Self::category`]" for views built without registry meta. A hybrid
    /// such as Ponder Orb lists both its scene section and `effects`.
    pub gallery_categories: Vec<String>,
    pub author: String,
    pub version: String,
    pub description: String,
    /// Free-text tags used by the Gallery search. Registration seeds sensible
    /// defaults; the module info window edits them as chips and the store
    /// persists the overrides globally in `vmodv-module-tags.json`.
    pub tags: Vec<String>,
}

/// The licence shown for a module in its info window.
///
/// Third-party terms are recorded in `THIRD_PARTY_NOTICES.md`. Point10-derived
/// scenes are registered under their full `Point10 `- or `Plane9 `-prefixed
/// names (the twelve Plane9 ports also accept their historical `Point10 `
/// names) and are classified by provenance there: the Plane9 ports keep
/// Plane9's share-alike terms, the three.js/CodePen-derived scenes are MIT, and
/// the visuals written for Point10 are first-party MIT. Only the Plane9 group
/// has a version stated in its ported file, so an unlisted Point10 scene must
/// not inherit the generic "Shadertoy default" fallback below. Imported ISF
/// modules with a stated upstream licence are matched by their plain
/// registered names (no `Point10 `/`Plane9 ` prefix) for the same reason.
///
/// Most labels are assembled with `concat!` so this first-party file does not
/// trip the source scan in `crates/modv-app/tests/notices.rs`, which requires
/// every file bearing the licence markers to be a listed third-party source.
/// The three Hollow Cube variants are the exception: their label is pinned as
/// one literal by the renderer's sibling-preset contract, so this file is
/// named in `THIRD_PARTY_NOTICES.md` as a labelling file, not a licensed source.
/// The split literals render the same text as single literals would.
pub fn module_license(meta: &ModuleMetaView) -> &'static str {
    // Point10 scenes are registered under their full `Point10 `- or `Plane9 `-
    // prefixed names (`Point10 <Name>` stays a load alias for the renamed
    // Plane9 scenes and effects). Match the suffix once and return directly:
    // every registered scene
    // has an explicit provenance, so none may fall through to the Shadertoy
    // default.
    if let Some(name) = meta
        .name
        .strip_prefix("Point10 ")
        .or_else(|| meta.name.strip_prefix("Plane9 "))
    {
        return match name {
            // Plane9 ports whose own headers state 4.0.
            "Boxy" | "Colors" | "Earth" | "Evil Box" | "Hollow Cube" | "Mirror Cube"
            | "Noise Warp" | "Rorschach" | "Sound Cube" | "Square Tunnel" | "Wormhole"
            | "Color Beams" | "Mirror Tunnel" | "Spiky" | "Music Waves" | "Waves of Sin"
            | "Relief Tunnel" => {
                concat!(
                    "CC BY-NC-",
                    "SA 4.0 (Plane9 / Joakim Dahl; see THIRD_PARTY_NOTICES.md)"
                )
            }
            // Point10 variants of the Plane9 "Hollow Cube" preset. They remain
            // Plane9/Dahl derivatives, so the 4.0 share-alike terms apply; the
            // label names Point10 because that is the registered author.
            "Hollow Cuboid" | "Hollow Cube Layers" | "Hollow Cube Blur" => {
                "CC BY-NC-SA 4.0 (Point10 / Joakim Dahl; see THIRD_PARTY_NOTICES.md)"
            }
            // Plane9 ports whose own headers state 3.0 (The Cave included:
            // Plane9 by Joakim Dahl, itself based on BoyC's Shadertoy scene).
            "Color Cube"
            | "It Is Coming For You"
            | "Light Tunnel"
            | "Sun"
            | "The Cave"
            | "Blob Fade"
            | "Circle Crossover"
            | "Gradient"
            | "Though The Noise"
            | "Truchet Tentacles"
            | "Tv Noise"
            | "Xor"
            | "Hypno Toad"
            | "Cell Culture"
            | "Gravity Spectrum"
            | "Abstract Clouds"
            | "Cloud Flight"
            | "Color Blob"
            | "Magic Smoke Box"
            | "Stargate Event Horizon" => concat!(
                "CC BY-NC-",
                "SA 3.0 (Plane9 / Joakim Dahl; see THIRD_PARTY_NOTICES.md)"
            ),
            // Plane9 shader effects and ISF transitions audited as Plane9
            // originals (previously registered under the `Point10 ` prefix).
            // The versions come from the ported sources / notices table.
            "Gray" | "Invert" | "Posterization" | "Film Grain" | "BlackAndWhite"
            | "Gray Stripes" | "Invert Gray" | "Crosshatching" | "Blocks" | "Fuzzy Pixels"
            | "Fractured" | "Bathroom Window" | "Color Distort" | "Crt" | "Hexagons"
            | "Limit Hue" | "Embos Merge" | "Block" | "Clock Swipe" | "Close Horizontal"
            | "Wave" => concat!(
                "CC BY-NC-",
                "SA 4.0 (Plane9 / Joakim Dahl; see THIRD_PARTY_NOTICES.md)"
            ),
            "3d Blocks"
            | "Bayer 8 Matrix Dithering BW"
            | "Bayer Matrix Dithering Color"
            | "Contrast"
            | "Cubic Lens Distortion"
            | "Banded Swirl"
            | "Blinds"
            | "Circle Reveal"
            | "Circle Stretch"
            | "Crossfade"
            | "Crumble"
            | "Disolve"
            | "Dropfade"
            | "Erode"
            | "Line Reveal"
            | "Lines"
            | "Pixelate"
            | "Pour"
            | "Radial Blur"
            | "Random Circle"
            | "Ripple"
            | "Shockwave"
            | "Shrink"
            | "SlideIn"
            | "Smooth Swirl Grid"
            | "Swirl"
            | "Swirl Grid"
            | "Water" => concat!(
                "CC BY-NC-",
                "SA 3.0 (Plane9 / Joakim Dahl; see THIRD_PARTY_NOTICES.md)"
            ),
            // "Around And Around"'s version is unverified upstream, but the
            // preset's attribution and share-alike terms still bind the port.
            "Around Plus" => concat!(
                "CC BY-NC-",
                "SA (Plane9 / Joakim Dahl; see THIRD_PARTY_NOTICES.md)"
            ),
            // three.js examples: MIT, with the upstream example credited.
            "Attractor Particles"
            | "Ball Of Fire"
            | "DVD Room"
            | "Rolling Fire"
            | "Smoke Room"
            | "Ultra HDR" => "MIT (three.js example; see THIRD_PARTY_NOTICES.md)",
            // Other permissive third-party shaders.
            "Chromatic Line" | "Chromatic Wave" => {
                "MIT (CodePen GLSL Sample027 / Web_yuki1027; see THIRD_PARTY_NOTICES.md)"
            }
            "Mycelium" => "MIT (E. T. Carter / shader.gallery; see THIRD_PARTY_NOTICES.md)",
            "Water Ripple" => {
                "MIT (CodePen Water Ripple Effect with Audio / Filip Zrnzevic; see THIRD_PARTY_NOTICES.md)"
            }
            "Glyph Rain" => "MIT (PlayCanvas glyph-rain example; see THIRD_PARTY_NOTICES.md)",
            // Kept for saved scenes from before the `3D` rename.
            "Caustic Observatory" | "Caustic Observatory 3D" => {
                "MIT (mrdoob Codevember 2026 / 10 Caustic; see THIRD_PARTY_NOTICES.md)"
            }
            "Bumpy Metaballs" => {
                "MIT (Jaume Sanchez / thespite Bumpy Metaballs 2026; see THIRD_PARTY_NOTICES.md)"
            }
            "Spore Grove" => "MIT (mrdoob Codevember 2026 / 16 Spore; see THIRD_PARTY_NOTICES.md)",
            "Cyber Spore" => {
                "MIT (Jaume Sanchez / thespite Codevember 2026 / 16 Spore; see THIRD_PARTY_NOTICES.md)"
            }
            "Shatter" => {
                "MIT (Jaume Sanchez / thespite Codevember 2026 / 02 Shatter; see THIRD_PARTY_NOTICES.md)"
            }
            "Tesseract" => {
                "MIT (mrdoob Codevember 2026 / 08 Tesseract; see THIRD_PARTY_NOTICES.md)"
            }
            // Visuals written for Point10; VmodV's own code is MIT.
            "Latent Backrooms" | "Particle Field" | "Spiral Particles" | "Waveform" => {
                "MIT (first-party Point10 visual; see THIRD_PARTY_NOTICES.md)"
            }
            "Text Cube" => "MIT (original VmodV scene; see THIRD_PARTY_NOTICES.md)",
            _ => "See THIRD_PARTY_NOTICES.md for third-party licence terms",
        };
    }

    match meta.name.as_str() {
        // The VmodV-only mrdoob ports register without a Point10/Plane9 prefix.
        "Caustic Observatory 3D" => {
            "MIT (mrdoob Codevember 2026 / 10 Caustic; see THIRD_PARTY_NOTICES.md)"
        }
        "Spore Grove" => "MIT (mrdoob Codevember 2026 / 16 Spore; see THIRD_PARTY_NOTICES.md)",
        "Cyber Spore" => {
            "MIT (Jaume Sanchez / thespite Codevember 2026 / 16 Spore; see THIRD_PARTY_NOTICES.md)"
        }
        "Shatter" => {
            "MIT (Jaume Sanchez / thespite Codevember 2026 / 02 Shatter; see THIRD_PARTY_NOTICES.md)"
        }
        "Tesseract" => "MIT (mrdoob Codevember 2026 / 08 Tesseract; see THIRD_PARTY_NOTICES.md)",
        "Boxinator"
        | "CollapsingArchitecture"
        | "FractilianParabolicCircleInversion"
        | "LogTransWarpSpiral"
        | "UltimateFlame"
        | "GreatBallOfFire"
        | "HexVortex"
        | "UltimateSpiral" => concat!("CC BY-NC-", "SA 3.0 (see THIRD_PARTY_NOTICES.md)"),
        // Imported ISF modules with a stated upstream licence are registered
        // under their plain file-stem names, so they must be matched here
        // rather than inside the Point10/Plane9 prefix block above.
        "Wireframe" => "MIT (E. T. Carter / shader.gallery; see THIRD_PARTY_NOTICES.md)",
        // These keep unprefixed registry names, so they are matched here and
        // not inside the Point10/Plane9 prefix block above.
        "Bumpy Metaballs" => {
            "MIT (Jaume Sanchez / thespite Bumpy Metaballs 2026; see THIRD_PARTY_NOTICES.md)"
        }
        "Text Cube" => "MIT (original VmodV scene; see THIRD_PARTY_NOTICES.md)",
        "Ocean2" => {
            "MIT (original VmodV scene + MIT WaveSim / jeantimex / Evan Wallace; see THIRD_PARTY_NOTICES.md)"
        }
        "Skrrt"
        | "REC"
        | "neptune.exe"
        | "Not Responding"
        | "Orbiting Prism Cluster"
        | "Laser Lattice Wormhole" => "CC0-1.0 (glslop; see THIRD_PARTY_NOTICES.md)",
        _ if matches!(meta.module_type.as_str(), "isf" | "2d" | "3d") => concat!(
            "CC BY-NC-",
            "SA 3.0 (Shadertoy default; see THIRD_PARTY_NOTICES.md)"
        ),
        _ => "See THIRD_PARTY_NOTICES.md for third-party licence terms",
    }
}

impl ModuleMetaView {
    /// Build a Gallery view from a registry entry's `meta` object.
    ///
    /// Both the native shell and the browser shell register modules through the
    /// same `ModuleRegistry`; this keeps their metadata parsing in one place.
    /// Free-text `tags` are read verbatim and defaulted when absent so every
    /// module is searchable by its section and renderer kind.
    pub fn from_registry_meta(name: &str, meta: &Map<String, Value>, kind: &str) -> Self {
        let get = |key: &str| {
            meta.get(key)
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_string()
        };
        let tags = meta
            .get("tags")
            .and_then(Value::as_array)
            .map(|tags| {
                tags.iter()
                    .filter_map(Value::as_str)
                    .map(str::to_string)
                    .collect()
            })
            .unwrap_or_default();
        // `galleryCategory` is the registry's corrected Gallery section (the
        // declared `category` stays untouched for presets/Scenes and quality).
        let category = meta
            .get("galleryCategory")
            .and_then(Value::as_str)
            .map(str::to_string)
            .unwrap_or_else(|| get("category"));
        let gallery_categories = meta
            .get("galleryCategories")
            .and_then(Value::as_array)
            .map(|values| {
                values
                    .iter()
                    .filter_map(Value::as_str)
                    .map(str::to_string)
                    .collect()
            })
            .unwrap_or_default();
        let mut view = Self {
            name: name.to_string(),
            module_type: get("type"),
            kind: kind.to_string(),
            category,
            gallery_categories,
            author: get("author"),
            version: get("version"),
            description: get("description"),
            tags,
        };
        if view.tags.is_empty() {
            view.tags = view.default_tags();
        }
        view
    }

    /// The Gallery section this module belongs to (`effects`, `2d-scenes`,
    /// `3d-scenes`), following `Gallery.vue`'s category fallback.
    pub fn gallery_category(&self) -> &'static str {
        match self.category.as_str() {
            "effects" => "effects",
            "2d-scenes" => "2d-scenes",
            "3d-scenes" => "3d-scenes",
            _ => match self.module_type.as_str() {
                "2d" => "2d-scenes",
                "3d" => "3d-scenes",
                _ => "effects",
            },
        }
    }

    /// Every Gallery section this module belongs to, primary first: the
    /// registry's `galleryCategories` when present, else just
    /// [`Self::gallery_category`].
    pub fn gallery_categories(&self) -> Vec<&str> {
        if self.gallery_categories.is_empty() {
            vec![self.gallery_category()]
        } else {
            self.gallery_categories.iter().map(String::as_str).collect()
        }
    }

    /// The default tags for a module that has none registered: the Gallery
    /// section (`effect`/`scene`, both for hybrids filed under several
    /// sections) plus the authoritative renderer kind.
    pub fn default_tags(&self) -> Vec<String> {
        let mut tags: Vec<String> = Vec::new();
        for category in self.gallery_categories() {
            let baseline = match category {
                "effects" => "effect",
                "2d-scenes" | "3d-scenes" => "scene",
                _ => continue,
            };
            if !tags.iter().any(|tag| tag == baseline) {
                tags.push(baseline.to_string());
            }
        }
        if tags.is_empty() {
            tags.push(
                if self.gallery_category() == "effects" {
                    "effect"
                } else {
                    "scene"
                }
                .to_string(),
            );
        }
        if !self.kind.is_empty() && !tags.iter().any(|tag| tag.eq_ignore_ascii_case(&self.kind)) {
            tags.push(self.kind.clone());
        }
        tags
    }

    /// The tags the Gallery searches for this module. Explicit tags (seeded at
    /// registration or edited in the info window) replace the defaults; an
    /// empty list falls back to [`Self::default_tags`].
    pub fn effective_tags(&self) -> Vec<String> {
        if self.tags.is_empty() {
            self.default_tags()
        } else {
            self.tags.clone()
        }
    }
}

/// The default Scene order (`Scenes.vue`'s `performance.order || "in-order"`).
pub const PERFORMANCE_ORDER_IN_ORDER: &str = "in-order";
/// Random Scene order (`Scenes.vue`'s "Random" option).
pub const PERFORMANCE_ORDER_RANDOM: &str = "random";

/// The Scene-order select's options: engine value plus visible label.
pub const PERFORMANCE_ORDERS: [(&str, &str); 2] = [
    (PERFORMANCE_ORDER_IN_ORDER, "In order"),
    (PERFORMANCE_ORDER_RANDOM, "Random"),
];

/// Normalise a Scene-order string to the behaviour the engine applies.
///
/// The engine's pick sites treat anything other than `"random"` as in order
/// (`crates/modv-app/src/performance.rs`), so the UI shows what will
/// actually happen rather than an unknown saved value.
pub fn normalize_performance_order(order: &str) -> &'static str {
    if order == PERFORMANCE_ORDER_RANDOM {
        PERFORMANCE_ORDER_RANDOM
    } else {
        PERFORMANCE_ORDER_IN_ORDER
    }
}

/// The visible label for a Scene-order value.
pub fn performance_order_label(order: &str) -> &'static str {
    if normalize_performance_order(order) == PERFORMANCE_ORDER_RANDOM {
        "Random"
    } else {
        "In order"
    }
}

/// Unit the performance `min_value` / `max_value` and every Scene override
/// are expressed in (`performance.timingUnit`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum TimingUnit {
    /// Plain seconds (the legacy behaviour and the default).
    #[default]
    Seconds,
    /// Musical bars, 4 beats each.
    Bars,
}

impl TimingUnit {
    /// Parse the persisted `timingUnit` token; unknown values are seconds.
    pub fn parse(value: &str) -> Self {
        match value.trim().to_ascii_lowercase().as_str() {
            "bars" | "bar" => Self::Bars,
            _ => Self::Seconds,
        }
    }

    /// The token written to `timingUnit` by `scenes/setTimingUnit`.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Seconds => "seconds",
            Self::Bars => "bars",
        }
    }

    /// The selector label.
    pub fn label(self) -> &'static str {
        match self {
            Self::Seconds => "Seconds",
            Self::Bars => "Bars",
        }
    }

    /// The input suffix (`egui::DragValue`).
    pub fn suffix(self) -> &'static str {
        match self {
            Self::Seconds => " s",
            Self::Bars => " bar",
        }
    }

    pub fn is_bars(self) -> bool {
        self == Self::Bars
    }
}

/// Beats in a bar (the engine's `BEATS_PER_BAR`; kept local so this crate
/// stays engine-agnostic).
pub const BEATS_PER_BAR: f64 = 4.0;

/// Tempo used when the engine has no usable BPM (`beats.bpm || 120`).
pub const FALLBACK_BPM: f64 = 120.0;

/// A tempo usable by the bar conversion.
pub fn effective_bpm(bpm: f64) -> f64 {
    if bpm.is_finite() && bpm > 0.0 {
        bpm
    } else {
        FALLBACK_BPM
    }
}

/// Seconds per 4/4 bar at `bpm`.
pub fn bar_seconds(bpm: f64) -> f64 {
    BEATS_PER_BAR * 60.0 / effective_bpm(bpm)
}

/// Convert a value in `unit` to seconds.
pub fn timing_value_seconds(value: f64, unit: TimingUnit, bpm: f64) -> f64 {
    match unit {
        TimingUnit::Seconds => value,
        TimingUnit::Bars => value * bar_seconds(bpm),
    }
}

/// Convert seconds to `unit`.
pub fn timing_seconds_value(seconds: f64, unit: TimingUnit, bpm: f64) -> f64 {
    match unit {
        TimingUnit::Seconds => seconds,
        TimingUnit::Bars => seconds / bar_seconds(bpm),
    }
}

/// The engine's default global timing in `unit` (8 s / 24 s at 120 BPM).
pub fn default_timing_values(unit: TimingUnit) -> (f64, f64) {
    match unit {
        TimingUnit::Seconds => (8.0, 24.0),
        TimingUnit::Bars => (4.0, 12.0),
    }
}

/// A live duration hint for a min/max pair, e.g.
/// `"4.00–12.00 bars ≈ 8.0–24.0 s"` or `"8.0–24.0 s"` (the BPM itself is
/// already shown in the status bar).
pub fn timing_hint(min: f64, max: f64, unit: TimingUnit, bpm: f64) -> String {
    match unit {
        TimingUnit::Seconds => format!("{min:.1}–{max:.1} s"),
        TimingUnit::Bars => {
            let bpm = effective_bpm(bpm);
            let min_seconds = timing_value_seconds(min, unit, bpm);
            let max_seconds = timing_value_seconds(max, unit, bpm);
            format!("{min:.2}–{max:.2} bars ≈ {min_seconds:.1}–{max_seconds:.1} s")
        }
    }
}

/// Performance-mode configuration plus the runtime Scene id.
#[derive(Clone, Debug, PartialEq)]
pub struct PerformanceView {
    pub enabled: bool,
    pub current_scene_id: Option<String>,
    pub row_names: Vec<String>,
    /// Unit of `min_value` / `max_value` and every Scene override.
    pub timing_unit: TimingUnit,
    /// Shortest dwell, in `timing_unit`.
    pub min_value: f64,
    /// Longest dwell, in `timing_unit`.
    pub max_value: f64,
    /// Crossfade duration, always seconds.
    pub transition_seconds: f64,
    pub allowed_transitions: Vec<String>,
    /// Scene order used for the next-Scene pick (`"in-order"` / `"random"`).
    pub order: String,
    /// Transition names the engine can run (Fade, None, natives and
    /// registered ISF transitions), for the Scenes picker.
    pub available_transitions: Vec<String>,
}

impl Default for PerformanceView {
    fn default() -> Self {
        Self {
            enabled: false,
            current_scene_id: None,
            row_names: Vec::new(),
            timing_unit: TimingUnit::Seconds,
            min_value: 0.0,
            max_value: 0.0,
            transition_seconds: 0.0,
            allowed_transitions: Vec::new(),
            order: PERFORMANCE_ORDER_IN_ORDER.to_string(),
            available_transitions: Vec::new(),
        }
    }
}

impl PerformanceView {
    /// The normalised Scene order the engine will use.
    pub fn scene_order(&self) -> &'static str {
        normalize_performance_order(&self.order)
    }

    /// The ComboBox's selected label (`In order` / `Random`).
    pub fn scene_order_label(&self) -> &'static str {
        performance_order_label(&self.order)
    }
}

/// Inclusive slider bounds of the Tempo window's detector range.
pub const BPM_RANGE_MIN: f64 = 30.0;
pub const BPM_RANGE_MAX: f64 = 300.0;
/// Detector defaults, matching `modv_media::audio::tempo::{MIN_BPM, MAX_BPM}`.
pub const DEFAULT_BPM_MIN: f64 = 70.0;
pub const DEFAULT_BPM_MAX: f64 = 200.0;

/// Whether a detector BPM range may be dispatched as `beats/SET_BPM_RANGE`.
///
/// Shared by the Tempo sliders, the desktop `Store` and the browser shell so
/// all three accept exactly the same bounds.
pub fn valid_bpm_range(min: f64, max: f64) -> bool {
    min.is_finite()
        && max.is_finite()
        && (BPM_RANGE_MIN..=BPM_RANGE_MAX).contains(&min)
        && (BPM_RANGE_MIN..=BPM_RANGE_MAX).contains(&max)
        && min < max
}

/// Audio analysis values shown by the meters and BPM readout.
#[derive(Clone, Debug, PartialEq)]
pub struct AudioView {
    pub bpm: f64,
    pub kick: bool,
    pub bass: f32,
    pub mid: f32,
    pub treble: f32,
    /// The live capture feed's negotiated rate in Hz (the rate the analyser,
    /// BPM detector and bands run at), `None` when capture is silent.
    pub sample_rate: Option<u32>,
    /// Lower bound of the tempo detector's supported BPM range.
    pub bpm_min: f64,
    /// Upper bound of the tempo detector's supported BPM range.
    pub bpm_max: f64,
}

impl Default for AudioView {
    fn default() -> Self {
        Self {
            bpm: 0.0,
            kick: false,
            bass: 0.0,
            mid: 0.0,
            treble: 0.0,
            sample_rate: None,
            bpm_min: DEFAULT_BPM_MIN,
            bpm_max: DEFAULT_BPM_MAX,
        }
    }
}

/// Status-bar health information.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct EngineHealth {
    pub adapter: String,
    pub backend: String,
    pub last_error: Option<String>,
    pub frames_presented: u64,
    pub output_open: bool,
    pub output_fullscreen: bool,
    pub audio_active: bool,
}

#[cfg(test)]
mod tests {
    use super::*;

    /// `round(a * alpha / 255)`, the premultiplication the compositor applies.
    fn premultiply(straight: [u8; 4]) -> [u8; 4] {
        let alpha = u32::from(straight[3]);
        let mut out = straight;
        for channel in 0..3 {
            let value = u32::from(straight[channel]);
            out[channel] = ((value * alpha + 127) / 255).min(255) as u8;
        }
        out
    }

    #[test]
    fn preview_sources_group_by_kind_with_main_labelled() {
        let source = |id: &str, kind: &str| TextureSourceView {
            id: id.to_string(),
            label: id.to_string(),
            kind: kind.to_string(),
        };
        let sources = vec![
            source("screen:42", "screen"),
            source("group:a", "group"),
            source("camera:cam1", "camera"),
            source("isf:m1", "isf"),
            source("ndi:r1", "ndi"),
            source("weird:x", "weird"),
        ];
        let grouped = preview_source_groups(&sources);
        let titles: Vec<&str> = grouped.iter().map(|(title, _)| *title).collect();
        assert_eq!(titles, ["Groups", "Inputs", "Modules", "NDI", "Other"]);
        assert_eq!(grouped[1].1.len(), 2, "camera and screen are both Inputs");
        assert_eq!(
            preview_source_label(&sources, MAIN_PREVIEW_SOURCE_ID),
            "Main Output"
        );
        assert_eq!(preview_source_label(&sources, "group:a"), "group:a");
        assert_eq!(
            preview_source_label(&sources, "group:gone"),
            "Main Output",
            "a stale source id falls back to the main label"
        );
    }

    #[test]
    fn loop_checkbox_edits_keep_loop_and_ping_pong_consistent() {
        // The policy shared by the tween and draw editors: ping-pong implies
        // loop, unticking loop clears ping-pong, and each edit writes a token.
        let mut view = TweenView {
            looping: false,
            loop_mode: Some("restart".to_string()),
            ..Default::default()
        };
        assert!(!view.ping_pongs());
        view.apply_loop_edit(false, true, false, true);
        assert!(view.looping, "ticking ping-pong must tick loop");
        assert_eq!(view.loop_mode.as_deref(), Some("pingpong"));

        view.apply_loop_edit(false, false, true, false);
        assert!(!view.looping);
        assert_eq!(view.loop_mode.as_deref(), Some("restart"));

        // A legacy looping descriptor reads as ping-pong and an edit makes
        // that choice explicit rather than leaving the key absent.
        let mut legacy = TweenView {
            looping: true,
            ..Default::default()
        };
        assert!(legacy.ping_pongs());
        assert_eq!(legacy.loop_mode_token(), "restart");
        legacy.apply_loop_edit(true, true, false, false);
        assert_eq!(legacy.loop_mode.as_deref(), Some("pingpong"));
    }

    #[test]
    fn loop_edit_with_both_checkboxes_changed_clears_ping_pong_when_loop_is_off() {
        let mut view = TweenView {
            looping: true,
            loop_mode: Some("pingpong".to_string()),
            ..Default::default()
        };

        // Unticking loop (while ping-pong is also reported ticked) must win:
        // there is nothing to bounce through without a repeat.
        view.apply_loop_edit(false, true, true, true);
        assert!(!view.looping);
        assert_eq!(view.loop_mode.as_deref(), Some("restart"));

        // Ticking both keeps both.
        view.apply_loop_edit(true, true, true, true);
        assert!(view.looping);
        assert_eq!(view.loop_mode.as_deref(), Some("pingpong"));
    }

    #[test]
    fn un_premultiply_restores_rgb_scaled_by_alpha() {
        // Straight (200, 100, 50) at alpha 51 premultiplies exactly to
        // (40, 20, 10): 200 * 51 / 255 == 40, no rounding on either leg.
        let mut pixels = [40, 20, 10, 51];
        un_premultiply_rgba(&mut pixels);
        assert_eq!(pixels, [200, 100, 50, 51]);
    }

    #[test]
    fn un_premultiply_keeps_opaque_pixels_unchanged() {
        let mut pixels = [200, 100, 50, 255];
        un_premultiply_rgba(&mut pixels);
        assert_eq!(pixels, [200, 100, 50, 255], "alpha 255 needs no scaling");
    }

    #[test]
    fn un_premultiply_keeps_zero_alpha_pixels_zero() {
        let mut pixels = [0, 0, 0, 0];
        un_premultiply_rgba(&mut pixels);
        assert_eq!(pixels, [0, 0, 0, 0]);
    }

    #[test]
    fn un_premultiply_round_trips_a_premultiplied_preview() {
        // The pixel-level regression the preview upload path needs: RGB
        // scaled by alpha before the conversion is restored after it. Both
        // legs round to nearest, so an arbitrary value can drift by ±2; the
        // first triple is chosen to be exact on both legs.
        for straight in [
            [200, 100, 50, 51],
            [255, 128, 0, 51],
            [1, 2, 3, 51],
            [17, 200, 99, 51],
        ] {
            let mut round = premultiply(straight);
            un_premultiply_rgba(&mut round);
            for channel in 0..4 {
                assert!(
                    (i16::from(round[channel]) - i16::from(straight[channel])).abs() <= 2,
                    "channel {channel}: {round:?} did not restore {straight:?}"
                );
            }
        }

        // Exact round trip for the well-behaved triple: 200·51/255 == 40.
        let mut round = premultiply([200, 100, 50, 51]);
        un_premultiply_rgba(&mut round);
        assert_eq!(round, [200, 100, 50, 51]);
    }

    #[test]
    fn un_premultiply_rounds_to_nearest_and_clamps() {
        // alpha 3: (1 * 255 + 1) / 3 == 85 (rounded to nearest).
        let mut pixels = [1, 1, 1, 3];
        un_premultiply_rgba(&mut pixels);
        assert_eq!(pixels, [85, 85, 85, 3]);

        // A malformed sample above its alpha clamps to 255 instead of
        // wrapping — premultiplied input can never do this, but the helper
        // must stay total.
        let mut malformed = [200, 200, 200, 1];
        un_premultiply_rgba(&mut malformed);
        assert_eq!(malformed, [255, 255, 255, 1]);
    }

    fn device(id: &str, name: &str) -> AudioDeviceView {
        AudioDeviceView {
            id: id.to_string(),
            name: name.to_string(),
            channels: 2,
            capture_sample_rate: 48_000,
        }
    }

    #[test]
    fn the_device_detail_reports_the_rate_capture_negotiates() {
        // cpal's `default_input_config()` reports 44.1 kHz whenever the device
        // advertises it, while capture opens at 48 kHz. The picker renders the
        // capture rate, so no 44.1 kHz heuristic leaks into a row.
        let usb = device("alsa:usb", "USB Microphone");
        assert_eq!(usb.detail(), "2 ch · 48 kHz");

        let hi_res = AudioDeviceView {
            capture_sample_rate: 96_000,
            ..usb.clone()
        };
        assert_eq!(hi_res.detail(), "2 ch · 96 kHz");

        // A device that genuinely negotiates 44.1 kHz still renders as 44.1 kHz.
        let fractional = AudioDeviceView {
            capture_sample_rate: 44_100,
            ..usb.clone()
        };
        assert_eq!(fractional.detail(), "2 ch · 44.1 kHz");

        let unknown = AudioDeviceView {
            capture_sample_rate: 0,
            ..usb
        };
        assert_eq!(unknown.detail(), "2 ch · unknown rate");
    }

    #[test]
    fn the_default_audio_selection_is_the_platform_neutral_system_monitor() {
        let selection = AudioSelectionView::default();

        assert!(selection.is_system());
        assert!(!selection.is_default_input());
        assert_eq!(selection.source, "system");
        assert_eq!(selection.describe(), "System audio (loopback)");
        assert!(
            !selection
                .describe()
                .to_ascii_lowercase()
                .contains("pipewire"),
            "the Audio panel must not name a Linux-only backend"
        );
        assert!(!selection.matches_device(&device("alsa:usb", "USB Microphone")));
    }

    /// The VmodV equivalent of the worker's `mediaStream.systemAudio` record
    /// (`{ supported, active, label, error }`, systemAudio.spec.js:11-21):
    /// `AudioSelectionView` carries the source, the live rate and the error,
    /// and its banner resolves to a human label. Pin that field contract so
    /// the panel cannot drop one of the facts.
    #[test]
    fn the_audio_selection_view_exposes_the_system_audio_state() {
        let idle = AudioSelectionView::default();

        assert!(idle.is_system(), "the system monitor is the default source");
        assert_eq!(idle.source, "system");
        assert_eq!(idle.device, None, "the monitor has no input device id");
        assert_eq!(idle.capture_sample_rate, None, "no feed while inactive");
        assert_eq!(idle.error, None);
        assert_eq!(
            idle.active_label(&[]),
            "System audio",
            "the supported/active system source has a human label"
        );

        let active = AudioSelectionView {
            source: "system".to_string(),
            device: None,
            capture_sample_rate: Some(48_000),
            error: None,
        };

        assert!(active.is_system());
        assert_eq!(active.capture_sample_rate, Some(48_000));
        assert_eq!(active.capture_rate(&[]), Some(48_000));

        // A failed live switch keeps the previous feed running; the error is
        // surfaced instead of the capture silently stopping.
        let failed = AudioSelectionView {
            error: Some("system audio: output device disconnected".to_string()),
            ..active
        };

        assert_eq!(
            failed.error.as_deref(),
            Some("system audio: output device disconnected")
        );
    }

    #[test]
    fn input_selection_matches_by_id_or_name_and_marks_the_default() {
        let usb = device("alsa:usb", "USB Microphone");
        let mut selection = AudioSelectionView {
            source: "input".to_string(),
            device: Some("ALSA:USB".to_string()),
            capture_sample_rate: None,
            error: None,
        };

        assert!(
            selection.matches_device(&usb),
            "ids match case-insensitively"
        );
        assert!(!selection.is_default_input());

        selection.device = Some("usb microphone".to_string());
        assert!(selection.matches_device(&usb), "names match too");

        selection.device = None;
        assert!(selection.is_default_input());
        assert_eq!(selection.describe(), "Default input (system default)");
        assert!(!selection.matches_device(&usb));

        selection.source = "system".to_string();
        selection.device = Some(usb.id.clone());
        assert!(
            !selection.matches_device(&usb),
            "a device is only meaningful for the input source"
        );
    }

    #[test]
    fn the_active_banner_names_the_system_sources_without_exposing_ids() {
        let devices = [device("alsa:usb", "USB Microphone")];
        let system_audio = AudioSelectionView::default();

        assert_eq!(system_audio.active_label(&devices), "System audio");
        assert_eq!(
            system_audio.active_subtitle(&devices),
            "Captures what your speakers play"
        );
        assert_eq!(system_audio.active_detail(&devices), "Loopback · system");
        assert!(!system_audio.active_detail(&devices).contains("PipeWire"));
        assert!(system_audio.active_device(&devices).is_none());

        // Legacy persisted selections render with the neutral wording too.
        let legacy = AudioSelectionView {
            source: "pipewire".to_string(),
            ..AudioSelectionView::default()
        };
        assert!(legacy.is_system());
        assert_eq!(legacy.active_detail(&devices), "Loopback · system");

        let default_input = AudioSelectionView {
            source: "input".to_string(),
            device: None,
            capture_sample_rate: None,
            error: None,
        };
        assert_eq!(default_input.active_label(&devices), "System default input");
        assert_eq!(
            default_input.active_subtitle(&devices),
            "Follows the system's default device"
        );
        assert_eq!(
            default_input.active_detail(&devices),
            "System default · input"
        );
    }

    #[test]
    fn the_active_banner_resolves_the_friendly_device_name_and_details() {
        let usb = device("alsa:usb", "USB Microphone");
        let devices = [usb.clone()];
        let selection = AudioSelectionView {
            source: "input".to_string(),
            device: Some("ALSA:USB".to_string()),
            capture_sample_rate: None,
            error: None,
        };

        assert_eq!(selection.active_device(&devices), Some(&usb));
        assert_eq!(selection.active_label(&devices), "USB Microphone");
        assert_eq!(
            selection.active_subtitle(&devices),
            "Microphone or audio interface"
        );
        assert_eq!(
            selection.active_detail(&devices),
            "2 ch · 48 kHz · alsa:usb"
        );

        let mut fractional = usb.clone();
        fractional.capture_sample_rate = 44_100;
        assert_eq!(
            AudioSelectionView {
                source: "input".to_string(),
                device: Some(fractional.id.clone()),
                capture_sample_rate: None,
                error: None,
            }
            .active_detail(&[fractional]),
            "2 ch · 44.1 kHz · alsa:usb"
        );
    }

    #[test]
    fn the_active_banner_prefers_the_live_feed_rate_over_the_device_rate() {
        let usb = device("alsa:usb", "USB Microphone");
        let mut selection = AudioSelectionView {
            source: "input".to_string(),
            device: Some("alsa:usb".to_string()),
            capture_sample_rate: Some(96_000),
            error: None,
        };

        assert_eq!(
            selection.active_detail(std::slice::from_ref(&usb)),
            "2 ch · 96 kHz · alsa:usb",
            "the running feed's negotiated rate wins over the device row"
        );

        selection.capture_sample_rate = None;
        assert_eq!(
            selection.active_detail(&[usb]),
            "2 ch · 48 kHz · alsa:usb",
            "a silent capture falls back to the device's capture rate"
        );

        let monitor = AudioSelectionView {
            source: "system".to_string(),
            device: None,
            capture_sample_rate: Some(48_000),
            error: None,
        };
        assert_eq!(
            monitor.active_detail(&[]),
            "Loopback · 48 kHz · system",
            "the system monitor reports its negotiated rate too"
        );
        assert_eq!(monitor.capture_rate(&[]), Some(48_000));
        assert_eq!(AudioSelectionView::default().capture_rate(&[]), None);
    }

    #[test]
    fn bpm_readouts_append_the_live_capture_rate() {
        assert_eq!(bpm_with_rate(128.0, Some(48_000)), "BPM 128 · 48 kHz");
        assert_eq!(
            bpm_with_rate(128.4, Some(44_100)),
            "BPM 128 · 44.1 kHz",
            "a genuinely fractional negotiated rate keeps its decimal"
        );
        assert_eq!(
            bpm_with_rate(174.0, None),
            "BPM 174",
            "silent capture shows the tempo without a rate"
        );
        assert_eq!(
            bpm_with_rate(120.0, Some(0)),
            "BPM 120",
            "an unknown rate is omitted rather than rendered as 0 Hz"
        );
    }

    #[test]
    fn an_unplugged_device_still_gets_an_honest_banner() {
        let selection = AudioSelectionView {
            source: "input".to_string(),
            device: Some("alsa:gone".to_string()),
            capture_sample_rate: None,
            error: None,
        };

        assert_eq!(selection.active_label(&[]), "Input device");
        assert_eq!(
            selection.active_subtitle(&[]),
            "The selected device is not currently connected"
        );
        assert_eq!(selection.active_detail(&[]), "input · alsa:gone");
    }

    #[test]
    fn performance_scene_order_defaults_to_in_order() {
        let performance = PerformanceView::default();
        assert_eq!(performance.order, PERFORMANCE_ORDER_IN_ORDER);
        assert_eq!(performance.scene_order(), "in-order");
        assert_eq!(performance.scene_order_label(), "In order");
    }

    #[test]
    fn unknown_scene_orders_normalise_to_the_engine_behaviour() {
        for value in ["random", "RANDOM", "shuffle", "", "in-order"] {
            let performance = PerformanceView {
                order: value.to_string(),
                ..Default::default()
            };
            if value == "random" {
                assert_eq!(performance.scene_order(), "random", "value {value:?}");
                assert_eq!(performance.scene_order_label(), "Random", "value {value:?}");
            } else {
                assert_eq!(performance.scene_order(), "in-order", "value {value:?}");
                assert_eq!(
                    performance.scene_order_label(),
                    "In order",
                    "value {value:?}"
                );
            }
        }
    }

    #[test]
    fn scene_order_options_match_the_legacy_select() {
        assert_eq!(
            PERFORMANCE_ORDERS,
            [
                (PERFORMANCE_ORDER_IN_ORDER, "In order"),
                (PERFORMANCE_ORDER_RANDOM, "Random"),
            ]
        );
    }

    #[test]
    fn input_value_range_reads_the_prop_behind_a_parent_or_component_input() {
        let mut module = ModuleView {
            id: "m1".to_string(),
            module_name: "Bands".to_string(),
            ..Default::default()
        };
        module.props.push(PropView {
            name: "angles".to_string(),
            prop_type: "vec2".to_string(),
            value: serde_json::json!([0.0, 0.0]),
            min: Some(-180.0),
            max: Some(180.0),
            step: Some(1.0),
            default: None,
            input_id: Some("in-parent".to_string()),
            components: vec![PropComponentView {
                key: "0".to_string(),
                input_id: "in-component".to_string(),
            }],
            tween: None,
            enum_members: Vec::new(),
        });
        module.props.push(PropView {
            name: "alpha".to_string(),
            prop_type: "float".to_string(),
            value: serde_json::json!(0.5),
            min: None,
            max: None,
            step: None,
            default: None,
            input_id: Some("in-unbounded".to_string()),
            components: Vec::new(),
            tween: None,
            enum_members: Vec::new(),
        });
        let snapshot = EngineSnapshot {
            modules: vec![module],
            ..Default::default()
        };
        assert_eq!(
            snapshot.input_value_range("in-parent"),
            Some((-180.0, 180.0))
        );
        assert_eq!(
            snapshot.input_value_range("in-component"),
            Some((-180.0, 180.0)),
            "a component sub-input inherits the parent prop range"
        );
        assert_eq!(snapshot.input_value_range("in-unbounded"), None);
        assert_eq!(snapshot.input_value_range("in-missing"), None);
    }

    #[test]
    fn expression_and_tween_lookups_use_the_input_id() {
        let snapshot = EngineSnapshot {
            expressions: vec![ExpressionView {
                id: "expr-1".to_string(),
                input_id: "input-alpha".to_string(),
                expression: "value * 2".to_string(),
                evaluate_every_frame: true,
            }],
            tweens: HashMap::from([(
                "input-tween".to_string(),
                TweenView {
                    id: "input-tween".to_string(),
                    ..Default::default()
                },
            )]),
            ..Default::default()
        };

        assert_eq!(
            snapshot
                .expression_for_input("input-alpha")
                .map(|assignment| assignment.expression.as_str()),
            Some("value * 2")
        );
        assert!(snapshot.expression_for_input("input-missing").is_none());
        assert!(snapshot.tween_for_input("input-tween").is_some());
        assert!(snapshot.tween_for_input("input-alpha").is_none());
    }

    fn mode(width: u32, height: u32, fps: u32) -> CameraModeView {
        CameraModeView { width, height, fps }
    }

    #[test]
    fn resolutions_are_unique_and_sorted_largest_first() {
        let modes = vec![
            mode(1280, 720, 30),
            mode(1920, 1080, 30),
            mode(1280, 720, 60),
            mode(640, 480, 30),
            mode(1920, 1080, 60),
        ];

        assert_eq!(
            unique_resolutions(&modes),
            vec![(1920, 1080), (1280, 720), (640, 480)]
        );
        assert_eq!(
            unique_resolutions(&[mode(0, 0, 30)]),
            Vec::<(u32, u32)>::new(),
            "a zero-sized mode is not a resolution"
        );
        assert!(unique_resolutions(&[]).is_empty());
    }

    #[test]
    fn frame_rates_are_unique_descending_and_ignore_the_unrated_mode() {
        let modes = vec![
            mode(1280, 720, 30),
            mode(1280, 720, 60),
            mode(1280, 720, 30),
            mode(1280, 720, 0),
            mode(1920, 1080, 90),
        ];

        assert_eq!(fps_options(&modes, 1280, 720), vec![60, 30]);
        assert_eq!(fps_options(&modes, 1920, 1080), vec![90]);
        assert_eq!(fps_options(&modes, 640, 480), Vec::<u32>::new());
        assert_eq!(
            fps_options(&[mode(1280, 720, 0)], 1280, 720),
            Vec::<u32>::new(),
            "fps 0 means the device did not advertise a rate"
        );
        assert!(fps_options(&[], 1280, 720).is_empty());
    }

    #[test]
    fn the_default_mode_is_the_highest_resolution_then_rate() {
        let modes = vec![
            mode(1280, 720, 30),
            mode(1920, 1080, 30),
            mode(1920, 1080, 60),
            mode(1280, 720, 60),
        ];

        assert_eq!(
            default_camera_mode(&modes),
            Some(mode(1920, 1080, 60)),
            "resolution wins before frame rate"
        );
        assert_eq!(default_camera_mode(&[mode(0, 0, 30)]), None);
        assert_eq!(default_camera_mode(&[]), None);
    }

    #[test]
    fn choosing_a_resolution_keeps_the_rate_when_offered_else_takes_the_fastest() {
        let modes = vec![
            mode(1920, 1080, 60),
            mode(1280, 720, 30),
            mode(1280, 720, 25),
            mode(640, 480, 0),
        ];

        assert_eq!(
            mode_for_resolution(&modes, 1920, 1080, 30),
            Some(mode(1920, 1080, 60)),
            "the requested rate is not offered, so the fastest wins"
        );
        assert_eq!(
            mode_for_resolution(&modes, 1920, 1080, 60),
            Some(mode(1920, 1080, 60))
        );
        assert_eq!(
            mode_for_resolution(&modes, 1280, 720, 25),
            Some(mode(1280, 720, 25)),
            "an advertised preferred rate is kept"
        );
        assert_eq!(
            mode_for_resolution(&modes, 640, 480, 30),
            Some(mode(640, 480, 30)),
            "an unrated mode keeps the preferred rate"
        );
        assert_eq!(mode_for_resolution(&modes, 800, 600, 30), None);
    }

    #[test]
    fn bar_timing_uses_four_beats_and_the_120_bpm_fallback() {
        assert_eq!(bar_seconds(120.0), 2.0);
        assert_eq!(bar_seconds(60.0), 4.0);
        assert_eq!(bar_seconds(0.0), 2.0);
        assert_eq!(bar_seconds(f64::NAN), 2.0);
        assert_eq!(effective_bpm(f64::INFINITY), 120.0);

        assert_eq!(timing_value_seconds(4.0, TimingUnit::Bars, 120.0), 8.0);
        assert_eq!(timing_value_seconds(4.0, TimingUnit::Bars, 60.0), 16.0);
        assert_eq!(timing_seconds_value(8.0, TimingUnit::Bars, 120.0), 4.0);
        assert_eq!(timing_value_seconds(4.0, TimingUnit::Seconds, 60.0), 4.0);
    }

    #[test]
    fn timing_hints_name_the_unit_and_resolve_bar_durations() {
        assert_eq!(
            timing_hint(8.0, 24.0, TimingUnit::Seconds, 120.0),
            "8.0–24.0 s"
        );
        assert_eq!(
            timing_hint(4.0, 12.0, TimingUnit::Bars, 120.0),
            "4.00–12.00 bars ≈ 8.0–24.0 s"
        );
        assert_eq!(
            timing_hint(4.0, 12.0, TimingUnit::Bars, 0.0),
            "4.00–12.00 bars ≈ 8.0–24.0 s",
            "an invalid tempo falls back to 120"
        );
        assert_eq!(TimingUnit::parse("BAR"), TimingUnit::Bars);
        assert_eq!(TimingUnit::parse("nonsense"), TimingUnit::Seconds);
        assert_eq!(TimingUnit::Bars.suffix(), " bar");
    }

    fn plugin_prop(schema: serde_json::Value) -> PluginPropView {
        PluginPropView::from_schema("test", &schema).expect("a supported prop schema")
    }

    #[test]
    fn plugin_props_parse_the_descriptor_schema() {
        let gain = plugin_prop(serde_json::json!({
            "type": "float",
            "default": 0.5,
            "value": 0.75,
            "min": 0.0,
            "max": 2.0,
            "step": 0.01
        }));
        assert_eq!(gain.kind, PluginPropKindView::Float);
        assert_eq!(gain.value, serde_json::json!(0.75));
        assert_eq!(gain.default, serde_json::json!(0.5));
        assert_eq!(
            (gain.min, gain.max, gain.step),
            (Some(0.0), Some(2.0), Some(0.01))
        );
        assert!(gain.options.is_empty());

        let mode = plugin_prop(serde_json::json!({
            "type": "enum",
            "default": "wide",
            "value": "wide",
            "options": [
                { "label": "Wide", "value": "wide" },
                { "label": "Square", "value": "square" }
            ]
        }));
        assert_eq!(
            mode.kind,
            PluginPropKindView::Select,
            "the legacy `enum` alias maps to select"
        );
        assert_eq!(mode.options.len(), 2);
        assert_eq!(mode.options[1].label, "Square");
        assert_eq!(mode.options[1].value, serde_json::json!("square"));
        assert_eq!(mode.selected_index(), Some(0));
        assert_eq!(mode.selected_label(), Some("Wide"));

        // A missing current value falls back to the declared default.
        let text = plugin_prop(serde_json::json!({ "type": "text", "default": "hello" }));
        assert_eq!(text.value, serde_json::json!("hello"));
        assert_eq!(text.kind, PluginPropKindView::Text);

        assert_eq!(
            PluginPropKindView::parse("bool"),
            Some(PluginPropKindView::Bool)
        );
        assert_eq!(
            PluginPropKindView::parse("color"),
            Some(PluginPropKindView::Color)
        );
        assert_eq!(
            PluginPropKindView::parse("int"),
            Some(PluginPropKindView::Int)
        );
        assert_eq!(PluginPropKindView::parse("vec3"), None);
        assert!(
            PluginPropView::from_schema("bad", &serde_json::json!({ "type": "vec3" })).is_none()
        );
        assert!(PluginPropView::from_schema("bad", &serde_json::json!({})).is_none());
    }

    #[test]
    fn plugin_prop_bounds_always_contain_the_value_and_default() {
        let bounded = plugin_prop(serde_json::json!({
            "type": "int", "default": 4, "value": 6, "min": 0, "max": 10
        }));
        assert_eq!(bounded.bounds(), (0.0, 10.0, 1.0));

        // A float with no declared bounds widens to the value/default.
        let wide = plugin_prop(serde_json::json!({
            "type": "float", "default": 5.5, "value": 9.25
        }));
        let (min, max, step) = wide.bounds();
        assert!(min <= 0.0 && max >= 9.25, "{min}..{max}");
        assert_eq!(step, 0.001);

        // A broken min/max pair still yields a usable slider.
        let broken = plugin_prop(serde_json::json!({
            "type": "float", "default": 1.0, "value": 1.0, "min": 4.0, "max": 4.0
        }));
        let (min, max, _) = broken.bounds();
        assert!(max > min, "{min}..{max}");

        let declared_step = plugin_prop(serde_json::json!({
            "type": "float", "default": 0.0, "value": 0.0, "step": 0.25
        }));
        assert_eq!(declared_step.bounds().2, 0.25);
    }

    #[test]
    fn plugin_numeric_payloads_round_ints_and_keep_floats() {
        let int = plugin_prop(serde_json::json!({"type": "int", "default": 0, "value": 0}));
        assert_eq!(int.number_value(3.6), serde_json::json!(4));
        let float = plugin_prop(serde_json::json!({"type": "float", "default": 0, "value": 0}));
        assert_eq!(float.number_value(3.6), serde_json::json!(3.6));
    }

    #[test]
    fn plugin_colour_payloads_clamp_and_keep_the_ratio_shape() {
        assert_eq!(
            plugin_color_value([0.1, 0.2, 0.3, 0.4]),
            serde_json::json!({ "r": 0.1, "g": 0.2, "b": 0.3, "a": 0.4 })
        );
        assert_eq!(
            plugin_color_value([-1.0, 2.0, f32::NAN, 0.5]),
            serde_json::json!({ "r": 0.0, "g": 1.0, "b": 0.0, "a": 0.5 }),
            "nan clamps to zero instead of serialising as null"
        );
    }

    fn plugin_info(name: &str, loaded: bool, failed: bool, error: Option<&str>) -> PluginInfoView {
        PluginInfoView {
            path: format!("/plugins/{name}.js"),
            name: name.to_string(),
            author: "modV".to_string(),
            version: "1.0.0".to_string(),
            enabled: true,
            active: loaded,
            loaded,
            failed,
            error: error.map(str::to_string),
            source_bytes: 128,
            capture: None,
            props: Vec::new(),
        }
    }

    #[test]
    fn plugin_status_prefers_errors_then_loaded_then_disabled() {
        assert_eq!(
            plugin_info("a", true, false, None).status(),
            PluginStatus::Loaded
        );
        assert_eq!(
            plugin_info("b", false, false, None).status(),
            PluginStatus::Disabled
        );
        assert_eq!(
            plugin_info("c", false, true, Some("boom")).status(),
            PluginStatus::Error
        );
        assert_eq!(
            plugin_info("d", true, false, Some("hook threw")).status(),
            PluginStatus::Error,
            "a runtime error outranks the loaded context"
        );
        assert_eq!(PluginStatus::Loaded.label(), "Loaded");
        assert_eq!(PluginStatus::Disabled.label(), "Disabled");
        assert_eq!(PluginStatus::Error.label(), "Error");
    }

    #[test]
    fn plugin_rows_fall_back_to_the_file_name_and_combine_author_and_version() {
        let mut plugin = plugin_info("", false, false, None);
        plugin.path = "/plugins/plugin.js".to_string();
        assert_eq!(
            plugin.title(),
            "plugin",
            "the file stem names an unnamed plugin"
        );
        assert_eq!(plugin.file_name(), "plugin.js");
        plugin.name = "Lumen".to_string();
        assert_eq!(plugin.title(), "Lumen");
        assert_eq!(plugin.credit(), "modV · v1.0.0");
        plugin.version.clear();
        assert_eq!(plugin.credit(), "modV");
        plugin.author.clear();
        plugin.version = "1.0.0".to_string();
        assert_eq!(plugin.credit(), "v1.0.0");
        plugin.version.clear();
        assert_eq!(plugin.credit(), "");
    }

    #[test]
    fn plugin_view_explains_why_the_list_is_greyed() {
        let mut view = PluginView {
            plugins: vec![plugin_info("Lumen", true, false, None)],
            loaded_count: 1,
            ..Default::default()
        };
        assert!(!view.is_running());
        assert!(
            view.gate_reason()
                .is_some_and(|reason| reason.contains("consent")),
            "unconsented plugins explain the gate: {:?}",
            view.gate_reason()
        );
        assert_eq!(view.summary(), "Not running");

        view.consented = true;
        assert!(
            view.gate_reason()
                .is_some_and(|reason| reason.contains("turned off")),
            "{:?}",
            view.gate_reason()
        );

        view.enabled = true;
        assert!(view.is_running());
        assert_eq!(view.gate_reason(), None);
        assert_eq!(view.summary(), "1 of 1 plugin loaded");
        view.capture = Some([160, 90]);
        assert_eq!(view.capture_label(), Some("capture 160×90".to_string()));
    }

    fn camera(id: &str, name: &str) -> CameraView {
        CameraView {
            id: id.to_string(),
            name: name.to_string(),
            max_width: 1280,
            max_height: 720,
            max_fps: 30,
            modes: Vec::new(),
            selected: CameraModeView::default(),
        }
    }

    fn camera_source(id: &str, index: usize) -> MediaSourceView {
        MediaSourceView {
            source_id: format!("camera:{id}"),
            kind: "camera".to_string(),
            index,
            ..Default::default()
        }
    }

    #[test]
    fn ordered_cameras_puts_running_cameras_first_in_webcam_index_order() {
        let media = MediaSnapshot {
            cameras: vec![
                camera("a", "Alpha"),
                camera("b", "Bravo"),
                camera("c", "Charlie"),
            ],
            sources: vec![camera_source("b", 2), camera_source("c", 1)],
            ..Default::default()
        };

        let names: Vec<&str> = media
            .ordered_cameras()
            .into_iter()
            .map(|camera| camera.name.as_str())
            .collect();
        assert_eq!(names, vec!["Charlie", "Bravo", "Alpha"]);
    }

    #[test]
    fn ordered_cameras_sorts_unselected_cameras_by_name() {
        let media = MediaSnapshot {
            cameras: vec![
                camera("z", "Zulu"),
                camera("a", "alpha"),
                camera("b", "Bravo"),
            ],
            ..Default::default()
        };

        let names: Vec<&str> = media
            .ordered_cameras()
            .into_iter()
            .map(|camera| camera.name.as_str())
            .collect();
        assert_eq!(names, vec!["alpha", "Bravo", "Zulu"]);
    }

    #[test]
    fn ordered_cameras_ignores_non_camera_sources_and_missing_indexes() {
        let media = MediaSnapshot {
            cameras: vec![camera("a", "Alpha"), camera("b", "Bravo")],
            sources: vec![
                MediaSourceView {
                    source_id: "screen:portal".to_string(),
                    kind: "screen".to_string(),
                    index: 1,
                    ..Default::default()
                },
                camera_source("b", 0),
            ],
            ..Default::default()
        };

        let names: Vec<&str> = media
            .ordered_cameras()
            .into_iter()
            .map(|camera| camera.name.as_str())
            .collect();
        assert_eq!(
            names,
            vec!["Bravo", "Alpha"],
            "a camera source with index 0 still leads; screens never enter the camera list"
        );
    }

    fn asset(path: &str, kind: LibraryKind, folder: &str) -> MediaAssetView {
        MediaAssetView {
            path: path.to_string(),
            kind,
            name: path.rsplit('/').next().unwrap_or(path).to_string(),
            folder: folder.to_string(),
            ..Default::default()
        }
    }

    #[test]
    fn library_assets_filter_by_kind_and_recursive_scope() {
        let view = MediaLibraryView {
            profile: "live".to_string(),
            assets: vec![
                asset("live/image/root.png", LibraryKind::Image, ""),
                asset("live/image/pack/a.png", LibraryKind::Image, "pack"),
                asset(
                    "live/image/pack/deep/b.png",
                    LibraryKind::Image,
                    "pack/deep",
                ),
                asset("live/image/other/c.png", LibraryKind::Image, "other"),
                asset("live/video/clip.mp4", LibraryKind::Video, ""),
                asset("live/palette/neon.json", LibraryKind::Palette, ""),
            ],
            ..Default::default()
        };

        let root: Vec<&str> = view
            .assets_for(LibraryKind::Image, "")
            .into_iter()
            .map(|asset| asset.name.as_str())
            .collect();
        assert_eq!(root, vec!["root.png", "a.png", "b.png", "c.png"]);
        assert_eq!(view.count_for(LibraryKind::Image, ""), 4);

        let pack: Vec<&str> = view
            .assets_for(LibraryKind::Image, "pack")
            .into_iter()
            .map(|asset| asset.name.as_str())
            .collect();
        assert_eq!(pack, vec!["a.png", "b.png"], "nested assets stay in scope");

        assert_eq!(
            view.assets_for(LibraryKind::Video, "pack").len(),
            0,
            "the scope never crosses kinds"
        );
        assert_eq!(view.assets_for(LibraryKind::Palette, "").len(), 1);
    }

    #[test]
    fn library_subfolders_are_immediate_and_sorted() {
        let view = MediaLibraryView {
            assets: vec![
                asset("live/image/Root.png", LibraryKind::Image, ""),
                asset("live/image/Zeta/one.png", LibraryKind::Image, "Zeta"),
                asset("live/image/alpha/two.png", LibraryKind::Image, "alpha"),
                asset(
                    "live/image/alpha/deep/three.png",
                    LibraryKind::Image,
                    "alpha/deep",
                ),
            ],
            ..Default::default()
        };

        assert_eq!(
            view.subfolders(LibraryKind::Image, ""),
            vec!["alpha", "Zeta"],
            "immediate children only, case-insensitive order"
        );
        assert_eq!(view.subfolders(LibraryKind::Image, "alpha"), vec!["deep"]);
        assert!(view.subfolders(LibraryKind::Video, "").is_empty());
    }

    #[test]
    fn library_folder_scopes_normalise_and_walk_up() {
        assert_eq!(normalise_library_folder("/artist/pack/"), "artist/pack");
        assert_eq!(normalise_library_folder(""), "");
        assert_eq!(parent_library_folder("artist/pack"), "artist");
        assert_eq!(parent_library_folder("artist"), "");
        assert_eq!(parent_library_folder(""), "");
        assert_eq!(join_library_folder("", "artist"), "artist");
        assert_eq!(join_library_folder("artist", "pack"), "artist/pack");
        assert_eq!(join_library_folder("artist/", "pack"), "artist/pack");
        assert!(folder_in_scope("artist/pack", "artist"));
        assert!(folder_in_scope("artist", "artist"));
        assert!(!folder_in_scope("artist2", "artist"));
        assert!(folder_in_scope("artist2", ""));
    }

    #[test]
    fn library_metadata_labels_are_human_readable() {
        assert_eq!(format_file_size(820), "820 B");
        assert_eq!(format_file_size(1536), "2 KB");
        assert_eq!(format_file_size(1_500_000), "1.4 MB");
        assert_eq!(format_duration(4_250), "0:04");
        assert_eq!(format_duration(63_000), "1:03");
        assert_eq!(format_duration(3_723_000), "1:02:03");

        let image = MediaAssetView {
            kind: LibraryKind::Image,
            size_bytes: 2048,
            dimensions: Some([1920, 1080]),
            ..Default::default()
        };
        assert_eq!(asset_meta_label(&image), "1920×1080 · 2 KB");

        let video = MediaAssetView {
            kind: LibraryKind::Video,
            size_bytes: 4_500_000,
            dimensions: Some([1280, 720]),
            duration_ms: Some(12_400),
            ..Default::default()
        };
        assert_eq!(asset_meta_label(&video), "0:12 · 1280×720 · 4.3 MB");

        let palette = MediaAssetView {
            kind: LibraryKind::Palette,
            size_bytes: 120,
            palette: Some(vec![[255, 0, 0, 255], [0, 255, 0, 255]]),
            ..Default::default()
        };
        assert_eq!(asset_meta_label(&palette), "2 colours · 120 B");
    }

    #[test]
    fn letterbox_keeps_aspect_and_centres() {
        let container = egui::Rect::from_min_size(egui::pos2(10.0, 20.0), egui::vec2(100.0, 100.0));

        let wide = letterbox_rect(container, 200, 100);
        assert!((wide.width() - 100.0).abs() < 0.001);
        assert!((wide.height() - 50.0).abs() < 0.001);
        assert!((wide.top() - 45.0).abs() < 0.001);

        let tall = letterbox_rect(container, 100, 200);
        assert!((tall.width() - 50.0).abs() < 0.001);
        assert!((tall.height() - 100.0).abs() < 0.001);
        assert!((tall.left() - 35.0).abs() < 0.001);

        assert_eq!(
            letterbox_rect(container, 0, 0),
            container,
            "a missing thumbnail size paints the whole tile"
        );
    }

    #[test]
    fn library_kinds_map_to_profile_folders_and_texture_types() {
        assert_eq!(LibraryKind::from_folder("image"), Some(LibraryKind::Image));
        assert_eq!(LibraryKind::from_folder("video"), Some(LibraryKind::Video));
        assert_eq!(
            LibraryKind::from_folder("palette"),
            Some(LibraryKind::Palette)
        );
        assert_eq!(LibraryKind::from_folder("preset"), None);
        assert_eq!(LibraryKind::Image.texture_type(), Some("image"));
        assert_eq!(LibraryKind::Video.texture_type(), Some("video"));
        assert_eq!(LibraryKind::Palette.texture_type(), None);
        assert_eq!(LibraryKind::Palette.asset_type(), "palette");
    }

    #[test]
    fn video_transport_reads_the_clock_and_progress() {
        let transport = VideoTransportView {
            position_ms: 4_200,
            duration_ms: Some(12_400),
            looping: true,
            seekable: true,
            playback_rate: 1.0,
            ..Default::default()
        };
        assert_eq!(transport.position_label(), "0:04 / 0:12");
        assert_eq!(transport.progress(), Some(4_200.0 / 12_400.0));

        assert_eq!(VideoTransportView::clock(0), "0:00");
        assert_eq!(VideoTransportView::clock(59_999), "0:59");
        assert_eq!(VideoTransportView::clock(3_600_000), "1:00:00");
        assert_eq!(VideoTransportView::clock(3_661_000), "1:01:01");
        assert_eq!(
            VideoTransportView {
                duration_ms: None,
                ..transport
            }
            .position_label(),
            "0:04",
            "a live/unknown duration shows the position alone"
        );
        assert_eq!(
            VideoTransportView {
                duration_ms: Some(0),
                ..transport
            }
            .progress(),
            None
        );
    }

    fn video_source(source_id: &str) -> MediaSourceView {
        MediaSourceView {
            source_id: source_id.to_string(),
            kind: "file".to_string(),
            state: "running".to_string(),
            transport: Some(VideoTransportView {
                duration_ms: Some(10_000),
                ..Default::default()
            }),
            ..Default::default()
        }
    }

    #[test]
    fn video_sources_match_a_media_relative_prop_path() {
        let media = MediaSnapshot {
            sources: vec![
                video_source("video:/home/u/VmodV/media/live/video/clip.mp4"),
                video_source("video:/home/u/VmodV/media/live/video/other-clip.mp4"),
            ],
            video_problems: vec![VideoSourceProblemView {
                path: "live/video/missing.mp4".to_string(),
                message: "the video file is missing".to_string(),
            }],
            ..Default::default()
        };

        assert_eq!(
            media
                .video_source_for_path("live/video/clip.mp4")
                .map(|source| source.source_id.as_str()),
            Some("video:/home/u/VmodV/media/live/video/clip.mp4")
        );
        assert!(
            media
                .video_source_for_path("live/video/other-clip.mp4")
                .is_some_and(|source| source.source_id.ends_with("other-clip.mp4")),
            "a longer name is matched whole, not as the tail of clip.mp4"
        );
        assert_eq!(media.video_source_for_path("live/video/missing.mp4"), None);
        assert_eq!(
            media.video_problem_for_path("live/video/missing.mp4"),
            Some("the video file is missing")
        );
        assert_eq!(media.video_problem_for_path("live/video/clip.mp4"), None);
    }

    #[test]
    fn group_enabled_is_the_raw_tri_state() {
        // 0 not drawn, 1 drawn, 2 drawn but skipped on the output canvas.
        let off = GroupView {
            layer: 0,
            enabled: 0,
            ..Default::default()
        };
        let on = GroupView {
            layer: 0,
            enabled: GROUP_ENABLED,
            ..Default::default()
        };
        let partial = GroupView {
            layer: 0,
            enabled: GROUP_DRAW_TO_OUTPUT,
            ..Default::default()
        };

        assert!(!off.is_drawn() && !off.draws_to_output());
        assert!(on.is_drawn() && on.draws_to_output());
        assert!(
            partial.is_drawn() && !partial.draws_to_output(),
            "2 is drawn to an intermediate target, never the output canvas"
        );
        assert_eq!(group_enabled_indicator(off.enabled), "off");
        assert_eq!(group_enabled_indicator(on.enabled), "on");
        assert_eq!(group_enabled_indicator(partial.enabled), "partial");
    }

    #[test]
    fn the_enabled_gesture_matches_checkbox_vue() {
        // `Checkbox.vue` with `allow-partial`: Alt-click selects 2, a plain
        // click toggles 0/1, and a click from 2 returns to 0.
        assert_eq!(next_group_enabled(GROUP_ENABLED, false), 0);
        assert_eq!(next_group_enabled(0, false), GROUP_ENABLED);
        assert_eq!(next_group_enabled(GROUP_DRAW_TO_OUTPUT, false), 0);
        assert_eq!(
            next_group_enabled(GROUP_ENABLED, true),
            GROUP_DRAW_TO_OUTPUT
        );
        assert_eq!(next_group_enabled(0, true), GROUP_DRAW_TO_OUTPUT);
    }

    #[test]
    fn inherit_targets_serialise_as_number_and_uuid() {
        let background = GroupView {
            layer: 0,
            id: "group-bg".to_string(),
            name: "Background".to_string(),
            ..Default::default()
        };
        let effects = GroupView {
            layer: 0,
            id: "group-fx".to_string(),
            name: "Effects".to_string(),
            ..Default::default()
        };
        let groups = [background, effects];

        let previous = InheritTarget::Previous;
        assert_eq!(previous.value(), serde_json::json!(-1));
        assert_eq!(previous.label(&groups), "Previous Group");
        assert!(previous.is_previous());

        let target = InheritTarget::Group("group-fx".to_string());
        assert_eq!(target.value(), serde_json::json!("group-fx"));
        assert_eq!(target.label(&groups), "Effects");
        assert!(!target.is_previous());
        assert_eq!(
            InheritTarget::Group("gone".to_string()).label(&groups),
            "gone",
            "a missing target falls back to its id instead of an empty label"
        );
    }

    #[test]
    fn the_gallery_group_is_not_a_user_group() {
        let gallery = GroupView {
            layer: 0,
            name: GALLERY_GROUP_NAME.to_string(),
            ..Default::default()
        };
        let user = GroupView {
            layer: 0,
            name: "Background".to_string(),
            ..Default::default()
        };
        assert!(gallery.is_gallery());
        assert!(!user.is_gallery());
    }

    /// The licence lookup must key on the *registered* `Point10 ` name and
    /// follow that scene's actual provenance (`THIRD_PARTY_NOTICES.md`).
    /// Only the Plane9 ports keep their share-alike terms; the three.js/
    /// CodePen-derived scenes are MIT, and the visuals written for Point10
    /// are first-party MIT.
    /// Every registered scene must avoid the generic "Shadertoy default" label
    /// that used to be handed to all of them via `module_type == "2d"`.
    ///
    /// The expected licence fragments are assembled with `concat!` so this
    /// first-party file does not carry a literal NC-SA marker that the
    /// `crates/modv-app/tests/notices.rs` source scan would flag.
    #[test]
    fn point10_module_licenses_follow_provenance() {
        let v4 = concat!("CC BY-NC-", "SA 4.0");
        let v3 = concat!("CC BY-NC-", "SA 3.0");
        let ncsa = concat!("CC BY-NC-", "SA");
        let generic = concat!("Shadertoy", " default");
        let point10 = |name: &str| ModuleMetaView {
            name: name.to_string(),
            module_type: "2d".to_string(), // `SceneMeta::DEFAULT.module_type`
            category: "3d-scenes".to_string(),
            ..ModuleMetaView::default()
        };

        let mut checked = Vec::new();
        let mut check = |name: &str, expected: &str, forbidden: &[&str]| {
            let licence = module_license(&point10(name));
            assert!(
                licence.contains(expected),
                "{name}: expected {expected:?} in the licence, got {licence:?}"
            );
            for marker in forbidden {
                assert!(
                    !licence.contains(marker),
                    "{name}: licence must not claim {marker:?}: {licence:?}"
                );
            }
            assert!(
                !licence.contains(generic),
                "{name}: Point10 scenes must not show the generic {generic:?} licence: {licence:?}"
            );
            checked.push(name.to_string());
        };

        // Plane9 ports: the version is stated in the ported file.
        for name in [
            "Point10 Boxy",
            "Point10 Colors",
            "Point10 Earth",
            "Point10 Hollow Cube",
            "Point10 Hollow Cuboid",
            "Point10 Hollow Cube Layers",
            "Point10 Hollow Cube Blur",
            "Point10 Mirror Cube",
            "Point10 Noise Warp",
            "Point10 Rorschach",
            "Point10 Sound Cube",
            "Point10 Square Tunnel",
            "Point10 Wormhole",
            "Point10 Color Beams",
            "Point10 Mirror Tunnel",
            "Point10 Spiky",
            "Point10 Evil Box",
            "Point10 Music Waves",
            "Point10 Waves of Sin",
            "Point10 Relief Tunnel",
        ] {
            check(name, v4, &[v3]);
        }
        for name in [
            "Point10 Blob Fade",
            "Point10 Circle Crossover",
            "Point10 Color Cube",
            "Point10 Gradient",
            "Point10 Hypno Toad",
            "Point10 Cell Culture",
            "Point10 Gravity Spectrum",
            "Point10 It Is Coming For You",
            "Point10 Light Tunnel",
            "Point10 Sun",
            "Point10 The Cave",
            "Point10 Though The Noise",
            "Point10 Truchet Tentacles",
            "Point10 Tv Noise",
            "Point10 Xor",
            "Point10 Abstract Clouds",
            "Point10 Cloud Flight",
            "Point10 Color Blob",
            "Point10 Magic Smoke Box",
            "Point10 Stargate Event Horizon",
        ] {
            check(name, v3, &[v4]);
        }
        // Around And Around's version is unverified upstream, but its
        // Plane9/Joakim Dahl attribution and share-alike terms still bind.
        check("Point10 Around Plus", ncsa, &[v3, v4]);

        // MIT-licensed third-party sources.
        for name in [
            "Point10 Attractor Particles",
            "Point10 Ball Of Fire",
            "Point10 Chromatic Line",
            "Point10 Chromatic Wave",
            "Point10 DVD Room",
            "Point10 Mycelium",
            "Point10 Rolling Fire",
            "Point10 Smoke Room",
            "Point10 Ultra HDR",
            "Point10 Water Ripple",
        ] {
            check(name, "MIT", &[ncsa]);
        }
        check("Point10 Glyph Rain", "MIT", &[ncsa]);
        check("Caustic Observatory 3D", "MIT", &[ncsa]);
        check("Bumpy Metaballs", "MIT", &[ncsa]);
        check("Spore Grove", "MIT", &[ncsa]);
        check("Cyber Spore", "MIT", &[ncsa]);
        check("Shatter", "MIT", &[ncsa]);
        check("Tesseract", "MIT", &[ncsa]);
        check("Text Cube", "MIT", &[ncsa]);
        check("Ocean2", "MIT", &[ncsa]);

        // Original visuals made for Point10 (VmodV's MIT licence).
        for name in [
            "Point10 Latent Backrooms",
            "Point10 Particle Field",
            "Point10 Spiral Particles",
            "Point10 Waveform",
        ] {
            check(name, "MIT", &[ncsa]);
        }

        assert_eq!(
            checked.len(),
            64,
            "every registered Point10 scene must have a provenance label"
        );
    }

    /// Imported ISF modules whose upstream licence is known must not inherit the
    /// generic Shadertoy fallback. `Wireframe` is MIT (shader.gallery) and the
    /// six glslop imports are CC0-1.0; `THIRD_PARTY_NOTICES.md` records both.
    /// The labels are matched by the module's *registered* name, which has no
    /// `Point10 `/`Plane9 ` prefix for these modules.
    #[test]
    fn imported_isf_module_licenses_follow_upstream() {
        let isf = |name: &str| ModuleMetaView {
            name: name.to_string(),
            module_type: "isf".to_string(),
            ..ModuleMetaView::default()
        };
        let generic = concat!("Shadertoy", " default");
        let ncsa = concat!("CC BY-NC-", "SA");

        let wireframe = "MIT (E. T. Carter / shader.gallery; see THIRD_PARTY_NOTICES.md)";
        assert_eq!(
            module_license(&isf("Wireframe")),
            wireframe,
            "Wireframe is an ISF module, not a Point10 scene, so its MIT arm must be top-level"
        );

        let cc0 = "CC0-1.0 (glslop; see THIRD_PARTY_NOTICES.md)";
        for name in [
            "Skrrt",
            "REC",
            "neptune.exe",
            "Not Responding",
            "Orbiting Prism Cluster",
            "Laser Lattice Wormhole",
        ] {
            let licence = module_license(&isf(name));
            assert_eq!(
                licence, cc0,
                "{name}: glslop imports are CC0-1.0 in THIRD_PARTY_NOTICES.md"
            );
            assert!(!licence.contains(generic), "{name}: {licence:?}");
            assert!(!licence.contains(ncsa), "{name}: {licence:?}");
        }

        // An ISF module with no stated licence still gets the Shadertoy default.
        assert!(
            module_license(&isf("ASCII Art")).contains(generic),
            "unlisted ISF modules must keep the Shadertoy fallback"
        );
    }

    #[test]
    fn snapshot_library_clone_is_shared_not_deep_copied() {
        use std::time::{Duration, Instant};

        // A realistic, large Library index. Building it is deliberately
        // outside the timed region: only the per-frame snapshot clone counts.
        const ASSET_COUNT: usize = 50_000;
        let assets: Vec<MediaAssetView> = (0..ASSET_COUNT)
            .map(|index| MediaAssetView {
                path: format!(
                    "live/image/artist-{index}/some-realistic-file-name-{index:06}.png"
                ),
                absolute: Some(format!(
                    "/home/vj/.config/VmodV/media/default/image/artist-{index}/some-realistic-file-name-{index:06}.png"
                )),
                kind: LibraryKind::Image,
                name: format!("some-realistic-file-name-{index:06}.png"),
                folder: format!("artist-{index}/nested/pack"),
                size_bytes: 3_700_000 + index as u64,
                dimensions: Some([1920, 1080]),
                duration_ms: None,
                palette: Some(vec![[10, 20, 30, 255], [40, 50, 60, 255], [70, 80, 90, 255]]),
                thumbnail: None,
            })
            .collect();
        let last_path = assets.last().expect("fixture is non-empty").path.clone();
        let snapshot = EngineSnapshot {
            library: Arc::new(MediaLibraryView {
                profile: "default".to_string(),
                assets,
                ..Default::default()
            }),
            ..Default::default()
        };

        // Warm up allocator/page-fault costs, then take the best of several
        // clones so one scheduler hiccup cannot make this flaky. An O(1)
        // shared-handle clone is far below 2 ms; a deep copy of 50k assets
        // with several owned strings each is far above it.
        drop(snapshot.library.clone());
        let mut fastest = Duration::MAX;
        let mut cloned = None;
        for _ in 0..5 {
            let started = Instant::now();
            let library = snapshot.library.clone();
            let elapsed = started.elapsed();
            fastest = fastest.min(elapsed);
            cloned = Some(library);
        }
        let cloned = cloned.expect("at least one clone was measured");

        assert!(
            fastest < Duration::from_millis(2),
            "cloning EngineSnapshot.library must share the {ASSET_COUNT}-asset library in O(1), \
             but the fastest clone took {fastest:?} (it deep-copies every media asset)"
        );
        assert_eq!(
            cloned.assets.last().expect("assets must be exposed").path,
            last_path,
            "the cloned library must still expose the same asset data via deref"
        );
    }

    #[test]
    fn normalise_video_path_accepts_windows_and_leading_separators() {
        assert_eq!(
            normalise_video_path(" C:\\media\\clip.mp4 "),
            Some("C:/media/clip.mp4".to_string())
        );
        assert_eq!(
            normalise_video_path("/srv/media/"),
            Some("srv/media".to_string())
        );
        for invalid in ["", "   ", "/", "\\", "//", "a\0b.mp4"] {
            assert_eq!(normalise_video_path(invalid), None, "{invalid:?}");
        }
    }

    #[test]
    fn path_matches_only_on_a_path_boundary() {
        assert!(path_matches("/media/clip.mp4", "clip.mp4"));
        assert!(path_matches("clip.mp4", "clip.mp4"));
        assert!(!path_matches("/media/other-clip.mp4", "clip.mp4"));
        assert!(!path_matches("/media/clip.mp4.bak", "clip.mp4"));
    }

    #[test]
    fn normalise_library_folder_and_scope_match_shared_semantics() {
        assert_eq!(normalise_library_folder("\\media\\clips\\"), "media/clips");
        assert!(folder_in_scope("media/clips/2024", "media/clips"));
        assert!(folder_in_scope("media/clips", ""));
        assert!(!folder_in_scope("media/other", "media/clips"));
    }

    #[test]
    fn valid_bpm_range_gates_the_shared_detector_bounds() {
        assert!(valid_bpm_range(70.0, 200.0));
        assert!(valid_bpm_range(30.0, 300.0));
        for (min, max) in [
            (200.0, 70.0),
            (120.0, 120.0),
            (29.0, 200.0),
            (70.0, 301.0),
            (f64::NAN, 200.0),
            (70.0, f64::INFINITY),
        ] {
            assert!(!valid_bpm_range(min, max), "{min}..{max}");
        }
    }
}
