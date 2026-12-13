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
const BIAS_YAW_DEG: f64 = 10.0;
const BIAS_PITCH_DEG: f64 = -14.0;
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
            TwoDProp::float("size", 0.55)
                .range(0.1, 0.95)
                .step(0.01)
                .label("Cube size"),
            TwoDProp::color_unit("faceColor", [0.9, 0.9, 1.0, 1.0]).label("Face colour"),
            TwoDProp::color_unit("textColor", [0.05, 0.05, 0.1, 1.0]).label("Text colour"),
        ]
    }

    fn init(&mut self, _ctx: &mut ModuleContext) {}

    fn draw(&mut self, ctx: &mut DrawContext) {
        let text = prop_str(ctx.props, "text", "TEXT CUBE");
        let period = prop_f64(ctx.props, "period", 1.0);
        let mode = TimingMode::parse(prop_str(ctx.props, "timingMode", "beats"));
        let chars_per_face = prop_i64(ctx.props, "charsPerFace", 1).clamp(1, 8) as usize;
        let size = prop_f64(ctx.props, "size", 0.55).clamp(0.05, 1.0);
        let face_colour = prop_rgba_unit(ctx.props, "faceColor", [0.9, 0.9, 1.0, 1.0]);
        let text_colour = prop_rgba_unit(ctx.props, "textColor", [0.05, 0.05, 0.1, 1.0]);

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

        let (yaw, pitch) = orientation_at(step);
        let yaw = yaw + BIAS_YAW_DEG;
        let pitch = pitch + BIAS_PITCH_DEG;

        let width = ctx.canvas.width() as f64;
        let height = ctx.canvas.height() as f64;
        if width <= 0.0 || height <= 0.0 {
            return;
        }
        let centre = [width / 2.0, height / 2.0];
        let half = size * width.min(height) / 2.0;

        // Project every visible face, painter-sorted far first.
        struct ProjectedFace {
            face: usize,
            corners: [[f64; 2]; 4],
            depth: f64,
            facing: f64,
        }
        let mut faces: Vec<ProjectedFace> = Vec::new();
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

        let light = [0.4f64, 0.55, 0.75];
        let light_len = (light[0] * light[0] + light[1] * light[1] + light[2] * light[2]).sqrt();
        for projected in &faces {
            let normal = rotate(FACE_NORMALS[projected.face], yaw, pitch);
            let diffuse =
                (normal[0] * light[0] + normal[1] * light[1] + normal[2] * light[2]) / light_len;
            let shade = 0.38 + 0.62 * diffuse.max(0.0);
            let mut fill = face_colour;
            fill[0] *= shade as f32;
            fill[1] *= shade as f32;
            fill[2] *= shade as f32;
            ctx.canvas.set_fill_style(fill);
            ctx.canvas.begin_path();
            ctx.canvas.move_to(
                projected.corners[0][0] as f32,
                projected.corners[0][1] as f32,
            );
            for corner in &projected.corners[1..] {
                ctx.canvas.line_to(corner[0] as f32, corner[1] as f32);
            }
            ctx.canvas.close_path();
            ctx.canvas.fill();
            ctx.canvas.set_stroke_style([0.05, 0.05, 0.08, 0.85]);
            ctx.canvas.set_line_width(2.0 * ctx.pixel_scale);
            ctx.canvas.stroke();
        }

        // Stamp each visible face's chunk at its projected centre. Text is
        // drawn upright (the canvas mask path has no per-face shear), sized
        // by how squarely the face fronts the camera.
        ctx.canvas.set_text_align(crate::two_d::TextAlign::Center);
        ctx.canvas
            .set_text_baseline(crate::two_d::TextBaseline::Middle);
        for projected in &faces {
            let Some(chunk) = layout.chunk_at(page, projected.face) else {
                continue;
            };
            if chunk.trim().is_empty() {
                continue;
            }
            let cx = projected.corners.iter().map(|c| c[0]).sum::<f64>() / 4.0;
            let cy = projected.corners.iter().map(|c| c[1]).sum::<f64>() / 4.0;
            let font = (half * 0.85 * (0.45 + 0.55 * projected.facing)).max(8.0) as f32;
            ctx.canvas.set_fill_style(text_colour);
            ctx.canvas
                .set_font("bold", font * ctx.pixel_scale, "sans-serif");
            ctx.canvas
                .fill_text(&chunk, cx as f32, cy as f32, Some((half * 1.5) as f32));
        }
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
