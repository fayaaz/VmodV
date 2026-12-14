//! `Text Cube` — sequential letters on the faces of a rotating cube.
//!
//! Pure sequencing/timing logic lives in this file as small testable
//! structs/functions; [`TextCube::draw`] only projects the cube and stamps
//! each visible face's chunk with the canvas text path.

#![forbid(unsafe_code)]

use crate::two_d::modules::{
    DrawContext, ModuleContext, TwoDModule, TwoDModuleMeta, TwoDProp, prop_f64, prop_i64,
    prop_rgba_unit, prop_str,
};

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
    pub(crate) fn chunk_at(&self, page: usize, face: usize) -> Option<String> {
        let pages = self.pages();
        if pages == 0 || face >= FACE_COUNT {
            return None;
        }
        self.chunk_by_index((page % pages) * FACE_COUNT + face)
    }

    /// (page, face) for a global chunk index, in reading order.
    pub(crate) fn locate(chunk_index: usize) -> (usize, usize) {
        (chunk_index / FACE_COUNT, chunk_index % FACE_COUNT)
    }

    /// The chunk active at a continuous step position (wrapped by page, so
    /// this always agrees with [`orientation_at`]'s presented face).
    ///
    /// Within step `k` the cube rotates from face `k` to face `k + 1` during
    /// the first [`ROTATE_FRACTION`], then rests on face `k + 1`; the active
    /// (settled) face is therefore `floor(step + 1 - ROTATE_FRACTION)`.
    #[allow(dead_code)] // pure-logic API; `draw` pages faces via `chunk_at`
    pub(crate) fn chunk_at_step(&self, step: f64) -> Option<String> {
        if self.is_empty() || !step.is_finite() {
            return None;
        }
        let segment = (step.max(0.0) + (1.0 - ROTATE_FRACTION)).floor() as usize;
        let (page, face) = Self::locate(segment);
        self.chunk_at(page, face)
    }
}

/// Timing unit for the per-face period.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum TimingMode {
    Beats,
    Seconds,
}

impl TimingMode {
    pub(crate) fn parse(value: &str) -> Self {
        match value.trim().to_ascii_lowercase().as_str() {
            "seconds" | "second" | "secs" | "s" => Self::Seconds,
            _ => Self::Beats,
        }
    }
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
/// `FACE_ORDER` reading order.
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

/// Face corners in cube-local space (unit cube, +z toward the viewer), in
/// the same reading order as [`FACE_TARGETS_DEG`].
const FACE_CORNERS: [[[f64; 3]; 4]; FACE_COUNT] = [
    // Front (+z)
    [
        [-1.0, -1.0, 1.0],
        [1.0, -1.0, 1.0],
        [1.0, 1.0, 1.0],
        [-1.0, 1.0, 1.0],
    ],
    // Right (+x)
    [
        [1.0, -1.0, 1.0],
        [1.0, -1.0, -1.0],
        [1.0, 1.0, -1.0],
        [1.0, 1.0, 1.0],
    ],
    // Back (-z)
    [
        [1.0, -1.0, -1.0],
        [-1.0, -1.0, -1.0],
        [-1.0, 1.0, -1.0],
        [1.0, 1.0, -1.0],
    ],
    // Left (-x)
    [
        [-1.0, -1.0, -1.0],
        [-1.0, -1.0, 1.0],
        [-1.0, 1.0, 1.0],
        [-1.0, 1.0, -1.0],
    ],
    // Top (+y)
    [
        [-1.0, 1.0, 1.0],
        [1.0, 1.0, 1.0],
        [1.0, 1.0, -1.0],
        [-1.0, 1.0, -1.0],
    ],
    // Bottom (-y)
    [
        [-1.0, -1.0, -1.0],
        [1.0, -1.0, -1.0],
        [1.0, -1.0, 1.0],
        [-1.0, -1.0, 1.0],
    ],
];

const FACE_NORMALS: [[f64; 3]; FACE_COUNT] = [
    [0.0, 0.0, 1.0],
    [1.0, 0.0, 0.0],
    [0.0, 0.0, -1.0],
    [-1.0, 0.0, 0.0],
    [0.0, 1.0, 0.0],
    [0.0, -1.0, 0.0],
];

/// Fixed showroom tilt so neighbouring faces stay visible while the active
/// face is presented (degrees).
const BIAS_YAW_DEG: f64 = 26.0;
const BIAS_PITCH_DEG: f64 = -18.0;
/// Perspective focal length in cube units.
const FOCAL: f64 = 3.0;

/// Rotate `v` by yaw around Y, then pitch around X (degrees).
fn rotate(v: [f64; 3], yaw_deg: f64, pitch_deg: f64) -> [f64; 3] {
    let yaw = yaw_deg.to_radians();
    let pitch = pitch_deg.to_radians();
    let (sy, cy) = yaw.sin_cos();
    let x1 = v[0] * cy + v[2] * sy;
    let z1 = -v[0] * sy + v[2] * cy;
    let (sp, cp) = pitch.sin_cos();
    [x1, v[1] * cp - z1 * sp, v[1] * sp + z1 * cp]
}

/// A face after rotation + perspective projection, ready to paint.
struct ProjectedFace {
    face: usize,
    corners: [[f64; 2]; 4],
    depth: f64,
    facing: f64,
}

/// Project every camera-visible face at `(yaw, pitch)`, painter-sorted far
/// first.
fn project_faces(yaw: f64, pitch: f64, centre: [f64; 2], half: f64) -> Vec<ProjectedFace> {
    let mut faces = Vec::new();
    for face in 0..FACE_COUNT {
        let normal = rotate(FACE_NORMALS[face], yaw, pitch);
        if normal[2] <= 0.02 {
            continue;
        }
        let mut corners = [[0.0f64; 2]; 4];
        let mut depth = 0.0;
        for (corner, local) in FACE_CORNERS[face].iter().enumerate() {
            let rotated = rotate(*local, yaw, pitch);
            depth += rotated[2];
            let persp = FOCAL / (FOCAL - rotated[2]);
            corners[corner] = [
                centre[0] + rotated[0] * half * persp,
                centre[1] - rotated[1] * half * persp,
            ];
        }
        faces.push(ProjectedFace {
            face,
            corners,
            depth: depth / 4.0,
            facing: normal[2],
        });
    }
    faces.sort_by(|a, b| a.depth.total_cmp(&b.depth));
    faces
}

/// Raster glyph size (px) the face-plane affine scales down from.
const GLYPH_RASTER_PX: f64 = 224.0;

/// Affine `[a, b, c, d, e, f]` laying text centred at local `(0, 0)` onto
/// the projected face quad: columns are the screen-space images of the
/// face-local axes (so glyphs foreshorten/shear with the plane), scaled so
/// the cap height (≈0.72 × [`GLYPH_RASTER_PX`]) spans 65% of the face
/// height, shrinking further when a multi-grapheme chunk would overflow
/// the face width.
pub(crate) fn face_text_affine(corners: &[[f64; 2]; 4], graphemes: usize) -> [f64; 6] {
    let centre = bilinear(corners, 0.0, 0.0);
    let left_mid = bilinear(corners, -1.0, 0.0);
    let right_mid = bilinear(corners, 1.0, 0.0);
    let top_mid = bilinear(corners, 0.0, 1.0);
    let bottom_mid = bilinear(corners, 0.0, -1.0);
    let ex = [
        (right_mid[0] - left_mid[0]) / 2.0,
        (right_mid[1] - left_mid[1]) / 2.0,
    ];
    let ey = [
        (bottom_mid[0] - top_mid[0]) / 2.0,
        (bottom_mid[1] - top_mid[1]) / 2.0,
    ];
    let graphemes = graphemes.max(1) as f64;
    let s_height = 1.3 / (0.72 * GLYPH_RASTER_PX);
    let s_width = 1.7 / (graphemes * 0.66 * GLYPH_RASTER_PX);
    let s = s_height.min(s_width);
    [
        ex[0] * s,
        ex[1] * s,
        ey[0] * s,
        ey[1] * s,
        centre[0],
        centre[1],
    ]
}

/// Bilinearly map face-local `(u, v)` in [-1, 1] to screen space over the
/// projected corners (whose order follows [`FACE_CORNERS`]).
fn bilinear(corners: &[[f64; 2]; 4], u: f64, v: f64) -> [f64; 2] {
    let s = (u + 1.0) / 2.0;
    let t = (v + 1.0) / 2.0;
    let bottom = [
        corners[0][0] + (corners[1][0] - corners[0][0]) * s,
        corners[0][1] + (corners[1][1] - corners[0][1]) * s,
    ];
    let top = [
        corners[3][0] + (corners[2][0] - corners[3][0]) * s,
        corners[3][1] + (corners[2][1] - corners[3][1]) * s,
    ];
    [
        bottom[0] + (top[0] - bottom[0]) * t,
        bottom[1] + (top[1] - bottom[1]) * t,
    ]
}

/// Deterministic glowing-fissure polylines in face-local UV space.
///
/// Three short random walks per face, seeded by `(face, page, walk)` so a
/// page's cracks are stable, with a small time-varying jitter so the energy
/// churns instead of sitting still. Every point stays inside [-0.92, 0.92]
/// so segments never spill off the face.
pub(crate) fn fissure_segments(face: usize, page: usize, t: f64) -> Vec<([f64; 2], [f64; 2])> {
    let mut segments = Vec::new();
    for walk in 0..5usize {
        let mut state = ((face as u64 + 1).wrapping_mul(0x9E37_79B9))
            ^ ((page as u64 + 1).wrapping_mul(0x85EB_CA6B))
            ^ ((walk as u64 + 1).wrapping_mul(0xC2B2_AE35));
        let mut next_rand = move || {
            state = state
                .wrapping_mul(6_364_136_223_846_793_005)
                .wrapping_add(1);
            ((state >> 33) as f64) / ((1u64 << 31) as f64)
        };
        // Cracks start at a random edge point and walk inward, turning only
        // slightly each step so they read as fractures, not scribbles.
        let edge = (next_rand() * 4.0) as usize;
        let along = next_rand() * 1.84 - 0.92;
        let mut point = match edge {
            0 => [along, -0.92],
            1 => [0.92, along],
            2 => [along, 0.92],
            _ => [-0.92, along],
        };
        let mut angle = match edge {
            0 => std::f64::consts::FRAC_PI_2,
            1 => std::f64::consts::PI,
            2 => -std::f64::consts::FRAC_PI_2,
            _ => 0.0,
        } + (next_rand() - 0.5) * 0.9;
        for step_index in 0..7usize {
            angle += (next_rand() - 0.5) * 0.65;
            let reach = 0.1 + next_rand() * 0.13;
            let next = [
                (point[0] + angle.cos() * reach).clamp(-0.92, 0.92),
                (point[1] + angle.sin() * reach).clamp(-0.92, 0.92),
            ];
            let jitter = |p: [f64; 2], phase: f64| {
                [
                    p[0] + (t * 1.7 + phase).sin() * 0.03,
                    p[1] + (t * 1.3 + phase * 1.7).cos() * 0.03,
                ]
            };
            segments.push((
                jitter(point, (walk * 7 + step_index) as f64),
                jitter(next, (walk * 7 + step_index) as f64 + 0.9),
            ));
            point = next;
        }
    }
    segments
}

/// The `Text Cube` module.
#[derive(Default)]
pub struct TextCube;

impl TwoDModule for TextCube {
    fn meta(&self) -> TwoDModuleMeta {
        TwoDModuleMeta::new("Text Cube")
    }

    fn props(&self) -> Vec<TwoDProp> {
        vec![
            TwoDProp::text("text", "TEXT CUBE"),
            TwoDProp::float("period", 1.0)
                .range(0.05, 16.0)
                .step(0.05)
                .label("Period per face (beats or seconds)"),
            TwoDProp::enum_prop(
                "timingMode",
                "beats",
                &[("Beats", "beats"), ("Seconds", "seconds")],
            )
            .label("Timing mode"),
            TwoDProp::int("charsPerFace", 1)
                .range(1.0, 8.0)
                .label("Characters per face"),
            TwoDProp::float("size", 0.5)
                .range(0.1, 0.95)
                .step(0.01)
                .label("Cube size"),
            TwoDProp::color_unit("faceColor", [0.07, 0.08, 0.12, 1.0]).label("Face colour"),
            TwoDProp::color_unit("textColor", [1.0, 0.92, 0.75, 1.0]).label("Text colour"),
            TwoDProp::color_unit("glowColor", [0.35, 0.85, 1.0, 1.0]).label("Glow / edge colour"),
            TwoDProp::float("glow", 1.0)
                .range(0.0, 2.0)
                .step(0.01)
                .label("Glow (letters and edges)"),
            TwoDProp::float("trail", 0.45)
                .range(0.0, 1.0)
                .step(0.01)
                .label("Rotation trail"),
            TwoDProp::float("energy", 1.0)
                .range(0.0, 2.0)
                .step(0.01)
                .label("Energy fissures"),
        ]
    }

    fn init(&mut self, _ctx: &mut ModuleContext) {}

    fn draw(&mut self, ctx: &mut DrawContext) {
        let text = prop_str(ctx.props, "text", "TEXT CUBE");
        let period = prop_f64(ctx.props, "period", 1.0);
        let mode = TimingMode::parse(prop_str(ctx.props, "timingMode", "beats"));
        let chars_per_face = prop_i64(ctx.props, "charsPerFace", 1).clamp(1, 8) as usize;
        let size = prop_f64(ctx.props, "size", 0.5).clamp(0.05, 1.0);
        let face_colour = prop_rgba_unit(ctx.props, "faceColor", [0.07, 0.08, 0.12, 1.0]);
        let text_colour = prop_rgba_unit(ctx.props, "textColor", [1.0, 0.92, 0.75, 1.0]);
        let glow_colour = prop_rgba_unit(ctx.props, "glowColor", [0.35, 0.85, 1.0, 1.0]);
        let glow = prop_f64(ctx.props, "glow", 1.0).clamp(0.0, 2.0);
        let trail = prop_f64(ctx.props, "trail", 0.45).clamp(0.0, 1.0);
        let energy = prop_f64(ctx.props, "energy", 1.0).clamp(0.0, 2.0);
        let ps = ctx.pixel_scale;
        // Beat-reactive brightness: the kick envelope swells the glow.
        let pulse = 1.0 + f64::from(ctx.audio.beat.clamp(0.0, 1.0)) * 0.55 * glow;

        let clock = match mode {
            TimingMode::Beats => f64::from(ctx.audio.beat_phase),
            TimingMode::Seconds => f64::from(ctx.delta) / 1000.0,
        };
        let step = step_position(clock, period);
        let layout = TextCubeLayout::new(text, chars_per_face);
        // The page whose chunks are painted on the cube now: the settled
        // segment's page, so the incoming face already carries its chunk
        // while the cube turns towards it.
        let settled_segment = (step + (1.0 - ROTATE_FRACTION)).floor().max(0.0) as usize;
        let page = if layout.pages() == 0 {
            0
        } else {
            (settled_segment / FACE_COUNT) % layout.pages()
        };

        let width = ctx.canvas.width() as f64;
        let height = ctx.canvas.height() as f64;
        if width <= 0.0 || height <= 0.0 {
            return;
        }
        let centre = [width / 2.0, height / 2.0];
        let half = size * width.min(height) / 2.0;

        let light = [0.4f64, 0.55, 0.75];
        let light_len = (light[0] * light[0] + light[1] * light[1] + light[2] * light[2]).sqrt();
        let shade_for = |face: usize, yaw: f64, pitch: f64| -> f64 {
            let normal = rotate(FACE_NORMALS[face], yaw, pitch);
            let diffuse =
                (normal[0] * light[0] + normal[1] * light[1] + normal[2] * light[2]) / light_len;
            0.38 + 1.05 * diffuse.max(0.0)
        };

        // Near-black stage: the cube is the only light source.
        ctx.canvas.set_fill_style([0.012, 0.015, 0.028, 1.0]);
        ctx.canvas.fill_rect(0.0, 0.0, width as f32, height as f32);

        let (yaw, pitch) = orientation_at(step);
        let yaw = yaw + BIAS_YAW_DEG;
        let pitch = pitch + BIAS_PITCH_DEG;

        // Short clean trail: a translucent ghost of the cube a beat behind
        // the current orientation, selling the turn without smearing text.
        if trail > 0.02 && step > 0.25 {
            let (ghost_yaw, ghost_pitch) = orientation_at(step - 0.22);
            let ghosts = project_faces(
                ghost_yaw + BIAS_YAW_DEG,
                ghost_pitch + BIAS_PITCH_DEG,
                centre,
                half,
            );
            for ghost in &ghosts {
                let shade = shade_for(
                    ghost.face,
                    ghost_yaw + BIAS_YAW_DEG,
                    ghost_pitch + BIAS_PITCH_DEG,
                );
                let mut fill = face_colour;
                fill[0] *= shade as f32;
                fill[1] *= shade as f32;
                fill[2] *= shade as f32;
                fill[3] = (trail * 0.42) as f32;
                ctx.canvas.set_fill_style(fill);
                trace_path(ctx.canvas, &ghost.corners);
                ctx.canvas.fill();
                let mut edge = glow_colour;
                edge[3] = (trail * 0.45) as f32;
                ctx.canvas.set_stroke_style(edge);
                ctx.canvas.set_line_width(1.2 * ps);
                trace_path(ctx.canvas, &ghost.corners);
                ctx.canvas.stroke();
            }
        }

        let faces = project_faces(yaw, pitch, centre, half);
        for projected in &faces {
            let shade = shade_for(projected.face, yaw, pitch);
            // Fresnel-ish rim: grazing faces pick up a little glow colour.
            let fresnel = (1.0 - projected.facing).powi(2);
            let rim_mix = fresnel * 0.22 * (0.5 + 0.5 * energy);
            let mut fill = face_colour;
            for lane in 0..3 {
                let base = f64::from(face_colour[lane]) * shade * (0.75 + 0.25 * pulse);
                fill[lane] =
                    (base + (f64::from(glow_colour[lane]) - base) * rim_mix).clamp(0.0, 1.0) as f32;
            }
            ctx.canvas.set_fill_style(fill);
            trace_path(ctx.canvas, &projected.corners);
            ctx.canvas.fill();

            // Bevel hint: a faint inset outline catching the key light.
            let face_centre = [
                projected.corners.iter().map(|c| c[0]).sum::<f64>() / 4.0,
                projected.corners.iter().map(|c| c[1]).sum::<f64>() / 4.0,
            ];
            let inset: [[f64; 2]; 4] = std::array::from_fn(|i| {
                [
                    face_centre[0] + (projected.corners[i][0] - face_centre[0]) * 0.86,
                    face_centre[1] + (projected.corners[i][1] - face_centre[1]) * 0.86,
                ]
            });
            ctx.canvas
                .set_stroke_style([1.0, 1.0, 1.0, (0.12 * projected.facing) as f32]);
            ctx.canvas.set_line_width(1.2 * ps);
            trace_path(ctx.canvas, &inset);
            ctx.canvas.stroke();

            // Turbulent energy: glowing fissures crawling over the face.
            if energy > 0.01 && projected.facing > 0.2 {
                let segments = fissure_segments(projected.face, page, step);
                let energy_alpha = (energy / 1.5).min(1.0);
                for (width_factor, alpha_scale) in [(5.0f32, 0.26f32), (1.6, 0.85)] {
                    let mut stroke = glow_colour;
                    if width_factor < 2.0 {
                        // Hot white core inside the coloured halo.
                        for lane in stroke.iter_mut().take(3) {
                            *lane += (1.0 - *lane) * 0.35;
                        }
                    }
                    stroke[3] = (alpha_scale * energy_alpha as f32 * pulse as f32).min(1.0);
                    ctx.canvas.set_stroke_style(stroke);
                    ctx.canvas
                        .set_line_width(width_factor * ps * (0.6 + 0.4 * glow as f32));
                    ctx.canvas.begin_path();
                    for (a, b) in &segments {
                        let pa = bilinear(&projected.corners, a[0], a[1]);
                        let pb = bilinear(&projected.corners, b[0], b[1]);
                        ctx.canvas.move_to(pa[0] as f32, pa[1] as f32);
                        ctx.canvas.line_to(pb[0] as f32, pb[1] as f32);
                    }
                    ctx.canvas.stroke();
                }
            }

            // Crisp dark seam, then the leaking edge glow over it.
            ctx.canvas.set_stroke_style([0.02, 0.02, 0.03, 0.9]);
            ctx.canvas.set_line_width(2.5 * ps);
            trace_path(ctx.canvas, &projected.corners);
            ctx.canvas.stroke();
            if glow > 0.01 {
                let mut edge = glow_colour;
                edge[3] = (0.5 * glow * pulse).min(1.0) as f32;
                ctx.canvas.set_stroke_style(edge);
                ctx.canvas.set_line_width((1.0 + 2.0 * glow as f32) * ps);
                trace_path(ctx.canvas, &projected.corners);
                ctx.canvas.stroke();
            }
        }

        // Letters as emissive glyphs lying ON the face plane: the glyph
        // mask is rasterised large, then an affine built from the face's
        // projected axes warps it onto the quad (foreshortening, tilt and
        // shear included), so the character moves with the cube instead of
        // floating upright over it.
        ctx.canvas.set_text_align(crate::two_d::TextAlign::Center);
        ctx.canvas
            .set_text_baseline(crate::two_d::TextBaseline::Middle);
        for projected in &faces {
            let Some(chunk) = layout.chunk_at(page, projected.face) else {
                continue;
            };
            if chunk.trim().is_empty() || projected.facing < 0.12 {
                continue;
            }
            let [a, b, c, d, e, f] = face_text_affine(&projected.corners, chunk.chars().count());
            ctx.canvas.save();
            ctx.canvas.concat(crate::two_d::path::Affine {
                a: a as f32,
                b: b as f32,
                c: c as f32,
                d: d as f32,
                e: e as f32,
                f: f as f32,
            });
            ctx.canvas
                .set_font("bold", GLYPH_RASTER_PX as f32, "sans-serif");
            if glow > 0.01 {
                let mut halo = glow_colour;
                halo[3] = (0.32 * glow * pulse).min(1.0) as f32;
                ctx.canvas.set_stroke_style(halo);
                ctx.canvas
                    .set_line_width((GLYPH_RASTER_PX * 0.09 * glow) as f32);
                ctx.canvas.stroke_text(&chunk, 0.0, 0.0, None);
            }
            let mut core = text_colour;
            for lane in core.iter_mut().take(3) {
                *lane = (f64::from(*lane) * pulse).min(1.0) as f32;
            }
            ctx.canvas.set_fill_style(core);
            ctx.canvas.fill_text(&chunk, 0.0, 0.0, None);
            ctx.canvas.restore();
        }
    }
}

/// Trace a closed quad path on the canvas.
fn trace_path(canvas: &mut crate::two_d::Canvas, corners: &[[f64; 2]; 4]) {
    canvas.begin_path();
    canvas.move_to(corners[0][0] as f32, corners[0][1] as f32);
    for corner in &corners[1..] {
        canvas.line_to(corner[0] as f32, corner[1] as f32);
    }
    canvas.close_path();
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
        // 13 graphemes over 6 faces = 3 pages; page 2 shows only "M".
        let layout = TextCubeLayout::new("ABCDEFGHIJKLM", 1);
        assert_eq!(layout.chunk_count(), 13);
        assert_eq!(layout.pages(), 3);
        assert_eq!(layout.chunk_at(1, 0), Some("G".to_string()));
        assert_eq!(layout.chunk_at(2, 0), Some("M".to_string()));
        assert_eq!(layout.chunk_at(2, 1), None);
        // The tail faces of the last page are blank, then stepping wraps
        // back to the first page (consistent with the cube orientation).
        assert_eq!(layout.chunk_at_step(13.0), None);
        assert_eq!(layout.chunk_at_step(18.0), Some("A".to_string()));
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
        // e + combining acute is one cluster; the family emoji (ZWJ
        // sequence) is one cluster; both take one face each.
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
        assert_eq!(TimingMode::parse("beats"), TimingMode::Beats);
        assert_eq!(TimingMode::parse("Seconds"), TimingMode::Seconds);
        assert_eq!(TimingMode::parse("nonsense"), TimingMode::Beats);
        // 8 beats at 2 beats/face and 8 seconds at 2 s/face both give step 4.
        assert!((step_position(8.0, 2.0) - 4.0).abs() < 1e-9);
        assert!((step_position(1.5, 0.5) - 3.0).abs() < 1e-9);
        assert_eq!(step_position(8.0, 0.0), 0.0);
        assert_eq!(step_position(f64::NAN, 1.0), 0.0);
    }

    #[test]
    fn beats_convert_to_seconds_at_a_tempo() {
        // 120 bpm = 2 beats/second, so 4 beats = 2 seconds.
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
        // Orientation rests exactly on the next face target during the settle.
        assert_eq!(orientation_at(2.75), FACE_TARGETS_DEG[3]);
        assert_eq!(orientation_at(0.0), FACE_TARGETS_DEG[0]);
        // Mid-rotation is halfway (eased) between consecutive targets.
        let (yaw, pitch) = orientation_at(ROTATE_FRACTION / 2.0);
        assert!((yaw + 45.0).abs() < 1.0, "yaw {yaw}");
        assert_eq!(pitch, 0.0);
        // After the bottom face the cube returns towards the front face.
        let (yaw, pitch) = orientation_at(5.0 + ROTATE_FRACTION);
        assert_eq!((yaw, pitch), (-360.0, 0.0));
    }

    #[test]
    fn fissures_are_deterministic_bounded_and_face_specific() {
        let segments = fissure_segments(0, 0, 1.25);
        assert!(!segments.is_empty());
        for (a, b) in &segments {
            for point in [a, b] {
                assert!(
                    point[0].abs() <= 0.95 && point[1].abs() <= 0.95,
                    "fissure point {point:?} must stay on the face"
                );
            }
        }
        assert_eq!(segments, fissure_segments(0, 0, 1.25));
        assert_ne!(segments, fissure_segments(1, 0, 1.25));
        assert_ne!(segments, fissure_segments(0, 1, 1.25));
    }

    #[test]
    fn face_text_affine_lays_glyphs_on_the_face_plane() {
        // Axis-aligned 200x200 face centred at (300, 300).
        let corners = [
            [200.0, 400.0],
            [400.0, 400.0],
            [400.0, 200.0],
            [200.0, 200.0],
        ];
        let [a, b, c, d, e, f] = face_text_affine(&corners, 1);
        // Centre maps to the face centre.
        assert!((e - 300.0).abs() < 1e-9 && (f - 300.0).abs() < 1e-9);
        // +x raster direction maps to screen +x (100px per local unit),
        // +y (down) maps to screen +y: glyphs sit upright on this face.
        assert!(a > 0.0 && b.abs() < 1e-9 && c.abs() < 1e-9 && d > 0.0);
        // Cap height (0.72 * raster) spans 65% of the 200px face height.
        let cap_px = d * 0.72 * GLYPH_RASTER_PX;
        assert!((cap_px - 130.0).abs() < 0.5, "cap {cap_px}px");
        // A sheared (side) face tilts the glyph axes with the plane.
        let side = [
            [300.0, 400.0],
            [380.0, 340.0],
            [380.0, 240.0],
            [300.0, 300.0],
        ];
        let [a2, b2, ..] = face_text_affine(&side, 1);
        assert!(b2.abs() > 0.05, "side face must shear the glyphs, b={b2}");
        assert!(a2 > 0.0);
        // Wide chunks shrink to fit the face width.
        let wide = face_text_affine(&corners, 4);
        let narrow = face_text_affine(&corners, 1);
        assert!(wide[0] < narrow[0] * 0.6, "multi-grapheme chunks shrink");
    }

    #[test]
    fn active_chunk_advances_with_the_step_clock() {
        let layout = TextCubeLayout::new("AB", 1);
        // During the rotation portion of step 0 the outgoing face is still
        // active; once the cube settles on face 1 (at ROTATE_FRACTION) its
        // chunk takes over and rests until the next rotation completes.
        assert_eq!(layout.chunk_at_step(0.0), Some("A".to_string()));
        assert_eq!(
            layout.chunk_at_step(ROTATE_FRACTION - 0.01),
            Some("A".to_string())
        );
        assert_eq!(layout.chunk_at_step(ROTATE_FRACTION), Some("B".to_string()));
        assert_eq!(layout.chunk_at_step(1.0), Some("B".to_string()));
    }
}
