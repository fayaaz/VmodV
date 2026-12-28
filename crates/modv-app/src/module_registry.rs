//! The combined module registry (M3 + M4): shader modules, the ported 2D
//! modules and the ported Point10 scenes.
//!
//! M2 only knew the shader registry ([`modv_renderers::shader::all_modules`]);
//! `modules/makeActiveModule` therefore turned every 2D module into an
//! "unregistered" record and the compositor logged and skipped it. M3 adds the
//! 15 hand-written 2D modules ([`modv_renderers::two_d::all_modules`]) to the
//! same lookup table so
//!
//! * `modules/makeActiveModule` produces a real record with `meta.type: "2d"`
//!   and the module's prop defaults, and
//! * the compositor can tell a shader module (pipeline slot) from a 2D module
//!   (canvas facade instance) by name.
//!
//! M4 adds the Point10 scenes ([`modv_renderers::point10::all_scenes`]). They
//! are registered as **`meta.type: "2d"`** modules under their JS wrapper name
//! (`Point10 <Scene>`, `renderers/2d/modules/Point10*.js`) so Scene documents,
//! presets and the Gallery keep working unchanged, but they render through
//! their own scene path in the compositor (see [`ModuleKind::Point10`]). The
//! Gallery `category`, `audioFeatures` and prop schema come straight from each
//! scene's [`modv_renderers::point10::Point10Scene::meta`]/`props` report.
//!
//! ## Point10 prop binding
//!
//! [`modv_renderers::point10::Point10Scene`] deliberately has no prop binder:
//! the scene schemas live in `modv-renderers` while the resolved prop values
//! live in the engine store. The vendored scenes do expose an inherent
//! `apply_props(getter)` (the `sceneProps.js` binder), so
//! [`Point10SceneKind`] wraps the concrete Point10 scenes, delegates the
//! trait, and adds [`Point10SceneKind::apply_props`]. The compositor needs
//! that wrapper to push prop changes into a live scene; the trait-object form
//! the plan asks for is [`ModuleRegistry::create_point10`].
//!
//! ## Two prop-metadata gaps in [`TwoDProp`]
//!
//! `TwoDProp` carries `name`, `prop_type`, `default`, `min`, `max`, `label`,
//! `enum_members`, `component` and `step` — everything the controls need — but
//! **not** the JS descriptor's `strict`/`abs` coercion flags, and
//! [`TwoDModuleMeta`] has no `previewWithOutput`. Rather than change
//! `modv-renderers` in M3, this file keeps the handful of JS declarations that
//! set them in [`TWO_D_PROP_FLAGS`] / [`TWO_D_PREVIEW_WITH_OUTPUT`]. Both
//! tables are exhaustive against the corpus (`grep -n "strict:\\|abs:"
//! renderers/2d/modules/*.js`) and are the intended home for the flags once
//! `TwoDProp`/`TwoDModuleMeta` grow the fields.
//!
//! ## Prop coercion
//!
//! [`ModuleRegistry::prop_schema`] maps a [`TwoDProp`] onto the same
//! [`PropSchema`] the shader path uses, so `modules/updateProp`
//! (`modules.js:481-562`) runs one coercion pipeline for both module types:
//! `type` is the JS `dataTypes` key (`TwoDProp::prop_type`), `min`/`max` come
//! from the descriptor, and `strict`/`abs` from the flags table above.
//!
//! ## Default props and `data`
//!
//! [`ModuleRegistry::default_props`] is the JS `getPropDefault`
//! (`utils/get-prop-default.js`): the descriptor's `default` verbatim, in
//! declaration order. The 2D modules keep their mutable state in the
//! [`TwoDModule`] instance (the port of the JS `data` object), so the store's
//! `data` starts empty — see the M3 report and the compositor's module docs.
//!
//! ## Registry parity
//!
//! The built-in registry covers the legacy Gallery set: 15 ported 2D modules,
//! 64 Point10 scenes and 35 shader modules, plus the VmodV-only `Video` 2D
//! module, the VmodV-only `Caustic Observatory` shader and the 450 `.fs` shaders
//! of the ISF corpus (565 total). Names match
//! the JS registrations
//! (`X Drips`, `Texture 2D`, `Grid Stretch`, …) so presets cross over
//! unchanged. `module_registry_matches_the_legacy_manifest` compares this
//! registry against the committed snapshot generated from the legacy worker's
//! `import.meta.glob` list (`tests/fixtures/module-parity.json`), and
//! `every_default_scene_module_resolves_in_the_registry` checks the seeded
//! default Scenes against it.
//!
//! ## ISF corpus (WS-4)
//!
//! The 450 `.fs` shaders under `resources/isf`
//! are not compiled into the binary: [`ModuleRegistry::build`] scans a
//! directory at startup and registers one [`IsfDefinition`] per parsable
//! shader (name = file stem, matching the JS `getIsfModuleName`). The scan is
//! header-only ([`parse_isf`] never compiles GLSL), so startup stays fast; the
//! compositor compiles a shader the first time its module draws.
//!
//! * [`ModuleRegistry::builtin`] registers no ISF module, which keeps the
//!   existing unit tests and the headless benchmark independent of a corpus
//!   on disk.
//! * The engine resolves the corpus directory from `--isf-dir`, then
//!   `$MODV_ISF_DIR`, then a development default relative to the executable
//!   (see [`crate::cli::resolve_isf_dir`]) and hands it to
//!   [`ModuleRegistry::build`]. The VmodV packages ship the corpus as
//!   `/usr/share/vmodv/isf` (`.deb`) or `usr/share/vmodv/isf` inside the
//!   AppImage (see `tools/vmodv-appimage.sh`/`tools/vmodv-deb.sh`).
//! * A file that cannot be read or parsed is skipped with a one-line warning;
//!   the summary line reports the registered/failed counts.
//! * The built-in corpus is scanned flat. User ISF folders supplied through
//!   [`ModuleRegistry::build_with_extra`] are scanned **recursively** (sorted
//!   paths, hidden/temporary entries skipped, depth/entry caps per root); the
//!   module name stays the file stem. Duplicate stems keep the corpus first,
//!   then the first sorted path, and the ignored copies are logged once.
//! * ISF float props carry `MIN`/`MAX` but never `strict` in the JS renderer
//!   (`renderers/isf/index.js:210-257`), so writes are **not** clamped. The
//!   range is metadata for the UI controls only, exactly as in JS.
//! * A `texture` prop is a declared image input, not a shader uniform: it is
//!   registered so the UI can show it. The compositor resolves assigned image
//!   props through `texture_sources` and keeps the group canvas for unassigned
//!   inputs (the JS default at `renderers/isf/index.js:84-91`).
//!
//! ## MilkDrop presets
//!
//! User MilkDrop directories supplied through
//! [`ModuleRegistry::build_with_milkdrop`] are scanned recursively with the
//! same bounded walker as user ISF folders. Both the legacy `.mlk` and the
//! conventional `.milk` extension are accepted case-insensitively; the module
//! name is the file stem, and a duplicate stem keeps the first sorted path.
//! Presets are parsed header-only so startup stays fast (see
//! [`collect_milkdrop_definitions`]).

use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::OnceLock;

use indexmap::IndexMap;
use serde_json::{Map, Value, json};

use modv_engine::props::PropSchema;
use modv_renderers::isf::{
    IsfDocument, IsfMeta, IsfProp, IsfPropType, meta_from_document, parse_isf, synthesise_props,
};
use modv_renderers::milkdrop::{
    MilkDocument, MilkMeta, MilkProp, MilkPropType, meta_from_document as milk_meta_from_document,
    parse_milk, synthesise_props as milk_synthesise_props,
};
use modv_renderers::point10::chromatic::line::ChromaticLine;
use modv_renderers::point10::chromatic::wave::ChromaticWave;
use modv_renderers::point10::scenes::abstract_clouds::AbstractClouds;
use modv_renderers::point10::scenes::around_plus::AroundPlus;
use modv_renderers::point10::scenes::attractor_particles::AttractorParticles;
use modv_renderers::point10::scenes::blob_fade::BlobFade;
use modv_renderers::point10::scenes::boxy::Boxy;
use modv_renderers::point10::scenes::bumpy::BumpyMetaballs;
use modv_renderers::point10::scenes::caustic_observatory::CausticObservatory;
use modv_renderers::point10::scenes::cell_culture::CellCulture;
use modv_renderers::point10::scenes::circle_crossover::CircleCrossover;
use modv_renderers::point10::scenes::cloud_flight::CloudFlight;
use modv_renderers::point10::scenes::color_beams::ColorBeams;
use modv_renderers::point10::scenes::color_blob::ColorBlob;
use modv_renderers::point10::scenes::color_cube::ColorCube;
use modv_renderers::point10::scenes::colors::Colors;
use modv_renderers::point10::scenes::dvd_room::DvdRoom;
use modv_renderers::point10::scenes::earth::Earth;
use modv_renderers::point10::scenes::evil_box::EvilBox;
use modv_renderers::point10::scenes::glyph_rain::GlyphRain;
use modv_renderers::point10::scenes::gradient::Gradient;
use modv_renderers::point10::scenes::gravity_spectrum::GravitySpectrum;
use modv_renderers::point10::scenes::hollow_cube::HollowCube;
use modv_renderers::point10::scenes::hypno_toad::HypnoToad;
use modv_renderers::point10::scenes::it_is_coming_for_you::ItIsComingForYou;
use modv_renderers::point10::scenes::latent_backrooms::LatentBackrooms;
use modv_renderers::point10::scenes::light_tunnel::LightTunnel;
use modv_renderers::point10::scenes::magic_smoke_box::MagicSmokeBox;
use modv_renderers::point10::scenes::mirror_cube::MirrorCube;
use modv_renderers::point10::scenes::mirror_tunnel::MirrorTunnel;
use modv_renderers::point10::scenes::music_waves::MusicWaves;
use modv_renderers::point10::scenes::mycelium::Mycelium;
use modv_renderers::point10::scenes::noise_warp::NoiseWarp;
use modv_renderers::point10::scenes::ocean2::Ocean2;
use modv_renderers::point10::scenes::particle_field::ParticleField;
use modv_renderers::point10::scenes::relief_tunnel::ReliefTunnel;
use modv_renderers::point10::scenes::rolling_fire::{BallOfFire, RollingFire};
use modv_renderers::point10::scenes::rorschach::Rorschach;
use modv_renderers::point10::scenes::shatter::Shatter;
use modv_renderers::point10::scenes::smoke_room::SmokeRoom;
use modv_renderers::point10::scenes::sound_cube::SoundCube;
use modv_renderers::point10::scenes::spiky::Spiky;
use modv_renderers::point10::scenes::spiral_particles::SpiralParticles;
use modv_renderers::point10::scenes::spore::Spore;
use modv_renderers::point10::scenes::spore_grove::SporeGrove;
use modv_renderers::point10::scenes::square_tunnel::SquareTunnel;
use modv_renderers::point10::scenes::stargate_event_horizon::StargateEventHorizon;
use modv_renderers::point10::scenes::sun::Sun;
use modv_renderers::point10::scenes::tesseract::Tesseract;
use modv_renderers::point10::scenes::text_cube::TextCube as TextCubeScene;
use modv_renderers::point10::scenes::the_cave::TheCave;
use modv_renderers::point10::scenes::though_the_noise::ThoughTheNoise;
use modv_renderers::point10::scenes::truchet_tentacles::TruchetTentacles;
use modv_renderers::point10::scenes::tv_noise::TvNoise;
use modv_renderers::point10::scenes::ultra_hdr::UltraHdr;
use modv_renderers::point10::scenes::water_ripple::WaterRipple;
use modv_renderers::point10::scenes::waveform::Waveform;
use modv_renderers::point10::scenes::waves_of_sin::WavesOfSin;
use modv_renderers::point10::scenes::wormhole::Wormhole;
use modv_renderers::point10::scenes::xor::Xor;
use modv_renderers::point10::{
    Point10Scene, SceneMeta, SceneProp, ScenePropKind, all_scenes as all_point10_scenes,
};
use modv_renderers::shader::uniforms::{PropKind, ShaderProp};
use modv_renderers::shader::{ShaderModule, all_modules as all_shader_modules};
use modv_renderers::two_d::modules::default_props as two_d_default_props;
use modv_renderers::two_d::{
    TwoDModule, TwoDModuleMeta, TwoDProp, all_modules as all_two_d_modules,
};

/// Hidden/temporary media entries skipped by the user-ISF walk.
///
/// Mirrors `media_watch::is_ignored_media_name`; kept local so the registry
/// compiles in the browser shell, which has no filesystem watcher.
fn is_ignored_media_name(name: &str) -> bool {
    name.starts_with('.') || name.ends_with('~') || name.ends_with(".tmp")
}

/// Which renderer owns a registered module.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ModuleKind {
    /// A `modv-renderers::shader` module (fragment WGSL, pipeline slot).
    Shader,
    /// A `modv-renderers::two_d` module (canvas facade instance).
    TwoD,
    /// A `modv-renderers::point10` scene (own target texture + composite).
    ///
    /// Registered with `meta.type: "2d"` (the JS `createPoint10Module` meta) so
    /// Scene documents and presets resolve it, but rendered through the Point10
    /// path in the compositor, never the 2D canvas facade.
    Point10,
    /// A vendored ISF shader (`modv-renderers::isf`), registered with
    /// `meta.type: "isf"` and rendered through the ISF runtime into its own
    /// target texture (`IsfRuntime::draw`), then composited onto the group.
    Isf,
    /// A MilkDrop `.mlk` preset (`modv-renderers::milkdrop`), registered with
    /// `meta.type: "milkdrop"` following the ISF arm.
    Milkdrop,
}

impl ModuleKind {
    /// The stable Gallery search token for this renderer.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Shader => "shader",
            Self::TwoD => "2d",
            Self::Point10 => "point10",
            Self::Isf => "isf",
            Self::Milkdrop => "milkdrop",
        }
    }
}

/// A registered 2D module: its static metadata and prop descriptors, factored
/// out of the module instance so the store can answer without building one.
#[derive(Clone, Debug, PartialEq)]
pub struct TwoDDefinition {
    /// `meta` (`name`, `author`, `version`, `category`, `audioFeatures`).
    pub meta: TwoDModuleMeta,
    /// Prop descriptors in declaration order.
    pub props: Vec<TwoDProp>,
}

/// A registered Point10 scene: the metadata and prop schema the scene reports,
/// factored out of the GPU-backed instance.
///
/// Unlike [`TwoDDefinition`] there is no separate descriptor type: the scene's
/// [`SceneMeta`]/[`SceneProp`] values *are* the JS `meta`/`props` contract
/// (`adapter.js:857-871`), so they are stored verbatim.
#[derive(Clone, Debug, PartialEq)]
pub struct Point10Definition {
    /// `meta` (`name`, `author`, `version`, `module_type`, `category`,
    /// `audio_features`).
    pub meta: SceneMeta,
    /// The scene's own schema preceded by the responsiveness levers
    /// ([`modv_renderers::point10::scene_props_with_levers`]).
    pub props: Vec<SceneProp>,
}

/// A registered ISF corpus shader: the parsed document plus the synthesised
/// `meta`/prop table the store needs.
///
/// The parsed [`IsfDocument`] is kept so the compositor can compile the shader
/// on first draw ([`crate::compositor`]) without re-reading the file. The
/// document only holds header data and the GLSL body; no GPU work happens at
/// registration.
#[derive(Clone, Debug, PartialEq)]
pub struct IsfDefinition {
    /// Module name: the `.fs` file stem (`getIsfModuleName`,
    /// `worker/index.worker.js:27`).
    pub name: String,
    /// Metadata from the ISF header (`CREDIT`/`DESCRIPTION`/`VSN`/
    /// `MODV_CATEGORY`/`ISFVSN`).
    pub meta: IsfMeta,
    /// Synthesised props in declaration order, keyed by the ISF input `NAME`.
    ///
    /// Kept as an ordered `Vec` rather than a map because `modv-app` does not
    /// depend on `indexmap`; order is the JS declaration order and is what the
    /// prop panels and the compositor iterate.
    pub props: Vec<(String, IsfProp)>,
    /// The parsed shader (header inputs/passes + the GLSL body).
    pub document: IsfDocument,
}

impl IsfDefinition {
    /// The descriptor for one of the shader's inputs, if declared.
    pub fn prop(&self, name: &str) -> Option<&IsfProp> {
        self.props
            .iter()
            .find(|(prop_name, _)| prop_name == name)
            .map(|(_, prop)| prop)
    }
}

/// A registered MilkDrop `.mlk` preset: its display name, derived metadata and
/// synthesised prop table.
#[derive(Clone, Debug, PartialEq)]
pub struct MilkdropDefinition {
    /// Module name: the `.mlk` file stem.
    pub name: String,
    /// Metadata derived with `milkdrop::meta_from_document`.
    pub meta: MilkMeta,
    /// Synthesised look controls (decay/gamma/echo/warp/wave/blur), keyed by
    /// EEL variable name in declaration order — the value returned by
    /// `synthesise_props`. Values are applied after the preset's per-frame
    /// equations when the user changes them from the authored base.
    pub props: IndexMap<String, MilkProp>,
    /// The parsed preset, kept additively so the compositor can compile a
    /// `MilkCompiledPreset` on first draw without re-reading the source file.
    ///
    /// Re-parsing at draw time is not viable: the compositor only has the
    /// module's name (no file path), and that path may be gone by the time the
    /// module draws if the user removed the preset from disk. Parsing once here
    /// — alongside `meta`/`props` — also avoids duplicating the work.
    pub document: MilkDocument,
}

/// The app-side wrapper around the concrete Point10 scenes.
///
/// [`modv_renderers::point10::Point10Scene`] is the render contract and has no
/// prop binder, while every ported scene exposes an inherent
/// `apply_props(getter)` (the `sceneProps.js` binder). This enum keeps that
/// capability: it delegates every trait method to the live scene and adds
/// [`Point10SceneKind::apply_props`], which the compositor calls once per frame.
///
/// A new scene must be added here *and* to
/// [`modv_renderers::point10::all_scenes`]; `every_registered_scene_constructs`
/// fails when the two drift.
#[allow(clippy::large_enum_variant)]
pub enum Point10SceneKind {
    /// `Point10 Chromatic Line` (`chromatic/line.rs`).
    ChromaticLine(ChromaticLine),
    /// `Point10 Chromatic Wave` (`chromatic/wave.rs`).
    ChromaticWave(ChromaticWave),
    /// `Point10 Particle Field` (`scenes/particle_field.rs`).
    ParticleField(ParticleField),
    /// `Point10 Spiral Particles` (`scenes/spiral_particles.rs`).
    SpiralParticles(SpiralParticles),
    /// `Point10 Waveform` (`scenes/waveform.rs`).
    Waveform(Waveform),
    /// `Plane9 Square Tunnel` (`scenes/square_tunnel.rs`).
    SquareTunnel(SquareTunnel),
    /// `Plane9 Light Tunnel` (`scenes/light_tunnel.rs`).
    LightTunnel(LightTunnel),
    /// `Plane9 Wormhole` (`scenes/wormhole.rs`).
    Wormhole(Wormhole),
    /// `Plane9 It Is Coming For You` (`scenes/it_is_coming_for_you.rs`).
    ItIsComingForYou(ItIsComingForYou),
    /// `Point10 Water Ripple` (`scenes/water_ripple.rs`).
    WaterRipple(WaterRipple),
    /// `Ocean2` (`scenes/ocean2.rs`).
    Ocean2(Ocean2),
    /// `Point10 Mycelium` (`scenes/mycelium.rs`).
    Mycelium(Mycelium),
    /// `Point10 Around Plus` (`scenes/around_plus.rs`).
    AroundPlus(AroundPlus),
    /// `Point10 Ultra HDR` (`scenes/ultra_hdr.rs`).
    UltraHdr(UltraHdr),
    /// `Plane9 Mirror Cube` (`scenes/mirror_cube.rs`).
    MirrorCube(MirrorCube),
    /// `Plane9 Color Cube` (`scenes/color_cube.rs`).
    ColorCube(ColorCube),
    /// `Plane9 Boxy` (`scenes/boxy.rs`).
    Boxy(Boxy),
    /// `Plane9 Sound Cube` (`scenes/sound_cube.rs`).
    SoundCube(SoundCube),
    /// `Plane9 Hollow Cube` (`scenes/hollow_cube.rs`).
    HollowCube(HollowCube),
    /// `Point10 Hollow Cuboid` (`scenes/hollow_cube.rs`).
    HollowCuboid(HollowCube),
    /// `Point10 Hollow Cube Layers` (`scenes/hollow_cube.rs`).
    HollowCubeLayers(HollowCube),
    /// `Point10 Hollow Cube Blur` (`scenes/hollow_cube.rs`).
    HollowCubeBlur(HollowCube),
    /// `Point10 Attractor Particles` (`scenes/attractor_particles.rs`).
    AttractorParticles(AttractorParticles),
    /// `Point10 DVD Room` (`scenes/dvd_room.rs`).
    DvdRoom(DvdRoom),
    /// `Point10 Rolling Fire` (`scenes/rolling_fire.rs`).
    RollingFire(RollingFire),
    /// `Point10 Ball Of Fire` (`scenes/rolling_fire.rs`).
    BallOfFire(BallOfFire),
    /// `Point10 Smoke Room` (`scenes/smoke_room.rs`).
    SmokeRoom(SmokeRoom),
    /// `Point10 Latent Backrooms` (`scenes/latent_backrooms.rs`).
    LatentBackrooms(LatentBackrooms),
    /// `Plane9 Sun` (`scenes/sun.rs`).
    Sun(Sun),
    /// `Plane9 Earth` (`scenes/earth.rs`).
    Earth(Earth),
    /// `Plane9 The Cave` (`scenes/the_cave.rs`).
    TheCave(TheCave),
    /// `Plane9 Colors` (`scenes/colors.rs`).
    Colors(Colors),
    /// `Plane9 Gradient` (`scenes/gradient.rs`).
    Gradient(Gradient),
    /// `Plane9 Noise Warp` (`scenes/noise_warp.rs`).
    NoiseWarp(NoiseWarp),
    /// `Plane9 Rorschach` (`scenes/rorschach.rs`).
    Rorschach(Rorschach),
    /// `Plane9 Xor` (`scenes/xor.rs`).
    Xor(Xor),
    /// `Plane9 Truchet Tentacles` (`scenes/truchet_tentacles.rs`).
    TruchetTentacles(TruchetTentacles),
    /// `Plane9 Blob Fade` (`scenes/blob_fade.rs`).
    BlobFade(BlobFade),
    /// `Plane9 Though The Noise` (`scenes/though_the_noise.rs`).
    ThoughTheNoise(ThoughTheNoise),
    /// `Plane9 Tv Noise` (`scenes/tv_noise.rs`).
    TvNoise(TvNoise),
    /// `Plane9 Circle Crossover` (`scenes/circle_crossover.rs`).
    CircleCrossover(CircleCrossover),
    /// `Plane9 Abstract Clouds` (`scenes/abstract_clouds.rs`).
    AbstractClouds(AbstractClouds),
    /// `Plane9 Magic Smoke Box` (`scenes/magic_smoke_box.rs`).
    MagicSmokeBox(MagicSmokeBox),
    /// `Plane9 Color Blob` (`scenes/color_blob.rs`).
    ColorBlob(ColorBlob),
    /// `Plane9 Stargate Event Horizon` (`scenes/stargate_event_horizon.rs`).
    StargateEventHorizon(StargateEventHorizon),
    /// `Plane9 Color Beams` (`scenes/color_beams.rs`).
    ColorBeams(ColorBeams),
    /// `Plane9 Mirror Tunnel` (`scenes/mirror_tunnel.rs`).
    MirrorTunnel(MirrorTunnel),
    /// `Plane9 Cloud Flight` (`scenes/cloud_flight.rs`).
    CloudFlight(CloudFlight),
    /// `Plane9 Spiky` (`scenes/spiky.rs`).
    Spiky(Spiky),
    /// `Plane9 Evil Box` (`scenes/evil_box.rs`).
    EvilBox(EvilBox),
    /// `Plane9 Music Waves` (`scenes/music_waves.rs`).
    MusicWaves(MusicWaves),
    /// `Plane9 Hypno Toad` (`scenes/hypno_toad.rs`).
    HypnoToad(HypnoToad),
    /// `Plane9 Cell Culture` (`scenes/cell_culture.rs`).
    CellCulture(CellCulture),
    /// `Plane9 Waves of Sin` (`scenes/waves_of_sin.rs`).
    WavesOfSin(WavesOfSin),
    /// `Plane9 Gravity Spectrum` (`scenes/gravity_spectrum.rs`).
    GravitySpectrum(GravitySpectrum),
    /// `Point10 Glyph Rain` (`scenes/glyph_rain.rs`) — VmodV-only effect.
    GlyphRain(GlyphRain),
    /// `Caustic Observatory 3D` (`scenes/caustic_observatory.rs`).
    CausticObservatory(CausticObservatory),
    /// `Text Cube` (`scenes/text_cube.rs`).
    TextCube(TextCubeScene),
    /// `Plane9 Relief Tunnel` (`scenes/relief_tunnel.rs`).
    ReliefTunnel(ReliefTunnel),
    /// `Bumpy Metaballs` (`scenes/bumpy/mod.rs`).
    BumpyMetaballs(BumpyMetaballs),
    /// `Spore Grove` (`scenes/spore_grove.rs`) — VmodV-only multi-pass port of
    /// Codevember 2026 / 16 "Spore".
    SporeGrove(SporeGrove),
    /// `Tesseract` (`scenes/tesseract/`) — VmodV-only multi-pass port of
    /// Codevember 2026 / 08 "Tesseract".
    Tesseract(Tesseract),
    /// `Cyber Spore` (`scenes/spore/`) — VmodV-only multi-pass port of Jaume
    /// Sanchez's Codevember 2026 / 16 "Spore".
    CyberSpore(Spore),
    /// `Shatter` (`scenes/shatter/`) — VmodV-only multi-pass port of Jaume
    /// Sanchez's Codevember 2026 / 02 "Shatter".
    Shatter(Shatter),
}

impl Point10SceneKind {
    /// Whether `name` is one of the four raymarched volume scenes.
    ///
    /// Their instances allocate ~432 MB of 3D textures, so Gallery thumbnails
    /// must not keep them alive per tile. Name-based so the preview path can
    /// classify without building a scene.
    pub fn is_volumetric_name(name: &str) -> bool {
        matches!(
            name,
            "Point10 DVD Room"
                | "Point10 Rolling Fire"
                | "Point10 Ball Of Fire"
                | "Point10 Smoke Room"
        )
    }

    /// Build a fresh scene for a registered wrapper name.
    ///
    /// `None` when `name` is not a ported scene — the compositor then skips the
    /// module exactly like an unregistered 2D module.
    pub fn create(name: &str) -> Option<Self> {
        // Historical `Point10 <Name>` references resolve to their canonical
        // `Plane9 <Name>` scene (the alias table lives in `modv-renderers`).
        let name = modv_renderers::point10::resolve_scene_name(name);
        Some(match name {
            "Point10 Chromatic Line" => Self::ChromaticLine(ChromaticLine::new()),
            "Point10 Chromatic Wave" => Self::ChromaticWave(ChromaticWave::new()),
            "Point10 Particle Field" => Self::ParticleField(ParticleField::new()),
            "Point10 Spiral Particles" => Self::SpiralParticles(SpiralParticles::new()),
            "Point10 Waveform" => Self::Waveform(Waveform::new()),
            "Plane9 Square Tunnel" => Self::SquareTunnel(SquareTunnel::new()),
            "Plane9 Light Tunnel" => Self::LightTunnel(LightTunnel::new()),
            "Plane9 Wormhole" => Self::Wormhole(Wormhole::new()),
            "Plane9 It Is Coming For You" => Self::ItIsComingForYou(ItIsComingForYou::new()),
            "Point10 Water Ripple" => Self::WaterRipple(WaterRipple::new()),
            "Ocean2" => Self::Ocean2(Ocean2::new()),
            "Point10 Mycelium" => Self::Mycelium(Mycelium::new()),
            "Point10 Around Plus" => Self::AroundPlus(AroundPlus::new()),
            "Point10 Ultra HDR" => Self::UltraHdr(UltraHdr::new()),
            "Plane9 Mirror Cube" => Self::MirrorCube(MirrorCube::new()),
            "Plane9 Color Cube" => Self::ColorCube(ColorCube::new()),
            "Plane9 Boxy" => Self::Boxy(Boxy::new()),
            "Plane9 Sound Cube" => Self::SoundCube(SoundCube::new()),
            "Plane9 Hollow Cube" => Self::HollowCube(HollowCube::new()),
            "Point10 Hollow Cuboid" => Self::HollowCuboid(HollowCube::new_with_variant(
                modv_renderers::point10::scenes::hollow_cube::POINT10_HOLLOW_CUBOID,
            )),
            "Point10 Hollow Cube Layers" => Self::HollowCubeLayers(HollowCube::new_with_variant(
                modv_renderers::point10::scenes::hollow_cube::POINT10_HOLLOW_CUBE_LAYERS,
            )),
            "Point10 Hollow Cube Blur" => Self::HollowCubeBlur(HollowCube::new_with_variant(
                modv_renderers::point10::scenes::hollow_cube::POINT10_HOLLOW_CUBE_BLUR,
            )),
            "Point10 Attractor Particles" => Self::AttractorParticles(AttractorParticles::new()),
            "Point10 DVD Room" => Self::DvdRoom(DvdRoom::new()),
            "Point10 Rolling Fire" => Self::RollingFire(RollingFire::new()),
            "Point10 Ball Of Fire" => Self::BallOfFire(BallOfFire::new()),
            "Point10 Smoke Room" => Self::SmokeRoom(SmokeRoom::new()),
            "Point10 Latent Backrooms" => Self::LatentBackrooms(LatentBackrooms::new()),
            "Plane9 Sun" => Self::Sun(Sun::new()),
            "Plane9 Earth" => Self::Earth(Earth::new()),
            "Plane9 The Cave" => Self::TheCave(TheCave::new()),
            "Plane9 Colors" => Self::Colors(Colors::new()),
            "Plane9 Gradient" => Self::Gradient(Gradient::new()),
            "Plane9 Noise Warp" => Self::NoiseWarp(NoiseWarp::new()),
            "Plane9 Rorschach" => Self::Rorschach(Rorschach::new()),
            "Plane9 Xor" => Self::Xor(Xor::new()),
            "Plane9 Truchet Tentacles" => Self::TruchetTentacles(TruchetTentacles::new()),
            "Plane9 Blob Fade" => Self::BlobFade(BlobFade::new()),
            "Plane9 Though The Noise" => Self::ThoughTheNoise(ThoughTheNoise::new()),
            "Plane9 Tv Noise" => Self::TvNoise(TvNoise::new()),
            "Plane9 Circle Crossover" => Self::CircleCrossover(CircleCrossover::new()),
            "Plane9 Abstract Clouds" => Self::AbstractClouds(AbstractClouds::new()),
            "Plane9 Magic Smoke Box" => Self::MagicSmokeBox(MagicSmokeBox::new()),
            "Plane9 Color Blob" => Self::ColorBlob(ColorBlob::new()),
            "Plane9 Stargate Event Horizon" => {
                Self::StargateEventHorizon(StargateEventHorizon::new())
            }
            "Plane9 Color Beams" => Self::ColorBeams(ColorBeams::new()),
            "Plane9 Mirror Tunnel" => Self::MirrorTunnel(MirrorTunnel::new()),
            "Plane9 Cloud Flight" => Self::CloudFlight(CloudFlight::new()),
            "Plane9 Spiky" => Self::Spiky(Spiky::new()),
            "Plane9 Evil Box" => Self::EvilBox(EvilBox::new()),
            "Plane9 Music Waves" => Self::MusicWaves(MusicWaves::new()),
            "Plane9 Hypno Toad" => Self::HypnoToad(HypnoToad::new()),
            "Plane9 Cell Culture" => Self::CellCulture(CellCulture::new()),
            "Plane9 Waves of Sin" => Self::WavesOfSin(WavesOfSin::new()),
            "Plane9 Gravity Spectrum" => Self::GravitySpectrum(GravitySpectrum::new()),
            "Point10 Glyph Rain" => Self::GlyphRain(GlyphRain::new()),
            "Caustic Observatory 3D" => Self::CausticObservatory(CausticObservatory::new()),
            "Text Cube" => Self::TextCube(TextCubeScene::new()),
            "Plane9 Relief Tunnel" => Self::ReliefTunnel(ReliefTunnel::new()),
            "Bumpy Metaballs" => Self::BumpyMetaballs(BumpyMetaballs::new()),
            "Spore Grove" => Self::SporeGrove(SporeGrove::new()),
            "Tesseract" => Self::Tesseract(Tesseract::new()),
            "Cyber Spore" => Self::CyberSpore(Spore::new()),
            "Shatter" => Self::Shatter(Shatter::new()),
            _ => return None,
        })
    }

    /// Push the resolved modV props into the scene.
    ///
    /// The getter is the engine's prop bag (`modules.active[id].props`): each
    /// schema entry falls back to its default and clamps to its range, exactly
    /// like `sceneProps.js: readSceneProps` does once per frame
    /// (`adapter.js:797-800`).
    pub fn apply_props(
        &mut self,
        get: &mut dyn FnMut(&str) -> Option<f32>,
        get_text: &mut dyn FnMut(&str) -> Option<String>,
    ) {
        match self {
            Self::ChromaticLine(scene) => scene.apply_props(|key| get(key)),
            Self::BallOfFire(scene) => scene.apply_props(|key| get(key)),
            Self::RollingFire(scene) => scene.apply_props(|key| get(key)),
            Self::SmokeRoom(scene) => scene.apply_props(|key| get(key)),
            Self::LatentBackrooms(scene) => scene.apply_props(|key| get(key)),
            Self::Sun(scene) => scene.apply_props(|key| get(key)),
            Self::Earth(scene) => scene.apply_props(|key| get(key)),
            Self::TheCave(scene) => scene.apply_props(|key| get(key)),
            Self::HollowCube(scene) => scene.apply_props(|key| get(key)),
            Self::HollowCuboid(scene) => scene.apply_props(|key| get(key)),
            Self::HollowCubeLayers(scene) => scene.apply_props(|key| get(key)),
            Self::HollowCubeBlur(scene) => scene.apply_props(|key| get(key)),
            Self::AttractorParticles(scene) => scene.apply_props(|key| get(key)),
            Self::DvdRoom(scene) => scene.apply_props(|key| get(key)),
            Self::UltraHdr(scene) => scene.apply_props(|key| get(key)),
            Self::MirrorCube(scene) => scene.apply_props(|key| get(key)),
            Self::ColorCube(scene) => scene.apply_props(|key| get(key)),
            Self::Boxy(scene) => scene.apply_props(|key| get(key)),
            Self::SoundCube(scene) => scene.apply_props(|key| get(key)),
            Self::WaterRipple(scene) => scene.apply_props(|key| get(key)),
            Self::Ocean2(scene) => scene.apply_props(|key| get(key)),
            Self::Mycelium(scene) => scene.apply_props(|key| get(key)),
            Self::AroundPlus(scene) => scene.apply_props(|key| get(key)),
            Self::SquareTunnel(scene) => scene.apply_props(|key| get(key)),
            Self::LightTunnel(scene) => scene.apply_props(|key| get(key)),
            Self::Wormhole(scene) => scene.apply_props(|key| get(key)),
            Self::ItIsComingForYou(scene) => scene.apply_props(|key| get(key)),
            Self::ChromaticWave(scene) => scene.apply_props(|key| get(key)),
            Self::ParticleField(scene) => scene.apply_props(|key| get(key)),
            Self::SpiralParticles(scene) => scene.apply_props(|key| get(key)),
            Self::Waveform(scene) => scene.apply_props(|key| get(key)),
            Self::Colors(scene) => scene.apply_props(|key| get(key)),
            Self::Gradient(scene) => scene.apply_props(|key| get(key)),
            Self::NoiseWarp(scene) => scene.apply_props(|key| get(key)),
            Self::Rorschach(scene) => scene.apply_props(|key| get(key)),
            Self::Xor(scene) => scene.apply_props(|key| get(key)),
            Self::TruchetTentacles(scene) => scene.apply_props(|key| get(key)),
            Self::BlobFade(scene) => scene.apply_props(|key| get(key)),
            Self::ThoughTheNoise(scene) => scene.apply_props(|key| get(key)),
            Self::TvNoise(scene) => scene.apply_props(|key| get(key)),
            Self::CircleCrossover(scene) => scene.apply_props(|key| get(key)),
            Self::AbstractClouds(scene) => scene.apply_props(|key| get(key)),
            Self::MagicSmokeBox(scene) => scene.apply_props(|key| get(key)),
            Self::ColorBlob(scene) => scene.apply_props(|key| get(key)),
            Self::StargateEventHorizon(scene) => scene.apply_props(|key| get(key)),
            Self::ColorBeams(scene) => scene.apply_props(|key| get(key)),
            Self::MirrorTunnel(scene) => scene.apply_props(|key| get(key)),
            Self::CloudFlight(scene) => scene.apply_props(|key| get(key)),
            Self::Spiky(scene) => scene.apply_props(|key| get(key)),
            Self::EvilBox(scene) => scene.apply_props(|key| get(key)),
            Self::MusicWaves(scene) => scene.apply_props(|key| get(key)),
            Self::HypnoToad(scene) => scene.apply_props(|key| get(key)),
            Self::CellCulture(scene) => scene.apply_props(|key| get(key)),
            Self::WavesOfSin(scene) => scene.apply_props(|key| get(key)),
            Self::GravitySpectrum(scene) => scene.apply_props(|key| get(key)),
            Self::GlyphRain(scene) => scene.apply_props(|key| get(key)),
            Self::CausticObservatory(scene) => scene.apply_props(|key| get(key)),
            Self::TextCube(scene) => scene.apply_props(|key| get(key), |key| get_text(key)),
            Self::BumpyMetaballs(scene) => scene.apply_props(|key| get(key)),
            Self::SporeGrove(scene) => scene.apply_props(|key| get(key)),
            Self::Tesseract(scene) => scene.apply_props(|key| get(key)),
            Self::CyberSpore(scene) => scene.apply_props(|key| get(key)),
            Self::Shatter(scene) => scene.apply_props(|key| get(key)),
            Self::ReliefTunnel(scene) => scene.apply_props(|key| get(key)),
        }
    }
}

impl Point10SceneKind {
    /// The prop that names this scene's input texture, if it samples one.
    ///
    /// Glyph Rain uses the splat source as `input`; Caustic Observatory's
    /// `sample` is projected through the glass bowl. Every other scene ignores
    /// the inherited canvas.
    pub fn input_prop(&self) -> Option<&'static str> {
        match self {
            Self::GlyphRain(_) => Some("input"),
            Self::CausticObservatory(_) => Some("sample"),
            _ => None,
        }
    }

    /// Whether this scene reads the Group canvas it inherits.
    pub fn wants_input(&self) -> bool {
        self.input_prop().is_some()
    }

    /// Draw with the Group canvas this module inherits.
    ///
    /// The glyph-rain effect uses it as its splat source and Caustic
    /// Observatory projects it through its glass bowl; every other scene keeps
    /// the default [`Point10Scene::render`] path.
    pub fn render_with_input(
        &mut self,
        encoder: &mut modv_render::wgpu::CommandEncoder,
        target: &modv_render::wgpu::TextureView,
        input: Option<&modv_render::wgpu::TextureView>,
    ) {
        match self {
            Self::GlyphRain(scene) => scene.render_with_input(encoder, target, input),
            Self::CausticObservatory(scene) => scene.render_with_input(encoder, target, input),
            Self::TextCube(scene) => scene.render_with_input(encoder, target, input),
            _ => self.render(encoder, target),
        }
    }
}

/// Every trait method delegates to the concrete scene.
impl Point10Scene for Point10SceneKind {
    fn name(&self) -> &'static str {
        match self {
            Self::ChromaticLine(scene) => scene.name(),
            Self::BallOfFire(scene) => scene.name(),
            Self::RollingFire(scene) => scene.name(),
            Self::SmokeRoom(scene) => scene.name(),
            Self::LatentBackrooms(scene) => scene.name(),
            Self::Sun(scene) => scene.name(),
            Self::Earth(scene) => scene.name(),
            Self::TheCave(scene) => scene.name(),
            Self::HollowCube(scene) => scene.name(),
            Self::HollowCuboid(scene) => scene.name(),
            Self::HollowCubeLayers(scene) => scene.name(),
            Self::HollowCubeBlur(scene) => scene.name(),
            Self::AttractorParticles(scene) => scene.name(),
            Self::DvdRoom(scene) => scene.name(),
            Self::UltraHdr(scene) => scene.name(),
            Self::MirrorCube(scene) => scene.name(),
            Self::ColorCube(scene) => scene.name(),
            Self::Boxy(scene) => scene.name(),
            Self::SoundCube(scene) => scene.name(),
            Self::WaterRipple(scene) => scene.name(),
            Self::Ocean2(scene) => scene.name(),
            Self::Mycelium(scene) => scene.name(),
            Self::AroundPlus(scene) => scene.name(),
            Self::SquareTunnel(scene) => scene.name(),
            Self::LightTunnel(scene) => scene.name(),
            Self::Wormhole(scene) => scene.name(),
            Self::ItIsComingForYou(scene) => scene.name(),
            Self::ChromaticWave(scene) => scene.name(),
            Self::ParticleField(scene) => scene.name(),
            Self::SpiralParticles(scene) => scene.name(),
            Self::Waveform(scene) => scene.name(),
            Self::Colors(scene) => scene.name(),
            Self::Gradient(scene) => scene.name(),
            Self::NoiseWarp(scene) => scene.name(),
            Self::Rorschach(scene) => scene.name(),
            Self::Xor(scene) => scene.name(),
            Self::TruchetTentacles(scene) => scene.name(),
            Self::BlobFade(scene) => scene.name(),
            Self::ThoughTheNoise(scene) => scene.name(),
            Self::TvNoise(scene) => scene.name(),
            Self::CircleCrossover(scene) => scene.name(),
            Self::AbstractClouds(scene) => scene.name(),
            Self::MagicSmokeBox(scene) => scene.name(),
            Self::ColorBlob(scene) => scene.name(),
            Self::StargateEventHorizon(scene) => scene.name(),
            Self::ColorBeams(scene) => scene.name(),
            Self::MirrorTunnel(scene) => scene.name(),
            Self::CloudFlight(scene) => scene.name(),
            Self::Spiky(scene) => scene.name(),
            Self::EvilBox(scene) => scene.name(),
            Self::MusicWaves(scene) => scene.name(),
            Self::HypnoToad(scene) => scene.name(),
            Self::CellCulture(scene) => scene.name(),
            Self::WavesOfSin(scene) => scene.name(),
            Self::GravitySpectrum(scene) => scene.name(),
            Self::GlyphRain(scene) => scene.name(),
            Self::CausticObservatory(scene) => scene.name(),
            Self::TextCube(scene) => scene.name(),
            Self::BumpyMetaballs(scene) => scene.name(),
            Self::SporeGrove(scene) => scene.name(),
            Self::Tesseract(scene) => scene.name(),
            Self::CyberSpore(scene) => scene.name(),
            Self::Shatter(scene) => scene.name(),
            Self::ReliefTunnel(scene) => scene.name(),
        }
    }

    fn init(&mut self, ctx: &mut modv_renderers::point10::SceneContext) {
        match self {
            Self::ChromaticLine(scene) => scene.init(ctx),
            Self::BallOfFire(scene) => scene.init(ctx),
            Self::RollingFire(scene) => scene.init(ctx),
            Self::SmokeRoom(scene) => scene.init(ctx),
            Self::LatentBackrooms(scene) => scene.init(ctx),
            Self::Sun(scene) => scene.init(ctx),
            Self::Earth(scene) => scene.init(ctx),
            Self::TheCave(scene) => scene.init(ctx),
            Self::HollowCube(scene) => scene.init(ctx),
            Self::HollowCuboid(scene) => scene.init(ctx),
            Self::HollowCubeLayers(scene) => scene.init(ctx),
            Self::HollowCubeBlur(scene) => scene.init(ctx),
            Self::AttractorParticles(scene) => scene.init(ctx),
            Self::DvdRoom(scene) => scene.init(ctx),
            Self::UltraHdr(scene) => scene.init(ctx),
            Self::MirrorCube(scene) => scene.init(ctx),
            Self::ColorCube(scene) => scene.init(ctx),
            Self::Boxy(scene) => scene.init(ctx),
            Self::SoundCube(scene) => scene.init(ctx),
            Self::WaterRipple(scene) => scene.init(ctx),
            Self::Ocean2(scene) => scene.init(ctx),
            Self::Mycelium(scene) => scene.init(ctx),
            Self::AroundPlus(scene) => scene.init(ctx),
            Self::SquareTunnel(scene) => scene.init(ctx),
            Self::LightTunnel(scene) => scene.init(ctx),
            Self::Wormhole(scene) => scene.init(ctx),
            Self::ItIsComingForYou(scene) => scene.init(ctx),
            Self::ChromaticWave(scene) => scene.init(ctx),
            Self::ParticleField(scene) => scene.init(ctx),
            Self::SpiralParticles(scene) => scene.init(ctx),
            Self::Waveform(scene) => scene.init(ctx),
            Self::Colors(scene) => scene.init(ctx),
            Self::Gradient(scene) => scene.init(ctx),
            Self::NoiseWarp(scene) => scene.init(ctx),
            Self::Rorschach(scene) => scene.init(ctx),
            Self::Xor(scene) => scene.init(ctx),
            Self::TruchetTentacles(scene) => scene.init(ctx),
            Self::BlobFade(scene) => scene.init(ctx),
            Self::ThoughTheNoise(scene) => scene.init(ctx),
            Self::TvNoise(scene) => scene.init(ctx),
            Self::CircleCrossover(scene) => scene.init(ctx),
            Self::AbstractClouds(scene) => scene.init(ctx),
            Self::MagicSmokeBox(scene) => scene.init(ctx),
            Self::ColorBlob(scene) => scene.init(ctx),
            Self::StargateEventHorizon(scene) => scene.init(ctx),
            Self::ColorBeams(scene) => scene.init(ctx),
            Self::MirrorTunnel(scene) => scene.init(ctx),
            Self::CloudFlight(scene) => scene.init(ctx),
            Self::Spiky(scene) => scene.init(ctx),
            Self::EvilBox(scene) => scene.init(ctx),
            Self::MusicWaves(scene) => scene.init(ctx),
            Self::HypnoToad(scene) => scene.init(ctx),
            Self::CellCulture(scene) => scene.init(ctx),
            Self::WavesOfSin(scene) => scene.init(ctx),
            Self::GravitySpectrum(scene) => scene.init(ctx),
            Self::GlyphRain(scene) => scene.init(ctx),
            Self::CausticObservatory(scene) => scene.init(ctx),
            Self::TextCube(scene) => scene.init(ctx),
            Self::BumpyMetaballs(scene) => scene.init(ctx),
            Self::SporeGrove(scene) => scene.init(ctx),
            Self::Tesseract(scene) => scene.init(ctx),
            Self::CyberSpore(scene) => scene.init(ctx),
            Self::Shatter(scene) => scene.init(ctx),
            Self::ReliefTunnel(scene) => scene.init(ctx),
        }
    }

    fn resize(&mut self, width: u32, height: u32) {
        match self {
            Self::ChromaticLine(scene) => scene.resize(width, height),
            Self::BallOfFire(scene) => scene.resize(width, height),
            Self::RollingFire(scene) => scene.resize(width, height),
            Self::SmokeRoom(scene) => scene.resize(width, height),
            Self::LatentBackrooms(scene) => scene.resize(width, height),
            Self::Sun(scene) => scene.resize(width, height),
            Self::Earth(scene) => scene.resize(width, height),
            Self::TheCave(scene) => scene.resize(width, height),
            Self::HollowCube(scene) => scene.resize(width, height),
            Self::HollowCuboid(scene) => scene.resize(width, height),
            Self::HollowCubeLayers(scene) => scene.resize(width, height),
            Self::HollowCubeBlur(scene) => scene.resize(width, height),
            Self::AttractorParticles(scene) => scene.resize(width, height),
            Self::DvdRoom(scene) => scene.resize(width, height),
            Self::UltraHdr(scene) => scene.resize(width, height),
            Self::MirrorCube(scene) => scene.resize(width, height),
            Self::ColorCube(scene) => scene.resize(width, height),
            Self::Boxy(scene) => scene.resize(width, height),
            Self::SoundCube(scene) => scene.resize(width, height),
            Self::WaterRipple(scene) => scene.resize(width, height),
            Self::Ocean2(scene) => scene.resize(width, height),
            Self::Mycelium(scene) => scene.resize(width, height),
            Self::AroundPlus(scene) => scene.resize(width, height),
            Self::SquareTunnel(scene) => scene.resize(width, height),
            Self::LightTunnel(scene) => scene.resize(width, height),
            Self::Wormhole(scene) => scene.resize(width, height),
            Self::ItIsComingForYou(scene) => scene.resize(width, height),
            Self::ChromaticWave(scene) => scene.resize(width, height),
            Self::ParticleField(scene) => scene.resize(width, height),
            Self::SpiralParticles(scene) => scene.resize(width, height),
            Self::Waveform(scene) => scene.resize(width, height),
            Self::Colors(scene) => scene.resize(width, height),
            Self::Gradient(scene) => scene.resize(width, height),
            Self::NoiseWarp(scene) => scene.resize(width, height),
            Self::Rorschach(scene) => scene.resize(width, height),
            Self::Xor(scene) => scene.resize(width, height),
            Self::TruchetTentacles(scene) => scene.resize(width, height),
            Self::BlobFade(scene) => scene.resize(width, height),
            Self::ThoughTheNoise(scene) => scene.resize(width, height),
            Self::TvNoise(scene) => scene.resize(width, height),
            Self::CircleCrossover(scene) => scene.resize(width, height),
            Self::AbstractClouds(scene) => scene.resize(width, height),
            Self::MagicSmokeBox(scene) => scene.resize(width, height),
            Self::ColorBlob(scene) => scene.resize(width, height),
            Self::StargateEventHorizon(scene) => scene.resize(width, height),
            Self::ColorBeams(scene) => scene.resize(width, height),
            Self::MirrorTunnel(scene) => scene.resize(width, height),
            Self::CloudFlight(scene) => scene.resize(width, height),
            Self::Spiky(scene) => scene.resize(width, height),
            Self::EvilBox(scene) => scene.resize(width, height),
            Self::MusicWaves(scene) => scene.resize(width, height),
            Self::HypnoToad(scene) => scene.resize(width, height),
            Self::CellCulture(scene) => scene.resize(width, height),
            Self::WavesOfSin(scene) => scene.resize(width, height),
            Self::GravitySpectrum(scene) => scene.resize(width, height),
            Self::GlyphRain(scene) => scene.resize(width, height),
            Self::CausticObservatory(scene) => scene.resize(width, height),
            Self::TextCube(scene) => scene.resize(width, height),
            Self::BumpyMetaballs(scene) => scene.resize(width, height),
            Self::SporeGrove(scene) => scene.resize(width, height),
            Self::Tesseract(scene) => scene.resize(width, height),
            Self::CyberSpore(scene) => scene.resize(width, height),
            Self::Shatter(scene) => scene.resize(width, height),
            Self::ReliefTunnel(scene) => scene.resize(width, height),
        }
    }

    fn update(&mut self, dt: f32, audio: &modv_renderers::point10::audio_bridge::AudioBridge) {
        match self {
            Self::ChromaticLine(scene) => scene.update(dt, audio),
            Self::BallOfFire(scene) => scene.update(dt, audio),
            Self::RollingFire(scene) => scene.update(dt, audio),
            Self::SmokeRoom(scene) => scene.update(dt, audio),
            Self::LatentBackrooms(scene) => scene.update(dt, audio),
            Self::Sun(scene) => scene.update(dt, audio),
            Self::Earth(scene) => scene.update(dt, audio),
            Self::TheCave(scene) => scene.update(dt, audio),
            Self::HollowCube(scene) => scene.update(dt, audio),
            Self::HollowCuboid(scene) => scene.update(dt, audio),
            Self::HollowCubeLayers(scene) => scene.update(dt, audio),
            Self::HollowCubeBlur(scene) => scene.update(dt, audio),
            Self::AttractorParticles(scene) => scene.update(dt, audio),
            Self::DvdRoom(scene) => scene.update(dt, audio),
            Self::UltraHdr(scene) => scene.update(dt, audio),
            Self::MirrorCube(scene) => scene.update(dt, audio),
            Self::ColorCube(scene) => scene.update(dt, audio),
            Self::Boxy(scene) => scene.update(dt, audio),
            Self::SoundCube(scene) => scene.update(dt, audio),
            Self::WaterRipple(scene) => scene.update(dt, audio),
            Self::Ocean2(scene) => scene.update(dt, audio),
            Self::Mycelium(scene) => scene.update(dt, audio),
            Self::AroundPlus(scene) => scene.update(dt, audio),
            Self::SquareTunnel(scene) => scene.update(dt, audio),
            Self::LightTunnel(scene) => scene.update(dt, audio),
            Self::Wormhole(scene) => scene.update(dt, audio),
            Self::ItIsComingForYou(scene) => scene.update(dt, audio),
            Self::ChromaticWave(scene) => scene.update(dt, audio),
            Self::ParticleField(scene) => scene.update(dt, audio),
            Self::SpiralParticles(scene) => scene.update(dt, audio),
            Self::Waveform(scene) => scene.update(dt, audio),
            Self::Colors(scene) => scene.update(dt, audio),
            Self::Gradient(scene) => scene.update(dt, audio),
            Self::NoiseWarp(scene) => scene.update(dt, audio),
            Self::Rorschach(scene) => scene.update(dt, audio),
            Self::Xor(scene) => scene.update(dt, audio),
            Self::TruchetTentacles(scene) => scene.update(dt, audio),
            Self::BlobFade(scene) => scene.update(dt, audio),
            Self::ThoughTheNoise(scene) => scene.update(dt, audio),
            Self::TvNoise(scene) => scene.update(dt, audio),
            Self::CircleCrossover(scene) => scene.update(dt, audio),
            Self::AbstractClouds(scene) => scene.update(dt, audio),
            Self::MagicSmokeBox(scene) => scene.update(dt, audio),
            Self::ColorBlob(scene) => scene.update(dt, audio),
            Self::StargateEventHorizon(scene) => scene.update(dt, audio),
            Self::ColorBeams(scene) => scene.update(dt, audio),
            Self::MirrorTunnel(scene) => scene.update(dt, audio),
            Self::CloudFlight(scene) => scene.update(dt, audio),
            Self::Spiky(scene) => scene.update(dt, audio),
            Self::EvilBox(scene) => scene.update(dt, audio),
            Self::MusicWaves(scene) => scene.update(dt, audio),
            Self::HypnoToad(scene) => scene.update(dt, audio),
            Self::CellCulture(scene) => scene.update(dt, audio),
            Self::WavesOfSin(scene) => scene.update(dt, audio),
            Self::GravitySpectrum(scene) => scene.update(dt, audio),
            Self::GlyphRain(scene) => scene.update(dt, audio),
            Self::CausticObservatory(scene) => scene.update(dt, audio),
            Self::TextCube(scene) => scene.update(dt, audio),
            Self::BumpyMetaballs(scene) => scene.update(dt, audio),
            Self::SporeGrove(scene) => scene.update(dt, audio),
            Self::Tesseract(scene) => scene.update(dt, audio),
            Self::CyberSpore(scene) => scene.update(dt, audio),
            Self::Shatter(scene) => scene.update(dt, audio),
            Self::ReliefTunnel(scene) => scene.update(dt, audio),
        }
    }

    fn render(
        &mut self,
        encoder: &mut modv_render::wgpu::CommandEncoder,
        target: &modv_render::wgpu::TextureView,
    ) {
        match self {
            Self::ChromaticLine(scene) => scene.render(encoder, target),
            Self::BallOfFire(scene) => scene.render(encoder, target),
            Self::RollingFire(scene) => scene.render(encoder, target),
            Self::SmokeRoom(scene) => scene.render(encoder, target),
            Self::LatentBackrooms(scene) => scene.render(encoder, target),
            Self::Sun(scene) => scene.render(encoder, target),
            Self::Earth(scene) => scene.render(encoder, target),
            Self::TheCave(scene) => scene.render(encoder, target),
            Self::HollowCube(scene) => scene.render(encoder, target),
            Self::HollowCuboid(scene) => scene.render(encoder, target),
            Self::HollowCubeLayers(scene) => scene.render(encoder, target),
            Self::HollowCubeBlur(scene) => scene.render(encoder, target),
            Self::AttractorParticles(scene) => scene.render(encoder, target),
            Self::DvdRoom(scene) => scene.render(encoder, target),
            Self::UltraHdr(scene) => scene.render(encoder, target),
            Self::MirrorCube(scene) => scene.render(encoder, target),
            Self::ColorCube(scene) => scene.render(encoder, target),
            Self::Boxy(scene) => scene.render(encoder, target),
            Self::SoundCube(scene) => scene.render(encoder, target),
            Self::WaterRipple(scene) => scene.render(encoder, target),
            Self::Ocean2(scene) => scene.render(encoder, target),
            Self::Mycelium(scene) => scene.render(encoder, target),
            Self::AroundPlus(scene) => scene.render(encoder, target),
            Self::SquareTunnel(scene) => scene.render(encoder, target),
            Self::LightTunnel(scene) => scene.render(encoder, target),
            Self::Wormhole(scene) => scene.render(encoder, target),
            Self::ItIsComingForYou(scene) => scene.render(encoder, target),
            Self::ChromaticWave(scene) => scene.render(encoder, target),
            Self::ParticleField(scene) => scene.render(encoder, target),
            Self::SpiralParticles(scene) => scene.render(encoder, target),
            Self::Waveform(scene) => scene.render(encoder, target),
            Self::Colors(scene) => scene.render(encoder, target),
            Self::Gradient(scene) => scene.render(encoder, target),
            Self::NoiseWarp(scene) => scene.render(encoder, target),
            Self::Rorschach(scene) => scene.render(encoder, target),
            Self::Xor(scene) => scene.render(encoder, target),
            Self::TruchetTentacles(scene) => scene.render(encoder, target),
            Self::BlobFade(scene) => scene.render(encoder, target),
            Self::ThoughTheNoise(scene) => scene.render(encoder, target),
            Self::TvNoise(scene) => scene.render(encoder, target),
            Self::CircleCrossover(scene) => scene.render(encoder, target),
            Self::AbstractClouds(scene) => scene.render(encoder, target),
            Self::MagicSmokeBox(scene) => scene.render(encoder, target),
            Self::ColorBlob(scene) => scene.render(encoder, target),
            Self::StargateEventHorizon(scene) => scene.render(encoder, target),
            Self::ColorBeams(scene) => scene.render(encoder, target),
            Self::MirrorTunnel(scene) => scene.render(encoder, target),
            Self::CloudFlight(scene) => scene.render(encoder, target),
            Self::Spiky(scene) => scene.render(encoder, target),
            Self::EvilBox(scene) => scene.render(encoder, target),
            Self::MusicWaves(scene) => scene.render(encoder, target),
            Self::HypnoToad(scene) => scene.render(encoder, target),
            Self::CellCulture(scene) => scene.render(encoder, target),
            Self::WavesOfSin(scene) => scene.render(encoder, target),
            Self::GravitySpectrum(scene) => scene.render(encoder, target),
            Self::GlyphRain(scene) => scene.render(encoder, target),
            Self::CausticObservatory(scene) => scene.render(encoder, target),
            Self::TextCube(scene) => scene.render(encoder, target),
            Self::BumpyMetaballs(scene) => scene.render(encoder, target),
            Self::SporeGrove(scene) => scene.render(encoder, target),
            Self::Tesseract(scene) => scene.render(encoder, target),
            Self::CyberSpore(scene) => scene.render(encoder, target),
            Self::Shatter(scene) => scene.render(encoder, target),
            Self::ReliefTunnel(scene) => scene.render(encoder, target),
        }
    }

    fn dispose(&mut self) {
        match self {
            Self::ChromaticLine(scene) => scene.dispose(),
            Self::BallOfFire(scene) => scene.dispose(),
            Self::RollingFire(scene) => scene.dispose(),
            Self::SmokeRoom(scene) => scene.dispose(),
            Self::LatentBackrooms(scene) => scene.dispose(),
            Self::Sun(scene) => scene.dispose(),
            Self::Earth(scene) => scene.dispose(),
            Self::TheCave(scene) => scene.dispose(),
            Self::HollowCube(scene) => scene.dispose(),
            Self::HollowCuboid(scene) => scene.dispose(),
            Self::HollowCubeLayers(scene) => scene.dispose(),
            Self::HollowCubeBlur(scene) => scene.dispose(),
            Self::AttractorParticles(scene) => scene.dispose(),
            Self::DvdRoom(scene) => scene.dispose(),
            Self::UltraHdr(scene) => scene.dispose(),
            Self::MirrorCube(scene) => scene.dispose(),
            Self::ColorCube(scene) => scene.dispose(),
            Self::Boxy(scene) => scene.dispose(),
            Self::SoundCube(scene) => scene.dispose(),
            Self::WaterRipple(scene) => scene.dispose(),
            Self::Ocean2(scene) => scene.dispose(),
            Self::Mycelium(scene) => scene.dispose(),
            Self::AroundPlus(scene) => scene.dispose(),
            Self::SquareTunnel(scene) => scene.dispose(),
            Self::LightTunnel(scene) => scene.dispose(),
            Self::Wormhole(scene) => scene.dispose(),
            Self::ItIsComingForYou(scene) => scene.dispose(),
            Self::ChromaticWave(scene) => scene.dispose(),
            Self::ParticleField(scene) => scene.dispose(),
            Self::SpiralParticles(scene) => scene.dispose(),
            Self::Waveform(scene) => scene.dispose(),
            Self::Colors(scene) => scene.dispose(),
            Self::Gradient(scene) => scene.dispose(),
            Self::NoiseWarp(scene) => scene.dispose(),
            Self::Rorschach(scene) => scene.dispose(),
            Self::Xor(scene) => scene.dispose(),
            Self::TruchetTentacles(scene) => scene.dispose(),
            Self::BlobFade(scene) => scene.dispose(),
            Self::ThoughTheNoise(scene) => scene.dispose(),
            Self::TvNoise(scene) => scene.dispose(),
            Self::CircleCrossover(scene) => scene.dispose(),
            Self::AbstractClouds(scene) => scene.dispose(),
            Self::MagicSmokeBox(scene) => scene.dispose(),
            Self::ColorBlob(scene) => scene.dispose(),
            Self::StargateEventHorizon(scene) => scene.dispose(),
            Self::ColorBeams(scene) => scene.dispose(),
            Self::MirrorTunnel(scene) => scene.dispose(),
            Self::CloudFlight(scene) => scene.dispose(),
            Self::Spiky(scene) => scene.dispose(),
            Self::EvilBox(scene) => scene.dispose(),
            Self::MusicWaves(scene) => scene.dispose(),
            Self::HypnoToad(scene) => scene.dispose(),
            Self::CellCulture(scene) => scene.dispose(),
            Self::WavesOfSin(scene) => scene.dispose(),
            Self::GravitySpectrum(scene) => scene.dispose(),
            Self::GlyphRain(scene) => scene.dispose(),
            Self::CausticObservatory(scene) => scene.dispose(),
            Self::TextCube(scene) => scene.dispose(),
            Self::BumpyMetaballs(scene) => scene.dispose(),
            Self::SporeGrove(scene) => scene.dispose(),
            Self::Tesseract(scene) => scene.dispose(),
            Self::CyberSpore(scene) => scene.dispose(),
            Self::Shatter(scene) => scene.dispose(),
            Self::ReliefTunnel(scene) => scene.dispose(),
        }
    }

    fn props(&self) -> Vec<SceneProp> {
        match self {
            Self::ChromaticLine(scene) => scene.props(),
            Self::BallOfFire(scene) => scene.props(),
            Self::RollingFire(scene) => scene.props(),
            Self::SmokeRoom(scene) => scene.props(),
            Self::LatentBackrooms(scene) => scene.props(),
            Self::Sun(scene) => scene.props(),
            Self::Earth(scene) => scene.props(),
            Self::TheCave(scene) => scene.props(),
            Self::HollowCube(scene) => scene.props(),
            Self::HollowCuboid(scene) => scene.props(),
            Self::HollowCubeLayers(scene) => scene.props(),
            Self::HollowCubeBlur(scene) => scene.props(),
            Self::AttractorParticles(scene) => scene.props(),
            Self::DvdRoom(scene) => scene.props(),
            Self::UltraHdr(scene) => scene.props(),
            Self::MirrorCube(scene) => scene.props(),
            Self::ColorCube(scene) => scene.props(),
            Self::Boxy(scene) => scene.props(),
            Self::SoundCube(scene) => scene.props(),
            Self::WaterRipple(scene) => scene.props(),
            Self::Ocean2(scene) => scene.props(),
            Self::Mycelium(scene) => scene.props(),
            Self::AroundPlus(scene) => scene.props(),
            Self::SquareTunnel(scene) => scene.props(),
            Self::LightTunnel(scene) => scene.props(),
            Self::Wormhole(scene) => scene.props(),
            Self::ItIsComingForYou(scene) => scene.props(),
            Self::ChromaticWave(scene) => scene.props(),
            Self::ParticleField(scene) => scene.props(),
            Self::SpiralParticles(scene) => scene.props(),
            Self::Waveform(scene) => scene.props(),
            Self::Colors(scene) => scene.props(),
            Self::Gradient(scene) => scene.props(),
            Self::NoiseWarp(scene) => scene.props(),
            Self::Rorschach(scene) => scene.props(),
            Self::Xor(scene) => scene.props(),
            Self::TruchetTentacles(scene) => scene.props(),
            Self::BlobFade(scene) => scene.props(),
            Self::ThoughTheNoise(scene) => scene.props(),
            Self::TvNoise(scene) => scene.props(),
            Self::CircleCrossover(scene) => scene.props(),
            Self::AbstractClouds(scene) => scene.props(),
            Self::MagicSmokeBox(scene) => scene.props(),
            Self::ColorBlob(scene) => scene.props(),
            Self::StargateEventHorizon(scene) => scene.props(),
            Self::ColorBeams(scene) => scene.props(),
            Self::MirrorTunnel(scene) => scene.props(),
            Self::CloudFlight(scene) => scene.props(),
            Self::Spiky(scene) => scene.props(),
            Self::EvilBox(scene) => scene.props(),
            Self::MusicWaves(scene) => scene.props(),
            Self::HypnoToad(scene) => scene.props(),
            Self::CellCulture(scene) => scene.props(),
            Self::WavesOfSin(scene) => scene.props(),
            Self::GravitySpectrum(scene) => scene.props(),
            Self::GlyphRain(scene) => scene.props(),
            Self::CausticObservatory(scene) => scene.props(),
            Self::TextCube(scene) => scene.props(),
            Self::BumpyMetaballs(scene) => scene.props(),
            Self::SporeGrove(scene) => scene.props(),
            Self::Tesseract(scene) => scene.props(),
            Self::CyberSpore(scene) => scene.props(),
            Self::Shatter(scene) => scene.props(),
            Self::ReliefTunnel(scene) => scene.props(),
        }
    }

    fn meta(&self) -> SceneMeta {
        match self {
            Self::ChromaticLine(scene) => scene.meta(),
            Self::BallOfFire(scene) => scene.meta(),
            Self::RollingFire(scene) => scene.meta(),
            Self::SmokeRoom(scene) => scene.meta(),
            Self::LatentBackrooms(scene) => scene.meta(),
            Self::Sun(scene) => scene.meta(),
            Self::Earth(scene) => scene.meta(),
            Self::TheCave(scene) => scene.meta(),
            Self::HollowCube(scene) => scene.meta(),
            Self::HollowCuboid(scene) => scene.meta(),
            Self::HollowCubeLayers(scene) => scene.meta(),
            Self::HollowCubeBlur(scene) => scene.meta(),
            Self::AttractorParticles(scene) => scene.meta(),
            Self::DvdRoom(scene) => scene.meta(),
            Self::UltraHdr(scene) => scene.meta(),
            Self::MirrorCube(scene) => scene.meta(),
            Self::ColorCube(scene) => scene.meta(),
            Self::Boxy(scene) => scene.meta(),
            Self::SoundCube(scene) => scene.meta(),
            Self::WaterRipple(scene) => scene.meta(),
            Self::Ocean2(scene) => scene.meta(),
            Self::Mycelium(scene) => scene.meta(),
            Self::AroundPlus(scene) => scene.meta(),
            Self::SquareTunnel(scene) => scene.meta(),
            Self::LightTunnel(scene) => scene.meta(),
            Self::Wormhole(scene) => scene.meta(),
            Self::ItIsComingForYou(scene) => scene.meta(),
            Self::ChromaticWave(scene) => scene.meta(),
            Self::ParticleField(scene) => scene.meta(),
            Self::SpiralParticles(scene) => scene.meta(),
            Self::Waveform(scene) => scene.meta(),
            Self::Colors(scene) => scene.meta(),
            Self::Gradient(scene) => scene.meta(),
            Self::NoiseWarp(scene) => scene.meta(),
            Self::Rorschach(scene) => scene.meta(),
            Self::Xor(scene) => scene.meta(),
            Self::TruchetTentacles(scene) => scene.meta(),
            Self::BlobFade(scene) => scene.meta(),
            Self::ThoughTheNoise(scene) => scene.meta(),
            Self::TvNoise(scene) => scene.meta(),
            Self::CircleCrossover(scene) => scene.meta(),
            Self::AbstractClouds(scene) => scene.meta(),
            Self::MagicSmokeBox(scene) => scene.meta(),
            Self::ColorBlob(scene) => scene.meta(),
            Self::StargateEventHorizon(scene) => scene.meta(),
            Self::ColorBeams(scene) => scene.meta(),
            Self::MirrorTunnel(scene) => scene.meta(),
            Self::CloudFlight(scene) => scene.meta(),
            Self::Spiky(scene) => scene.meta(),
            Self::EvilBox(scene) => scene.meta(),
            Self::MusicWaves(scene) => scene.meta(),
            Self::HypnoToad(scene) => scene.meta(),
            Self::CellCulture(scene) => scene.meta(),
            Self::WavesOfSin(scene) => scene.meta(),
            Self::GravitySpectrum(scene) => scene.meta(),
            Self::GlyphRain(scene) => scene.meta(),
            Self::CausticObservatory(scene) => scene.meta(),
            Self::TextCube(scene) => scene.meta(),
            Self::BumpyMetaballs(scene) => scene.meta(),
            Self::SporeGrove(scene) => scene.meta(),
            Self::Tesseract(scene) => scene.meta(),
            Self::CyberSpore(scene) => scene.meta(),
            Self::Shatter(scene) => scene.meta(),
            Self::ReliefTunnel(scene) => scene.meta(),
        }
    }
}

impl std::fmt::Debug for Point10SceneKind {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_tuple("Point10SceneKind")
            .field(&self.name())
            .finish()
    }
}

/// The JS 2D props whose descriptor sets `strict: true` (clamp to
/// `[min, max]`). Exhaustive against `renderers/2d/modules/*.js`.
const TWO_D_PROP_FLAGS: &[(&str, &str, bool, bool)] = &[
    // (module, prop, strict, abs)
    ("Ball", "amount", true, false),              // Ball.js:21
    ("Ball", "size", false, true),                // Ball.js:46
    ("Ball", "intensity", false, true),           // Ball.js:56
    ("Line", "linesToShow", true, false),         // Line.js:14
    ("Line", "spacing", false, true),             // Line.js:22
    ("Line", "lineWidth", false, true),           // Line.js:30
    ("Line", "speed", false, true),               // Line.js:54
    ("Concentrics", "strokeWeight", true, false), // Concentrics.js:50
    ("Polygon", "strokeWeight", true, false),     // Polygon.js:36
    ("Text", "strokeSize", false, true),          // Text.js:55
    ("Waveform", "strokeWeight", false, true),    // Waveform.js:19
    ("X Drips", "maxDripHeight", false, true),    // X-Drips.js:28
    ("Video", "start", true, false),              // Video start trim clamps to 0..1
    ("Video", "finish", true, false),             // Video finish trim clamps to 0..1
];

/// The JS 2D modules whose `meta` sets `previewWithOutput: true`.
const TWO_D_PREVIEW_WITH_OUTPUT: &[&str] = &[
    "Grid Stretch", // GridStretch.js:7
    "Pixelate",     // Pixelate.js:9
];

/// All built-in registries, with the metadata the store and the compositor
/// need.
pub struct ModuleRegistry {
    shader: Vec<ShaderModule>,
    two_d: Vec<TwoDDefinition>,
    point10: Vec<Point10Definition>,
    isf: Vec<IsfDefinition>,
    milkdrop: Vec<MilkdropDefinition>,
    /// The `registered_modules()` document, built once on first use.
    ///
    /// The UI snapshot reads every registered module every frame; rebuilding
    /// this JSON (metadata, descriptions and every prop schema across the
    /// ~400-entry corpus) cost milliseconds per frame. The registry is
    /// immutable after construction, so the document is cached. A registry
    /// rebuilt after a user-ISF rescan is a fresh value with a fresh cache.
    registered_cache: OnceLock<Value>,
    /// Name -> renderer kind, built once. `kind()` used to linear-scan every
    /// definition bucket for each of the ~500 Gallery entries every frame.
    kind_index: OnceLock<HashMap<String, ModuleKind>>,
    /// Name -> bucket index per renderer, built once. The per-frame UI
    /// snapshot resolves a module's definition for every prop, and the ISF
    /// bucket alone holds ~450 definitions.
    definition_index: OnceLock<DefinitionIndex>,
}

/// First-registered index of each definition name, per renderer bucket.
///
/// A `HashMap` keeps the linear `find` semantics (first match wins) while
/// turning the per-prop lookups into O(1) hash probes.
#[derive(Default)]
struct DefinitionIndex {
    shader: HashMap<String, usize>,
    two_d: HashMap<String, usize>,
    point10: HashMap<String, usize>,
    isf: HashMap<String, usize>,
    milkdrop: HashMap<String, usize>,
}

impl DefinitionIndex {
    fn new(registry: &ModuleRegistry) -> Self {
        let mut index = Self::default();
        for (position, module) in registry.shader.iter().enumerate() {
            index
                .shader
                .entry(module.name.to_string())
                .or_insert(position);
        }
        for (position, module) in registry.two_d.iter().enumerate() {
            index
                .two_d
                .entry(module.meta.name.to_string())
                .or_insert(position);
        }
        for (position, module) in registry.point10.iter().enumerate() {
            index
                .point10
                .entry(module.meta.name.to_string())
                .or_insert(position);
        }
        for (position, module) in registry.isf.iter().enumerate() {
            index.isf.entry(module.name.clone()).or_insert(position);
        }
        for (position, module) in registry.milkdrop.iter().enumerate() {
            index
                .milkdrop
                .entry(module.name.clone())
                .or_insert(position);
        }
        index
    }
}

impl ModuleRegistry {
    /// The 35 built-in shader modules, the 16 2D modules (15 ported plus the
    /// VmodV-only `Video`) and the ported Point10 scenes, with no ISF corpus.
    ///
    /// Used by unit tests and the headless benchmark, which must not depend on
    /// files outside the process. The engine path calls [`Self::build`].
    #[cfg_attr(not(test), allow(dead_code))]
    pub fn builtin() -> Self {
        Self::build(None)
    }

    /// Register an in-memory ISF corpus (browser build).
    ///
    /// Each tuple is `(module name, fragment source, optional vertex sidecar)`.
    /// Names that collide with an existing shader/2D/Point10/ISF/MilkDrop
    /// definition are ignored, matching the file scanner's corpus-wins rule.
    /// Parsing is header-only, exactly like [`Self::build`]; the compositor
    /// compiles the GLSL on first draw.
    pub fn with_isf_sources(mut self, sources: &[(String, String, Option<String>)]) -> Self {
        for (name, fragment, vertex) in sources {
            if self.has_definition_name(name) {
                continue;
            }
            match parse_isf(fragment, vertex.as_deref()) {
                Ok(document) => {
                    let meta = meta_from_document(&document);
                    let props = synthesise_props(&document).into_iter().collect();
                    self.isf.push(IsfDefinition {
                        name: name.clone(),
                        meta,
                        props,
                        document,
                    });
                }
                Err(error) => eprintln!("engine: WARN skipping bundled ISF shader {name}: {error}"),
            }
        }
        self.registered_cache = OnceLock::new();
        self.kind_index = OnceLock::new();
        self
    }

    /// Register an in-memory MilkDrop corpus (browser build).
    ///
    /// Each tuple is `(module name, preset source)`. Names that collide with an
    /// existing shader/2D/Point10/ISF/MilkDrop definition are ignored, matching
    /// the file scanner's corpus-wins rule. Parsing is header-only, exactly like
    /// [`Self::build_with_milkdrop`]; the compositor compiles the preset's
    /// EEL equations and shaders on first draw.
    pub fn with_milkdrop_sources(mut self, sources: &[(String, String)]) -> Self {
        for (name, source) in sources {
            if self.has_definition_name(name) {
                continue;
            }
            match parse_milk(source, name) {
                Ok(document) => {
                    let meta = milk_meta_from_document(&document);
                    let props = milk_synthesise_props(&document);
                    self.milkdrop.push(MilkdropDefinition {
                        name: name.clone(),
                        meta,
                        props,
                        document,
                    });
                }
                Err(error) => {
                    eprintln!("engine: WARN skipping bundled MilkDrop preset {name}: {error}");
                }
            }
        }
        self.registered_cache = OnceLock::new();
        self.kind_index = OnceLock::new();
        self
    }

    fn has_definition_name(&self, name: &str) -> bool {
        self.shader
            .iter()
            .any(|module| module.name.as_ref() == name)
            || self
                .two_d
                .iter()
                .any(|definition| definition.meta.name == name)
            || self
                .point10
                .iter()
                .any(|definition| definition.meta.name == name)
            || self.isf.iter().any(|definition| definition.name == name)
            || self
                .milkdrop
                .iter()
                .any(|definition| definition.name == name)
    }

    /// Build the registry, scanning `isf_dir` for the vendored ISF corpus.
    ///
    /// `None` (or a missing directory) registers no ISF module. Every `*.fs`
    /// is parsed with its optional `*.vs` sidecar; unreadable or unparsable
    /// files are skipped with a one-line warning and counted in the summary.
    pub fn build(isf_dir: Option<&Path>) -> Self {
        Self::build_with_extra(isf_dir, &[])
    }

    /// Build the registry with the corpus plus user ISF directories.
    ///
    /// The corpus wins on a name collision; user folders are scanned
    /// recursively (subfolders allowed), sorted by path, and duplicate stems
    /// across folders keep the first sorted path. Every ignored duplicate is
    /// reported once at startup. This is the VmodV app's third-party ISF path
    /// (the media watcher calls it again when a `.fs` file changes).
    pub fn build_with_extra(isf_dir: Option<&Path>, extra_dirs: &[PathBuf]) -> Self {
        Self::build_with_milkdrop(isf_dir, extra_dirs, &[])
    }

    /// Build the registry with the ISF corpus plus user MilkDrop directories.
    ///
    /// `milkdrop_dirs` are scanned recursively by
    /// [`collect_milkdrop_definitions`]: case-insensitive `.mlk`/`.milk` files,
    /// sorted paths, hidden/temporary and symlink entries skipped, and the first
    /// sorted path winning a duplicate file stem. The walk shares the user-ISF
    /// caps [`USER_ISF_MAX_DEPTH`] and [`USER_ISF_MAX_ENTRIES`].
    pub fn build_with_milkdrop(
        isf_dir: Option<&Path>,
        extra_isf_dirs: &[PathBuf],
        milkdrop_dirs: &[PathBuf],
    ) -> Self {
        let shader = all_shader_modules();
        // `all_modules()` builds one default instance per module (all cheap,
        // no GPU work) so the descriptors can be copied out once.
        let two_d = all_two_d_modules()
            .into_iter()
            .map(|module| TwoDDefinition {
                meta: module.meta(),
                props: module.props(),
            })
            .collect();
        // Point10 scenes report their own meta/schema; no GPU work happens on
        // construction (pipelines and textures are built in `init`).
        let point10 = all_point10_scenes()
            .iter()
            .map(|scene| Point10Definition {
                meta: scene.meta(),
                props: scene.props(),
            })
            .collect();
        let (isf, duplicates) = collect_isf_definitions(isf_dir, extra_isf_dirs);
        for duplicate in &duplicates {
            let ignored: Vec<String> = duplicate
                .ignored
                .iter()
                .map(|path| path.display().to_string())
                .collect();
            eprintln!(
                "engine: WARN duplicate ISF module name `{}`: keeping {}; ignoring {}",
                duplicate.name,
                duplicate.kept.display(),
                ignored.join(", ")
            );
        }
        let milkdrop = collect_milkdrop_definitions(milkdrop_dirs);
        Self {
            shader,
            two_d,
            point10,
            isf,
            milkdrop,
            registered_cache: OnceLock::new(),
            kind_index: OnceLock::new(),
            definition_index: OnceLock::new(),
        }
    }

    /// Register user-authored WGSL + JSON modules discovered in `dirs` as
    /// built-in-style shader modules (BUGS.md item 5).
    ///
    /// Each descriptor becomes a [`ShaderModule`] whose fragment source is the
    /// referenced WGSL and whose meta/props feed the existing Gallery, prop
    /// schema and default-props paths. Registration names are resolved against
    /// the whole registry (all renderer buckets), so a user file can never
    /// shadow a built-in module — the first registration wins.
    pub fn with_user_modules(mut self, dirs: &[PathBuf]) -> Self {
        for descriptor in modv_renderers::user_module::load_user_modules(dirs) {
            if self.kind(&descriptor.name).is_some() {
                eprintln!(
                    "engine: WARN ignoring user module `{}`: name already registered",
                    descriptor.name
                );
                continue;
            }
            let props = descriptor
                .props
                .into_iter()
                .map(|prop| ShaderProp {
                    name: prop.name.into(),
                    label: prop.label.into(),
                    kind: prop.kind,
                    min: prop.min,
                    max: prop.max,
                    step: prop.step,
                    default: prop.default,
                })
                .collect();
            self.shader.push(ShaderModule {
                name: descriptor.name.into(),
                fragment_wgsl: descriptor.wgsl_source,
                meta_author: descriptor.author.into(),
                meta_version: descriptor.version.into(),
                category: descriptor.category.map(Into::into),
                audio: descriptor.audio,
                audio_features: &[],
                preview_with_output: descriptor.preview_with_output,
                props,
            });
        }
        // User modules modify the registry after construction, so a document
        // built before this call (a test calling `registered_modules()` first)
        // must not hide the new entries.
        self.registered_cache = OnceLock::new();
        self.kind_index = OnceLock::new();
        self
    }

    /// The shader modules, in Gallery registration order.
    pub fn shader_modules(&self) -> &[ShaderModule] {
        &self.shader
    }

    /// The 2D module definitions, in registration order.
    pub fn two_d_definitions(&self) -> &[TwoDDefinition] {
        &self.two_d
    }

    /// The Point10 scene definitions, in `all_scenes()` order.
    pub fn point10_definitions(&self) -> &[Point10Definition] {
        &self.point10
    }

    /// The ISF corpus definitions, in file-name order.
    pub fn isf_definitions(&self) -> &[IsfDefinition] {
        &self.isf
    }

    /// Look up a shader module by its registration name (`$moduleName`).
    ///
    /// Historical `Point10 <Name>` aliases of the renamed Plane9 shader effects
    /// resolve to their canonical module.
    pub fn shader_module(&self, name: &str) -> Option<&ShaderModule> {
        let name = modv_renderers::point10::resolve_effect_name(name);
        self.definition_index()
            .shader
            .get(name)
            .and_then(|&index| self.shader.get(index))
    }

    /// Look up a 2D module definition by its registration name.
    pub fn two_d_definition(&self, name: &str) -> Option<&TwoDDefinition> {
        self.definition_index()
            .two_d
            .get(name)
            .and_then(|&index| self.two_d.get(index))
    }

    /// Look up a Point10 scene definition by its wrapper module name
    /// (`"Point10 Chromatic Wave"` or `"Plane9 Light Tunnel"`).
    ///
    /// Historical `Point10 <Name>` aliases of the renamed Plane9 scenes
    /// resolve to the canonical `Plane9 <Name>` definition.
    pub fn point10_definition(&self, name: &str) -> Option<&Point10Definition> {
        let name = modv_renderers::point10::resolve_scene_name(name);
        self.definition_index()
            .point10
            .get(name)
            .and_then(|&index| self.point10.get(index))
    }

    /// Look up an ISF definition by the shader's file stem (`"Bloom"`).
    ///
    /// Historical `Point10 <Name>` aliases of the renamed Plane9 transitions
    /// resolve to their canonical definition.
    pub fn isf_definition(&self, name: &str) -> Option<&IsfDefinition> {
        let name = modv_renderers::point10::resolve_effect_name(name);
        self.definition_index()
            .isf
            .get(name)
            .and_then(|&index| self.isf.get(index))
    }

    /// The MilkDrop preset definitions, in file-name order.
    pub fn milkdrop_definitions(&self) -> &[MilkdropDefinition] {
        &self.milkdrop
    }

    /// Look up a MilkDrop definition by the preset's file stem.
    pub fn milkdrop_definition(&self, name: &str) -> Option<&MilkdropDefinition> {
        self.definition_index()
            .milkdrop
            .get(name)
            .and_then(|&index| self.milkdrop.get(index))
    }

    fn definition_index(&self) -> &DefinitionIndex {
        self.definition_index
            .get_or_init(|| DefinitionIndex::new(self))
    }

    /// Name -> renderer kind, built once and shared by every snapshot frame.
    pub fn kind_index(&self) -> &HashMap<String, ModuleKind> {
        self.kind_index.get_or_init(|| {
            let mut index = HashMap::new();
            for module in self.shader_modules() {
                index
                    .entry(module.name.to_string())
                    .or_insert(ModuleKind::Shader);
            }
            for module in self.two_d_definitions() {
                index
                    .entry(module.meta.name.to_string())
                    .or_insert(ModuleKind::TwoD);
            }
            for scene in self.point10_definitions() {
                index
                    .entry(scene.meta.name.to_string())
                    .or_insert(ModuleKind::Point10);
            }
            for definition in self.isf_definitions() {
                index
                    .entry(definition.name.to_string())
                    .or_insert(ModuleKind::Isf);
            }
            for definition in self.milkdrop_definitions() {
                index
                    .entry(definition.name.to_string())
                    .or_insert(ModuleKind::Milkdrop);
            }
            index
        })
    }

    /// Which renderer owns `name`, or `None` when it is not registered.
    ///
    /// Historical `Point10 <Name>` aliases of the renamed Plane9 scenes and
    /// effects report the canonical definition's kind.
    pub fn kind(&self, name: &str) -> Option<ModuleKind> {
        self.kind_index().get(name).copied().or_else(|| {
            modv_renderers::point10::canonical_scene_name(name)
                .or_else(|| modv_renderers::point10::canonical_effect_name(name))
                .and_then(|canonical| self.kind_index().get(canonical).copied())
        })
    }

    /// The `meta.type` a registered module reports, without building the whole
    /// [`Self::meta_fields`] map.
    ///
    /// The per-frame UI snapshot only needs this one field for each live
    /// module; `meta_fields` allocates a `serde_json::Map` per module for it.
    /// The values mirror that function exactly (Point10 scenes register as
    /// `"2d"`, see [`ModuleKind::Point10`]).
    pub fn module_type(&self, name: &str) -> Option<&'static str> {
        Some(match self.kind(name)? {
            ModuleKind::Shader => "shader",
            ModuleKind::TwoD => "2d",
            ModuleKind::Point10 => "2d",
            ModuleKind::Isf => "isf",
            ModuleKind::Milkdrop => "milkdrop",
        })
    }

    /// The registry-authored `meta` fields of a known module, or `None` when
    /// the name is not registered.
    ///
    /// This is the JS spread of `moduleDefinition.meta`
    /// (`modules.js:247-249`): `name`, `author`, `version`, `type`, plus
    /// `category`, `audioFeatures` and `previewWithOutput` when declared.
    /// `tags` is VmodV's addition ([`Self::descriptive_tags`]), and ISF
    /// modules may also carry app-side metadata the header format cannot
    /// express (`defaultCompositeOperation`). The JS defaults (`alpha`,
    /// `enabled`, `compositeOperation`), the caller's `moduleMeta` and
    /// `isGallery` are applied by the store afterwards.
    pub fn meta_fields(&self, name: &str) -> Option<Map<String, Value>> {
        let mut meta = self.meta_fields_untagged(name)?;
        let tags = self.descriptive_tags(name)?;
        meta.insert("tags".to_string(), json!(tags));
        meta.insert(
            "galleryCategory".to_string(),
            json!(self.gallery_category(name)?),
        );
        meta.insert(
            "galleryCategories".to_string(),
            json!(self.gallery_categories(name)?),
        );
        Some(meta)
    }

    /// The Gallery section a registered module belongs to.
    ///
    /// Native modules use their declared category. ISF is classified from the
    /// shader itself ([`modv_renderers::module_tags::isf_gallery_category`]):
    /// filters and transitions are effects, while generators are split into
    /// 2D and 3D by their header tags and raymarch source markers. The
    /// Gallery used to drop every undeclared ISF module into Effects, which
    /// left most generators misfiled.
    pub fn gallery_category(&self, name: &str) -> Option<&'static str> {
        use modv_renderers::module_tags::{GALLERY_EFFECTS, GALLERY_THREE_D, GALLERY_TWO_D};
        Some(match self.kind(name)? {
            ModuleKind::Shader => {
                let category = self.shader_module(name)?.category.as_deref();
                match category {
                    Some(GALLERY_TWO_D) => GALLERY_TWO_D,
                    Some(GALLERY_THREE_D) => GALLERY_THREE_D,
                    // Plasma predates the JS `meta.category` field and still
                    // has none; it is a self-contained generator like Bands.
                    _ if name == "Plasma" => GALLERY_TWO_D,
                    _ => GALLERY_EFFECTS,
                }
            }
            ModuleKind::TwoD => match self.two_d_definition(name)?.meta.category {
                Some(GALLERY_EFFECTS) => GALLERY_EFFECTS,
                Some(GALLERY_THREE_D) => GALLERY_THREE_D,
                _ => GALLERY_TWO_D,
            },
            ModuleKind::Point10 => match self.point10_definition(name)?.meta.category {
                GALLERY_EFFECTS => GALLERY_EFFECTS,
                GALLERY_THREE_D => GALLERY_THREE_D,
                _ => GALLERY_TWO_D,
            },
            ModuleKind::Isf => {
                let definition = self.isf_definition(name)?;
                modv_renderers::module_tags::isf_gallery_category(
                    name,
                    definition.document.filter_type(),
                    &definition.meta.tags,
                    &definition.document.fragment_source,
                    definition.meta.category.as_deref(),
                )
            }
            ModuleKind::Milkdrop => GALLERY_EFFECTS,
        })
    }

    /// Every Gallery section a registered module belongs to, primary
    /// ([`Self::gallery_category`]) first. Most modules live in exactly one
    /// section; an ISF filter/transition filed under a declared scene
    /// section (Ponder Orb) is also an effect, because it consumes the
    /// incoming canvas — see
    /// [`modv_renderers::module_tags::isf_gallery_categories`].
    pub fn gallery_categories(&self, name: &str) -> Option<Vec<&'static str>> {
        Some(match self.kind(name)? {
            ModuleKind::Isf => {
                let definition = self.isf_definition(name)?;
                modv_renderers::module_tags::isf_gallery_categories(
                    name,
                    definition.document.filter_type(),
                    &definition.meta.tags,
                    &definition.document.fragment_source,
                    definition.meta.category.as_deref(),
                )
            }
            _ => vec![self.gallery_category(name)?],
        })
    }

    /// The descriptive tags the Gallery and the module info window show for a
    /// registered module.
    ///
    /// ISF headers contribute their `CATEGORIES`/`TAGS`; every module also
    /// gets a baseline (`scene`/`effect`), its renderer kind, its name words
    /// and any curated extras from [`modv_renderers::module_tags`].
    pub fn descriptive_tags(&self, name: &str) -> Option<Vec<String>> {
        let kind = self.kind(name)?;
        let categories = self.gallery_categories(name)?;
        let header_tags: Vec<String> = match kind {
            ModuleKind::Isf => self.isf_definition(name)?.meta.tags.clone(),
            _ => Vec::new(),
        };
        Some(modv_renderers::module_tags::module_tags_for_categories(
            name,
            kind.as_str(),
            &categories,
            &header_tags,
        ))
    }

    fn meta_fields_untagged(&self, name: &str) -> Option<Map<String, Value>> {
        match self.kind(name)? {
            ModuleKind::Shader => {
                let definition = self.shader_module(name)?;
                let mut meta = Map::new();
                meta.insert("name".to_string(), json!(definition.name));
                meta.insert("author".to_string(), json!(definition.meta_author));
                meta.insert("version".to_string(), json!(definition.meta_version));
                meta.insert("type".to_string(), json!("shader"));
                if let Some(category) = &definition.category {
                    meta.insert("category".to_string(), json!(category));
                }
                if !definition.audio_features.is_empty() {
                    meta.insert(
                        "audioFeatures".to_string(),
                        json!(definition.audio_features),
                    );
                }
                meta.insert(
                    "previewWithOutput".to_string(),
                    json!(definition.preview_with_output),
                );
                Some(meta)
            }
            ModuleKind::TwoD => {
                let definition = self.two_d_definition(name)?;
                let mut meta = Map::new();
                meta.insert("name".to_string(), json!(definition.meta.name));
                // The JS `meta` object only carries `author`/`version` when the
                // module declares them (`Text.js` declares neither); a spread
                // therefore leaves the keys absent rather than empty.
                if !definition.meta.author.is_empty() {
                    meta.insert("author".to_string(), json!(definition.meta.author));
                }
                if !definition.meta.version.is_empty() {
                    meta.insert("version".to_string(), json!(definition.meta.version));
                }
                meta.insert("type".to_string(), json!("2d"));
                if let Some(category) = definition.meta.category {
                    meta.insert("category".to_string(), json!(category));
                }
                if !definition.meta.audio_features.is_empty() {
                    meta.insert(
                        "audioFeatures".to_string(),
                        json!(definition.meta.audio_features),
                    );
                }
                if TWO_D_PREVIEW_WITH_OUTPUT.contains(&definition.meta.name) {
                    meta.insert("previewWithOutput".to_string(), json!(true));
                }
                Some(meta)
            }
            ModuleKind::Point10 => {
                let definition = self.point10_definition(name)?;
                // `createPoint10Module` always spreads all five meta fields
                // (`adapter.js:857-866`), so unlike the 2D path none of them is
                // optional here.
                let mut meta = Map::new();
                meta.insert("name".to_string(), json!(definition.meta.name));
                meta.insert("author".to_string(), json!(definition.meta.author));
                meta.insert("version".to_string(), json!(definition.meta.version));
                meta.insert("type".to_string(), json!(definition.meta.module_type));
                if !definition.meta.category.is_empty() {
                    meta.insert("category".to_string(), json!(definition.meta.category));
                }
                if !definition.meta.audio_features.is_empty() {
                    meta.insert(
                        "audioFeatures".to_string(),
                        json!(definition.meta.audio_features),
                    );
                }
                Some(meta)
            }
            ModuleKind::Isf => {
                let definition = self.isf_definition(name)?;
                // `setupModule` (`renderers/isf/index.js:184-192`) overwrites
                // the registration-time `author`/`version` with `CREDIT`/`VSN`
                // and adds `description`/`category`/`isfVersion`. A missing
                // header field stays absent, exactly like the JS `undefined`
                // keys that `JSON.stringify` drops.
                let mut meta = Map::new();
                meta.insert("name".to_string(), json!(definition.name));
                if let Some(author) = &definition.meta.author {
                    meta.insert("author".to_string(), json!(author));
                }
                if let Some(version) = &definition.meta.version {
                    meta.insert("version".to_string(), json!(version));
                }
                meta.insert("type".to_string(), json!("isf"));
                if let Some(description) = &definition.meta.description {
                    meta.insert("description".to_string(), json!(description));
                }
                if let Some(category) = &definition.meta.category {
                    meta.insert("category".to_string(), json!(category));
                }
                meta.insert("isfVersion".to_string(), json!(definition.meta.isf_version));
                if definition.meta.preview_with_output {
                    meta.insert("previewWithOutput".to_string(), json!(true));
                }
                // App-side metadata the ISF header format has no field for.
                // The pixel-removal filters (Colour Key and its chroma-key
                // sibling) remove canvas pixels, which only works when the
                // module replaces the canvas rather than being layered over
                // it; ordinary canvas-sampling ISFs keep the implicit `normal`
                // default.
                if PIXEL_REMOVAL_MODULE_NAMES.contains(&definition.name.as_str()) {
                    meta.insert(
                        "defaultCompositeOperation".to_string(),
                        json!(PIXEL_REMOVAL_DEFAULT_COMPOSITE_OPERATION),
                    );
                    let note = "Defaults to copy blend so keyed pixels replace the canvas \
                                instead of being blended over it.";
                    let description = match meta.get("description").and_then(Value::as_str) {
                        Some(existing) if !existing.is_empty() => format!("{existing} {note}"),
                        _ => note.to_string(),
                    };
                    meta.insert("description".to_string(), json!(description));
                }
                Some(meta)
            }
            ModuleKind::Milkdrop => {
                let definition = self.milkdrop_definition(name)?;
                let mut meta = Map::new();
                meta.insert("name".to_string(), json!(definition.name));
                meta.insert("type".to_string(), json!("milkdrop"));
                meta.insert("category".to_string(), json!(definition.meta.category));
                meta.insert("author".to_string(), json!(definition.meta.author));
                meta.insert("version".to_string(), json!(definition.meta.version));
                meta.insert(
                    "description".to_string(),
                    json!(definition.meta.description),
                );
                meta.insert(
                    "previewWithOutput".to_string(),
                    json!(definition.meta.preview_with_output),
                );
                Some(meta)
            }
        }
    }

    /// The coercion schema for one of a module's props.
    ///
    /// Shader props never set `strict` (`renderers/shader/modules/*.js`), so
    /// their schemas keep `strict: false`; 2D props take `type`/`min`/`max`
    /// from [`TwoDProp`] and `strict`/`abs` from [`TWO_D_PROP_FLAGS`]; ISF props
    /// take every field from the synthesised [`IsfProp`] and are never strict
    /// (see [`schema_for_isf`]); Point10 props take both from the scene's
    /// [`SceneProp`] schema.
    pub fn prop_schema(&self, module_name: &str, prop: &str) -> Option<PropSchema> {
        if shader_texture_prop(module_name) == Some(prop) {
            return Some(shader_texture_schema());
        }
        if let Some(module) = self.shader_module(module_name) {
            let declared = module.props.iter().find(|declared| declared.name == prop)?;
            return Some(schema_for_shader(declared));
        }

        if let Some(definition) = self.two_d_definition(module_name) {
            let declared = definition
                .props
                .iter()
                .find(|declared| declared.name == prop)?;
            return Some(schema_for_two_d(definition.meta.name, declared));
        }

        if let Some(definition) = self.isf_definition(module_name) {
            // A shader that declares its own `quality` input keeps it; only
            // modules without a declared prop get the synthetic one.
            if let Some(prop) = definition.prop(prop) {
                return Some(schema_for_isf(prop));
            }
            return (prop == QUALITY_PROP).then(quality_schema);
        }

        if let Some(definition) = self.milkdrop_definition(module_name) {
            let declared = definition.props.get(prop)?;
            return Some(schema_for_milk(declared));
        }

        if prop == QUALITY_PROP {
            // Only ISF/Point10 report the synthetic prop; anything else
            // returns None like any other unknown prop name.
            return self
                .point10_definition(module_name)
                .is_some()
                .then(quality_schema);
        }
        let definition = self.point10_definition(module_name)?;
        let declared = definition
            .props
            .iter()
            .find(|declared| declared.name == prop)?;
        Some(schema_for_point10(declared))
    }

    /// The default prop values for a module, as the `props` object of a new
    /// active module (`getPropDefault`, `utils/get-prop-default.js`).
    /// The `state.registered` map the UI mirror needs in engine mode.
    ///
    /// The legacy worker registers every module definition locally
    /// (`modules.js` `ADD_REGISTERED_MODULE`), so the Gallery and the
    /// drag/preview surfaces can read `registered[name].meta`. In engine mode
    /// no worker exists; `state/sync` ships this map once per connection and
    /// the renderer replays it into the mirror. Names resolve with the same
    /// precedence as [`ModuleRegistry::kind`] (shader → 2D → Point10 → ISF), so
    /// a corpus shader that shares a built-in name does not shadow it.
    ///
    /// Only `meta` and the prop descriptors are included — the JS definition
    /// object also carries lifecycle functions, which the mirror never calls.
    pub fn registered_modules(&self) -> Value {
        self.registered_modules_ref().clone()
    }

    /// The registry document without the deep clone.
    ///
    /// The UI snapshot rebuilds its `ModuleMetaView` list from this document
    /// every frame; borrowing the cached value keeps that read to the string
    /// copies the view owns instead of re-serialising every definition and
    /// prop schema.
    pub fn registered_modules_ref(&self) -> &Value {
        self.registered_cache
            .get_or_init(|| self.build_registered_modules())
    }

    fn build_registered_modules(&self) -> Value {
        let mut names: Vec<&str> = Vec::new();
        for module in &self.shader {
            names.push(module.name.as_ref());
        }
        for definition in &self.two_d {
            names.push(definition.meta.name);
        }
        for definition in &self.point10 {
            names.push(definition.meta.name);
        }
        for definition in &self.isf {
            names.push(&definition.name);
        }
        for definition in &self.milkdrop {
            names.push(&definition.name);
        }
        names.sort_unstable();
        names.dedup();

        let mut registered = Map::new();
        for name in names {
            let Some(meta) = self.meta_fields(name) else {
                continue;
            };
            let props = self
                .prop_names(name)
                .into_iter()
                .filter_map(|prop| {
                    let schema = self.prop_schema(name, &prop)?;
                    Some((prop, schema_json(&schema)))
                })
                .collect::<Map<String, Value>>();
            registered.insert(name.to_string(), json!({ "meta": meta, "props": props }));
        }
        Value::Object(registered)
    }

    /// Prop names declared by a registered module, in declaration order.
    fn prop_names(&self, module_name: &str) -> Vec<String> {
        if let Some(module) = self.shader_module(module_name) {
            let mut names = Vec::with_capacity(module.props.len() + 1);
            if let Some(texture) = shader_texture_prop(module_name) {
                names.push(texture.to_string());
            }
            names.extend(module.props.iter().map(|prop| prop.name.to_string()));
            return names;
        }
        if let Some(definition) = self.two_d_definition(module_name) {
            return definition
                .props
                .iter()
                .map(|prop| prop.name.to_string())
                .collect();
        }
        if let Some(definition) = self.point10_definition(module_name) {
            return definition
                .props
                .iter()
                .map(|prop| prop.name.to_string())
                .chain(std::iter::once(QUALITY_PROP.to_string()))
                .collect();
        }
        if let Some(definition) = self.isf_definition(module_name) {
            return definition
                .props
                .iter()
                .map(|(name, _)| name.clone())
                .chain(std::iter::once(QUALITY_PROP.to_string()))
                .collect();
        }
        if let Some(definition) = self.milkdrop_definition(module_name) {
            return definition.props.keys().cloned().collect();
        }
        Vec::new()
    }

    pub fn default_props(&self, module_name: &str) -> Option<Value> {
        if let Some(module) = self.shader_module(module_name) {
            let mut props = Map::new();
            if let Some(texture) = shader_texture_prop(module_name) {
                props.insert(
                    texture.to_string(),
                    json!({ "type": "inherit", "options": {} }),
                );
            }
            for prop in &module.props {
                props.insert(prop.name.to_string(), default_shader_prop_value(prop));
            }
            return Some(Value::Object(props));
        }

        if let Some(definition) = self.two_d_definition(module_name) {
            return Some(two_d_default_props(&definition.props));
        }

        if let Some(definition) = self.isf_definition(module_name) {
            let mut props = Map::new();
            for (name, prop) in &definition.props {
                props.insert(name.clone(), default_isf_prop_value(prop));
            }
            if !props.contains_key(QUALITY_PROP) {
                props.insert(QUALITY_PROP.to_string(), quality_default());
            }
            return Some(Value::Object(props));
        }

        if let Some(definition) = self.milkdrop_definition(module_name) {
            let mut props = Map::new();
            for (name, prop) in &definition.props {
                props.insert(name.clone(), default_milk_prop_value(prop));
            }
            return Some(Value::Object(props));
        }

        let definition = self.point10_definition(module_name)?;
        let mut props = Map::new();
        for prop in &definition.props {
            props.insert(prop.name.to_string(), default_scene_prop_value(prop));
        }
        if !props.contains_key(QUALITY_PROP) {
            props.insert(QUALITY_PROP.to_string(), quality_default());
        }
        Some(Value::Object(props))
    }

    /// Build a fresh 2D module instance for `name`.
    ///
    /// `TwoDModule` is not `Clone` and its state is per instance, so the
    /// compositor asks for a new one when a module first draws. `all_modules()`
    /// constructs the 16 default structs (no GPU work) and the match is
    /// returned; activation/first draw is rare enough that this does not
    /// matter.
    pub fn create_two_d(&self, name: &str) -> Option<Box<dyn TwoDModule>> {
        all_two_d_modules()
            .into_iter()
            .find(|module| module.meta().name == name)
    }

    /// Build a fresh Point10 scene for `name`.
    ///
    /// Returns `None` when `name` is not a registered scene, matching
    /// [`ModuleRegistry::create_two_d`]. The concrete wrapper is returned (not
    /// a trait object) so the compositor can call
    /// [`Point10SceneKind::apply_props`]; it also implements [`Point10Scene`],
    /// so [`ModuleRegistry::create_point10`] hands out the trait-object form.
    pub fn create_point10_instance(&self, name: &str) -> Option<Point10SceneKind> {
        self.point10_definition(name)?;
        Point10SceneKind::create(name)
    }

    /// Build a fresh Point10 scene as the render-contract trait object.
    ///
    /// This is the `Box<dyn Point10Scene>` form of
    /// [`ModuleRegistry::create_point10_instance`]. The compositor itself uses
    /// the concrete wrapper because the trait has no prop binder (see the
    /// module docs); this form exists for generic consumers.
    #[cfg_attr(not(test), allow(dead_code))]
    pub fn create_point10(&self, name: &str) -> Option<Box<dyn Point10Scene>> {
        self.create_point10_instance(name)
            .map(|scene| Box::new(scene) as Box<dyn Point10Scene>)
    }
}

/// The ISF pixel-removal modules whose keyed pixels only become visible when
/// their output replaces the canvas: `copy` keeps the shader's alpha, while
/// `normal`/`source-over` re-composites the removed pixels back in.
const PIXEL_REMOVAL_MODULE_NAMES: [&str; 2] = ["Colour Key", "Chroma Key"];

/// The blend [`PIXEL_REMOVAL_MODULE_NAMES`] need, published as the registry
/// meta field `defaultCompositeOperation`.
const PIXEL_REMOVAL_DEFAULT_COMPOSITE_OPERATION: &str = "copy";

/// Migrate a legacy pixel-removal module's `meta` object to its copy-blend
/// default.
///
/// Preset/Scene documents and the browser's `localStorage` snapshot predate
/// `defaultCompositeOperation`: a Colour/Chroma Key saved then kept the JS
/// `normal` (or its alias `source-over`) default, which layers the keyed output
/// over the pixels it removed and makes the key invisible. Migration is
/// one-time and idempotent:
///
/// * any other module is left untouched;
/// * a meta that already carries `defaultCompositeOperation` is authoritative —
///   the user has since picked a blend (possibly `normal`) and must keep it;
/// * otherwise an absent/`normal`/`source-over` blend becomes `copy`, an
///   explicit non-normal blend is preserved, and the `copy` marker is added
///   either way so a later deliberate `normal` is never migrated again.
pub fn migrate_legacy_colour_key_meta(module_name: &str, meta: &mut Map<String, Value>) {
    if !PIXEL_REMOVAL_MODULE_NAMES.contains(&module_name) {
        return;
    }
    if meta.contains_key("defaultCompositeOperation") {
        return;
    }
    if matches!(
        meta.get("compositeOperation").and_then(Value::as_str),
        None | Some("normal") | Some("source-over")
    ) {
        meta.insert(
            "compositeOperation".to_string(),
            json!(PIXEL_REMOVAL_DEFAULT_COMPOSITE_OPERATION),
        );
    }
    meta.insert(
        "defaultCompositeOperation".to_string(),
        json!(PIXEL_REMOVAL_DEFAULT_COMPOSITE_OPERATION),
    );
}

/// Apply [`migrate_legacy_colour_key_meta`] to every module in a `modules`
/// object keyed by `$id` (`{ $moduleName, meta, ... }`).
pub fn migrate_legacy_colour_key_modules(modules: &mut Map<String, Value>) {
    for module in modules.values_mut() {
        let Some(object) = module.as_object_mut() else {
            continue;
        };
        let Some(module_name) = object
            .get("$moduleName")
            .and_then(Value::as_str)
            .map(str::to_owned)
        else {
            continue;
        };
        if let Some(meta) = object.get_mut("meta").and_then(Value::as_object_mut) {
            migrate_legacy_colour_key_meta(&module_name, meta);
        }
    }
}

/// Apply the pixel-removal (Colour/Chroma Key) migration to a document's
/// top-level `modules` object.
///
/// Preset, Scene and `engine-state.json` documents share that layout; every
/// other key (and every other module) is left byte-for-byte unchanged.
pub fn migrate_legacy_colour_key_document(document: &mut Value) {
    let Some(object) = document.as_object_mut() else {
        return;
    };
    if let Some(Value::Object(modules)) = object.get_mut("modules") {
        migrate_legacy_colour_key_modules(modules);
    }
}

/// The `dataTypes` key for a shader prop kind.
fn prop_kind_name(kind: PropKind) -> &'static str {
    match kind {
        PropKind::Float => "float",
        PropKind::Int => "int",
        PropKind::Bool => "bool",
        PropKind::Enum => "enum",
        PropKind::Vec2 => "vec2",
        PropKind::Vec3 => "vec3",
        PropKind::Vec4 => "vec4",
        PropKind::Color => "color",
    }
}

/// The synthetic `quality` prop: every ISF module and Point10 scene reports
/// it, regardless of what the header declares. The inspector renders it as
/// a dropdown; the compositor reads it to pick a render target size.
const QUALITY_PROP: &str = "quality";

fn quality_members() -> Vec<modv_engine::props::EnumMember> {
    [
        ("Global (follow the Quality setting)", "global"),
        ("Full (100%)", "full"),
        ("Balanced (75%)", "balanced"),
        ("Performance (50%)", "performance"),
    ]
    .into_iter()
    .map(|(label, value)| modv_engine::props::EnumMember {
        label: label.to_string(),
        value: Value::String(value.to_string()),
    })
    .collect()
}

/// The synthetic Quality prop descriptor shared by ISF and Point10 modules.
fn quality_schema() -> PropSchema {
    PropSchema {
        type_: "enum".to_string(),
        min: None,
        max: None,
        strict: false,
        abs: false,
        default: Some(Value::String("global".to_string())),
        enum_members: Some(quality_members()),
    }
}

/// The Quality prop's default value.
fn quality_default() -> Value {
    Value::String("global".to_string())
}

/// Serialise a [`PropSchema`] the way the JS prop descriptors are shaped.
fn schema_json(schema: &PropSchema) -> Value {
    let mut map = Map::new();
    map.insert("type".to_string(), json!(schema.type_));
    if let Some(default) = &schema.default {
        map.insert("default".to_string(), default.clone());
    }
    if let Some(members) = &schema.enum_members {
        map.insert(
            "options".to_string(),
            Value::Array(
                members
                    .iter()
                    .map(|member| {
                        json!({
                            "label": member.label,
                            "value": member.value,
                        })
                    })
                    .collect(),
            ),
        );
    }
    if let Some(min) = schema.min {
        map.insert("min".to_string(), json!(min));
    }
    if let Some(max) = schema.max {
        map.insert("max".to_string(), json!(max));
    }
    if schema.strict {
        map.insert("strict".to_string(), json!(true));
    }
    if schema.abs {
        map.insert("abs".to_string(), json!(true));
    }
    Value::Object(map)
}

/// Shader modules that declare a texture input next to their scalar props.
///
/// The shader prop layout only carries numeric lanes, so a texture prop is not
/// part of [`modv_renderers::shader::uniforms::PropLayout`]. The compositor
/// resolves it and binds the selected view as the module's sampled canvas.
/// Glyph Rain-like Point10 scenes declare theirs on the scene schema instead.
pub const SHADER_TEXTURE_PROPS: &[(&str, &str)] = &[("Caustic Observatory", "sample")];

/// The texture prop a shader module declares, if any.
pub fn shader_texture_prop(module_name: &str) -> Option<&'static str> {
    SHADER_TEXTURE_PROPS
        .iter()
        .find_map(|(name, prop)| (*name == module_name).then_some(*prop))
}

/// The schema for a shader module's texture input.
fn shader_texture_schema() -> PropSchema {
    PropSchema {
        type_: "texture".to_string(),
        min: None,
        max: None,
        strict: false,
        abs: false,
        default: Some(json!({ "type": "inherit", "options": {} })),
        enum_members: None,
    }
}

/// Build a [`PropSchema`] from a shader prop declaration.
fn schema_for_shader(prop: &ShaderProp) -> PropSchema {
    PropSchema {
        type_: prop_kind_name(prop.kind).to_string(),
        min: Some(prop.min),
        max: Some(prop.max),
        // JS shader props never set `strict`.
        strict: false,
        abs: false,
        default: Some(default_shader_prop_value(prop)),
        enum_members: None,
    }
}

/// Build a [`PropSchema`] from a 2D prop descriptor.
fn schema_for_two_d(module_name: &str, prop: &TwoDProp) -> PropSchema {
    let (strict, abs) = two_d_prop_flags(module_name, prop.name);
    PropSchema {
        type_: prop.prop_type.to_string(),
        min: prop.min,
        max: prop.max,
        strict,
        abs,
        default: Some(prop.default.clone()),
        enum_members: prop.enum_members.as_ref().map(|members| {
            members
                .iter()
                .map(|member| modv_engine::props::EnumMember {
                    label: member.label.to_string(),
                    value: Value::String(member.value.to_string()),
                })
                .collect()
        }),
    }
}

/// The `(strict, abs)` coercion flags of a 2D prop, from [`TWO_D_PROP_FLAGS`].
fn two_d_prop_flags(module_name: &str, prop: &str) -> (bool, bool) {
    TWO_D_PROP_FLAGS
        .iter()
        .find(|(module, name, ..)| *module == module_name && *name == prop)
        .map(|(_, _, strict, abs)| (*strict, *abs))
        .unwrap_or((false, false))
}

/// Build a [`PropSchema`] from a Point10 scene prop declaration.
///
/// The JS scene schemas always declare `min`/`max` and clamp on read
/// (`sceneProps.js: readSceneProps`), so the engine marks the numeric props
/// `strict`: an out-of-range `modules/updateProp` (a hand-edited preset, an
/// input link) is stored already clamped instead of only being clamped when the
/// scene reads it. Booleans are `type: "bool"` and go through the plain
/// `!= false` read, exactly like `props.useAgc`.
fn schema_for_point10(prop: &SceneProp) -> PropSchema {
    let is_texture = prop.kind == ScenePropKind::Texture;
    let is_text = prop.kind == ScenePropKind::Text;
    PropSchema {
        type_: scene_prop_kind_name(prop.kind).to_string(),
        min: (!is_texture && !is_text).then_some(f64::from(prop.min)),
        max: (!is_texture && !is_text).then_some(f64::from(prop.max)),
        strict: prop.kind == ScenePropKind::Float,
        abs: false,
        default: Some(default_scene_prop_value(prop)),
        enum_members: None,
    }
}

/// The `dataTypes` key for a Point10 prop kind.
fn scene_prop_kind_name(kind: ScenePropKind) -> &'static str {
    match kind {
        ScenePropKind::Float => "float",
        ScenePropKind::Bool => "bool",
        ScenePropKind::Texture => "texture",
        ScenePropKind::Text => "text",
    }
}

/// The JSON default for a Point10 prop declaration.
///
/// `SceneProp` stores the default as an `f32`; going through the shortest
/// round-trip decimal keeps the JSON readable and identical to the JS literals
/// (`0.05` stays `0.05`, not `0.05000000074505806`). Whole numbers are written
/// as floats (`1.0`) so every float prop has the same JSON number shape as the
/// shader and 2D default paths.
fn default_scene_prop_value(prop: &SceneProp) -> Value {
    match prop.kind {
        ScenePropKind::Bool => json!(prop.default != 0.0),
        ScenePropKind::Texture => json!({ "type": "inherit", "options": {} }),
        ScenePropKind::Text => json!(prop.text_default),
        ScenePropKind::Float => {
            let text = prop.default.to_string();
            let text = if text.contains(['.', 'e', 'E']) {
                text
            } else {
                format!("{text}.0")
            };
            serde_json::from_str(&text).unwrap_or_else(|_| json!(f64::from(prop.default)))
        }
    }
}

/// The JSON default for a shader prop declaration.
///
/// `ShaderProp` carries one `f64` default (every in-tree prop is a scalar
/// float); vector and colour kinds fan that number out to their lanes so the
/// shape is still a valid value for the type. `bool`/`int`/`enum` are cast to
/// their canonical scalar form, mirroring `dataTypes.js`.
fn default_shader_prop_value(prop: &ShaderProp) -> Value {
    match prop.kind {
        PropKind::Float => json!(prop.default),
        PropKind::Int | PropKind::Enum => json!(prop.default.round() as i64),
        PropKind::Bool => json!(prop.default != 0.0),
        PropKind::Vec2 => json!([prop.default, prop.default]),
        PropKind::Vec3 => json!([prop.default, prop.default, prop.default]),
        PropKind::Vec4 => json!([prop.default, prop.default, prop.default, prop.default]),
        PropKind::Color => json!({
            "r": prop.default,
            "g": prop.default,
            "b": prop.default,
            "a": prop.default,
        }),
    }
}

/// Build a [`PropSchema`] from a synthesised ISF prop.
///
/// `renderers/isf/index.js:210-275` never sets `strict` for ISF inputs, even
/// when the header declares `MIN`/`MAX`, so the schema keeps the bounds as
/// control metadata but does **not** clamp writes. That is the JS behaviour:
/// `modules/updateProp` only clamps `strict` props, and the shader receives
/// out-of-range values unchanged.
fn schema_for_milk(prop: &MilkProp) -> PropSchema {
    PropSchema {
        type_: prop.type_.as_str().to_string(),
        min: prop.min,
        max: prop.max,
        strict: false,
        abs: false,
        default: Some(default_milk_prop_value(prop)),
        enum_members: prop.enum_members.as_ref().map(|members| {
            members
                .iter()
                .map(|member| modv_engine::props::EnumMember {
                    label: if member.label.is_empty() {
                        member.value.to_string()
                    } else {
                        member.label.clone()
                    },
                    value: member.value.clone(),
                })
                .collect()
        }),
    }
}

fn default_milk_prop_value(prop: &MilkProp) -> Value {
    match prop.type_ {
        MilkPropType::Float => prop.default.clone().unwrap_or_else(|| json!(0.0)),
        MilkPropType::Bool => prop.default.clone().unwrap_or(json!(false)),
        MilkPropType::Enum => prop
            .enum_members
            .as_ref()
            .and_then(|members| {
                members
                    .iter()
                    .find(|member| member.selected)
                    .or_else(|| members.first())
            })
            .map(|member| member.value.clone())
            .unwrap_or(Value::Null),
        MilkPropType::Vec4 | MilkPropType::Vec2 => prop.default.clone().unwrap_or(Value::Null),
        MilkPropType::Texture | MilkPropType::Event => Value::Null,
    }
}

fn schema_for_isf(prop: &IsfProp) -> PropSchema {
    PropSchema {
        type_: prop.type_.as_str().to_string(),
        min: prop.min,
        max: prop.max,
        strict: false,
        abs: false,
        default: Some(default_isf_prop_value(prop)),
        enum_members: prop.enum_members.as_ref().map(|members| {
            members
                .iter()
                .map(|member| modv_engine::props::EnumMember {
                    label: if member.label.is_empty() {
                        member.value.to_string()
                    } else {
                        member.label.clone()
                    },
                    value: member.value.clone(),
                })
                .collect()
        }),
    }
}

/// The JSON default for an ISF prop, mirroring `getPropDefault`
/// (`utils/get-prop-default.js:10-19`) and the synthesiser.
///
/// * `float` always has a default (the header `DEFAULT`, else `0.0`).
/// * `bool` always has one (`Boolean(DEFAULT)`).
/// * `enum` takes the value of its `selected` member. The JS returns
///   `undefined` when no member matches the header `DEFAULT`; this port falls
///   back to the first member so a control always has a sensible value. (The
///   runtime still uses the document `DEFAULT` for the uniform, so the
///   rendered result is unchanged.)
/// * `point2D` always has one (the synthesiser substitutes `[0, 0]`).
/// * `color` only has one when the header declares `DEFAULT`.
/// * `image`/`event` have no default in JS; they map to `null`.
fn default_isf_prop_value(prop: &IsfProp) -> Value {
    match prop.type_ {
        IsfPropType::Float => prop.default.clone().unwrap_or_else(|| json!(0.0)),
        IsfPropType::Bool => prop.default.clone().unwrap_or(json!(false)),
        IsfPropType::Enum => prop
            .enum_members
            .as_ref()
            .and_then(|members| {
                members
                    .iter()
                    .find(|member| member.selected)
                    .or_else(|| members.first())
            })
            .map(|member| member.value.clone())
            .unwrap_or(Value::Null),
        IsfPropType::Vec4 | IsfPropType::Vec2 => prop.default.clone().unwrap_or(Value::Null),
        IsfPropType::Texture | IsfPropType::Event => Value::Null,
    }
}

/// How many folders below a user ISF root are scanned (the root is depth 0).
const USER_ISF_MAX_DEPTH: usize = 8;

/// Upper bound on directory entries visited under one user ISF root.
const USER_ISF_MAX_ENTRIES: usize = 4096;

/// Shader extensions (case-insensitive) collected by the ISF scanner.
const ISF_EXTENSIONS: &[&str] = &["fs"];
/// Preset extensions (case-insensitive) collected by the MilkDrop scanner.
const MILKDROP_EXTENSIONS: &[&str] = &["mlk", "milk"];

/// Limits for one module-directory walk, shared by the ISF and MilkDrop
/// scanners.
#[derive(Clone, Copy, Debug)]
struct IsfScanLimits {
    recursive: bool,
    max_depth: usize,
    max_entries: usize,
}

impl IsfScanLimits {
    /// The built-in corpus is flat and deterministic at its current size.
    const CORPUS: Self = Self {
        recursive: false,
        max_depth: 0,
        max_entries: usize::MAX,
    };

    /// User folders may be organised in subfolders, with a bound on runaway
    /// trees.
    const USER: Self = Self {
        recursive: true,
        max_depth: USER_ISF_MAX_DEPTH,
        max_entries: USER_ISF_MAX_ENTRIES,
    };
}

/// A module name claimed by more than one user ISF file.
#[derive(Clone, Debug, PartialEq, Eq)]
struct DuplicateIsfName {
    name: String,
    kept: PathBuf,
    ignored: Vec<PathBuf>,
}

/// One parsed shader together with the file it came from (used to report which
/// path won a duplicate-name collision).
#[derive(Clone, Debug)]
struct ScannedIsf {
    path: PathBuf,
    definition: IsfDefinition,
}

/// One sorted, bounded walk of a user module directory.
///
/// `extensions` selects which files are collected (case-insensitively) and
/// `label` names the module kind in warning messages. The walker is shared by
/// the ISF (`.fs`) and MilkDrop (`.mlk`/`.milk`) scanners so both honour
/// identical hidden/temporary/symlink skips and the depth/entry caps carried by
/// [`IsfScanLimits`] (the user caps reuse [`USER_ISF_MAX_DEPTH`] and
/// [`USER_ISF_MAX_ENTRIES`]). Every extension is matched in the same pass, so
/// those caps count each directory entry once rather than once per extension.
struct ModuleFileScan {
    limits: IsfScanLimits,
    extensions: &'static [&'static str],
    label: &'static str,
    files: Vec<PathBuf>,
    visited: usize,
    depth_limited: bool,
    entry_limited: bool,
}

impl ModuleFileScan {
    /// The ISF scanner: case-insensitive `.fs`, labelled "ISF" in warnings.
    fn collect_isf(root: &Path, limits: IsfScanLimits) -> Self {
        Self::collect_with_extensions(root, limits, ISF_EXTENSIONS, "ISF")
    }

    /// The MilkDrop scanner: case-insensitive `.mlk`/`.milk`, labelled
    /// "MilkDrop" in warnings.
    fn collect_milkdrop(root: &Path, limits: IsfScanLimits) -> Self {
        Self::collect_with_extensions(root, limits, MILKDROP_EXTENSIONS, "MilkDrop")
    }

    /// A generic scanner for the given extensions and warning label.
    fn collect_with_extensions(
        root: &Path,
        limits: IsfScanLimits,
        extensions: &'static [&'static str],
        label: &'static str,
    ) -> Self {
        let mut scan = Self {
            limits,
            extensions,
            label,
            files: Vec::new(),
            visited: 0,
            depth_limited: false,
            entry_limited: false,
        };
        scan.walk(root, 0);
        // Sort by full path so registration order is stable even when the
        // platform returns directory entries in hash order.
        scan.files.sort();
        if scan.depth_limited {
            eprintln!(
                "engine: WARN {} scan depth limit ({}) reached under {}; deeper folders were skipped",
                scan.label,
                limits.max_depth,
                root.display()
            );
        }
        if scan.entry_limited {
            eprintln!(
                "engine: WARN {} scan entry limit ({}) reached under {}; remaining files were skipped",
                scan.label,
                limits.max_entries,
                root.display()
            );
        }
        scan
    }

    fn walk(&mut self, dir: &Path, depth: usize) {
        let entries = match fs::read_dir(dir) {
            Ok(entries) => entries,
            Err(error) => {
                let suffix = if depth == 0 {
                    format!("; no {} modules registered from it", self.label)
                } else {
                    "; skipping that folder".to_owned()
                };
                eprintln!(
                    "engine: WARN {} directory {} is not readable: {error}{suffix}",
                    self.label,
                    dir.display()
                );
                return;
            }
        };

        // Sorting each directory makes the entry cap deterministic as well as
        // the final file order.
        let mut entries: Vec<_> = entries.filter_map(Result::ok).collect();
        entries.sort_by_key(|entry| entry.file_name());

        for entry in entries {
            if self.visited >= self.limits.max_entries {
                self.entry_limited = true;
                return;
            }
            self.visited += 1;

            let name = entry.file_name();
            let Some(name) = name.to_str() else {
                continue;
            };
            if is_ignored_media_name(name) {
                continue;
            }
            let Ok(file_type) = entry.file_type() else {
                continue;
            };
            let path = entry.path();
            if file_type.is_dir() {
                if !self.limits.recursive {
                    continue;
                }
                if depth < self.limits.max_depth {
                    self.walk(&path, depth + 1);
                } else {
                    self.depth_limited = true;
                }
                continue;
            }
            // Symlinks are deliberately not followed: a link cycle must not
            // turn a user module folder into an unbounded walk.
            if !file_type.is_file() {
                continue;
            }
            if path
                .extension()
                .and_then(|extension| extension.to_str())
                .is_some_and(|extension| {
                    self.extensions
                        .iter()
                        .any(|candidate| extension.eq_ignore_ascii_case(candidate))
                })
            {
                self.files.push(path);
            }
        }
    }
}

/// The `*.fs` files under `dir`, sorted by path and bounded by `limits`.
fn scan_isf_paths(dir: &Path, limits: IsfScanLimits) -> Vec<PathBuf> {
    ModuleFileScan::collect_isf(dir, limits).files
}

/// Scan the corpus and every extra user directory, then resolve duplicate
/// module names deterministically.
///
/// The built-in corpus is scanned first and flat, so it keeps winning against
/// a user shader with the same stem (existing Scene references never change
/// meaning). Extra directories are sorted before scanning; within a directory
/// the walk is sorted too, so the **first sorted path** wins a duplicate. The
/// ignored copies are collected so the caller can report them once.
fn collect_isf_definitions(
    isf_dir: Option<&Path>,
    extra_dirs: &[PathBuf],
) -> (Vec<IsfDefinition>, Vec<DuplicateIsfName>) {
    let mut scanned = Vec::new();
    if let Some(dir) = isf_dir {
        scanned.extend(scan_isf_directory(dir, IsfScanLimits::CORPUS));
    }
    let mut extras: Vec<&Path> = extra_dirs.iter().map(PathBuf::as_path).collect();
    extras.sort();
    extras.dedup();
    for dir in extras {
        scanned.extend(scan_isf_directory(dir, IsfScanLimits::USER));
    }

    let mut kept: std::collections::HashMap<String, PathBuf> = std::collections::HashMap::new();
    let mut seen_paths = std::collections::HashSet::new();
    let mut duplicate_index: std::collections::HashMap<String, usize> =
        std::collections::HashMap::new();
    let mut definitions = Vec::new();
    let mut duplicates: Vec<DuplicateIsfName> = Vec::new();
    for entry in scanned {
        // An extra root nested inside another watched root reaches the same
        // file twice; that is not a name collision.
        if !seen_paths.insert(entry.path.clone()) {
            continue;
        }
        let name = entry.definition.name.clone();
        if let Some(first) = kept.get(&name) {
            if let Some(&index) = duplicate_index.get(&name) {
                duplicates[index].ignored.push(entry.path);
            } else {
                let index = duplicates.len();
                duplicates.push(DuplicateIsfName {
                    name: name.clone(),
                    kept: first.clone(),
                    ignored: vec![entry.path],
                });
                duplicate_index.insert(name, index);
            }
            continue;
        }
        kept.insert(name, entry.path.clone());
        definitions.push(entry.definition);
    }
    (definitions, duplicates)
}

/// Parse the `*.fs` files found by [`scan_isf_paths`] into definitions.
fn scan_isf_directory(dir: &Path, limits: IsfScanLimits) -> Vec<ScannedIsf> {
    let files = scan_isf_paths(dir, limits);

    let mut definitions = Vec::with_capacity(files.len());
    let mut failed = 0usize;
    for path in files {
        let Some(stem) = path.file_stem().and_then(|stem| stem.to_str()) else {
            eprintln!(
                "engine: WARN skipping ISF shader with a non-UTF-8 file name: {}",
                path.display()
            );
            failed += 1;
            continue;
        };
        let name = stem.to_string();
        let fragment = match fs::read_to_string(&path) {
            Ok(source) => source,
            Err(error) => {
                eprintln!(
                    "engine: WARN skipping ISF shader {} (read failed: {error})",
                    path.display()
                );
                failed += 1;
                continue;
            }
        };
        let vertex_path = path.with_extension("vs");
        let vertex = if vertex_path.is_file() {
            match fs::read_to_string(&vertex_path) {
                Ok(source) => Some(source),
                Err(error) => {
                    eprintln!(
                        "engine: WARN skipping ISF shader {} (vertex sidecar read failed: {error})",
                        path.display()
                    );
                    failed += 1;
                    continue;
                }
            }
        } else {
            None
        };

        match parse_isf(&fragment, vertex.as_deref()) {
            Ok(document) => {
                let meta = meta_from_document(&document);
                let props = synthesise_props(&document).into_iter().collect();
                definitions.push(ScannedIsf {
                    path,
                    definition: IsfDefinition {
                        name,
                        meta,
                        props,
                        document,
                    },
                });
            }
            Err(error) => {
                eprintln!(
                    "engine: WARN skipping ISF shader {} (parse failed: {error})",
                    path.display()
                );
                failed += 1;
            }
        }
    }

    eprintln!(
        "engine: INFO registered {} ISF module(s) from {} ({} failed)",
        definitions.len(),
        dir.display(),
        failed
    );
    definitions
}

/// The `.mlk`/`.milk` files under `dir`, sorted by path and bounded by `limits`.
fn scan_milk_paths(dir: &Path, limits: IsfScanLimits) -> Vec<PathBuf> {
    ModuleFileScan::collect_milkdrop(dir, limits).files
}

/// Collect MilkDrop presets from user directories.
///
/// Roots are sorted and deduplicated before walking. Each root is scanned with
/// the same bounded walker as user ISF folders (see [`ModuleFileScan`]):
/// case-insensitive `.mlk`/`.milk` matches, sorted paths, hidden/temporary
/// entries and symlinks skipped, recursion capped by [`USER_ISF_MAX_DEPTH`] and
/// [`USER_ISF_MAX_ENTRIES`]. The first sorted path wins a duplicate file stem;
/// later duplicates are logged and skipped. Each preset is parsed header-only
/// with [`parse_milk`]; an unreadable or unparsable file is likewise logged and
/// skipped. The module name is the file stem, exactly like the ISF arm.
fn collect_milkdrop_definitions(user_dirs: &[PathBuf]) -> Vec<MilkdropDefinition> {
    let mut dirs: Vec<&Path> = user_dirs.iter().map(PathBuf::as_path).collect();
    dirs.sort_unstable();
    dirs.dedup();

    let mut seen_names: std::collections::HashSet<String> = std::collections::HashSet::new();
    let mut definitions = Vec::new();
    for dir in dirs {
        for path in scan_milk_paths(dir, IsfScanLimits::USER) {
            let Some(stem) = path.file_stem().and_then(|stem| stem.to_str()) else {
                eprintln!(
                    "engine: WARN skipping MilkDrop preset with a non-UTF-8 file name: {}",
                    path.display()
                );
                continue;
            };
            let name = stem.to_string();
            let content = match fs::read_to_string(&path) {
                Ok(content) => content,
                Err(error) => {
                    eprintln!(
                        "engine: WARN skipping MilkDrop preset {} (read failed: {error})",
                        path.display()
                    );
                    continue;
                }
            };
            let document = match parse_milk(&content, &name) {
                Ok(document) => document,
                Err(error) => {
                    eprintln!(
                        "engine: WARN skipping MilkDrop preset {} (parse failed: {error})",
                        path.display()
                    );
                    continue;
                }
            };
            if !seen_names.insert(name.clone()) {
                eprintln!(
                    "engine: WARN duplicate MilkDrop preset name `{name}`: keeping the first; ignoring {}",
                    path.display()
                );
                continue;
            }
            let meta = milk_meta_from_document(&document);
            let props = milk_synthesise_props(&document);
            definitions.push(MilkdropDefinition {
                name,
                meta,
                props,
                document,
            });
        }
    }
    definitions
}

#[cfg(test)]
mod tests {
    use super::*;
    use modv_renderers::milkdrop::MILKDROP_LOOK_PROP_NAMES;

    #[test]
    fn definition_index_is_built_once() {
        let registry = ModuleRegistry::builtin();
        let first = registry.definition_index();
        let second = registry.definition_index();
        assert!(
            std::ptr::eq(first, second),
            "definition index must be built once, not per prop lookup"
        );

        // The indexed lookup must still resolve every registered built-in.
        if let Value::Object(map) = registry.registered_modules_ref() {
            for name in map.keys() {
                assert!(
                    registry.shader_module(name).is_some()
                        || registry.two_d_definition(name).is_some()
                        || registry.point10_definition(name).is_some()
                        || registry.isf_definition(name).is_some()
                        || registry.milkdrop_definition(name).is_some(),
                    "definition index lost {name}"
                );
            }
        }
    }

    #[test]
    fn module_type_matches_meta_fields_type_for_every_builtin() {
        let registry = ModuleRegistry::builtin();
        let Value::Object(map) = registry.registered_modules_ref() else {
            panic!("registered modules must be an object");
        };
        for name in map.keys() {
            let expected = registry
                .meta_fields(name)
                .and_then(|meta| meta.get("type").cloned());
            let actual = registry.module_type(name).map(|kind| json!(kind));
            assert_eq!(actual, expected, "module_type mismatch for {name}");
        }
    }

    #[test]
    fn kind_index_covers_every_registered_module_and_is_built_once() {
        let registry = ModuleRegistry::builtin();
        let index = registry.kind_index();
        if let Value::Object(map) = registry.registered_modules_ref() {
            for name in map.keys() {
                assert!(
                    index.contains_key(name),
                    "registry kind index is missing {name}"
                );
            }
        }
        assert!(
            std::ptr::eq(index, registry.kind_index()),
            "kind index must be built once, not per frame"
        );
    }

    /// The per-frame UI snapshot reads this document for every registered
    /// module. Rebuilding it per read cost milliseconds within the frame
    /// budget, so the registry must serve one cached document.
    #[test]
    fn registered_modules_document_is_built_once() {
        let registry = ModuleRegistry::builtin();
        let first = registry.registered_modules_ref();
        let second = registry.registered_modules_ref();
        assert!(
            std::ptr::eq(first, second),
            "registered_modules_ref rebuilt the registry document"
        );
        assert_eq!(
            registry.registered_modules(),
            *first,
            "the owned copy must match the cached document"
        );
    }

    #[test]
    fn registry_knows_both_module_kinds() {
        let registry = ModuleRegistry::builtin();
        assert_eq!(registry.kind("Bands"), Some(ModuleKind::Shader));
        assert_eq!(registry.kind("Ball"), Some(ModuleKind::TwoD));
        assert_eq!(registry.kind("Not A Module"), None);
        assert_eq!(registry.shader_modules().len(), 35);
        assert_eq!(registry.two_d_definitions().len(), 16);
    }

    #[test]
    fn text_cube_is_registered_with_text_and_timing_props() {
        let registry = ModuleRegistry::builtin();
        assert_eq!(registry.kind("Text Cube"), Some(ModuleKind::Point10));
        let defaults = registry
            .default_props("Text Cube")
            .expect("Text Cube has prop defaults");
        assert_eq!(
            defaults.get("text").and_then(Value::as_str),
            Some("TEXT CUBE"),
            "Text Cube must ship a usable default text"
        );
        assert_eq!(
            defaults.get("period").and_then(Value::as_f64),
            Some(1.0),
            "one beat/second per face by default"
        );
        assert_eq!(
            defaults.get("timingMode").and_then(Value::as_f64),
            Some(0.0),
            "beats mode by default"
        );
        for key in ["glow", "trail", "energy", "hue"] {
            assert!(
                defaults.get(key).and_then(Value::as_f64).is_some(),
                "Text Cube must expose the {key} effect prop"
            );
        }
        // The timing props are ordinary numeric props, so input links and
        // tweens can drive them like any other module prop.
        let schema = registry.prop_schema("Text Cube", "period");
        assert_eq!(schema.map(|schema| schema.type_), Some("float".to_string()));
        let schema = registry.prop_schema("Text Cube", "text");
        assert_eq!(schema.map(|schema| schema.type_), Some("text".to_string()));
    }

    #[test]
    fn video_module_is_registered_with_start_and_finish_trims() {
        let registry = ModuleRegistry::builtin();
        assert_eq!(registry.kind("Video"), Some(ModuleKind::TwoD));
        let defaults = registry
            .default_props("Video")
            .expect("Video has prop defaults");
        for key in [
            "texture",
            "cropTop",
            "cropRight",
            "cropBottom",
            "cropLeft",
            "scale",
            "offsetX",
            "offsetY",
            "constrain",
        ] {
            assert!(
                defaults.get(key).is_some(),
                "Video is missing Texture 2D's `{key}` prop"
            );
        }
        assert_eq!(
            defaults["start"],
            json!(0.0),
            "start defaults to the beginning"
        );
        assert_eq!(defaults["finish"], json!(1.0), "finish defaults to the end");
        assert!(
            defaults.get("progress").is_none(),
            "the progress input must be removed"
        );
        for prop in ["start", "finish"] {
            let schema = registry
                .prop_schema("Video", prop)
                .unwrap_or_else(|| panic!("{prop} schema"));
            assert_eq!(schema.type_, "float");
            assert_eq!(schema.min, Some(0.0));
            assert_eq!(schema.max, Some(1.0));
        }
    }

    #[test]
    fn two_d_meta_fields_match_the_js_descriptors() {
        let registry = ModuleRegistry::builtin();
        let ball = registry.meta_fields("Ball").expect("Ball is registered");
        assert_eq!(ball["name"], json!("Ball"));
        assert_eq!(ball["author"], json!("2xAA"));
        assert_eq!(ball["version"], json!("1.0.1"));
        assert_eq!(ball["type"], json!("2d"));
        assert_eq!(ball["audioFeatures"], json!(["zcr", "rms"]));
        assert!(ball.get("category").is_none());
        assert!(ball.get("previewWithOutput").is_none());

        // Text declares neither author nor version (`Text.js`), so the spread
        // leaves them out.
        let text = registry.meta_fields("Text").expect("Text is registered");
        assert!(text.get("author").is_none());
        assert!(text.get("version").is_none());

        // Effects-category modules carry `category`; the two JS descriptors
        // that set `previewWithOutput` keep it.
        let pixelate = registry
            .meta_fields("Pixelate")
            .expect("Pixelate is registered");
        assert_eq!(pixelate["category"], json!("effects"));
        assert_eq!(pixelate["previewWithOutput"], json!(true));
        assert!(
            registry
                .meta_fields("Smear")
                .unwrap()
                .get("previewWithOutput")
                .is_none()
        );
    }

    fn meta_tags(registry: &ModuleRegistry, name: &str) -> Vec<String> {
        registry.meta_fields(name).expect("registered")["tags"]
            .as_array()
            .unwrap_or_else(|| panic!("{name} has no tags array"))
            .iter()
            .map(|tag| tag.as_str().expect("tag string").to_string())
            .collect()
    }

    #[test]
    fn meta_fields_carry_searchable_tags_for_every_builtin() {
        let registry = ModuleRegistry::builtin();

        // The reference example: Spore Grove is biological.
        let spore = meta_tags(&registry, "Spore Grove");
        for expected in ["mushroom", "spore", "biology", "scene", "point10"] {
            assert!(spore.iter().any(|tag| tag == expected), "{spore:?}");
        }

        let Value::Object(map) = registry.registered_modules_ref() else {
            panic!("registered modules must be an object");
        };
        for name in map.keys() {
            let tags = meta_tags(&registry, name);
            assert!(tags.len() >= 2, "{name} only has {tags:?}");
            for tag in &tags {
                assert_eq!(
                    tag,
                    &tag.to_lowercase(),
                    "{name} tag {tag:?} is not lowercase"
                );
            }
            let mut sorted = tags.clone();
            sorted.sort();
            sorted.dedup();
            assert_eq!(
                sorted.len(),
                tags.len(),
                "{name} has duplicate tags: {tags:?}"
            );
            let kind = registry.kind(name).expect("kind");
            assert!(
                tags.iter().any(|tag| tag == kind.as_str()),
                "{name} is missing its renderer tag {:?}: {tags:?}",
                kind.as_str()
            );
        }
    }

    #[test]
    fn gallery_category_files_native_generators_out_of_effects() {
        let registry = ModuleRegistry::builtin();
        assert_eq!(registry.gallery_category("Plasma"), Some("2d-scenes"));
        assert_eq!(registry.gallery_category("Bands"), Some("2d-scenes"));
        assert_eq!(registry.gallery_category("Ball"), Some("2d-scenes"));
        assert_eq!(registry.gallery_category("Spore Grove"), Some("3d-scenes"));
        assert_eq!(
            registry.gallery_category("Caustic Observatory"),
            Some("effects")
        );

        let plasma = registry
            .meta_fields("Plasma")
            .expect("Plasma is registered");
        assert_eq!(plasma["galleryCategory"], json!("2d-scenes"));
        assert!(
            plasma["tags"]
                .as_array()
                .unwrap()
                .iter()
                .any(|tag| tag == "scene"),
            "the generator baseline tag follows the corrected section: {plasma:?}"
        );
    }

    #[test]
    fn isf_generators_are_scenes_while_filters_and_transitions_are_effects() {
        let dir = write_inline_isf(
            r#"/*{ "CATEGORIES": ["generator"] }*/
            void main() { gl_FragColor = vec4(0.0); }"#,
        );
        let registry = ModuleRegistry::build(Some(&dir));
        assert_eq!(
            registry.gallery_category("Inline Test"),
            Some("2d-scenes"),
            "an image-free generator is not an effect"
        );
        assert_eq!(
            registry.meta_fields("Inline Test").unwrap()["galleryCategory"],
            json!("2d-scenes")
        );
        std::fs::remove_dir_all(&dir).ok();

        let dir = write_inline_isf(
            r#"/*{ "CATEGORIES": ["generator", "raymarch"] }*/
            vec3 ro; void main() { gl_FragColor = vec4(0.0); }"#,
        );
        let registry = ModuleRegistry::build(Some(&dir));
        assert_eq!(registry.gallery_category("Inline Test"), Some("3d-scenes"));
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn every_corpus_generator_is_a_scene_and_every_filter_is_an_effect() {
        let corpus = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../resources/isf");
        let registry = ModuleRegistry::build(Some(&corpus));
        for definition in registry.isf_definitions() {
            let name = &definition.name;
            // A module can belong to several Gallery sections (`galleryCategories`):
            // consumption decides the `effects` membership, generation the
            // scene membership, so a scene-declared filter (Ponder Orb, a
            // raymarched generator that also projects the inherited canvas)
            // is filed under both.
            let meta = registry.meta_fields(name).expect("meta");
            let categories: Vec<&str> = meta
                .get("galleryCategories")
                .and_then(Value::as_array)
                .map(|values| values.iter().filter_map(Value::as_str).collect())
                .unwrap_or_default();
            assert!(
                !categories.is_empty(),
                "{name} carries no galleryCategories"
            );
            assert_eq!(
                meta["galleryCategory"].as_str(),
                Some(categories[0]),
                "{name}: galleryCategory must stay the primary section"
            );
            match definition.document.filter_type() {
                "filter" | "transition" => assert!(
                    categories.contains(&"effects"),
                    "{name} consumes an image input and must be an effect: {categories:?}"
                ),
                _ => assert!(
                    categories.contains(&"2d-scenes") || categories.contains(&"3d-scenes"),
                    "{name} is a generator but was filed as {categories:?}"
                ),
            }
            if name == "Ponder Orb" {
                assert!(
                    categories.contains(&"effects") && categories.contains(&"3d-scenes"),
                    "Ponder Orb is both an effect (it projects the inherited \
                     canvas) and a 3D scene (a raymarched generator): {categories:?}"
                );
            }
            let tags = registry.descriptive_tags(name).expect("tags");
            if categories.contains(&"effects") {
                assert!(
                    tags.iter().any(|tag| tag == "effect"),
                    "{name} ({categories:?}) is missing the effect baseline: {tags:?}"
                );
            }
            if categories
                .iter()
                .any(|c| *c == "2d-scenes" || *c == "3d-scenes")
            {
                assert!(
                    tags.iter().any(|tag| tag == "scene"),
                    "{name} ({categories:?}) is missing the scene baseline: {tags:?}"
                );
            }
        }
    }

    #[test]
    fn isf_meta_fields_include_header_categories_as_tags() {
        let source = r#"/*{
            "CREDIT": "by test",
            "CATEGORIES": ["Generator", "Particles"],
            "TAGS": ["organic", "Generator"]
        }*/
        void main() { gl_FragColor = vec4(0.0); }"#;
        let dir = write_inline_isf(source);
        let registry = ModuleRegistry::build(Some(&dir));
        let tags = meta_tags(&registry, "Inline Test");
        for expected in ["generator", "particles", "organic", "scene", "isf"] {
            assert!(tags.iter().any(|tag| tag == expected), "{tags:?}");
        }
        assert_eq!(
            tags.iter()
                .filter(|tag| tag.as_str() == "generator")
                .count(),
            1,
            "{tags:?}"
        );
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn two_d_default_props_are_the_descriptor_defaults() {
        let registry = ModuleRegistry::builtin();
        let props = registry
            .default_props("Ball")
            .expect("Ball has prop defaults");
        assert_eq!(props["amount"], json!(10));
        assert_eq!(props["speed"], json!(2.0));
        assert_eq!(props["wrap"], json!(false));
        // The tween default is the raw palette control object, as in JS.
        assert!(props["color"]["data"].is_array());
        assert_eq!(props["color"]["duration"], json!(10000));
    }

    #[test]
    fn two_d_prop_schema_carries_the_js_coercion_flags() {
        let registry = ModuleRegistry::builtin();

        // Polygon.js:29-37 — `strict: true` clamps, `type: "int"` rounds.
        let stroke = registry
            .prop_schema("Polygon", "strokeWeight")
            .expect("Polygon declares strokeWeight");
        assert_eq!(stroke.type_, "int");
        assert_eq!(stroke.min, Some(1.0));
        assert_eq!(stroke.max, Some(20.0));
        assert!(stroke.strict);

        // Ball.js:38-48 — `size` is bounded but takes `abs`, not `strict`.
        let size = registry
            .prop_schema("Ball", "size")
            .expect("Ball declares size");
        assert!(!size.strict);
        assert!(size.abs);

        // A bounded prop with no flags stays unclamped.
        let speed = registry
            .prop_schema("Ball", "speed")
            .expect("Ball declares speed");
        assert!(!speed.strict && !speed.abs);
        assert_eq!(speed.max, Some(20.0));

        assert!(registry.prop_schema("Ball", "nope").is_none());
        assert!(registry.prop_schema("Not A Module", "amount").is_none());
    }

    #[test]
    fn create_two_d_builds_the_named_instance() {
        let registry = ModuleRegistry::builtin();
        let module = registry.create_two_d("Smear").expect("Smear is registered");
        assert_eq!(module.meta().name, "Smear");
        assert!(registry.create_two_d("Bands").is_none());
    }

    // ————————————————— Point10 scenes (M4) —————————————————

    #[test]
    fn registered_modules_cover_every_kind_and_match_meta_fields() {
        let registry = ModuleRegistry::builtin();
        let registered = registry.registered_modules();
        let map = registered.as_object().expect("registered is an object");

        for name in ["Bands", "Ball", "Point10 Chromatic Line"] {
            let entry = map.get(name).unwrap_or_else(|| panic!("{name} missing"));
            assert_eq!(
                entry["meta"],
                json!(registry.meta_fields(name).expect("meta fields")),
                "{name} meta must match meta_fields"
            );
            assert!(
                entry["props"]
                    .as_object()
                    .is_some_and(|props| !props.is_empty()),
                "{name} must expose prop descriptors"
            );
        }

        // Built-in shader + 2D + Point10 definitions, all unique.
        assert_eq!(map.len(), 35 + 16 + 64, "built-in shader + 2D + Point10");
        assert_eq!(map["Bands"]["props"]["u_ringWidth"]["type"], json!("float"));
        assert_eq!(map["Bands"]["props"]["u_ringWidth"]["min"], json!(0.01));
    }

    #[test]
    fn registry_knows_the_point10_scenes() {
        let registry = ModuleRegistry::builtin();
        assert_eq!(
            registry.kind("Point10 Chromatic Line"),
            Some(ModuleKind::Point10)
        );
        assert_eq!(
            registry.kind("Point10 Chromatic Wave"),
            Some(ModuleKind::Point10)
        );
        assert_eq!(registry.kind("Point10 Waveform"), Some(ModuleKind::Point10));
        // Point10 names are their own kind, not 2D modules.
        assert_eq!(registry.kind("Ball"), Some(ModuleKind::TwoD));
        assert_eq!(registry.kind("Point10 Not A Scene"), None);
        assert_eq!(
            registry.point10_definitions().len(),
            64,
            "Point10 scene definitions"
        );
    }

    #[test]
    fn point10_definitions_match_the_wrapper_modules() {
        let registry = ModuleRegistry::builtin();
        let names: Vec<&str> = registry
            .point10_definitions()
            .iter()
            .map(|definition| definition.meta.name)
            .collect();
        assert_eq!(
            names,
            vec![
                "Point10 Chromatic Line",
                "Point10 Chromatic Wave",
                "Point10 Particle Field",
                "Point10 Spiral Particles",
                "Point10 Waveform",
                "Plane9 Square Tunnel",
                "Plane9 Light Tunnel",
                "Plane9 Wormhole",
                "Plane9 It Is Coming For You",
                "Point10 Water Ripple",
                "Point10 Mycelium",
                "Point10 Around Plus",
                "Point10 Ultra HDR",
                "Plane9 Mirror Cube",
                "Plane9 Color Cube",
                "Plane9 Boxy",
                "Plane9 Sound Cube",
                "Plane9 Hollow Cube",
                "Point10 Hollow Cuboid",
                "Point10 Hollow Cube Layers",
                "Point10 Hollow Cube Blur",
                "Point10 Attractor Particles",
                "Point10 DVD Room",
                "Point10 Rolling Fire",
                "Point10 Ball Of Fire",
                "Point10 Smoke Room",
                "Point10 Latent Backrooms",
                "Plane9 Sun",
                "Plane9 Earth",
                "Plane9 The Cave",
                "Plane9 Colors",
                "Plane9 Gradient",
                "Plane9 Noise Warp",
                "Plane9 Rorschach",
                "Plane9 Xor",
                "Plane9 Truchet Tentacles",
                "Plane9 Blob Fade",
                "Plane9 Though The Noise",
                "Plane9 Tv Noise",
                "Plane9 Circle Crossover",
                "Plane9 Abstract Clouds",
                "Plane9 Magic Smoke Box",
                "Plane9 Color Blob",
                "Plane9 Stargate Event Horizon",
                "Plane9 Color Beams",
                "Plane9 Mirror Tunnel",
                "Plane9 Cloud Flight",
                "Plane9 Spiky",
                "Plane9 Evil Box",
                "Caustic Observatory 3D",
                "Spore Grove",
                "Plane9 Music Waves",
                "Plane9 Hypno Toad",
                "Plane9 Cell Culture",
                "Point10 Glyph Rain",
                "Plane9 Waves of Sin",
                "Plane9 Gravity Spectrum",
                "Bumpy Metaballs",
                "Tesseract",
                "Cyber Spore",
                "Shatter",
                "Text Cube",
                "Plane9 Relief Tunnel",
                "Ocean2",
            ]
        );

        for definition in registry.point10_definitions() {
            let expected_author = match definition.meta.name {
                name if name.starts_with("Plane9 ") => "Plane9 (Joakim Dahl)",
                "Caustic Observatory 3D" | "Spore Grove" | "Tesseract" => "mrdoob",
                "Bumpy Metaballs" | "Cyber Spore" | "Shatter" => "thespite",
                "Text Cube" | "Ocean2" => "modV",
                _ => "Point10",
            };
            assert_eq!(
                definition.meta.author, expected_author,
                "author for {}",
                definition.meta.name
            );
            assert_eq!(definition.meta.version, "1.0.0");
            // The JS wrappers register as `2d` modules so Scene documents and
            // presets keep resolving them (`adapter.js:857-866`).
            assert_eq!(definition.meta.module_type, "2d");
            assert_eq!(definition.meta.audio_features, &["bass", "mid", "treble"]);
            assert!(!definition.props.is_empty());

            // The levers come first and the scene schema follows
            // (`adapter.js:868-871`).
            let levers: Vec<&str> = definition.props[..6].iter().map(|prop| prop.name).collect();
            assert_eq!(
                levers,
                vec![
                    "gain",
                    "smoothing",
                    "bassGain",
                    "midGain",
                    "trebleGain",
                    "useAgc"
                ]
            );
        }

        // Categories mirror the legacy JS metadata and are independent of
        // render scale: Chromatic Line, Chromatic Wave and Waveform are filed
        // under 2D Scenes, while Particle Field, Spiral Particles, Sun and
        // Earth stay under 3D Scenes, as do the heavy ones.
        let category = |name: &str| {
            registry
                .point10_definition(name)
                .expect("registered")
                .meta
                .category
        };
        assert_eq!(category("Point10 Chromatic Line"), "2d-scenes");
        assert_eq!(category("Point10 Chromatic Wave"), "2d-scenes");
        assert_eq!(category("Point10 Waveform"), "2d-scenes");
        assert_eq!(category("Point10 Particle Field"), "3d-scenes");
        assert_eq!(category("Point10 Spiral Particles"), "3d-scenes");
        assert_eq!(category("Point10 Sun"), "3d-scenes");
        assert_eq!(category("Point10 Earth"), "3d-scenes");
        assert_eq!(category("Caustic Observatory 3D"), "3d-scenes");
        assert_eq!(category("Ocean2"), "3d-scenes");
    }

    #[test]
    fn point10_meta_fields_match_the_js_wrapper() {
        let registry = ModuleRegistry::builtin();
        let meta = registry
            .meta_fields("Point10 Chromatic Wave")
            .expect("registered");
        assert_eq!(meta["name"], json!("Point10 Chromatic Wave"));
        assert_eq!(meta["author"], json!("Point10"));
        assert_eq!(meta["version"], json!("1.0.0"));
        assert_eq!(meta["type"], json!("2d"));
        assert_eq!(meta["category"], json!("2d-scenes"));
        assert_eq!(meta["audioFeatures"], json!(["bass", "mid", "treble"]));

        let waveform = registry
            .meta_fields("Point10 Waveform")
            .expect("registered");
        assert_eq!(waveform["category"], json!("2d-scenes"));
    }

    #[test]
    fn point10_default_props_are_the_scene_defaults() {
        let registry = ModuleRegistry::builtin();

        // `sceneProps.js: CHROMATIC_LINE_PROPS` + the levers.
        let props = registry
            .default_props("Point10 Chromatic Wave")
            .expect("registered");
        assert_eq!(props["gain"], json!(1.0));
        assert_eq!(props["smoothing"], json!(0.0));
        assert_eq!(props["bassGain"], json!(1.0));
        assert_eq!(props["useAgc"], json!(true));
        assert_eq!(props["distortion"], json!(0.05));
        assert_eq!(props["amplitude"], json!(1.0));
        assert_eq!(props["glow"], json!(1.0));

        let waveform = registry
            .default_props("Point10 Waveform")
            .expect("registered");
        assert_eq!(waveform["height"], json!(1.0));
        assert_eq!(waveform["speed"], json!(1.0));
        assert_eq!(waveform["opacity"], json!(1.0));

        // Every registered scene has a default for every declared prop.
        for definition in registry.point10_definitions() {
            let props = registry
                .default_props(definition.meta.name)
                .expect("defaults");
            for prop in &definition.props {
                assert!(
                    props.get(prop.name).is_some(),
                    "{} is missing a default for {}",
                    definition.meta.name,
                    prop.name
                );
            }
        }
    }

    #[test]
    fn point10_texture_source_prop_defaults_to_inherit() {
        let registry = ModuleRegistry::builtin();
        let schema = registry
            .prop_schema("Point10 Glyph Rain", "input")
            .expect("Glyph Rain declares an input texture prop");
        assert_eq!(schema.type_, "texture");
        assert!(schema.min.is_none() && schema.max.is_none());
        assert_eq!(
            schema.default,
            Some(json!({ "type": "inherit", "options": {} }))
        );

        let defaults = registry
            .default_props("Point10 Glyph Rain")
            .expect("Glyph Rain defaults");
        assert_eq!(
            defaults["input"],
            json!({ "type": "inherit", "options": {} })
        );

        let sample = registry
            .prop_schema("Caustic Observatory 3D", "sample")
            .expect("Caustic Observatory 3D declares a sample texture prop");
        assert_eq!(sample.type_, "texture");
        assert!(sample.min.is_none() && sample.max.is_none());
        assert_eq!(
            sample.default,
            Some(json!({ "type": "inherit", "options": {} }))
        );
        let defaults = registry
            .default_props("Caustic Observatory 3D")
            .expect("Caustic Observatory 3D defaults");
        assert_eq!(
            defaults["sample"],
            json!({ "type": "inherit", "options": {} })
        );

        // The portable shader module carries the same texture input; the
        // compositor binds it to `u_modVCanvas`.
        let shader_sample = registry
            .prop_schema("Caustic Observatory", "sample")
            .expect("Caustic Observatory declares a sample texture prop");
        assert_eq!(shader_sample.type_, "texture");
        assert_eq!(
            shader_sample.default,
            Some(json!({ "type": "inherit", "options": {} }))
        );
        let shader_defaults = registry
            .default_props("Caustic Observatory")
            .expect("Caustic Observatory defaults");
        assert_eq!(
            shader_defaults["sample"],
            json!({ "type": "inherit", "options": {} })
        );
        let registered = registry.registered_modules();
        assert_eq!(
            registered["Caustic Observatory"]["props"]["sample"]["type"],
            json!("texture"),
            "the Inspector needs the sample schema to draw the texture picker"
        );
    }

    #[test]
    fn caustic_observatory_reads_its_sample_texture() {
        let scene = Point10SceneKind::create("Caustic Observatory 3D")
            .expect("Caustic Observatory 3D must be a registered scene");
        assert!(
            scene.wants_input(),
            "the bowl's sample texture must be resolved before the scene draws"
        );
    }

    #[test]
    fn point10_prop_schema_clamps_like_the_scene_binder() {
        let registry = ModuleRegistry::builtin();

        let gain = registry
            .prop_schema("Point10 Chromatic Wave", "gain")
            .expect("gain is declared");
        assert_eq!(gain.type_, "float");
        assert_eq!(gain.min, Some(0.0));
        assert_eq!(gain.max, Some(4.0));
        assert!(gain.strict);

        let use_agc = registry
            .prop_schema("Point10 Waveform", "useAgc")
            .expect("useAgc is declared");
        assert_eq!(use_agc.type_, "bool");
        assert!(!use_agc.strict);
        assert_eq!(use_agc.default, Some(json!(true)));

        assert!(
            registry
                .prop_schema("Point10 Waveform", "notAProp")
                .is_none()
        );
    }

    #[test]
    fn create_point10_builds_the_named_scene() {
        let registry = ModuleRegistry::builtin();

        let scene = registry
            .create_point10_instance("Point10 Waveform")
            .expect("Waveform is registered");
        assert_eq!(scene.name(), "Point10 Waveform");

        let boxed = registry
            .create_point10("Point10 Waveform")
            .expect("Waveform is registered");
        assert_eq!(boxed.name(), "Point10 Waveform");

        assert!(registry.create_point10("Bands").is_none());
        assert!(registry.create_point10_instance("Not A Scene").is_none());
    }

    #[test]
    fn every_registered_scene_constructs() {
        let registry = ModuleRegistry::builtin();
        for definition in registry.point10_definitions() {
            let scene = registry
                .create_point10(definition.meta.name)
                .unwrap_or_else(|| {
                    panic!(
                        "{} is registered but has no constructor in Point10SceneKind",
                        definition.meta.name
                    )
                });
            assert_eq!(
                scene.name(),
                definition.meta.name,
                "the constructor returns the definition it is registered under"
            );
        }
    }

    // ————————————————— ISF corpus (WS-4) —————————————————

    /// Write one inline ISF shader into a fresh temporary directory and return
    /// that directory.
    fn write_inline_isf(source: &str) -> std::path::PathBuf {
        let unique = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|duration| duration.as_nanos())
            .unwrap_or(0);
        let dir =
            std::env::temp_dir().join(format!("modv-isf-registry-{}-{unique}", std::process::id()));
        std::fs::create_dir_all(&dir).expect("temp corpus directory");
        std::fs::write(dir.join("Inline Test.fs"), source).expect("inline shader written");
        dir
    }

    /// Every input kind the synthesiser handles, in declaration order.
    const INLINE_ISF: &str = r#"/*{
        "CREDIT": "by test",
        "DESCRIPTION": "inline corpus entry",
        "VSN": "2.1",
        "ISFVSN": "2",
        "MODV_CATEGORY": "3D Scenes",
        "INPUTS": [
            { "NAME": "gain", "TYPE": "float", "MIN": 0.0, "MAX": 2.0, "DEFAULT": 0.75 },
            { "NAME": "flip", "TYPE": "bool", "DEFAULT": true },
            { "NAME": "mode", "LABEL": "ignored", "TYPE": "long", "DEFAULT": 2,
              "VALUES": [0, 2, 5], "LABELS": ["zero", "two", "five"] },
            { "NAME": "tint", "TYPE": "color", "DEFAULT": [0.5, 0.25, 0.0, 1.0] },
            { "NAME": "centre", "TYPE": "point2D", "DEFAULT": [0.25, 0.75] },
            { "NAME": "inputImage", "TYPE": "image" },
            { "NAME": "restart", "TYPE": "event" }
        ]
    }*/
    void main() { gl_FragColor = vec4(0.0); }
    "#;

    #[test]
    fn isf_props_match_the_javascript_synthesis() {
        let dir = write_inline_isf(INLINE_ISF);
        let registry = ModuleRegistry::build(Some(&dir));
        assert_eq!(registry.kind("Inline Test"), Some(ModuleKind::Isf));

        let props = registry
            .default_props("Inline Test")
            .expect("the shader declares props");
        assert_eq!(props["gain"], json!(0.75));
        assert_eq!(props["flip"], json!(true));
        assert_eq!(props["mode"], json!(2), "the selected enum member");
        assert_eq!(props["tint"], json!([0.5, 0.25, 0.0, 1.0]));
        assert_eq!(props["centre"], json!([0.25, 0.75]));
        assert_eq!(props["inputImage"], json!(null));
        assert_eq!(props["restart"], json!(null));

        let definition = registry
            .isf_definition("Inline Test")
            .expect("registered definition");
        let kinds: Vec<&str> = definition
            .props
            .iter()
            .map(|(_, prop)| prop.type_.as_str())
            .collect();
        assert_eq!(
            kinds,
            vec!["float", "bool", "enum", "vec4", "vec2", "texture", "event"]
        );
        assert_eq!(definition.props[0].1.step, Some(0.01));
        assert_eq!(definition.props[2].1.label, "mode");

        // `setupModule` metadata, including the image-input preview flag.
        assert_eq!(definition.meta.author.as_deref(), Some("by test"));
        assert_eq!(
            definition.meta.description.as_deref(),
            Some("inline corpus entry")
        );
        assert_eq!(definition.meta.version.as_deref(), Some("2.1"));
        assert_eq!(definition.meta.category.as_deref(), Some("3d-scenes"));
        assert!(definition.meta.preview_with_output);
        assert_eq!(definition.meta.isf_version, 2.0);

        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn isf_meta_fields_map_to_the_js_module_meta() {
        let dir = write_inline_isf(INLINE_ISF);
        let registry = ModuleRegistry::build(Some(&dir));
        let meta = registry.meta_fields("Inline Test").expect("registered");
        assert_eq!(meta["name"], json!("Inline Test"));
        assert_eq!(meta["author"], json!("by test"));
        assert_eq!(meta["description"], json!("inline corpus entry"));
        assert_eq!(meta["version"], json!("2.1"));
        assert_eq!(meta["type"], json!("isf"));
        assert_eq!(meta["category"], json!("3d-scenes"));
        assert_eq!(meta["isfVersion"], json!(2.0));
        assert_eq!(meta["previewWithOutput"], json!(true));
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn isf_prop_schemas_keep_bounds_but_do_not_clamp() {
        let dir = write_inline_isf(INLINE_ISF);
        let registry = ModuleRegistry::build(Some(&dir));

        let gain = registry.prop_schema("Inline Test", "gain").expect("float");
        assert_eq!(gain.type_, "float");
        assert_eq!(gain.min, Some(0.0));
        assert_eq!(gain.max, Some(2.0));
        assert!(!gain.strict, "ISF synthesis never sets strict");
        assert!(!gain.abs);

        // The store's coercion pipeline must leave an out-of-range write alone
        // (the JS renderer only clamps `strict` props).
        let coerced = modv_engine::props::coerce_prop_value(&gain, &json!(99.0));
        assert_eq!(coerced, json!(99.0));

        let mode = registry.prop_schema("Inline Test", "mode").expect("enum");
        assert_eq!(mode.type_, "enum");
        assert_eq!(mode.default, Some(json!(2)));

        let image = registry
            .prop_schema("Inline Test", "inputImage")
            .expect("texture");
        assert_eq!(image.type_, "texture");

        let event = registry
            .prop_schema("Inline Test", "restart")
            .expect("event");
        assert_eq!(event.type_, "event");

        std::fs::remove_dir_all(&dir).ok();
    }

    /// The vendored ISF corpus directory, or `None` when this checkout does
    /// not have it (the test then skips).
    fn corpus_dir() -> Option<PathBuf> {
        let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../resources/isf");
        dir.is_dir().then_some(dir)
    }

    /// The e2e gallery-category contract (`isfGalleryCategories.spec.js:1-30`):
    /// every named corpus entry is registered as an ISF module whose meta
    /// category is `3d-scenes`.
    fn assert_isf_modules_are_3d_scenes(names: &[&str]) {
        let Some(corpus) = corpus_dir() else {
            eprintln!("skipping ISF category test: the corpus is missing");
            return;
        };
        let registry = ModuleRegistry::build(Some(&corpus));

        for name in names {
            assert_eq!(
                registry.kind(name),
                Some(ModuleKind::Isf),
                "{name} should be registered from the corpus"
            );
            let meta = registry
                .meta_fields(name)
                .unwrap_or_else(|| panic!("{name} is registered but has no meta"));
            assert_eq!(meta["type"], json!("isf"), "{name}");
            assert_eq!(meta["category"], json!("3d-scenes"), "{name}");
        }
    }

    #[test]
    fn tunnel_isf_modules_are_registered_as_3d_scenes() {
        assert_isf_modules_are_3d_scenes(&[
            "digital-crystal-tunnel",
            "pixel-tunnel",
            "fractal-mage-tunnel",
            "lopy-frac-tunnel",
            "fractal-mountain-tunnel",
        ]);
    }

    #[test]
    fn nc_sa_scene_isf_modules_are_registered_as_3d_scenes() {
        assert_isf_modules_are_3d_scenes(&["Helix Eye", "Traced Tunnel", "Hot Shower"]);
    }

    #[test]
    fn isf_corpus_directory_is_scanned_into_definitions() {
        let corpus = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../resources/isf");
        if !corpus.is_dir() {
            eprintln!("skipping ISF corpus test: {} is missing", corpus.display());
            return;
        }

        let registry = ModuleRegistry::build(Some(&corpus));
        let definitions = registry.isf_definitions();
        let file_count = std::fs::read_dir(&corpus)
            .expect("corpus directory reads")
            .filter_map(Result::ok)
            .filter(|entry| {
                entry
                    .path()
                    .extension()
                    .and_then(|extension| extension.to_str())
                    .is_some_and(|extension| extension.eq_ignore_ascii_case("fs"))
            })
            .count();
        assert!(
            definitions.len() >= 340,
            "expected at least 340 parsable shaders, got {}",
            definitions.len()
        );
        assert!(
            definitions.len() <= file_count,
            "registered more definitions ({}) than .fs files ({file_count})",
            definitions.len()
        );

        for name in [
            "Color Invert",
            "Bloom",
            "badtv",
            "Circular Screen",
            "Posterize",
            "Vignette",
            "ASCII Art",
            "Colour Key",
        ] {
            assert_eq!(
                registry.kind(name),
                Some(ModuleKind::Isf),
                "{name} should be registered from the corpus"
            );
        }

        // A known filter exposes its image input and float props.
        let bloom = registry.isf_definition("Bloom").expect("Bloom registered");
        assert!(bloom.prop("inputImage").is_some());
        assert!(bloom.prop("blurAmount").is_some());
        assert!(bloom.meta.preview_with_output);
        assert!(bloom.document.passes.len() > 1, "Bloom is multi-pass");

        // Colour Key is the shipped chroma-key filter: an image input plus a
        // key colour and three float controls.
        let colour_key = registry
            .isf_definition("Colour Key")
            .expect("Colour Key registered");
        assert_eq!(colour_key.meta.filter_type, "filter");
        assert!(colour_key.meta.preview_with_output);
        assert_eq!(
            colour_key.prop("inputImage").map(|prop| prop.type_),
            Some(IsfPropType::Texture)
        );
        assert_eq!(
            colour_key.prop("keyColor").map(|prop| prop.type_),
            Some(IsfPropType::Vec4)
        );
        for control in ["tolerance", "softness", "spill"] {
            assert_eq!(
                colour_key.prop(control).map(|prop| prop.type_),
                Some(IsfPropType::Float),
                "Colour Key must expose the {control} float control"
            );
        }
    }

    #[test]
    fn colour_key_metadata_declares_copy_default_without_changing_vhs_glitch() {
        let Some(corpus) = corpus_dir() else {
            eprintln!("skipping ISF metadata test: the corpus is missing");
            return;
        };
        let registry = ModuleRegistry::build(Some(&corpus));

        let colour_key = registry
            .meta_fields("Colour Key")
            .expect("Colour Key is registered");
        assert_eq!(
            colour_key.get("defaultCompositeOperation"),
            Some(&json!("copy")),
            "Colour Key must advertise its pixel-removal copy default to module creation and Help"
        );
        let description = colour_key
            .get("description")
            .and_then(Value::as_str)
            .expect("Colour Key has a user-facing description");
        let description = description.to_ascii_lowercase();
        assert!(
            description.contains("copy") && description.contains("default"),
            "Colour Key's description must mention its copy-blend default: {description}"
        );

        let vhs = registry
            .meta_fields("VHS Glitch")
            .expect("VHS Glitch is registered");
        assert_eq!(
            vhs.get("defaultCompositeOperation"),
            None,
            "ordinary canvas-sampling ISFs keep the implicit normal default"
        );
        assert_eq!(
            vhs.get("description"),
            Some(&json!("VHS Glitch Style")),
            "VHS Glitch's user-facing metadata must remain unchanged"
        );
    }

    #[test]
    fn chroma_key_defaults_to_copy_blend_like_colour_key() {
        let Some(corpus) = corpus_dir() else {
            eprintln!("skipping ISF metadata test: the corpus is missing");
            return;
        };
        let registry = ModuleRegistry::build(Some(&corpus));

        assert_eq!(
            registry.kind("Chroma Key"),
            Some(ModuleKind::Isf),
            "Chroma Key should be registered from the corpus shader"
        );
        let chroma_key = registry
            .isf_definition("Chroma Key")
            .expect("Chroma Key is registered");
        assert_eq!(chroma_key.meta.filter_type, "filter");
        assert!(chroma_key.meta.preview_with_output);
        assert_eq!(
            chroma_key.prop("inputImage").map(|prop| prop.type_),
            Some(IsfPropType::Texture)
        );
        assert_eq!(
            chroma_key.prop("keyColor").map(|prop| prop.type_),
            Some(IsfPropType::Vec4)
        );
        for control in ["tolerance", "softness", "spill"] {
            assert_eq!(
                chroma_key.prop(control).map(|prop| prop.type_),
                Some(IsfPropType::Float),
                "Chroma Key must expose the {control} float control"
            );
        }

        let meta = registry
            .meta_fields("Chroma Key")
            .expect("Chroma Key has module metadata");
        assert_eq!(
            meta.get("defaultCompositeOperation"),
            Some(&json!("copy")),
            "Chroma Key must advertise its pixel-removal copy default to module creation and Help"
        );
        let description = meta
            .get("description")
            .and_then(Value::as_str)
            .expect("Chroma Key has a user-facing description")
            .to_ascii_lowercase();
        assert!(
            description.contains("copy") && description.contains("default"),
            "Chroma Key's description must mention its copy-blend default: {description}"
        );

        let mut legacy_meta = Map::new();
        legacy_meta.insert("compositeOperation".to_string(), json!("normal"));
        migrate_legacy_colour_key_meta("Chroma Key", &mut legacy_meta);
        assert_eq!(
            legacy_meta.get("compositeOperation"),
            Some(&json!("copy")),
            "legacy Chroma Key modules must migrate away from source-over compositing"
        );
        assert_eq!(
            legacy_meta.get("defaultCompositeOperation"),
            Some(&json!("copy")),
            "migrated Chroma Key metadata must record the copy default"
        );
    }

    fn registry_temp_dir(prefix: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "{prefix}-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map_or(0, |duration| duration.as_nanos())
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("temp registry dir");
        dir
    }

    fn write_shader(path: &Path, name: &str, description: &str) {
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent).expect("shader parent");
        }
        std::fs::write(
            path,
            format!(
                r#"/*{{
  "NAME": "{name}",
  "DESCRIPTION": "{description}",
  "CREDIT": "modV",
  "ISFVSN": "2",
  "CATEGORIES": ["Effects"],
  "INPUTS": []
}}*/
void main() {{ gl_FragColor = vec4(1.0); }}
"#
            ),
        )
        .expect("write test shader");
    }

    #[test]
    fn extra_isf_directories_are_scanned_recursively() {
        let dir = registry_temp_dir("modv-isf-nested");
        write_shader(
            &dir.join("artist/pack/Deep Shader.fs"),
            "Deep Shader",
            "nested in two folders",
        );
        write_shader(
            &dir.join("artist/Top Shader.fs"),
            "Top Shader",
            "directly in a subfolder",
        );
        std::fs::write(
            dir.join("artist/pack/Deep Shader.vs"),
            "void main() { gl_Position = vec4(0.0); }\n",
        )
        .expect("nested vertex sidecar");

        let registry = ModuleRegistry::build_with_extra(None, std::slice::from_ref(&dir));

        assert_eq!(registry.kind("Deep Shader"), Some(ModuleKind::Isf));
        assert_eq!(registry.kind("Top Shader"), Some(ModuleKind::Isf));
        let deep = registry
            .isf_definition("Deep Shader")
            .expect("nested shader registered");
        assert!(
            deep.document.vertex_source.is_some(),
            "a nested .fs picks up its sibling .vs"
        );

        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn extra_isf_scan_ignores_hidden_and_temporary_entries() {
        let dir = registry_temp_dir("modv-isf-ignored");
        write_shader(
            &dir.join("artist/Visible Shader.fs"),
            "Visible Shader",
            "kept",
        );
        write_shader(
            &dir.join("artist/.hidden/Hidden Folder Shader.fs"),
            "Hidden Folder Shader",
            "hidden directory",
        );
        write_shader(
            &dir.join("artist/.Hidden Shader.fs"),
            ".Hidden Shader",
            "hidden file",
        );
        std::fs::write(dir.join("artist/Backup Shader.fs~"), "backup").expect("editor backup");
        std::fs::write(dir.join("artist/Swap Shader.fs.tmp"), "swap").expect("editor swap");
        std::fs::write(dir.join("artist/Swap Shader.fs.part"), "part").expect("partial write");

        let registry = ModuleRegistry::build_with_extra(None, std::slice::from_ref(&dir));
        let names: Vec<&str> = registry
            .isf_definitions()
            .iter()
            .map(|definition| definition.name.as_str())
            .collect();

        assert_eq!(names, vec!["Visible Shader"]);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn duplicate_user_isf_stems_keep_the_first_sorted_directory() {
        let root = registry_temp_dir("modv-isf-duplicate");
        let first = root.join("a-pack");
        let second = root.join("b-pack");
        write_shader(
            &first.join("Shared Shader.fs"),
            "Shared Shader",
            "from a-pack",
        );
        write_shader(
            &second.join("Shared Shader.fs"),
            "Shared Shader",
            "from b-pack",
        );

        // The extra directories are supplied in reverse order on purpose: the
        // scan sorts them so the result does not depend on caller order.
        let registry = ModuleRegistry::build_with_extra(None, &[second, first]);

        let definition = registry
            .isf_definition("Shared Shader")
            .expect("duplicate name still registers once");
        assert_eq!(definition.meta.description.as_deref(), Some("from a-pack"));
        assert_eq!(
            registry
                .isf_definitions()
                .iter()
                .filter(|definition| definition.name == "Shared Shader")
                .count(),
            1
        );

        let (definitions, duplicates) =
            collect_isf_definitions(None, &[root.join("b-pack"), root.join("a-pack")]);
        assert_eq!(definitions.len(), 1);
        assert_eq!(duplicates.len(), 1, "the duplicate is reported");
        assert_eq!(duplicates[0].name, "Shared Shader");
        assert_eq!(duplicates[0].kept, root.join("a-pack/Shared Shader.fs"));
        assert_eq!(
            duplicates[0].ignored,
            vec![root.join("b-pack/Shared Shader.fs")]
        );

        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn overlapping_user_isf_roots_are_not_reported_as_duplicates() {
        let root = registry_temp_dir("modv-isf-overlap");
        write_shader(
            &root.join("pack/Only Shader.fs"),
            "Only Shader",
            "one file, two roots",
        );

        let (definitions, duplicates) =
            collect_isf_definitions(None, &[root.clone(), root.join("pack")]);

        assert_eq!(definitions.len(), 1);
        assert!(
            duplicates.is_empty(),
            "a file reached through two roots is not a duplicate"
        );
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn user_isf_scan_enforces_depth_and_entry_caps() {
        let dir = registry_temp_dir("modv-isf-caps");

        // Default depth cap: a folder at depth `USER_ISF_MAX_DEPTH` is
        // scanned (the root is depth 0), one below it is not.
        let mut deep = dir.join("a");
        for _ in 1..USER_ISF_MAX_DEPTH {
            deep.push("d");
        }
        write_shader(&deep.join("At Limit.fs"), "At Limit", "at the depth cap");
        deep.push("one-more");
        write_shader(&deep.join("Too Deep.fs"), "Too Deep", "below the depth cap");

        let found = scan_isf_paths(&dir, IsfScanLimits::USER);
        let names: Vec<String> = found
            .iter()
            .filter_map(|path| path.file_stem().and_then(|stem| stem.to_str()))
            .map(str::to_string)
            .collect();
        assert!(names.iter().any(|name| name == "At Limit"));
        assert!(
            !names.iter().any(|name| name == "Too Deep"),
            "folders below the depth cap are not scanned"
        );

        // Entry cap: entries are visited in sorted order, so the first files
        // win and the scan stops before reading the rest of the tree.
        let entries = registry_temp_dir("modv-isf-entries");
        for index in 0..5 {
            write_shader(
                &entries.join(format!("Shader {index}.fs")),
                &format!("Shader {index}"),
                "entry cap",
            );
        }
        let limits = IsfScanLimits {
            recursive: true,
            max_depth: USER_ISF_MAX_DEPTH,
            max_entries: 2,
        };
        let capped = scan_isf_paths(&entries, limits);
        let capped_names: Vec<String> = capped
            .iter()
            .filter_map(|path| path.file_stem().and_then(|stem| stem.to_str()))
            .map(str::to_string)
            .collect();
        assert_eq!(capped_names, vec!["Shader 0", "Shader 1"]);

        let _ = std::fs::remove_dir_all(dir);
        let _ = std::fs::remove_dir_all(entries);
    }

    #[test]
    fn extra_isf_directories_register_new_shaders() {
        let dir = std::env::temp_dir().join(format!(
            "modv-extra-isf-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map_or(0, |duration| duration.as_nanos())
        ));
        std::fs::create_dir_all(&dir).expect("create extra ISF dir");
        std::fs::write(
            dir.join("VmodV Test Shader.fs"),
            r#"/*{
  "NAME": "VmodV Test Shader",
  "DESCRIPTION": "VmodV registration test",
  "CREDIT": "modV",
  "ISFVSN": "2",
  "CATEGORIES": ["Effects"],
  "INPUTS": []
}*/
void main() { gl_FragColor = vec4(1.0); }
"#,
        )
        .expect("write test shader");
        let registry = ModuleRegistry::build_with_extra(None, std::slice::from_ref(&dir));
        assert!(
            registry
                .isf_definitions()
                .iter()
                .any(|definition| definition.name == "VmodV Test Shader"),
            "extra ISF directory was not registered"
        );
        let _ = std::fs::remove_dir_all(dir);
    }

    // ————————————————— MilkDrop presets (integration 1) —————————————————

    /// A minimal parsable `.mlk` preset. The title uses the `Name - Author`
    /// convention so `meta_from_document` recovers the author; the file stem
    /// is the module name (the same contract ISF uses).
    fn write_milk_preset(path: &Path, name: &str) {
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent).expect("milk preset parent");
        }
        std::fs::write(path, format!("[preset00]\ntitle={name} - Test Author\n"))
            .expect("write test milk preset");
    }

    #[test]
    fn milkdrop_preset_is_discovered_as_a_module() {
        let dir = registry_temp_dir("modv-milk-registry");
        write_milk_preset(&dir.join("Preset Name.mlk"), "Preset Name");

        let registry = ModuleRegistry::build_with_milkdrop(None, &[], std::slice::from_ref(&dir));

        assert_eq!(registry.kind("Preset Name"), Some(ModuleKind::Milkdrop));
        assert!(
            registry.milkdrop_definition("Preset Name").is_some(),
            "the preset has a MilkDrop definition"
        );
        assert_eq!(registry.milkdrop_definitions().len(), 1);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn the_bundled_milkdrop_corpus_registers_as_modules() {
        // `resources/milkdrop` is the corpus the installers ship; every file in
        // it must reach the Gallery as a `milkdrop` module, not just compile in
        // the renderer's own test.
        let corpus = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../resources/milkdrop");
        assert!(
            corpus.is_dir(),
            "the bundled MilkDrop corpus is missing at {}",
            corpus.display()
        );

        let registry =
            ModuleRegistry::build_with_milkdrop(None, &[], std::slice::from_ref(&corpus));
        let names: Vec<&str> = registry
            .milkdrop_definitions()
            .iter()
            .map(|definition| definition.name.as_str())
            .collect();

        assert!(
            names.contains(&"M0Rf30 - Aurora Cathedral"),
            "the bundled Aurora Cathedral preset must register, got {names:?}"
        );
        assert!(
            names.len() >= 8,
            "the bundled corpus must register its eight presets, got {names:?}"
        );
        for name in &names {
            assert_eq!(
                registry.kind(name),
                Some(ModuleKind::Milkdrop),
                "{name} must be registered as a MilkDrop module"
            );
        }
    }

    #[test]
    fn with_milkdrop_sources_registers_in_memory_presets() {
        // The browser build has no filesystem scanner, so it registers the
        // bundled corpus from embedded strings. The in-memory path must produce
        // the same definition the file scanner does, and duplicates (a bundled
        // preset shadowing a built-in name) must be ignored.
        let source = "[preset00]\ntitle=Embedded Aurora - Test Author\n\
                      per_frame_1=q1 = bass;\n\
                      warp_1=`shader_body { ret = tex2D(sampler_main, uv_orig).rgb; }\n";
        let registry = ModuleRegistry::builtin()
            .with_milkdrop_sources(&[("Embedded Aurora".to_string(), source.to_string())]);

        assert_eq!(registry.kind("Embedded Aurora"), Some(ModuleKind::Milkdrop));
        let definition = registry
            .milkdrop_definition("Embedded Aurora")
            .expect("the in-memory preset registers a definition");
        assert_eq!(definition.meta.author, "Test Author");
        assert!(
            !definition.props.is_empty(),
            "the in-memory preset must synthesise its Inspector look controls"
        );
        assert!(
            registry
                .registered_modules()
                .as_object()
                .is_some_and(|modules| modules.contains_key("Embedded Aurora")),
            "the in-memory preset must appear in the Gallery module list"
        );

        // A name that is already taken is ignored, matching the scanner.
        let registry =
            registry.with_milkdrop_sources(&[("Embedded Aurora".to_string(), source.to_string())]);
        assert_eq!(registry.milkdrop_definitions().len(), 1);
    }

    #[test]
    fn milkdrop_scan_is_case_insensitive_and_extension_scoped() {
        let dir = registry_temp_dir("modv-milk-extension");
        write_milk_preset(&dir.join("Upper Preset.MLK"), "Upper Preset");
        write_milk_preset(&dir.join("Mixed Preset.Mlk"), "Mixed Preset");
        write_milk_preset(&dir.join("Not A Preset.txt"), "Not A Preset");

        let registry = ModuleRegistry::build_with_milkdrop(None, &[], std::slice::from_ref(&dir));

        assert_eq!(registry.kind("Upper Preset"), Some(ModuleKind::Milkdrop));
        assert_eq!(registry.kind("Mixed Preset"), Some(ModuleKind::Milkdrop));
        assert_eq!(
            registry.kind("Not A Preset"),
            None,
            "non-.mlk is not scanned"
        );
        let _ = std::fs::remove_dir_all(dir);
    }

    /// The upstream MilkDrop preset extension is `.milk`; discovery must accept
    /// it alongside the legacy `.mlk` (case-insensitively), while keeping the
    /// extension scoping that rejects unrelated files.
    #[test]
    fn milkdrop_scan_accepts_the_conventional_milk_extension() {
        let dir = registry_temp_dir("modv-milk-conventional-extension");
        write_milk_preset(&dir.join("Preset A.mlk"), "Preset A");
        write_milk_preset(&dir.join("Preset B.milk"), "Preset B");
        write_milk_preset(&dir.join("Preset C.MILK"), "Preset C");
        write_milk_preset(&dir.join("notes.txt"), "notes");

        let registry = ModuleRegistry::build_with_milkdrop(None, &[], std::slice::from_ref(&dir));

        assert_eq!(registry.kind("Preset A"), Some(ModuleKind::Milkdrop));
        assert_eq!(registry.kind("Preset B"), Some(ModuleKind::Milkdrop));
        assert_eq!(registry.kind("Preset C"), Some(ModuleKind::Milkdrop));
        assert_eq!(
            registry.kind("notes"),
            None,
            "non-.mlk/.milk files are still not scanned"
        );
        assert_eq!(registry.milkdrop_definitions().len(), 3);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn milkdrop_meta_fields_map_to_the_js_module_meta() {
        let dir = registry_temp_dir("modv-milk-meta");
        write_milk_preset(&dir.join("Preset Name.mlk"), "Preset Name");

        let registry = ModuleRegistry::build_with_milkdrop(None, &[], std::slice::from_ref(&dir));
        let meta = registry.meta_fields("Preset Name").expect("registered");

        assert_eq!(meta["name"], json!("Preset Name"));
        assert_eq!(meta["type"], json!("milkdrop"));
        assert_eq!(meta["category"], json!("effects"));
        assert_eq!(meta["author"], json!("Test Author"));
        assert_eq!(meta["version"], json!(1));
        assert_eq!(meta["previewWithOutput"], json!(false));
        assert_eq!(meta["description"], json!(""));

        // Caller-style defaults are not registry meta fields, exactly like the
        // ISF arm (see `build_preview_module` in `module_preview.rs`).
        assert!(meta.get("alpha").is_none());
        assert!(meta.get("enabled").is_none());
        assert!(meta.get("compositeOperation").is_none());
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn milkdrop_look_props_are_registered_with_defaults() {
        let dir = registry_temp_dir("modv-milk-props");
        write_milk_preset(&dir.join("Preset Name.mlk"), "Preset Name");

        let registry = ModuleRegistry::build_with_milkdrop(None, &[], std::slice::from_ref(&dir));

        let names = registry.prop_names("Preset Name");
        assert_eq!(names.len(), MILKDROP_LOOK_PROP_NAMES.len());
        for name in MILKDROP_LOOK_PROP_NAMES {
            assert!(names.iter().any(|declared| declared == name), "{name}");
        }
        let decay = registry
            .prop_schema("Preset Name", "decay")
            .expect("decay schema");
        assert_eq!(decay.type_, "float");
        assert_eq!(decay.default, Some(json!(0.98)));
        assert_eq!(
            registry
                .prop_schema("Preset Name", "wave_mode")
                .expect("wave mode schema")
                .type_,
            "enum"
        );
        assert!(
            registry.prop_schema("Preset Name", "anything").is_none(),
            "unknown props stay unknown"
        );
        assert!(registry.prop_schema("Preset Name", QUALITY_PROP).is_none());
        let defaults = registry
            .default_props("Preset Name")
            .expect("prop defaults resolve");
        assert_eq!(defaults["decay"], json!(0.98));
        assert_eq!(defaults["wave_mode"], json!(0));
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn milkdrop_scan_ignores_hidden_temp_and_symlink_entries() {
        let dir = registry_temp_dir("modv-milk-ignored");
        write_milk_preset(&dir.join("Visible.mlk"), "Visible");
        write_milk_preset(&dir.join(".Hidden.mlk"), "Hidden");
        write_milk_preset(&dir.join(".hidden-dir/Nested.mlk"), "Nested");
        write_milk_preset(&dir.join("Backup.mlk~"), "Backup");
        write_milk_preset(&dir.join("Swap.mlk.tmp"), "Swap");
        std::os::unix::fs::symlink(dir.join("Visible.mlk"), dir.join("Link.mlk"))
            .expect("symlinked preset");

        let registry = ModuleRegistry::build_with_milkdrop(None, &[], std::slice::from_ref(&dir));
        let names: Vec<&str> = registry
            .milkdrop_definitions()
            .iter()
            .map(|definition| definition.name.as_str())
            .collect();

        assert_eq!(names, vec!["Visible"]);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn milkdrop_scan_respects_the_shared_depth_cap() {
        let dir = registry_temp_dir("modv-milk-depth");
        let mut deep = dir.join("a");
        for _ in 1..USER_ISF_MAX_DEPTH {
            deep.push("d");
        }
        write_milk_preset(&deep.join("At Limit.mlk"), "At Limit");
        write_milk_preset(&deep.join("one-more/Too Deep.mlk"), "Too Deep");

        let registry = ModuleRegistry::build_with_milkdrop(None, &[], std::slice::from_ref(&dir));

        assert!(registry.milkdrop_definition("At Limit").is_some());
        assert!(
            registry.milkdrop_definition("Too Deep").is_none(),
            "folders below USER_ISF_MAX_DEPTH are not scanned"
        );
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn milkdrop_duplicate_stems_keep_the_first_sorted_path() {
        let root = registry_temp_dir("modv-milk-duplicate");
        std::fs::create_dir_all(root.join("a-pack")).expect("a-pack");
        std::fs::create_dir_all(root.join("b-pack")).expect("b-pack");
        std::fs::write(
            root.join("a-pack/Shared.mlk"),
            "[preset00]\ntitle=Shared - From A\n",
        )
        .expect("a-pack preset");
        std::fs::write(
            root.join("b-pack/Shared.mlk"),
            "[preset00]\ntitle=Shared - From B\n",
        )
        .expect("b-pack preset");

        // Supplied in reverse order on purpose: the scan sorts the roots.
        let registry = ModuleRegistry::build_with_milkdrop(
            None,
            &[],
            &[root.join("b-pack"), root.join("a-pack")],
        );

        let definition = registry
            .milkdrop_definition("Shared")
            .expect("duplicate stem still registers once");
        assert_eq!(definition.meta.author, "From A");
        assert_eq!(registry.milkdrop_definitions().len(), 1);
        let _ = std::fs::remove_dir_all(root);
    }

    /// A duplicate file stem across the two accepted extensions still keeps a
    /// single definition: the first sorted path wins (here the `.milk` in the
    /// alphabetically-first pack), even when the roots are supplied reversed.
    #[test]
    fn milkdrop_duplicate_stems_across_extensions_keep_the_first_sorted_path() {
        let root = registry_temp_dir("modv-milk-duplicate-extensions");
        std::fs::create_dir_all(root.join("a-pack")).expect("a-pack");
        std::fs::create_dir_all(root.join("b-pack")).expect("b-pack");
        std::fs::write(
            root.join("a-pack/Shared.milk"),
            "[preset00]\ntitle=Shared - From A\n",
        )
        .expect("a-pack preset");
        std::fs::write(
            root.join("b-pack/Shared.mlk"),
            "[preset00]\ntitle=Shared - From B\n",
        )
        .expect("b-pack preset");

        // Supplied in reverse order on purpose: the scan sorts the roots.
        let registry = ModuleRegistry::build_with_milkdrop(
            None,
            &[],
            &[root.join("b-pack"), root.join("a-pack")],
        );

        let definition = registry
            .milkdrop_definition("Shared")
            .expect("duplicate stem still registers once");
        assert_eq!(definition.meta.author, "From A");
        assert_eq!(registry.milkdrop_definitions().len(), 1);
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn milkdrop_malformed_preset_is_skipped_without_panic() {
        let dir = registry_temp_dir("modv-milk-malformed");
        std::fs::write(dir.join("Broken.mlk"), "not a preset\nfoo=1\n").expect("malformed preset");
        write_milk_preset(&dir.join("Good.mlk"), "Good");

        let registry = ModuleRegistry::build_with_milkdrop(None, &[], std::slice::from_ref(&dir));

        assert!(registry.milkdrop_definition("Broken").is_none());
        assert!(registry.milkdrop_definition("Good").is_some());
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn registered_modules_includes_the_milkdrop_bucket() {
        let dir = registry_temp_dir("modv-milk-registered");
        write_milk_preset(&dir.join("Preset Name.mlk"), "Preset Name");

        let registry = ModuleRegistry::build_with_milkdrop(None, &[], std::slice::from_ref(&dir));
        let registered = registry.registered_modules();
        let map = registered.as_object().expect("registered is an object");

        let entry = map.get("Preset Name").expect("MilkDrop module registered");
        assert_eq!(
            entry["meta"],
            json!(registry.meta_fields("Preset Name").expect("meta fields"))
        );
        assert_eq!(entry["props"]["decay"]["default"], json!(0.98));
        assert_eq!(entry["props"]["wave_mode"]["type"], json!("enum"));
        assert_eq!(
            registry
                .default_props("Preset Name")
                .expect("MilkDrop prop defaults")["decay"],
            json!(0.98)
        );
        assert!(
            entry["props"]
                .as_object()
                .is_some_and(|props| props.contains_key("decay")),
            "MilkDrop modules expose the look controls"
        );

        // Existing kinds are still registered alongside the new bucket.
        for name in ["Bands", "Ball", "Point10 Chromatic Line"] {
            assert!(map.contains_key(name), "{name} is missing");
        }
        let _ = std::fs::remove_dir_all(dir);
    }

    /// The committed registry snapshot generated from the legacy worker's
    /// `import.meta.glob` registrations. See `tests/unit/module-parity.test.js`
    /// for the generator/regenerator and the JS-side half of this guard.
    fn legacy_module_manifest() -> Value {
        let path =
            Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tests/fixtures/module-parity.json");
        let text = fs::read_to_string(&path).unwrap_or_else(|error| {
            panic!(
                "could not read the legacy module manifest {}: {error}",
                path.display()
            )
        });
        serde_json::from_str(&text).unwrap_or_else(|error| {
            panic!(
                "could not parse the legacy module manifest {}: {error}",
                path.display()
            )
        })
    }

    fn manifest_names(manifest: &Value, group: &str) -> Vec<String> {
        manifest[group]
            .as_array()
            .unwrap_or_else(|| panic!("manifest group {group:?} is not an array"))
            .iter()
            .map(|name| {
                name.as_str()
                    .unwrap_or_else(|| panic!("manifest group {group:?} has a non-string"))
                    .to_string()
            })
            .collect()
    }

    /// Assert set equality (and no duplicate registrations) and print the
    /// symmetric difference on failure instead of two 450-entry lists.
    fn assert_same_module_names(group: &str, actual: Vec<String>, expected: Vec<String>) {
        use std::collections::BTreeSet;

        let actual_set: BTreeSet<String> = actual.iter().cloned().collect();
        let expected_set: BTreeSet<String> = expected.into_iter().collect();
        let missing: Vec<&String> = expected_set.difference(&actual_set).collect();
        let stale: Vec<&String> = actual_set.difference(&expected_set).collect();

        assert!(
            missing.is_empty() && stale.is_empty(),
            "{group} registry drifted from tests/fixtures/module-parity.json\n\
             missing from the Rust registry: {missing:?}\n\
             registered in Rust but not legacy: {stale:?}"
        );
        assert_eq!(
            actual_set.len(),
            actual.len(),
            "{group} registry registers a name more than once"
        );
    }

    /// Exact bucket counts from the legacy manifest. Kept under the original
    /// guard name for compatibility with the e2e manifest; the name-set check lives in
    /// [`module_registry_matches_the_legacy_manifest`].
    #[test]
    fn registered_module_count_matches_the_parity_baseline() {
        let corpus = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../resources/isf");
        assert!(
            corpus.is_dir(),
            "ISF corpus missing at {}; the parity guard needs the source tree",
            corpus.display()
        );
        let manifest = legacy_module_manifest();
        let registry = ModuleRegistry::build(Some(&corpus));

        assert_eq!(
            registry.two_d_definitions().len(),
            manifest["counts"]["twoD"].as_u64().unwrap_or(0) as usize,
            "2D modules"
        );
        assert_eq!(
            registry.point10_definitions().len(),
            manifest["counts"]["point10"].as_u64().unwrap_or(0) as usize,
            "Point10 scenes"
        );
        assert_eq!(
            registry.shader_modules().len(),
            manifest["counts"]["shader"].as_u64().unwrap_or(0) as usize,
            "shader modules"
        );
        assert_eq!(
            registry.isf_definitions().len(),
            manifest["counts"]["isf"].as_u64().unwrap_or(0) as usize,
            "ISF corpus"
        );
        let milkdrop_count = manifest["counts"]["milkdrop"]
            .as_u64()
            .expect("milkdrop count in the parity fixture") as usize;
        assert_eq!(
            registry.milkdrop_definitions().len(),
            milkdrop_count,
            "MilkDrop presets"
        );
        assert_eq!(
            registry
                .registered_modules()
                .as_object()
                .map_or(0, serde_json::Map::len),
            35 + 16 + 64 + 450 + milkdrop_count,
            "registered module total (module-parity guard)"
        );
    }

    #[test]
    fn module_registry_matches_the_legacy_manifest() {
        let corpus = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../resources/isf");
        assert!(
            corpus.is_dir(),
            "ISF corpus missing at {}; the parity guard needs the source tree",
            corpus.display()
        );
        let manifest = legacy_module_manifest();
        let registry = ModuleRegistry::build(Some(&corpus));

        let two_d: Vec<String> = registry
            .two_d_definitions()
            .iter()
            .map(|definition| definition.meta.name.to_string())
            .collect();
        let point10: Vec<String> = registry
            .point10_definitions()
            .iter()
            .map(|definition| definition.meta.name.to_string())
            .collect();
        let shader: Vec<String> = registry
            .shader_modules()
            .iter()
            .map(|module| module.name.to_string())
            .collect();
        let isf: Vec<String> = registry
            .isf_definitions()
            .iter()
            .map(|definition| definition.name.clone())
            .collect();
        let milkdrop: Vec<String> = registry
            .milkdrop_definitions()
            .iter()
            .map(|definition| definition.name.clone())
            .collect();

        assert_same_module_names("2D", two_d, manifest_names(&manifest, "twoD"));
        // `tests/fixtures/module-parity.json` is the historical baseline and
        // keeps the old `Point10 <Name>` strings for the twelve Plane9 ports;
        // normalise them through the alias table before comparing. The
        // manifest is never rewritten.
        let historical_point10: Vec<String> = manifest_names(&manifest, "point10")
            .into_iter()
            .map(|name| modv_renderers::point10::resolve_scene_name(&name).to_string())
            .collect();
        assert_same_module_names("Point10", point10, historical_point10);
        // The shader and ISF buckets were renamed to `Plane9 <Name>`; the
        // historical manifest keeps the old `Point10 <Name>` strings, so
        // alias-normalise them before comparing. The manifest is never
        // rewritten.
        let historical_shader: Vec<String> = manifest_names(&manifest, "shader")
            .into_iter()
            .map(|name| modv_renderers::point10::resolve_effect_name(&name).to_string())
            .collect();
        assert_same_module_names("shader", shader, historical_shader);
        let historical_isf: Vec<String> = manifest_names(&manifest, "isf")
            .into_iter()
            .map(|name| modv_renderers::point10::resolve_effect_name(&name).to_string())
            .collect();
        assert_same_module_names("ISF", isf, historical_isf);
        assert_same_module_names("MilkDrop", milkdrop, manifest_names(&manifest, "milkdrop"));

        let milkdrop_count = manifest["counts"]["milkdrop"]
            .as_u64()
            .expect("milkdrop count in the parity fixture") as usize;
        assert_eq!(
            registry
                .registered_modules()
                .as_object()
                .map_or(0, serde_json::Map::len),
            35 + 16 + 64 + 450 + milkdrop_count,
            "registered module total (module-parity guard)"
        );
        assert_eq!(
            manifest["counts"]["total"].as_u64(),
            Some(565),
            "manifest total"
        );
    }

    #[test]
    fn every_default_scene_module_resolves_in_the_registry() {
        let corpus = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../resources/isf");
        let manifest = legacy_module_manifest();
        let registry = ModuleRegistry::build(Some(&corpus));

        // The legacy manifest is the authority: a default Scene naming a
        // module legacy cannot register would render differently in engine
        // mode even if the Rust registry happens to know it.
        let legacy: std::collections::HashSet<String> =
            ["twoD", "point10", "shader", "isf", "milkdrop"]
                .iter()
                .flat_map(|group| manifest_names(&manifest, group))
                .collect();

        let mut unresolved = Vec::new();
        let mut not_in_legacy = Vec::new();
        let mut names = std::collections::BTreeSet::new();
        for scene in modv_engine::default_scenes::default_scenes() {
            for name in scene.module_names() {
                names.insert(name.to_string());
                if registry.kind(name).is_none() {
                    unresolved.push(format!("{}: {name}", scene.name));
                }
                if !legacy.contains(name) {
                    not_in_legacy.push(format!("{}: {name}", scene.name));
                }
            }
        }

        assert!(
            unresolved.is_empty(),
            "default Scenes reference unregistered modules: {unresolved:?}"
        );
        assert!(
            not_in_legacy.is_empty(),
            "default Scenes reference modules absent from the legacy registry: {not_in_legacy:?}"
        );
        assert!(
            !names.is_empty(),
            "default-Scene resolution guard found no modules to check"
        );
    }
}

#[cfg(test)]
mod quality_prop_tests {
    use super::*;

    fn inline_isf(source: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "modv-quality-inline-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map_or(0, |duration| duration.as_nanos())
        ));
        std::fs::create_dir_all(&dir).expect("create inline isf dir");
        std::fs::write(dir.join("Quality Test.fs"), source).expect("write inline isf");
        dir
    }

    const SIMPLE_ISF: &str = r#"/*{
  "NAME": "Quality Test",
  "CREDIT": "test",
  "INPUTS": []
}*/
void main() { gl_FragColor = vec4(1.0); }
"#;

    #[test]
    fn an_isf_module_reports_the_quality_prop_last() {
        let dir = inline_isf(SIMPLE_ISF);
        let registry = ModuleRegistry::build(Some(&dir));
        let names: Vec<&str> = registry
            .prop_names("Quality Test")
            .into_iter()
            .map(|name| Box::leak(name.into_boxed_str()) as &str)
            .collect();
        assert_eq!(names.last(), Some(&"quality"));
        let defaults = registry.default_props("Quality Test").expect("registered");
        assert_eq!(defaults["quality"], json!("global"));
        let schema = registry
            .prop_schema("Quality Test", "quality")
            .expect("quality prop");
        assert_eq!(schema.type_, "enum");
        assert_eq!(schema.default, Some(json!("global")));
        let members = schema.enum_members.as_ref().expect("members");
        assert_eq!(
            members
                .iter()
                .map(|member| member.value.as_str().unwrap())
                .collect::<Vec<_>>(),
            vec!["global", "full", "balanced", "performance"]
        );
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn a_point10_scene_reports_the_quality_prop_last() {
        let registry = ModuleRegistry::builtin();
        let names: Vec<&str> = registry
            .prop_names("Point10 Smoke Room")
            .into_iter()
            .map(|name| Box::leak(name.into_boxed_str()) as &str)
            .collect();
        assert_eq!(names.last(), Some(&"quality"));
        let defaults = registry
            .default_props("Point10 Smoke Room")
            .expect("registered");
        assert_eq!(defaults["quality"], json!("global"));
        let schema = registry
            .prop_schema("Point10 Smoke Room", "quality")
            .expect("quality prop");
        assert_eq!(schema.type_, "enum");
        assert_eq!(schema.default, Some(json!("global")));
        let members = schema.enum_members.as_ref().expect("members");
        assert_eq!(
            members
                .iter()
                .map(|member| member.value.as_str().unwrap())
                .collect::<Vec<_>>(),
            vec!["global", "full", "balanced", "performance"]
        );
    }

    /// Scenes with their own detail knob must not shadow the synthetic
    /// Quality prop, which defaults to `global` like every other module.
    #[test]
    fn scenes_with_detail_controls_still_default_quality_to_global() {
        let registry = ModuleRegistry::builtin();
        for name in [
            "Spore Grove",
            "Caustic Observatory 3D",
            "Cyber Spore",
            "Tesseract",
        ] {
            let defaults = registry.default_props(name).expect("registered");
            assert_eq!(
                defaults["quality"],
                json!("global"),
                "{name} must follow the global Quality setting by default"
            );
            assert_eq!(
                registry
                    .prop_schema(name, "quality")
                    .expect("quality prop")
                    .default,
                Some(json!("global")),
                "{name} reports the synthetic enum schema"
            );
        }
    }
}

#[cfg(test)]
mod user_module_registry_tests {
    use super::*;
    use std::sync::atomic::{AtomicU64, Ordering};

    const USER_WGSL: &str = "@fragment fn fs_main(@builtin(position) p: vec4<f32>) -> @location(0) vec4<f32> { return vec4<f32>(p.x / 100.0, p.y / 100.0, 0.0, 1.0); } // SINE_FIELD_SOURCE_SENTINEL";
    const COLLISION_WGSL: &str = "@fragment fn fs_main() -> @location(0) vec4<f32> { return vec4<f32>(1.0); } // USER_COLLISION_SENTINEL";

    struct FixtureDir {
        root: PathBuf,
    }

    impl FixtureDir {
        fn new() -> Self {
            static NEXT: AtomicU64 = AtomicU64::new(0);
            let nanos = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|duration| duration.as_nanos())
                .unwrap_or(0);
            let root = std::env::temp_dir().join(format!(
                "vmodv_user_module_registry_{}_{}_{}",
                std::process::id(),
                nanos,
                NEXT.fetch_add(1, Ordering::Relaxed)
            ));
            fs::create_dir_all(&root).expect("create fixture root");
            Self { root }
        }

        fn write(&self, relative: &str, contents: &str) {
            let path = self.root.join(relative);
            if let Some(parent) = path.parent() {
                fs::create_dir_all(parent).expect("create fixture subdirectory");
            }
            fs::write(path, contents).expect("write fixture file");
        }
    }

    impl Drop for FixtureDir {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.root);
        }
    }

    #[test]
    fn user_modules_registered_from_directories_and_collisions_ignored() {
        let fixture = FixtureDir::new();
        fixture.write(
            "modules/00_sine.json",
            r#"{
                "name": "Sine Field",
                "author": "Ada",
                "version": "2.1.0",
                "description": "A user-authored sine field",
                "category": "effects",
                "license": "MIT",
                "wgsl": "sine.wgsl",
                "entry": "fs_main",
                "audio": true,
                "previewWithOutput": false,
                "props": [
                    {"name":"u_speed","label":"Speed","type":"float","default":0.5,"min":0.0,"max":2.0,"step":0.05},
                    {"name":"u_gain","type":"float","default":1.0}
                ]
            }"#,
        );
        fixture.write("modules/sine.wgsl", USER_WGSL);
        // A descriptor sharing a built-in shader name must be ignored.
        fixture.write(
            "modules/01_collision.json",
            &format!(
                r#"{{"name":"Bands","wgslSource":"{COLLISION_WGSL}","props":[{{"name":"u_user_collision_prop","type":"float","default":1.0}}]}}"#
            ),
        );

        let registry = ModuleRegistry::builtin().with_user_modules(&[fixture.root.join("modules")]);

        let mut failures = Vec::new();

        // (a) Registration as a shader module.
        let kind = registry.kind("Sine Field");
        if kind != Some(ModuleKind::Shader) {
            failures.push(format!(
                "kind(\"Sine Field\"): got {kind:?}, expected Some(Shader)"
            ));
        }

        // (b) The descriptor's WGSL source and meta survive the conversion.
        match registry.shader_module("Sine Field") {
            Some(module) => {
                if !module.fragment_wgsl.contains("SINE_FIELD_SOURCE_SENTINEL") {
                    failures.push(format!(
                        "shader_module(\"Sine Field\").fragment_wgsl: got {:?}, expected the sibling WGSL source",
                        module.fragment_wgsl
                    ));
                }
                if json!(module.meta_author) != json!("Ada") {
                    failures.push(format!(
                        "shader_module(\"Sine Field\").meta_author: got {:?}, expected \"Ada\"",
                        json!(module.meta_author)
                    ));
                }
                if json!(module.meta_version) != json!("2.1.0") {
                    failures.push(format!(
                        "shader_module(\"Sine Field\").meta_version: got {:?}, expected \"2.1.0\"",
                        json!(module.meta_version)
                    ));
                }
            }
            None => failures.push("shader_module(\"Sine Field\") returned None".to_string()),
        }
        match registry.meta_fields("Sine Field") {
            Some(meta) => {
                if meta.get("category") != Some(&json!("effects")) {
                    failures.push(format!(
                        "meta_fields(\"Sine Field\").category: got {:?}, expected \"effects\"",
                        meta.get("category")
                    ));
                }
                if meta.get("previewWithOutput") != Some(&json!(false)) {
                    failures.push(format!(
                        "meta_fields(\"Sine Field\").previewWithOutput: got {:?}, expected false",
                        meta.get("previewWithOutput")
                    ));
                }
            }
            None => failures.push("meta_fields(\"Sine Field\") returned None".to_string()),
        }

        // (c) The Gallery mirror includes the module and its declared props.
        let registered = registry.registered_modules();
        match registered.get("Sine Field") {
            Some(entry) => {
                let props = entry.get("props").and_then(Value::as_object);
                if let Some(props) = props {
                    for (name, min, max, default) in
                        [("u_speed", 0.0, 2.0, 0.5), ("u_gain", 0.0, 1.0, 1.0)]
                    {
                        match props.get(name) {
                            Some(schema) => {
                                if schema.get("type") != Some(&json!("float"))
                                    || schema.get("min") != Some(&json!(min))
                                    || schema.get("max") != Some(&json!(max))
                                    || schema.get("default") != Some(&json!(default))
                                {
                                    failures.push(format!(
                                        "registered_modules()[\"Sine Field\"].props[\"{name}\"]: got {schema:?}, expected a float schema with min={min}, max={max}, default={default}"
                                    ));
                                }
                            }
                            None => failures.push(format!(
                                "registered_modules()[\"Sine Field\"] is missing prop `{name}`"
                            )),
                        }
                    }
                } else {
                    failures.push(format!(
                        "registered_modules()[\"Sine Field\"].props is not an object: {entry:?}"
                    ));
                }
            }
            None => failures.push(format!(
                "registered_modules() is missing \"Sine Field\" ({} entries total)",
                registered.as_object().map_or(0, Map::len)
            )),
        }

        // (d) A descriptor sharing a built-in name must be ignored entirely.
        let bands: Vec<&ShaderModule> = registry
            .shader_modules()
            .iter()
            .filter(|module| module.name == "Bands")
            .collect();
        if bands.len() != 1 {
            failures.push(format!(
                "shader modules named \"Bands\": got {}, expected 1 (built-in must not be duplicated)",
                bands.len()
            ));
        }
        if bands
            .iter()
            .any(|module| module.fragment_wgsl.contains("USER_COLLISION_SENTINEL"))
        {
            failures.push(
                "the colliding user descriptor replaced the built-in Bands WGSL source".to_string(),
            );
        }
        if registered
            .get("Bands")
            .and_then(|entry| entry.get("props"))
            .and_then(Value::as_object)
            .is_some_and(|props| props.contains_key("u_user_collision_prop"))
        {
            failures.push(
                "the colliding user descriptor leaked its prop into the built-in Bands registry entry"
                    .to_string(),
            );
        }

        assert!(
            failures.is_empty(),
            "user modules must be registered from directories without shadowing built-ins:\n  {}",
            failures.join("\n  ")
        );
    }
}
