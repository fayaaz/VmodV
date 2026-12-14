//! Text Cube — sequential letters on the faces of a rotating cube, in the
//! Evil Box mood: a dark rounded cube on black, turbulent glowing energy
//! fissures crawling over its surface, light leaking from the seams, and
//! emissive glyphs sitting on the faces like light escaping from inside.
//!
//! The cube is raymarched from a rounded-box SDF in WGSL
//! (`text_cube.wgsl`); the glyphs come from a CPU-rasterised atlas texture
//! (one cell per grapheme of the current text, mip chain generated on the
//! CPU so the shader can sample a soft halo mip for bloom-like glow). The
//! HDR composer adds Unreal bloom, ACES tone mapping and grading on top.
//! Timing (face sequence, pagination, beats/seconds stepping, eased
//! rotation) is the pure logic below, shared with the sequencing rules the
//! retired 2D version shipped.

#![forbid(unsafe_code)]

use std::collections::HashMap;

use crate::point10::audio_bridge::AudioBridge;
use crate::point10::postfx::{Composer, ToneMapping};
use crate::point10::{
    FULLSCREEN_TRIANGLE_WGSL, Point10Scene, SceneContext, SceneMeta, SceneProp, frame_dt,
    read_scene_props, scene_props_with_levers,
};
use crate::two_d::text::{TextAlign, TextBaseline, TextEngine, TextStyle};

/// Registry name.
pub const NAME: &str = "Text Cube";

/// The scene's own controls, after the six responsiveness levers.
pub const TEXT_CUBE_PROPS: &[SceneProp] = &[
    SceneProp::text("text", "Text", "TEXT CUBE"),
    SceneProp::float(
        "period",
        "Period per face (beats or seconds)",
        1.0,
        0.05,
        16.0,
        0.05,
    ),
    SceneProp::float(
        "timingMode",
        "Timing Mode (0=Beats, 1=Seconds)",
        0.0,
        0.0,
        1.0,
        1.0,
    ),
    SceneProp::float("charsPerFace", "Characters per Face", 1.0, 1.0, 4.0, 1.0),
    SceneProp::float("size", "Cube Size", 0.55, 0.2, 0.95, 0.01),
    SceneProp::float("glow", "Glow", 1.0, 0.0, 2.0, 0.01),
    SceneProp::float("trail", "Rotation Trail", 0.45, 0.0, 1.0, 0.01),
    SceneProp::float("energy", "Energy Fissures", 1.0, 0.0, 2.0, 0.01),
    SceneProp::float("hue", "Hue", 0.0, 0.0, 1.0, 0.01),
    SceneProp::float("cameraWobble", "Camera Wobble", 0.35, 0.0, 1.0, 0.01),
    SceneProp::float("dust", "Dust Particles", 0.5, 0.0, 1.0, 0.01),
    SceneProp::float("smoke", "Smoke", 0.5, 0.0, 1.0, 0.01),
    SceneProp::float("lens", "Lens", 1.0, 0.25, 4.0, 0.01),
];

/// Number of faces on the cube, in reading order.
pub(crate) const FACE_COUNT: usize = 6;

/// Fraction of each timing step spent rotating onto the next face; the rest
/// of the step the cube rests settled on the active face.
pub(crate) const ROTATE_FRACTION: f64 = 0.45;

/// Split `text` into grapheme-like clusters.
///
/// Whitespace newlines/tabs normalise to a single space cluster each;
/// combining marks and ZWJ sequences stay attached to their base character.
/// All-whitespace (or empty) text yields no clusters.
pub(crate) fn grapheme_clusters(text: &str) -> Vec<String> {
    let chars: Vec<char> = text.chars().collect();
    let mut clusters: Vec<String> = Vec::new();
    let mut index = 0;
    let mut regional_run = 0usize;
    // Normalise hard whitespace so a newline/tab takes exactly one face.
    let normalised = |c: char| {
        if matches!(c, '\n' | '\r' | '\t') {
            ' '
        } else {
            c
        }
    };
    while index < chars.len() {
        let c = chars[index];
        index += 1;
        // Swallow the LF of a CRLF pair so the pair is one cluster.
        if c == '\r' && chars.get(index) == Some(&'\n') {
            index += 1;
        }
        if is_regional_indicator(c) {
            regional_run += 1;
        } else {
            regional_run = 0;
        }
        match clusters.last_mut() {
            // Attach combining marks, variation selectors, emoji modifiers
            // and ZWJ sequences to the previous cluster; also never break
            // immediately before a regional-indicator pair completes.
            Some(last)
                if attaches_to_previous(c)
                    || last.ends_with('\u{200d}')
                    || (is_regional_indicator(c) && regional_run % 2 == 1) =>
            {
                last.push(normalised(c));
            }
            _ => clusters.push(normalised(c).to_string()),
        }
    }
    if clusters.iter().all(|cluster| cluster.trim().is_empty()) {
        return Vec::new();
    }
    clusters
}

/// combining marks, joined-control ranges, variation selectors and emoji
/// skin-tone modifiers continue the previous cluster instead of breaking.
fn attaches_to_previous(c: char) -> bool {
    let cp = c as u32;
    matches!(cp,
        0x0300..=0x036F
        | 0x0483..=0x0489
        | 0x0591..=0x05BD
        | 0x0610..=0x061A
        | 0x064B..=0x065F
        | 0x0670
        | 0x06D6..=0x06DC
        | 0x0E31
        | 0x0E34..=0x0E3A
        | 0x0E47..=0x0E4E
        | 0x1AB0..=0x1AFF
        | 0x1DC0..=0x1DFF
        | 0x20D0..=0x20FF
        | 0xFE00..=0xFE0F
        | 0xFE20..=0xFE2F
        | 0x1F3FB..=0x1F3FF
        | 0xE0100..=0xE01EF)
        || c == '\u{200d}'
}

fn is_regional_indicator(c: char) -> bool {
    matches!(c as u32, 0x1F1E6..=0x1F1FF)
}

/// Sequential face assignment with pagination/wrap-around.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct TextCubeLayout {
    clusters: Vec<String>,
    chars_per_face: usize,
}

impl TextCubeLayout {
    pub(crate) fn new(text: &str, chars_per_face: usize) -> Self {
        Self {
            clusters: grapheme_clusters(text),
            chars_per_face: chars_per_face.max(1),
        }
    }

    pub(crate) fn is_empty(&self) -> bool {
        self.clusters.is_empty()
    }

    /// Number of character chunks (each shown on one face).
    pub(crate) fn chunk_count(&self) -> usize {
        self.clusters.len().div_ceil(self.chars_per_face)
    }

    /// Number of cube cycles needed to show every chunk (0 when empty).
    #[allow(dead_code)] // pure-logic API, unit-tested below
    pub(crate) fn pages(&self) -> usize {
        self.chunk_count().div_ceil(FACE_COUNT)
    }

    fn chunk_by_index(&self, chunk_index: usize) -> Option<String> {
        if chunk_index >= self.chunk_count() {
            return None;
        }
        let start = chunk_index * self.chars_per_face;
        let end = (start + self.chars_per_face).min(self.clusters.len());
        Some(self.clusters[start..end].concat())
    }

    /// The chunk shown on `face` (0..6) during `page`. Pages wrap modulo the
    /// page count, so the cube keeps cycling the text forever; faces past
    /// the end of the final page are blank.
    #[allow(dead_code)] // pure-logic API, unit-tested below
    pub(crate) fn chunk_at(&self, page: usize, face: usize) -> Option<String> {
        let pages = self.pages();
        if pages == 0 || face >= FACE_COUNT {
            return None;
        }
        self.chunk_by_index((page % pages) * FACE_COUNT + face)
    }

    /// (page, face) for a global chunk index, in reading order.
    #[allow(dead_code)] // pure-logic API, unit-tested below
    pub(crate) fn locate(chunk_index: usize) -> (usize, usize) {
        (chunk_index / FACE_COUNT, chunk_index % FACE_COUNT)
    }

    /// The chunk active at a continuous step position: the settled
    /// segment's chunk, wrapping around the chunk stream so long text
    /// cycles forever instead of blanking at page tails.
    ///
    /// Within step `k` the cube rotates from face `k` to face `k + 1` during
    /// the first [`ROTATE_FRACTION`], then rests on face `k + 1`; the active
    /// (settled) segment is therefore `floor(step + 1 - ROTATE_FRACTION)`.
    #[allow(dead_code)] // pure-logic API; the scene paints via `chunk_for_face_at_step`
    pub(crate) fn chunk_at_step(&self, step: f64) -> Option<String> {
        if self.is_empty() || !step.is_finite() {
            return None;
        }
        let segment = (step.max(0.0) + (1.0 - ROTATE_FRACTION)).floor() as usize;
        self.chunk_by_index(segment % self.chunk_count())
    }

    /// The chunk painted on `face` at a continuous step position.
    ///
    /// Each face keeps one chunk index congruent to itself modulo the face
    /// count and swaps to the next cycle's chunk at step ≈ presentation − 3
    /// — the middle of the half-cycle where that face points away from the
    /// camera — so long text streams through the cube with no visible pop
    /// and no blank faces. Indices wrap around the chunk stream.
    pub(crate) fn chunk_for_face_at_step(&self, face: usize, step: f64) -> Option<String> {
        if self.is_empty() || face >= FACE_COUNT || !step.is_finite() {
            return None;
        }
        let idx = face_chunk_index(face, step);
        let wrapped = idx.rem_euclid(self.chunk_count() as i64) as usize;
        self.chunk_by_index(wrapped)
    }
}

/// The global chunk index painted on `face` at a continuous step position:
/// the most recent chunk index ≡ `face` (mod [`FACE_COUNT`]) whose swap
/// moment (`index − 3`, mid-hidden) has passed. Negative before the first
/// cycle completes (the stream wraps it to the tail).
pub(crate) fn face_chunk_index(face: usize, step: f64) -> i64 {
    let face = face as i64;
    if !step.is_finite() {
        return face;
    }
    let cycles = ((step.max(0.0) - face as f64 + 3.0) / FACE_COUNT as f64).floor() as i64;
    face + FACE_COUNT as i64 * cycles
}

/// Continuous step position (in faces) from a clock and a period.
///
/// `clock` is accumulated beats in beats mode or seconds in seconds mode;
/// `period` is beats-per-face or seconds-per-face respectively. A
/// non-positive/non-finite period holds step 0.
pub(crate) fn step_position(clock: f64, period: f64) -> f64 {
    if !clock.is_finite() || !period.is_finite() || period <= 0.0 {
        return 0.0;
    }
    (clock.max(0.0) / period).max(0.0)
}

/// Convert a duration in beats to seconds at `bpm` (0 for non-positive bpm).
#[allow(dead_code)] // pure conversion helper, unit-tested below
pub(crate) fn beats_to_seconds(beats: f64, bpm: f64) -> f64 {
    if !beats.is_finite() || !bpm.is_finite() || bpm <= 0.0 {
        return 0.0;
    }
    beats.max(0.0) * 60.0 / bpm
}

/// Smoothstep easing over the rotation portion of a step: the cube turns
/// during the first [`ROTATE_FRACTION`] of the step, then settles.
pub(crate) fn eased_step_fraction(frac: f64) -> f64 {
    if !frac.is_finite() {
        return 0.0;
    }
    let t = (frac / ROTATE_FRACTION).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

/// Target (yaw, pitch) in degrees presenting each face to camera, in
/// reading order (front, right, back, left, top, bottom).
pub(crate) const FACE_TARGETS_DEG: [(f64, f64); FACE_COUNT] = [
    (0.0, 0.0),
    (-90.0, 0.0),
    (-180.0, 0.0),
    (-270.0, 0.0),
    (-360.0, 90.0),
    (-360.0, -90.0),
];

/// Orientation (yaw, pitch degrees) at a continuous step position, easing
/// between successive face targets and wrapping after the last face back to
/// the front face of the next page.
pub(crate) fn orientation_at(step: f64) -> (f64, f64) {
    if !step.is_finite() || step <= 0.0 {
        return FACE_TARGETS_DEG[0];
    }
    let segment = step.floor() as usize;
    let frac = step.fract();
    let eased = eased_step_fraction(frac);
    // The closing target is the front face one full turn on (yaw -360), so
    // wrapping from the bottom face back to the front stays continuous.
    let from = FACE_TARGETS_DEG[segment % FACE_COUNT];
    let to = if segment % FACE_COUNT == FACE_COUNT - 1 {
        (-360.0, 0.0)
    } else {
        FACE_TARGETS_DEG[(segment + 1) % FACE_COUNT]
    };
    if eased >= 1.0 {
        return to;
    }
    (
        from.0 + (to.0 - from.0) * eased,
        from.1 + (to.1 - from.1) * eased,
    )
}

/// Subtle music-driven camera wobble (degrees): slow drift plus a
/// band-reactive shiver, scaled by `amount` (0 = locked-off). At the
/// default amount the combined offset stays under a degree.
pub(crate) fn camera_wobble(
    seconds: f64,
    bass: f32,
    mid: f32,
    _treble: f32,
    amount: f32,
) -> (f64, f64) {
    if !seconds.is_finite() || !amount.is_finite() || amount <= 0.0 {
        return (0.0, 0.0);
    }
    let t = seconds.max(0.0);
    let bass = f64::from(bass.clamp(0.0, 1.5));
    let mid = f64::from(mid.clamp(0.0, 1.5));
    let amount = f64::from(amount);
    let yaw = ((t * 0.83).sin() * 0.62 + (t * 2.17 + bass * 3.0).sin() * 0.38)
        * amount
        * (0.35 + 0.65 * bass)
        * 1.35;
    let pitch = ((t * 1.07 + 1.7).sin() * 0.55 + (t * 1.83 + mid * 2.0).sin() * 0.35)
        * amount
        * (0.35 + 0.65 * mid)
        * 1.35;
    (yaw, pitch)
}

/// Fixed showroom tilt so neighbouring faces stay visible while the active
/// face is presented (degrees).
const BIAS_YAW_DEG: f64 = 26.0;
const BIAS_PITCH_DEG: f64 = -18.0;

/// Rotate `v` by yaw around Y, then pitch around X (degrees).
fn rotate3(v: [f64; 3], yaw_deg: f64, pitch_deg: f64) -> [f64; 3] {
    let yaw = yaw_deg.to_radians();
    let pitch = pitch_deg.to_radians();
    let (sy, cy) = yaw.sin_cos();
    let x1 = v[0] * cy + v[2] * sy;
    let z1 = -v[0] * sy + v[2] * cy;
    let (sp, cp) = pitch.sin_cos();
    [x1, v[1] * cp - z1 * sp, v[1] * sp + z1 * cp]
}

/// The inverse rotation (world → cube-local) rows for `(yaw, pitch)` plus
/// the showroom bias, as three `[x, y, z]` rows for the shader uniforms.
fn inverse_rotation_rows(yaw: f64, pitch: f64) -> [[f32; 3]; 3] {
    let yaw = yaw + BIAS_YAW_DEG;
    let pitch = pitch + BIAS_PITCH_DEG;
    // Columns of the forward rotation are the rows of its transpose.
    let c0 = rotate3([1.0, 0.0, 0.0], yaw, pitch);
    let c1 = rotate3([0.0, 1.0, 0.0], yaw, pitch);
    let c2 = rotate3([0.0, 0.0, 1.0], yaw, pitch);
    [
        [c0[0] as f32, c0[1] as f32, c0[2] as f32],
        [c1[0] as f32, c1[1] as f32, c1[2] as f32],
        [c2[0] as f32, c2[1] as f32, c2[2] as f32],
    ]
}

/// Glyph atlas geometry: an 8×8 grid of 128px cells (1024px RGBA8).
pub(crate) const ATLAS_COLS: u32 = 8;
pub(crate) const ATLAS_CELL: u32 = 128;
pub(crate) const ATLAS_SIZE: u32 = ATLAS_COLS * ATLAS_CELL;
/// Mip levels uploaded for the atlas texture (1024 → 64).
pub(crate) const ATLAS_MIPS: u32 = 5;
/// Cell reserved as always-blank (unknown/overflow graphemes).
pub(crate) const BLANK_CELL: u32 = 63;

/// A rasterised glyph atlas plus the grapheme → cell map.
pub(crate) struct TextAtlas {
    /// RGBA8 pixels per mip level, largest first.
    pub levels: Vec<Vec<u8>>,
    /// Grapheme cluster → atlas cell index (63 is the reserved blank).
    pub cell_of: HashMap<String, u32>,
}

/// Rasterise `graphemes` (distinct, in first-seen order) into atlas cells
/// with the system fonts, centre each glyph in its cell, and build the
/// box-downsampled mip chain the shader samples for its glow halo.
/// Graphemes past the 63 usable cells map to the reserved blank cell.
pub(crate) fn build_text_atlas(graphemes: &[String]) -> TextAtlas {
    let mut cell_of: HashMap<String, u32> = HashMap::new();
    let mut level0 = vec![0u8; (ATLAS_SIZE * ATLAS_SIZE * 4) as usize];
    let style = TextStyle {
        size: 92.0,
        family: "sans-serif".to_string(),
        bold: true,
        align: TextAlign::Center,
        baseline: TextBaseline::Middle,
    };
    let mut engine = TextEngine::new();
    let mut next_cell = 0u32;
    for grapheme in graphemes {
        if cell_of.contains_key(grapheme) {
            continue;
        }
        if next_cell >= BLANK_CELL || grapheme.trim().is_empty() {
            cell_of.insert(grapheme.clone(), BLANK_CELL);
            continue;
        }
        let cell = next_cell;
        next_cell += 1;
        cell_of.insert(grapheme.clone(), cell);
        let Some(engine) = engine.as_mut() else {
            continue;
        };
        let Some(raster) = engine.rasterise(grapheme, None, &style, 0.0, 0.0) else {
            continue;
        };
        let cell_x = (cell % ATLAS_COLS) as i32 * ATLAS_CELL as i32;
        let cell_y = (cell / ATLAS_COLS) as i32 * ATLAS_CELL as i32;
        // The raster pixels are the glyph bounding box (`origin` is where
        // that box sat in user space): centre the box itself in the cell
        // and clip to the cell so glyphs never bleed into neighbours.
        let offset_x = cell_x + (ATLAS_CELL as i32 - raster.width as i32) / 2;
        let offset_y = cell_y + (ATLAS_CELL as i32 - raster.height as i32) / 2;
        for row in 0..raster.height as i32 {
            let y = offset_y + row;
            if y < cell_y || y >= cell_y + ATLAS_CELL as i32 {
                continue;
            }
            for column in 0..raster.width as i32 {
                let x = offset_x + column;
                if x < cell_x || x >= cell_x + ATLAS_CELL as i32 {
                    continue;
                }
                let source = (row as u32 * raster.width + column as u32) as usize;
                let Some(coverage) = raster.pixels.get(source).copied() else {
                    continue;
                };
                let target = ((y as u32 * ATLAS_SIZE + x as u32) * 4) as usize;
                for lane in 0..3 {
                    level0[target + lane] = level0[target + lane].max(coverage);
                }
                level0[target + 3] = 255;
            }
        }
    }
    let mut levels = vec![level0];
    for _ in 1..ATLAS_MIPS {
        levels.push(downsample_half(levels.last().expect("level chain")));
    }
    TextAtlas { levels, cell_of }
}

/// 2×2 box downsample of an RGBA8 level.
fn downsample_half(src: &[u8]) -> Vec<u8> {
    let src_size = (src.len() / 4) as f64;
    let src_w = src_size.sqrt() as usize;
    let dst_w = src_w / 2;
    let mut dst = vec![0u8; dst_w * dst_w * 4];
    for y in 0..dst_w {
        for x in 0..dst_w {
            for lane in 0..4 {
                let mut sum = 0u32;
                for dy in 0..2 {
                    for dx in 0..2 {
                        let s = ((2 * y + dy) * src_w + (2 * x + dx)) * 4 + lane;
                        sum += src[s] as u32;
                    }
                }
                dst[(y * dst_w + x) * 4 + lane] = (sum / 4) as u8;
            }
        }
    }
    dst
}

/// Per-face atlas cells at a continuous step position:
/// `cells[face][slot]`, plus grapheme counts per face. Each face carries
/// the chunk it swapped to while hidden (see
/// [`TextCubeLayout::chunk_for_face_at_step`]); blank faces (empty text)
/// get `BLANK_CELL` slots and count 0.
pub(crate) fn face_cells(
    layout: &TextCubeLayout,
    step: f64,
    cell_of: &HashMap<String, u32>,
) -> ([[u32; 4]; FACE_COUNT], [u32; FACE_COUNT]) {
    let mut cells = [[BLANK_CELL; 4]; FACE_COUNT];
    let mut counts = [0u32; FACE_COUNT];
    for face in 0..FACE_COUNT {
        let Some(chunk) = layout.chunk_for_face_at_step(face, step) else {
            continue;
        };
        let clusters = grapheme_clusters(&chunk);
        counts[face] = clusters.len().min(4) as u32;
        for (slot, cluster) in clusters.iter().take(4).enumerate() {
            cells[face][slot] = cell_of.get(cluster).copied().unwrap_or(BLANK_CELL);
        }
    }
    (cells, counts)
}

/// The resolved scene controls.
#[derive(Clone, Debug)]
pub struct TextCubeParams {
    /// Per-face period (beats or seconds, see `timing_mode`).
    pub period: f64,
    /// 0 = beats, 1 = seconds.
    pub timing_mode: f64,
    /// Graphemes shown per face.
    pub chars_per_face: usize,
    /// Cube size (fraction of the smaller viewport dimension-ish scale).
    pub size: f32,
    /// Emissive glow strength (letters, seams, fissures).
    pub glow: f32,
    /// Trail ghost strength.
    pub trail: f32,
    /// Energy fissure strength.
    pub energy: f32,
    /// Glow hue rotation in turns.
    pub hue: f32,
    /// Camera zoom.
    pub lens: f32,
    /// Music-driven camera wobble amount (0.35 = subtle default).
    pub camera_wobble: f32,
    /// Airborne dust particle amount.
    pub dust: f32,
    /// Smoke emanating from the cube amount.
    pub smoke: f32,
}

impl Default for TextCubeParams {
    fn default() -> Self {
        Self {
            period: 1.0,
            timing_mode: 0.0,
            chars_per_face: 1,
            size: 0.55,
            glow: 1.0,
            trail: 0.45,
            energy: 1.0,
            hue: 0.0,
            lens: 1.0,
            camera_wobble: 0.35,
            dust: 0.5,
            smoke: 0.5,
        }
    }
}

/// Scene uniforms, mirrored by `TextCubeUniforms` in `text_cube.wgsl`.
#[repr(C)]
#[derive(Clone, Copy, Debug, bytemuck::Pod, bytemuck::Zeroable)]
struct TextCubeUniforms {
    resolution: [f32; 2],
    time: f32,
    size: f32,
    glow: f32,
    trail: f32,
    energy: f32,
    hue: f32,
    bass: f32,
    mid: f32,
    treble: f32,
    kick: f32,
    lens: f32,
    dust: f32,
    smoke: f32,
    _pad: [f32; 1],
    inv_rot: [[f32; 4]; 3],
    ghost_inv_rot: [[f32; 4]; 3],
    face_cells: [[u32; 4]; FACE_COUNT],
    face_counts_a: [u32; 4],
    face_counts_b: [u32; 4],
}

struct TextCubeGpu {
    device: wgpu::Device,
    queue: wgpu::Queue,
    pipeline: wgpu::RenderPipeline,
    bind_group_layout: wgpu::BindGroupLayout,
    uniform_buffer: wgpu::Buffer,
    atlas_sampler: wgpu::Sampler,
    atlas_texture: wgpu::Texture,
    atlas_view: wgpu::TextureView,
    composer: Composer,
}

/// The Text Cube scene.
pub struct TextCube {
    /// Accumulated scene seconds (seconds-mode clock + crack animation).
    seconds: f64,
    bass: f32,
    mid: f32,
    treble: f32,
    kick: f32,
    beat_phase: f32,
    /// User text (the `text` prop).
    pub text: String,
    /// Atlas cache key (`text` + chars-per-face); rebuilt on change.
    atlas_key: String,
    /// Grapheme → cell map for the cached atlas.
    atlas_cells: HashMap<String, u32>,
    /// Per-face cells/counts for the current page (atlas-independent part).
    params: TextCubeParams,
    size: (u32, u32),
    gpu: Option<TextCubeGpu>,
}

impl Default for TextCube {
    fn default() -> Self {
        Self::new()
    }
}

impl TextCube {
    pub fn new() -> Self {
        Self {
            seconds: 0.0,
            bass: 0.0,
            mid: 0.0,
            treble: 0.0,
            kick: 0.0,
            beat_phase: 0.0,
            text: "TEXT CUBE".to_string(),
            atlas_key: String::new(),
            atlas_cells: HashMap::new(),
            params: TextCubeParams::default(),
            size: (1, 1),
            gpu: None,
        }
    }

    /// Apply the resolved modV props (numeric bag plus the text string).
    pub fn apply_props(
        &mut self,
        mut get: impl FnMut(&str) -> Option<f32>,
        mut get_text: impl FnMut(&str) -> Option<String>,
    ) {
        for (key, value) in read_scene_props(TEXT_CUBE_PROPS, &mut get) {
            match key {
                "period" => self.params.period = f64::from(value),
                "timingMode" => self.params.timing_mode = f64::from(value),
                "charsPerFace" => self.params.chars_per_face = (value.round() as usize).clamp(1, 4),
                "size" => self.params.size = value,
                "glow" => self.params.glow = value,
                "trail" => self.params.trail = value,
                "energy" => self.params.energy = value,
                "hue" => self.params.hue = value,
                "lens" => self.params.lens = value,
                "cameraWobble" => self.params.camera_wobble = value,
                "dust" => self.params.dust = value,
                "smoke" => self.params.smoke = value,
                _ => {}
            }
        }
        if let Some(text) = get_text("text") {
            self.text = text;
        }
    }

    fn sanitize(value: f32) -> f32 {
        if value.is_finite() { value } else { 0.0 }
    }

    /// Continuous step position for the current clocks.
    fn step(&self) -> f64 {
        let clock = if self.params.timing_mode > 0.5 {
            self.seconds
        } else {
            f64::from(self.beat_phase)
        };
        step_position(clock, self.params.period)
    }

    fn layout(&self) -> TextCubeLayout {
        TextCubeLayout::new(&self.text, self.params.chars_per_face)
    }

    /// The atlas cache key for the current text/layout.
    fn atlas_cache_key(&self) -> String {
        format!("{}|{}", self.text, self.params.chars_per_face)
    }

    /// Distinct graphemes of the current text, in first-seen order.
    fn distinct_graphemes(&self) -> Vec<String> {
        let mut seen: Vec<String> = Vec::new();
        for cluster in grapheme_clusters(&self.text) {
            if !seen.contains(&cluster) {
                seen.push(cluster);
            }
        }
        seen
    }

    fn uniforms(
        &self,
        cells: [[u32; 4]; FACE_COUNT],
        counts: [u32; FACE_COUNT],
    ) -> TextCubeUniforms {
        let step = self.step();
        let (yaw, pitch) = orientation_at(step);
        let (ghost_yaw, ghost_pitch) = orientation_at((step - 0.22).max(0.0));
        let (wobble_yaw, wobble_pitch) = camera_wobble(
            self.seconds,
            self.bass,
            self.mid,
            self.treble,
            self.params.camera_wobble,
        );
        let yaw = yaw + wobble_yaw;
        let pitch = pitch + wobble_pitch;
        let ghost_yaw = ghost_yaw + wobble_yaw;
        let ghost_pitch = ghost_pitch + wobble_pitch;
        let pad3 = |rows: [[f32; 3]; 3]| -> [[f32; 4]; 3] {
            [
                [rows[0][0], rows[0][1], rows[0][2], 0.0],
                [rows[1][0], rows[1][1], rows[1][2], 0.0],
                [rows[2][0], rows[2][1], rows[2][2], 0.0],
            ]
        };
        TextCubeUniforms {
            resolution: [self.size.0 as f32, self.size.1 as f32],
            time: self.seconds as f32,
            size: self.params.size,
            glow: self.params.glow,
            trail: self.params.trail,
            energy: self.params.energy,
            hue: self.params.hue,
            bass: self.bass,
            mid: self.mid,
            treble: self.treble,
            kick: self.kick,
            lens: self.params.lens,
            dust: self.params.dust,
            smoke: self.params.smoke,
            _pad: [0.0; 1],
            inv_rot: pad3(inverse_rotation_rows(yaw, pitch)),
            ghost_inv_rot: pad3(inverse_rotation_rows(ghost_yaw, ghost_pitch)),
            face_cells: cells,
            face_counts_a: [counts[0], counts[1], counts[2], counts[3]],
            face_counts_b: [counts[4], counts[5], 0, 0],
        }
    }

    fn upload(&self, cells: [[u32; 4]; FACE_COUNT], counts: [u32; FACE_COUNT]) {
        let Some(gpu) = self.gpu.as_ref() else {
            return;
        };
        gpu.queue.write_buffer(
            &gpu.uniform_buffer,
            0,
            bytemuck::bytes_of(&self.uniforms(cells, counts)),
        );
    }

    /// Rebuild + upload the glyph atlas when the text/layout changed.
    /// Returns the cell map to bind this frame.
    fn refresh_atlas(&mut self) -> HashMap<String, u32> {
        let key = self.atlas_cache_key();
        if key == self.atlas_key {
            return self.atlas_cells.clone();
        }
        let graphemes = self.distinct_graphemes();
        let atlas = build_text_atlas(&graphemes);
        if let Some(gpu) = self.gpu.as_mut() {
            upload_atlas(&gpu.device, &gpu.queue, &gpu.atlas_texture, &atlas.levels);
        }
        self.atlas_key = key;
        self.atlas_cells = atlas.cell_of;
        self.atlas_cells.clone()
    }
}

/// Upload every mip level of the atlas into its texture.
fn upload_atlas(
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    texture: &wgpu::Texture,
    levels: &[Vec<u8>],
) {
    let _ = device;
    for (level, pixels) in levels.iter().enumerate() {
        let size = (ATLAS_SIZE >> level).max(1);
        let row_bytes = (size * 4) as usize;
        queue.write_texture(
            wgpu::TexelCopyTextureInfo {
                texture,
                mip_level: level as u32,
                origin: wgpu::Origin3d::ZERO,
                aspect: wgpu::TextureAspect::All,
            },
            pixels,
            wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(row_bytes as u32),
                rows_per_image: Some(size),
            },
            wgpu::Extent3d {
                width: size,
                height: size,
                depth_or_array_layers: 1,
            },
        );
    }
}

impl TextCubeGpu {
    fn bind_group(&self) -> wgpu::BindGroup {
        self.device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("point10-text-cube-bind-group"),
            layout: &self.bind_group_layout,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: self.uniform_buffer.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: wgpu::BindingResource::TextureView(&self.atlas_view),
                },
                wgpu::BindGroupEntry {
                    binding: 2,
                    resource: wgpu::BindingResource::Sampler(&self.atlas_sampler),
                },
            ],
        })
    }
}

impl Point10Scene for TextCube {
    fn name(&self) -> &'static str {
        NAME
    }

    fn init(&mut self, ctx: &mut SceneContext) {
        let device = &ctx.device;
        let queue = &ctx.queue;

        let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("point10-text-cube-shader"),
            source: wgpu::ShaderSource::Wgsl(
                format!(
                    "{FULLSCREEN_TRIANGLE_WGSL}\n{}",
                    include_str!("text_cube.wgsl")
                )
                .into(),
            ),
        });

        let layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("point10-text-cube-layout"),
            entries: &[
                wgpu::BindGroupLayoutEntry {
                    binding: 0,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Buffer {
                        ty: wgpu::BufferBindingType::Uniform,
                        has_dynamic_offset: false,
                        min_binding_size: None,
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 1,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Texture {
                        sample_type: wgpu::TextureSampleType::Float { filterable: true },
                        view_dimension: wgpu::TextureViewDimension::D2,
                        multisampled: false,
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 2,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
                    count: None,
                },
            ],
        });

        let uniform_buffer = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("point10-text-cube-uniforms"),
            size: std::mem::size_of::<TextCubeUniforms>() as u64,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });

        let atlas_texture = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("point10-text-cube-atlas"),
            size: wgpu::Extent3d {
                width: ATLAS_SIZE,
                height: ATLAS_SIZE,
                depth_or_array_layers: 1,
            },
            mip_level_count: ATLAS_MIPS,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: wgpu::TextureFormat::Rgba8Unorm,
            usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
            view_formats: &[],
        });
        let atlas_view = atlas_texture.create_view(&wgpu::TextureViewDescriptor::default());
        let atlas_sampler = device.create_sampler(&wgpu::SamplerDescriptor {
            label: Some("point10-text-cube-atlas-sampler"),
            address_mode_u: wgpu::AddressMode::ClampToEdge,
            address_mode_v: wgpu::AddressMode::ClampToEdge,
            address_mode_w: wgpu::AddressMode::ClampToEdge,
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            mipmap_filter: wgpu::MipmapFilterMode::Linear,
            ..Default::default()
        });

        let pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("point10-text-cube-pipeline-layout"),
            bind_group_layouts: &[Some(&layout)],
            immediate_size: 0,
        });
        let pipeline = ctx.fullscreen_pipeline_with_format(
            "point10-text-cube-pipeline",
            &shader,
            &pipeline_layout,
            Composer::scene_format(),
            None,
        );

        let mut composer =
            Composer::new(device, queue, self.size.0, self.size.1, ctx.target_format);
        composer.enable_bloom(0.3, 0.5, 0.9);
        composer
            .output_mut()
            .set_tone_mapping(ToneMapping::AcesFilmic);
        composer.output_mut().set_exposure(1.0);
        composer.output_mut().set_grade(1.08, 1.02, 0.38);

        self.gpu = Some(TextCubeGpu {
            device: device.clone(),
            queue: queue.clone(),
            pipeline,
            bind_group_layout: layout,
            uniform_buffer,
            atlas_sampler,
            atlas_texture,
            atlas_view,
            composer,
        });
        self.atlas_key.clear();
        let cell_of = self.refresh_atlas();
        let layout = self.layout();
        let (cells, counts) = face_cells(&layout, self.step(), &cell_of);
        self.upload(cells, counts);
    }

    fn resize(&mut self, width: u32, height: u32) {
        self.size = (width.max(1), height.max(1));
        if let Some(gpu) = self.gpu.as_mut() {
            gpu.composer.resize(self.size.0, self.size.1);
        }
    }

    fn update(&mut self, dt: f32, audio: &AudioBridge) {
        self.seconds += f64::from(frame_dt(dt));
        self.bass = Self::sanitize(audio.bands[0]).clamp(0.0, 2.0);
        self.mid = Self::sanitize(audio.bands[1]).clamp(0.0, 2.0);
        self.treble = Self::sanitize(audio.bands[2]).clamp(0.0, 2.0);
        self.kick = Self::sanitize(audio.beat_env).clamp(0.0, 1.5);
        self.beat_phase = Self::sanitize(audio.beat_phase).max(0.0);
        let cell_of = self.refresh_atlas();
        let layout = self.layout();
        let (cells, counts) = face_cells(&layout, self.step(), &cell_of);
        self.upload(cells, counts);
    }

    fn render(&mut self, encoder: &mut wgpu::CommandEncoder, target: &wgpu::TextureView) {
        let Some(gpu) = self.gpu.as_mut() else {
            return;
        };
        let bind_group = gpu.bind_group();
        {
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("point10-text-cube-scene"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: gpu.composer.scene_view(),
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
            pass.set_pipeline(&gpu.pipeline);
            pass.set_bind_group(0, &bind_group, &[]);
            pass.draw(0..3, 0..1);
        }
        gpu.composer.render(encoder, target);
    }

    fn dispose(&mut self) {
        self.gpu = None;
    }

    fn props(&self) -> Vec<SceneProp> {
        scene_props_with_levers(TEXT_CUBE_PROPS)
    }

    fn meta(&self) -> SceneMeta {
        SceneMeta::for_scene_with_author(NAME, "modV", "3d-scenes")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn empty_and_whitespace_text_have_no_clusters() {
        assert!(grapheme_clusters("").is_empty());
        assert!(grapheme_clusters(" \n\t\r").is_empty());
        let layout = TextCubeLayout::new("", 1);
        assert!(layout.is_empty());
        assert_eq!(layout.pages(), 0);
        assert_eq!(layout.chunk_at(0, 0), None);
        assert_eq!(layout.chunk_at_step(3.7), None);
    }

    #[test]
    fn faces_assign_graphemes_sequentially_in_reading_order() {
        let layout = TextCubeLayout::new("ABCDEF", 1);
        assert_eq!(layout.chunk_count(), 6);
        assert_eq!(layout.pages(), 1);
        for face in 0..6 {
            let expected = (b'A' + face as u8) as char;
            assert_eq!(
                layout.chunk_at(0, face),
                Some(expected.to_string()),
                "face {face}"
            );
        }
        assert_eq!(TextCubeLayout::locate(0), (0, 0));
        assert_eq!(TextCubeLayout::locate(5), (0, 5));
        assert_eq!(TextCubeLayout::locate(6), (1, 0));
        assert_eq!(TextCubeLayout::locate(13), (2, 1));
    }

    #[test]
    fn long_text_paginates_and_wraps_instead_of_dropping() {
        let layout = TextCubeLayout::new("ABCDEFGHIJKLM", 1);
        assert_eq!(layout.chunk_count(), 13);
        assert_eq!(layout.pages(), 3);
        assert_eq!(layout.chunk_at(1, 0), Some("G".to_string()));
        assert_eq!(layout.chunk_at(2, 0), Some("M".to_string()));
        assert_eq!(layout.chunk_at(2, 1), None);
        // The active-chunk stream wraps instead of blanking at page tails.
        assert_eq!(layout.chunk_at_step(13.0), Some("A".to_string()));
        assert_eq!(layout.chunk_at_step(18.0), Some("F".to_string()));
    }

    #[test]
    fn chars_per_face_chunks_consecutive_graphemes() {
        let layout = TextCubeLayout::new("ABCDEFGH", 2);
        assert_eq!(layout.chunk_count(), 4);
        assert_eq!(layout.chunk_at(0, 0), Some("AB".to_string()));
        assert_eq!(layout.chunk_at(0, 1), Some("CD".to_string()));
        assert_eq!(layout.chunk_at(0, 3), Some("GH".to_string()));
        assert_eq!(layout.chunk_at_step(1.0), Some("CD".to_string()));
    }

    #[test]
    fn newlines_and_tabs_become_single_space_clusters() {
        let layout = TextCubeLayout::new("A\nB\tC", 1);
        assert_eq!(layout.chunk_at(0, 1), Some(" ".to_string()));
        assert_eq!(layout.chunk_at(0, 3), Some(" ".to_string()));
    }

    #[test]
    fn unicode_clusters_keep_combining_marks_and_emoji_together() {
        let text = "e\u{301}👨\u{200d}👩\u{200d}👧x";
        let clusters = grapheme_clusters(text);
        assert_eq!(clusters.len(), 3, "clusters: {clusters:?}");
        assert_eq!(clusters[0], "e\u{301}");
        let layout = TextCubeLayout::new(text, 1);
        assert_eq!(layout.chunk_at(0, 1), Some(clusters[1].clone()));
        assert_eq!(layout.chunk_at(0, 2), Some("x".to_string()));
    }

    #[test]
    fn beats_and_seconds_modes_share_the_step_math() {
        assert!((step_position(8.0, 2.0) - 4.0).abs() < 1e-9);
        assert!((step_position(1.5, 0.5) - 3.0).abs() < 1e-9);
        assert_eq!(step_position(8.0, 0.0), 0.0);
        assert_eq!(step_position(f64::NAN, 1.0), 0.0);
    }

    #[test]
    fn beats_convert_to_seconds_at_a_tempo() {
        assert!((beats_to_seconds(4.0, 120.0) - 2.0).abs() < 1e-9);
        assert_eq!(beats_to_seconds(4.0, 0.0), 0.0);
    }

    #[test]
    fn rotation_eases_then_settles_within_each_step() {
        assert_eq!(eased_step_fraction(0.0), 0.0);
        assert_eq!(eased_step_fraction(ROTATE_FRACTION), 1.0);
        assert_eq!(eased_step_fraction(0.9), 1.0);
        let mid = eased_step_fraction(ROTATE_FRACTION / 2.0);
        assert!(
            mid > 0.4 && mid < 0.6,
            "smoothstep midpoint ~0.5, got {mid}"
        );
        assert_eq!(orientation_at(2.75), FACE_TARGETS_DEG[3]);
        assert_eq!(orientation_at(0.0), FACE_TARGETS_DEG[0]);
        let (yaw, pitch) = orientation_at(ROTATE_FRACTION / 2.0);
        assert!((yaw + 45.0).abs() < 1.0, "yaw {yaw}");
        assert_eq!(pitch, 0.0);
        let (yaw, pitch) = orientation_at(5.0 + ROTATE_FRACTION);
        assert_eq!((yaw, pitch), (-360.0, 0.0));
    }

    #[test]
    fn faces_swap_their_letter_while_hidden() {
        // 13 chunks over 6 faces: face f carries chunk f+6k, swapping to
        // the next cycle's chunk at step ≈ presentation-3 (mid-hidden).
        let layout = TextCubeLayout::new("ABCDEFGHIJKLM", 1);
        // At step 0 every face shows its first-cycle chunk (face 5 wraps to
        // the stream tail, index -1 ≡ 12).
        assert_eq!(layout.chunk_for_face_at_step(0, 0.0), Some("A".to_string()));
        assert_eq!(layout.chunk_for_face_at_step(1, 0.0), Some("B".to_string()));
        assert_eq!(layout.chunk_for_face_at_step(5, 0.0), Some("M".to_string()));
        // Face 0 swaps A->G at step 3 (while it is on the back), before its
        // next presentation at segment 6.
        assert_eq!(layout.chunk_for_face_at_step(0, 2.9), Some("A".to_string()));
        assert_eq!(layout.chunk_for_face_at_step(0, 3.1), Some("G".to_string()));
        // At step 7.2 (face 1 presented): face 0 already carries G, face 1
        // carries H, face 5 still carries F (swaps at step 8).
        assert_eq!(layout.chunk_at_step(7.2), Some("H".to_string()));
        assert_eq!(layout.chunk_for_face_at_step(0, 7.2), Some("G".to_string()));
        assert_eq!(layout.chunk_for_face_at_step(1, 7.2), Some("H".to_string()));
        assert_eq!(layout.chunk_for_face_at_step(5, 7.2), Some("F".to_string()));
        assert_eq!(layout.chunk_for_face_at_step(5, 8.1), Some("L".to_string()));
        // The presented face always carries the active chunk, and the whole
        // stream wraps modulo the chunk count rather than blanking.
        assert_eq!(layout.chunk_at_step(13.0), Some("A".to_string()));
        assert_eq!(layout.chunk_at_step(18.0), Some("F".to_string()));
        for step in [0.0f64, 0.7, 2.9, 3.1, 5.5, 7.2, 11.9, 17.3, 25.8] {
            let segment = (step + (1.0 - ROTATE_FRACTION)).floor() as usize;
            let presented = segment % FACE_COUNT;
            assert_eq!(
                layout.chunk_for_face_at_step(presented, step),
                layout.chunk_at_step(step),
                "step {step}: presented face {presented} must carry the active chunk"
            );
        }
        assert_eq!(face_chunk_index(0, 0.0), 0);
        assert_eq!(face_chunk_index(0, 3.0), 6);
        assert_eq!(face_chunk_index(5, 0.0), -1);
        assert_eq!(face_chunk_index(5, 2.0), 5);
        assert_eq!(face_chunk_index(3, 10.0), 9);
    }

    #[test]
    fn active_chunk_advances_with_the_step_clock() {
        let layout = TextCubeLayout::new("AB", 1);
        assert_eq!(layout.chunk_at_step(0.0), Some("A".to_string()));
        assert_eq!(
            layout.chunk_at_step(ROTATE_FRACTION - 0.01),
            Some("A".to_string())
        );
        assert_eq!(layout.chunk_at_step(ROTATE_FRACTION), Some("B".to_string()));
        assert_eq!(layout.chunk_at_step(1.0), Some("B".to_string()));
    }

    #[test]
    fn atlas_rasterises_distinct_graphemes_into_cells() {
        let atlas = build_text_atlas(&[
            "A".to_string(),
            "B".to_string(),
            "A".to_string(),
            " ".to_string(),
        ]);
        assert_eq!(atlas.cell_of.get("A"), Some(&0));
        assert_eq!(atlas.cell_of.get("B"), Some(&1));
        assert_eq!(atlas.cell_of.get(" "), Some(&BLANK_CELL));
        assert_eq!(atlas.levels.len(), ATLAS_MIPS as usize);
        assert_eq!(
            atlas.levels[0].len(),
            (ATLAS_SIZE * ATLAS_SIZE * 4) as usize
        );
        assert_eq!(
            atlas.levels[1].len(),
            (ATLAS_SIZE / 2 * (ATLAS_SIZE / 2) * 4) as usize
        );
        // Cell 0 (letter A) is lit; cell 63 (blank) is empty.
        let lit = |cell: u32| -> bool {
            let cx = (cell % ATLAS_COLS) * ATLAS_CELL;
            let cy = (cell / ATLAS_COLS) * ATLAS_CELL;
            (cy..cy + ATLAS_CELL).any(|y| {
                (cx..cx + ATLAS_CELL)
                    .any(|x| atlas.levels[0][((y * ATLAS_SIZE + x) * 4) as usize] > 64)
            })
        };
        if TextEngine::new().is_some() {
            assert!(lit(0), "glyph A cell must be rasterised");
            assert!(!lit(BLANK_CELL), "blank cell must stay blank");
            // The glyph must be centred in its cell, not shoved into a
            // corner (regression: the blit dropped the raster origin).
            let mut min_x = ATLAS_SIZE;
            let mut max_x = 0u32;
            let mut min_y = ATLAS_SIZE;
            let mut max_y = 0u32;
            for y in 0..ATLAS_CELL {
                for x in 0..ATLAS_CELL {
                    if atlas.levels[0][((y * ATLAS_SIZE + x) * 4) as usize] > 64 {
                        min_x = min_x.min(x);
                        max_x = max_x.max(x);
                        min_y = min_y.min(y);
                        max_y = max_y.max(y);
                    }
                }
            }
            let centre_x = (min_x + max_x) / 2;
            let centre_y = (min_y + max_y) / 2;
            assert!(
                centre_x.abs_diff(ATLAS_CELL / 2) <= ATLAS_CELL / 6
                    && centre_y.abs_diff(ATLAS_CELL / 2) <= ATLAS_CELL / 6,
                "glyph A must be centred in its cell (centre {centre_x},{centre_y})"
            );
        }
    }

    #[test]
    fn face_cells_map_chunks_to_atlas_cells() {
        let layout = TextCubeLayout::new("AB", 1);
        let mut cell_of: HashMap<String, u32> = HashMap::new();
        cell_of.insert("A".to_string(), 5);
        cell_of.insert("B".to_string(), 9);
        let (cells, counts) = face_cells(&layout, 0.0, &cell_of);
        assert_eq!(cells[0], [5, BLANK_CELL, BLANK_CELL, BLANK_CELL]);
        assert_eq!(cells[1], [9, BLANK_CELL, BLANK_CELL, BLANK_CELL]);
        // The stream wraps: faces 2-5 already carry their wrapped chunks.
        assert_eq!(cells[2], [5, BLANK_CELL, BLANK_CELL, BLANK_CELL]);
        assert_eq!(counts, [1, 1, 1, 1, 1, 1]);
        // Unknown graphemes fall back to the blank cell.
        let layout2 = TextCubeLayout::new("Z", 1);
        let (cells2, counts2) = face_cells(&layout2, 0.0, &cell_of);
        assert_eq!(cells2[0][0], BLANK_CELL);
        assert_eq!(counts2[0], 1);
    }

    #[test]
    fn props_include_text_timing_and_effect_controls() {
        let scene = TextCube::new();
        let props = scene.props();
        let names: Vec<&str> = props.iter().map(|prop| prop.name).collect();
        for name in [
            "gain",
            "smoothing",
            "bassGain",
            "midGain",
            "trebleGain",
            "useAgc",
            "text",
            "period",
            "timingMode",
            "charsPerFace",
            "size",
            "glow",
            "trail",
            "energy",
            "hue",
            "lens",
            "cameraWobble",
            "dust",
            "smoke",
        ] {
            assert!(names.contains(&name), "missing prop {name}");
        }
        let text = props
            .iter()
            .find(|prop| prop.name == "text")
            .expect("text prop");
        assert_eq!(text.kind, crate::point10::ScenePropKind::Text);
        assert_eq!(text.text_default, "TEXT CUBE");
        let period = props
            .iter()
            .find(|prop| prop.name == "period")
            .expect("period prop");
        assert_eq!(period.default, 1.0);
        assert!(period.label.contains("beats"), "label: {}", period.label);
    }

    #[test]
    fn apply_props_reads_text_and_numeric_controls() {
        let mut scene = TextCube::new();
        scene.apply_props(
            |key| match key {
                "period" => Some(2.5),
                "timingMode" => Some(1.0),
                "glow" => Some(1.7),
                _ => None,
            },
            |key| match key {
                "text" => Some("HELLO".to_string()),
                _ => None,
            },
        );
        assert_eq!(scene.text, "HELLO");
        assert!((scene.params.period - 2.5).abs() < 1e-6);
        assert!(scene.params.timing_mode > 0.5);
        assert_eq!(scene.params.glow, 1.7);
        // Seconds mode: step follows the accumulated scene clock.
        scene.seconds = 5.0;
        assert!((scene.step() - 2.0).abs() < 1e-9);
    }

    #[test]
    fn camera_wobble_is_zero_when_off_and_bounded_when_on() {
        assert_eq!(camera_wobble(3.7, 0.8, 0.5, 0.2, 0.0), (0.0, 0.0));
        for t in [0.0, 0.4, 1.3, 7.9, 42.0] {
            let (yaw, pitch) = camera_wobble(t, 1.0, 1.0, 1.0, 1.0);
            assert!(yaw.abs() <= 2.2, "yaw {yaw} at t={t}");
            assert!(pitch.abs() <= 2.2, "pitch {pitch} at t={t}");
        }
        // Louder music wobbles more; silence barely moves.
        let loud = camera_wobble(1.3, 1.2, 1.0, 0.8, 0.35);
        let quiet = camera_wobble(1.3, 0.0, 0.0, 0.0, 0.35);
        assert!(
            loud.0.abs() + loud.1.abs() >= quiet.0.abs() + quiet.1.abs(),
            "loud {loud:?} vs quiet {quiet:?}"
        );
        // Default amount is subtle: never more than ~1 degree combined.
        let (yaw, pitch) =
            camera_wobble(2.9, 1.2, 1.0, 0.8, TextCubeParams::default().camera_wobble);
        assert!(
            yaw.abs() + pitch.abs() <= 1.6,
            "default wobble {yaw},{pitch}"
        );
    }

    #[test]
    fn inverse_rotation_rows_are_transposed_forward_columns() {
        // At yaw=0/pitch=0 plus bias, forward-rotating the presented front
        // normal (+z) by the bias must be undone by the inverse rows.
        let rows = inverse_rotation_rows(0.0, 0.0);
        let apply = |v: [f64; 3]| {
            [
                rows[0][0] as f64 * v[0] + rows[0][1] as f64 * v[1] + rows[0][2] as f64 * v[2],
                rows[1][0] as f64 * v[0] + rows[1][1] as f64 * v[1] + rows[1][2] as f64 * v[2],
                rows[2][0] as f64 * v[0] + rows[2][1] as f64 * v[1] + rows[2][2] as f64 * v[2],
            ]
        };
        let world = rotate3([0.0, 0.0, 1.0], BIAS_YAW_DEG, BIAS_PITCH_DEG);
        let local = apply(world);
        assert!(
            (local[0]).abs() < 1e-4 && local[1].abs() < 1e-4,
            "{local:?}"
        );
        assert!((local[2] - 1.0).abs() < 1e-4, "{local:?}");
    }
}
