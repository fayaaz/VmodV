//! CPU data for the Tesseract port: the 4D hypercube, its rotation and pose
//! choreography, the projection that fits it into the room, the neon palette
//! and blink pattern, and the procedural concrete/grain textures.
//!
//! Ported from `08/hypercube.js`, `08/pose-motion.js`, `08/neon-pattern.js`,
//! `08/sculpture.js` (projection/fit), `08/room-layout.js`,
//! `08/camera-framing.js` / `08/camera-shots.js` and
//! `08/concrete-texture.js` / `08/studio.js` (grain) of mrdoob's MIT-licensed
//! Codevember 2026 / 08 "Tesseract".

#![allow(clippy::needless_range_loop)]

use std::f32::consts::{PI, SQRT_2, TAU};

// ---------------------------------------------------------------------------
// Hypercube topology and 4D transforms (hypercube.js)
// ---------------------------------------------------------------------------

/// Ring duration of the legacy rotation modes (`LOOP_SECONDS`).
pub const LOOP_SECONDS: f32 = 80.0;

/// The sixteen vertices of `[-1, 1]^4`, indexed by their sign bits.
pub fn vertices() -> [[f32; 4]; 16] {
    let mut out = [[0.0; 4]; 16];
    for index in 0..16 {
        for axis in 0..4 {
            out[index][axis] = if index & (1 << axis) != 0 { 1.0 } else { -1.0 };
        }
    }
    out
}

/// The thirty-two edges: vertex pairs that differ in exactly one axis.
pub fn edges() -> [[usize; 2]; 32] {
    let mut out = [[0usize; 2]; 32];
    let mut count = 0;
    for index in 0..16usize {
        for axis in 0..4 {
            let other = index ^ (1 << axis);
            if index < other {
                out[count] = [index, other];
                count += 1;
            }
        }
    }
    debug_assert_eq!(count, 32);
    out
}

/// A column-major 4x4 matrix, matching the JS arrays.
pub type Mat4 = [[f32; 4]; 4];

/// The identity 4x4.
pub const IDENTITY4: Mat4 = [
    [1.0, 0.0, 0.0, 0.0],
    [0.0, 1.0, 0.0, 0.0],
    [0.0, 0.0, 1.0, 0.0],
    [0.0, 0.0, 0.0, 1.0],
];

/// The four upstream rotation modes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MotionMode {
    /// `"Multi-axis poses"` (the keyframed pose choreography).
    MultiAxisPoses,
    /// `"Coupled rotation"`.
    CoupledRotation,
    /// `"Double rotation"`.
    DoubleRotation,
    /// `"Inside out"` (the upstream default).
    InsideOut,
}

impl MotionMode {
    /// Resolve the numeric prop (integer, clamped).
    pub fn from_prop(value: f32) -> Self {
        match value.round() as i32 {
            0 => Self::MultiAxisPoses,
            1 => Self::CoupledRotation,
            2 => Self::DoubleRotation,
            _ => Self::InsideOut,
        }
    }
}

/// Rotate the two given axes of a column-major matrix in place
/// (`hypercube.js` `rotate`).
fn rotate4(matrix: &mut Mat4, a: usize, b: usize, angle: f32) {
    let (c, s) = angle.sin_cos();
    for column in 0..4 {
        let x = matrix[column][a];
        let y = matrix[column][b];
        matrix[column][a] = c * x - s * y;
        matrix[column][b] = s * x + c * y;
    }
}

/// `rotation4(time, mode, offsetX, offsetY)`.
pub fn rotation4(time: f32, mode: MotionMode, offset_x: f32, offset_y: f32) -> Mat4 {
    let phase = ((time % LOOP_SECONDS) / LOOP_SECONDS) * TAU;
    let mut matrix = IDENTITY4;
    rotate4(&mut matrix, 0, 3, phase + offset_x);
    match mode {
        MotionMode::CoupledRotation => rotate4(&mut matrix, 1, 3, phase.sin() * 0.48 + offset_y),
        MotionMode::DoubleRotation => rotate4(&mut matrix, 1, 2, phase + offset_y),
        _ => rotate4(&mut matrix, 1, 3, offset_y),
    }
    rotate4(
        &mut matrix,
        2,
        3,
        if mode == MotionMode::CoupledRotation {
            (phase * 2.0).sin() * 0.23
        } else {
            0.0
        },
    );
    matrix
}

/// `transform4(point, matrix)`: the matrix as a row-major multiply.
pub fn transform4(point: [f32; 4], matrix: &Mat4) -> [f32; 4] {
    let mut out = [0.0; 4];
    for row in 0..4 {
        let mut sum = 0.0;
        for column in 0..4 {
            sum += point[column] * matrix[column][row];
        }
        out[row] = sum;
    }
    out
}

/// `project4(point, distance, scale)`: perspective divide by `distance - w`.
///
/// The upstream throws a `RangeError` when the eye is inside the radius-two
/// hypercube; callers clamp the perspective prop to `[2.8, 7]`, so this
/// asserts in debug builds and falls back to the minimum in release.
pub fn project4(point: [f32; 4], distance: f32, scale: f32) -> [f32; 3] {
    debug_assert!(
        distance.is_finite() && distance > 2.0,
        "The 4D eye must lie outside the radius-two hypercube."
    );
    let distance = if distance.is_finite() {
        distance.max(2.0 + 1e-4)
    } else {
        3.6
    };
    let factor = (scale * (distance - 1.0)) / (distance - point[3]);
    [point[0] * factor, point[1] * factor, point[2] * factor]
}

// ---------------------------------------------------------------------------
// Room layout (room-layout.js)
// ---------------------------------------------------------------------------

/// Floor height.
pub const FLOOR_Y: f32 = -3.0;
/// Ceiling deck height.
pub const CEILING_Y: f32 = 6.4;
/// Conservative vertical depth of the hanging ceiling services.
pub const CEILING_FIXTURE_DEPTH: f32 = 1.15;
/// Half the room width.
pub const ROOM_HALF_WIDTH: f32 = 9.5;
/// Back wall Z.
pub const ROOM_BACK_Z: f32 = -8.6;
/// Maximum camera distance.
pub const CAMERA_MAX_DISTANCE: f32 = 40.0;
/// Camera minimum height.
pub const CAMERA_MIN_Y: f32 = FLOOR_Y + 0.18;
/// Camera maximum height.
pub const CAMERA_MAX_Y: f32 = CEILING_Y - CEILING_FIXTURE_DEPTH - 0.18;
/// Broad slab half size.
pub const ENVIRONMENT_HALF_SIZE: f32 = CAMERA_MAX_DISTANCE * 8.0;
/// Ceiling bay width.
pub const CEILING_BAY_WIDTH: f32 = ROOM_HALF_WIDTH * 2.0;
/// Ceiling bay depth.
pub const CEILING_BAY_DEPTH: f32 = 24.8;

/// The column footprints.
pub const COLUMN_LOCATIONS: [[f32; 2]; 4] = [[-8.15, 1.5], [8.15, 1.5], [-6.8, -6.2], [6.8, -6.2]];
/// Column plinth width.
pub const COLUMN_BASE_WIDTH: f32 = 1.05;
/// Column shaft width.
pub const COLUMN_SHAFT_WIDTH: f32 = 0.65;

/// Bay offsets covering the camera orbit (`CEILING_BAY_OFFSETS`).
pub fn ceiling_bay_offsets() -> Vec<[f32; 3]> {
    let bays_x = ((CAMERA_MAX_DISTANCE + 1.0) / CEILING_BAY_WIDTH - 0.5).ceil() as i32;
    let bays_z = ((CAMERA_MAX_DISTANCE + 1.0 + (ROOM_BACK_Z + CEILING_BAY_DEPTH / 2.0).abs())
        / CEILING_BAY_DEPTH
        - 0.5)
        .ceil() as i32;
    let mut offsets = Vec::new();
    for x in -bays_x..=bays_x {
        for z in -bays_z..=bays_z {
            offsets.push([
                x as f32 * CEILING_BAY_WIDTH,
                0.0,
                z as f32 * CEILING_BAY_DEPTH,
            ]);
        }
    }
    offsets
}

// ---------------------------------------------------------------------------
// Pose choreography (pose-motion.js)
// ---------------------------------------------------------------------------

/// The key poses in radians (quarter-pi units in the source).
pub fn key_poses() -> [[f32; 6]; 24] {
    const QUARTERS: [[f32; 6]; 24] = [
        [0.0, 0.0, 0.0, 0.0, 0.0, 0.0],
        [1.0, 0.0, 0.0, 0.0, 0.0, 0.0],
        [1.0, 0.8, 0.0, 0.3, 0.0, 0.0],
        [0.0, 1.0, 0.6, 0.3, -0.3, 0.0],
        [-0.7, 1.0, 1.0, 0.0, -0.3, 0.3],
        [-1.0, 0.2, 1.3, -0.5, 0.0, 0.3],
        [-0.4, -0.8, 0.8, -0.5, 0.5, 0.0],
        [0.4, -1.0, 0.0, 0.0, 0.5, -0.5],
        [1.2, -0.4, -0.6, 0.5, 0.2, -0.5],
        [0.6, 0.5, -1.0, 0.5, -0.4, 0.0],
        [-0.3, 1.1, -0.8, 0.0, -0.4, 0.6],
        [-1.0, 0.6, 0.0, -0.6, 0.0, 0.6],
        [-1.3, -0.3, 0.5, -0.6, 0.4, 0.0],
        [-0.6, -1.1, 1.1, 0.0, 0.4, -0.6],
        [0.3, -0.6, 1.4, 0.6, 0.0, -0.6],
        [1.0, 0.3, 0.7, 0.6, -0.5, 0.0],
        [0.8, 1.2, -0.2, 0.0, -0.5, 0.5],
        [0.0, 0.6, -1.2, -0.5, 0.0, 0.5],
        [-0.8, -0.3, -1.4, -0.5, 0.6, 0.0],
        [-1.1, -1.0, -0.6, 0.0, 0.6, -0.4],
        [-0.2, -0.7, 0.4, 0.4, 0.2, -0.4],
        [0.9, 0.0, 0.9, 0.4, -0.4, 0.0],
        [0.7, 0.7, 0.4, 0.0, -0.4, 0.4],
        [0.0, 0.5, -0.3, -0.3, 0.0, 0.4],
    ];
    let mut out = [[0.0; 6]; 24];
    for (i, pose) in QUARTERS.iter().enumerate() {
        for j in 0..6 {
            out[i][j] = pose[j] * PI / 4.0;
        }
    }
    out
}

/// Number of key poses.
pub const POSE_COUNT: usize = 24;
/// Seconds per pose step.
pub const POSE_INTERVAL: f32 = 10.0;
/// Seconds a pose is held before easing.
pub const POSE_HOLD: f32 = POSE_INTERVAL * 0.4;
/// Full choreography duration.
pub const POSE_LOOP_SECONDS: f32 = POSE_COUNT as f32 * POSE_INTERVAL;
/// Angular travel per radian of pose rotation, for the blink accumulator.
pub const BLINK_PER_RADIAN: f32 = 2.5;

/// One sample of [`pose_motion`].
#[derive(Clone, Copy, Debug, Default)]
pub struct Pose {
    /// Current key-pose index.
    pub index: usize,
    /// Continuous pose time (index + eased) * interval.
    pub time: f32,
    /// Linear progress through the current interval.
    pub progress: f32,
    /// Quintic-eased progress.
    pub eased: f32,
    /// Accumulated arc length.
    pub travel: f32,
    /// Arc-length velocity.
    pub velocity: f32,
    /// Total arc length of the choreography.
    pub total_travel: f32,
    /// Whether the pose is easing between keys.
    pub moving: bool,
}

fn key_pose_distances() -> [f32; 24] {
    let poses = key_poses();
    let mut out = [0.0; 24];
    for i in 0..POSE_COUNT {
        let next = poses[(i + 1) % POSE_COUNT];
        let mut sum = 0.0;
        for j in 0..6 {
            let d = next[j] - poses[i][j];
            sum += d * d;
        }
        out[i] = sum.sqrt();
    }
    out
}

/// The cumulative arc length at each key pose (25 entries).
pub fn pose_cumulative() -> [f32; 25] {
    let distances = key_pose_distances();
    let mut out = [0.0; 25];
    for i in 0..POSE_COUNT {
        out[i + 1] = out[i] + distances[i];
    }
    out
}

/// `poseMotion(time, mode)`.
pub fn pose_motion(time: f32, mode: MotionMode) -> Pose {
    let wrapped = ((time % POSE_LOOP_SECONDS) + POSE_LOOP_SECONDS) % POSE_LOOP_SECONDS;
    let index = (wrapped / POSE_INTERVAL).floor() as usize % POSE_COUNT;
    let local = wrapped - index as f32 * POSE_INTERVAL;
    let progress = ((local - POSE_HOLD) / (POSE_INTERVAL - POSE_HOLD)).clamp(0.0, 1.0);
    let eased = progress.powi(3) * (progress * (progress * 6.0 - 15.0) + 10.0);
    let multi = mode == MotionMode::MultiAxisPoses;
    let legacy = ((TAU * POSE_INTERVAL) / LOOP_SECONDS)
        * if mode == MotionMode::DoubleRotation {
            SQRT_2
        } else {
            1.0
        };
    let distances = key_pose_distances();
    let cumulative = pose_cumulative();
    let distance = if multi { distances[index] } else { legacy };
    let travel = (if multi {
        cumulative[index]
    } else {
        index as f32 * legacy
    }) + eased * distance;
    let velocity = if multi {
        (distance * 30.0 * progress.powi(2) * (1.0 - progress).powi(2))
            / (POSE_INTERVAL - POSE_HOLD)
    } else {
        0.0
    };
    Pose {
        index,
        time: (index as f32 + eased) * POSE_INTERVAL,
        progress,
        eased,
        travel,
        velocity,
        total_travel: if multi {
            cumulative[POSE_COUNT]
        } else {
            POSE_COUNT as f32 * legacy
        },
        moving: progress > 0.0 && progress < 1.0,
    }
}

/// `poseRotation(pose, mode, offsetX, offsetY)`.
pub fn pose_rotation(pose: &Pose, mode: MotionMode, offset_x: f32, offset_y: f32) -> Mat4 {
    if mode != MotionMode::MultiAxisPoses {
        return rotation4(pose.time, mode, offset_x, offset_y);
    }
    let poses = key_poses();
    let current = poses[pose.index];
    let next = poses[(pose.index + 1) % POSE_COUNT];
    let mut angles = [0.0; 6];
    for i in 0..6 {
        angles[i] = current[i] + (next[i] - current[i]) * pose.eased;
    }
    let mut matrix = IDENTITY4;
    let planes = [[0, 3], [1, 3], [2, 3], [0, 1], [0, 2], [1, 2]];
    for (i, [a, b]) in planes.iter().enumerate() {
        rotate4(&mut matrix, *a, *b, angles[i]);
    }
    rotate4(&mut matrix, 0, 3, offset_x);
    rotate4(&mut matrix, 1, 3, offset_y);
    matrix
}

// ---------------------------------------------------------------------------
// Neon palette and blink (neon-pattern.js)
// ---------------------------------------------------------------------------

/// The three neon tints as sRGB hex.
pub const NEON_COLORS: [u32; 3] = [0x0047ff, 0x21ff00, 0x2400ff];

/// The upstream colour modes (`Multicolor` first).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ColorMode {
    /// Cycle through all three tints.
    Multicolor,
    /// Blue.
    Blue,
    /// Green.
    Green,
    /// Purple.
    Purple,
}

impl ColorMode {
    /// Resolve the numeric prop.
    pub fn from_prop(value: f32) -> Self {
        match value.round() as i32 {
            1 => Self::Blue,
            2 => Self::Green,
            3 => Self::Purple,
            _ => Self::Multicolor,
        }
    }
}

/// sRGB hex to linear RGB (three's colour management).
pub fn linear_color(hex: u32) -> [f32; 3] {
    let channel = |shift: u32| {
        let c = ((hex >> shift) & 0xff) as f32 / 255.0;
        if c <= 0.04045 {
            c / 12.92
        } else {
            ((c + 0.055) / 1.055).powf(2.4)
        }
    };
    [channel(16), channel(8), channel(0)]
}

/// `tubeColor(index, mode)`.
pub fn tube_color(index: usize, mode: ColorMode) -> [f32; 3] {
    match mode {
        ColorMode::Multicolor => {
            let slot = (index * 5 + (index / 8) * 3) % 3;
            linear_color(NEON_COLORS[slot])
        }
        ColorMode::Blue => linear_color(NEON_COLORS[0]),
        ColorMode::Green => linear_color(NEON_COLORS[1]),
        ColorMode::Purple => linear_color(NEON_COLORS[2]),
    }
}

/// The integer hash shared by the blink and grain generators.
fn hash_u32(x: i32, y: i32) -> f32 {
    let mut n = (x.wrapping_add(13).wrapping_mul(374_761_393))
        ^ (y.wrapping_add(47).wrapping_mul(668_265_263));
    n = (n ^ ((n as u32) >> 13) as i32).wrapping_mul(1_274_126_177);
    (((n ^ ((n as u32) >> 16) as i32) as u32) as f64 / 4_294_967_295.0) as f32
}

fn smooth01(a: f32, b: f32, x: f32) -> f32 {
    let t = ((x - a) / (b - a)).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

/// `tubeBlink(index, seconds, speed)`.
pub fn tube_blink(index: usize, seconds: f32, speed: f32) -> f32 {
    let index = index as i32;
    let period = 2.1 + hash_u32(index, -1) * 3.7;
    let clock = seconds * speed + hash_u32(index, -2) * period;
    let cycle = (clock / period).floor();
    let phase = clock - cycle * period;
    let duration = period * (0.5 + hash_u32(index, cycle as i32 * 2) * 0.3);
    let start = 0.15 + hash_u32(index, cycle as i32 * 2 + 1) * (period - duration - 0.3);
    let end = start + duration;
    1.0 - smooth01(start, start + 0.06, phase) * (1.0 - smooth01(end - 0.1, end, phase))
}

// ---------------------------------------------------------------------------
// Sculpture projection and fitting (sculpture.js)
// ---------------------------------------------------------------------------

/// Scale applied to the 4D projection.
pub const SCULPTURE_SCALE: f32 = 4.0;
/// Floating centre of the installation.
pub const FLOAT_HEIGHT: f32 = (FLOOR_Y + CEILING_Y - CEILING_FIXTURE_DEPTH) / 2.0;
/// Surface clearance used by the fit.
pub const SURFACE_CLEARANCE: f32 = 0.08;
/// Minimum 4D perspective.
pub const MIN_PERSPECTIVE: f32 = 2.8;
/// Maximum 4D perspective.
pub const MAX_PERSPECTIVE: f32 = 7.0;
/// Diffuser transmission.
pub const TUBE_TRANSMISSION: f32 = 0.82;
/// Default tube radius.
pub const DEFAULT_TUBE_RADIUS: f32 = 0.035;
/// Maximum tube radius.
pub const MAX_TUBE_RADIUS: f32 = 0.06;

/// `projectedInstallation(matrix, perspective)`: project all sixteen vertices
/// and uniformly fit the complete envelope inside the room.
pub fn projected_installation(matrix: &Mat4, perspective: f32) -> [[f32; 3]; 16] {
    let source = vertices();
    let mut points = [[0.0; 3]; 16];
    for (i, point) in source.iter().enumerate() {
        points[i] = project4(transform4(*point, matrix), perspective, SCULPTURE_SCALE);
    }
    let padding = SURFACE_CLEARANCE + MAX_TUBE_RADIUS * 2.2;
    let floor_space = FLOAT_HEIGHT - FLOOR_Y - padding;
    let roof_space = CEILING_Y - CEILING_FIXTURE_DEPTH - FLOAT_HEIGHT - padding;
    let mut fit = 1.0f32;
    for [x, y, z] in points {
        if y < 0.0 {
            fit = fit.min(floor_space / -y);
        }
        if y > 0.0 {
            fit = fit.min(roof_space / y);
        }
        if x != 0.0 {
            fit = fit.min((ROOM_HALF_WIDTH - padding) / x.abs());
        }
        if z < 0.0 {
            fit = fit.min((-ROOM_BACK_Z - padding) / -z);
        }
    }
    for point in &mut points {
        point[0] *= fit;
        point[1] = point[1] * fit + FLOAT_HEIGHT;
        point[2] *= fit;
    }
    points
}

// ---------------------------------------------------------------------------
// Camera framing (camera-framing.js, camera-shots.js)
// ---------------------------------------------------------------------------

/// Reference aspect.
pub const REFERENCE_ASPECT: f32 = 1200.0 / 675.0;
/// Reference vertical field of view.
pub const REFERENCE_FOV: f32 = 68.0;
/// Default camera offset.
pub const CAMERA_OFFSET: [f32; 3] = [-4.9, -1.4, 10.4];
/// Default target offset.
pub const TARGET_OFFSET: [f32; 3] = [-0.65, 0.2, 0.0];
/// Default camera roll.
pub const CAMERA_ROLL: f32 = -0.004_174_923;

/// One camera preset (`CAMERA_VIEWS`).
#[derive(Clone, Copy, Debug)]
pub struct CameraView {
    /// Eye position.
    pub position: [f32; 3],
    /// Look-at target.
    pub target: [f32; 3],
    /// Roll in radians.
    pub roll: f32,
    /// Vertical field of view in degrees.
    pub fov: f32,
}

/// The reference "three" smoothstep: `MathUtils.smoothstep(x, min, max)`.
fn smoothstep_js(x: f32, min: f32, max: f32) -> f32 {
    if x <= min {
        return 0.0;
    }
    if x >= max {
        return 1.0;
    }
    let t = (x - min) / (max - min);
    t * t * (3.0 - 2.0 * t)
}

/// Quadratic Bezier midpoint `(a + 2b + c) / 4`.
const fn bezier_mid(a: f32, b: f32, c: f32) -> f32 {
    (a + 2.0 * b + c) * 0.25
}

/// The video-shot camera presets in `VIDEO_SHOT_ORDER`
/// (`[1, 2, 5, 4, 3, 6, 0]`, mid-frame of each shot).
pub fn camera_shots() -> [[f32; 3]; 7] {
    [
        // Side tracking
        [
            bezier_mid(-10.5, -12.8, -13.0),
            bezier_mid(-0.5, 0.1, 0.75),
            bezier_mid(12.5, 9.0, 5.0),
        ],
        // Ceiling light
        [
            bezier_mid(5.5, 6.6, 7.6),
            bezier_mid(1.5, 1.6, 1.7),
            bezier_mid(7.0, 6.0, 5.0),
        ],
        // Floor light
        [
            bezier_mid(-5.5, -2.8, 0.0),
            bezier_mid(2.8, 2.4, 2.0),
            bezier_mid(10.5, 10.0, 9.8),
        ],
        // Low reflection pass
        [
            bezier_mid(7.8, 2.0, -3.8),
            -2.62,
            bezier_mid(14.0, 13.4, 14.0),
        ],
        // Tube detail
        [
            bezier_mid(5.6, 6.4, 7.0),
            bezier_mid(1.1, 1.35, 1.7),
            bezier_mid(8.0, 7.5, 6.5),
        ],
        // Ceiling-height pullback
        [
            bezier_mid(-8.8, -11.2, -13.0),
            bezier_mid(4.8, 4.9, 5.0),
            bezier_mid(12.0, 14.5, 17.0),
        ],
        // Distant orbit (azimuth 175 degrees, radius 36)
        [
            36.0 * (175.0f32.to_radians()).sin(),
            0.35,
            36.0 * (175.0f32.to_radians()).cos(),
        ],
    ]
}

/// Shot targets at the midpoint, in `VIDEO_SHOT_ORDER`.
pub fn camera_shot_targets() -> [[f32; 3]; 7] {
    [
        [bezier_mid(0.0, 0.15, 0.0), bezier_mid(1.0, 1.1, 1.2), 0.0],
        [
            bezier_mid(0.0, -0.5, -1.0),
            6.0,
            bezier_mid(0.0, -0.5, -1.0),
        ],
        [bezier_mid(1.8, 2.0, 2.3), -2.98, bezier_mid(1.5, 2.2, 3.0)],
        [0.0, bezier_mid(0.1, 0.25, 0.4), 0.0],
        [
            bezier_mid(1.2, 1.0, 0.8),
            bezier_mid(1.2, 1.45, 1.6),
            bezier_mid(0.2, 0.0, -0.2),
        ],
        [0.0, bezier_mid(1.15, 1.1, 1.0), 0.0],
        [0.0, 1.125, 0.0],
    ]
}

/// Shot FOVs (constant per shot), in `VIDEO_SHOT_ORDER`.
pub const CAMERA_SHOT_FOVS: [f32; 7] = [48.0, 52.0, 45.0, 51.0, 40.0, 52.0, 52.0];
/// Shot rolls at the midpoint (quadratic Bezier at t = 0.5, then radians),
/// in `VIDEO_SHOT_ORDER`.
pub fn camera_shot_rolls() -> [f32; 7] {
    let mid = |a: f32, b: f32, c: f32| bezier_mid(a, b, c) * PI / 180.0;
    [
        mid(0.0, 0.0, 0.0),
        mid(-6.0, -1.0, 4.0),
        mid(0.0, 0.0, 0.0),
        mid(4.0, 0.0, -4.0),
        mid(0.0, 0.0, 0.0),
        mid(-5.0, -1.0, 3.0),
        0.0,
    ]
}

/// A view entry: position/target already include the floating height where
/// the upstream applies it (`changeView`).
#[derive(Clone, Copy, Debug)]
pub struct ResolvedView {
    /// Eye.
    pub position: [f32; 3],
    /// Target.
    pub target: [f32; 3],
    /// Roll.
    pub roll: f32,
    /// FOV.
    pub fov: f32,
}

/// Resolve a view index with the same offsets `main.js` applies.
pub fn camera_view(index: usize) -> ResolvedView {
    if index == 0 {
        return ResolvedView {
            position: [
                CAMERA_OFFSET[0],
                CAMERA_OFFSET[1] + FLOAT_HEIGHT,
                CAMERA_OFFSET[2],
            ],
            target: [
                TARGET_OFFSET[0],
                TARGET_OFFSET[1] + FLOAT_HEIGHT,
                TARGET_OFFSET[2],
            ],
            roll: CAMERA_ROLL,
            fov: REFERENCE_FOV,
        };
    }
    let shot = index - 1;
    let positions = camera_shots();
    let targets = camera_shot_targets();
    let rolls = camera_shot_rolls();
    ResolvedView {
        position: positions[shot],
        target: targets[shot],
        roll: rolls[shot],
        fov: CAMERA_SHOT_FOVS[shot],
    }
}

/// `framing(aspect, viewIndex)`: `(fov, target x)`.
pub fn framing(aspect: f32, view_index: usize) -> (f32, f32) {
    if view_index != 0 {
        let view = camera_view(view_index);
        let fov =
            2.0 * ((view.fov.to_radians() * 0.5).tan() * (1.0 / aspect).max(1.0)).atan() * 180.0
                / PI;
        return (fov, view.target[0]);
    }
    let composition = smoothstep_js(aspect, 0.75, 1.5);
    let fov =
        2.0 * ((REFERENCE_FOV.to_radians() * 0.5).tan() * (1.45 / aspect).max(1.0)).atan() * 180.0
            / PI;
    (fov, TARGET_OFFSET[0] * composition)
}

// ---------------------------------------------------------------------------
// Procedural textures (concrete-texture.js, studio.js makeGrain)
// ---------------------------------------------------------------------------

fn smooth(x: f32) -> f32 {
    x * x * (3.0 - 2.0 * x)
}

fn hash2(x: i32, y: i32, seed: i32) -> f32 {
    let mut n = x
        .wrapping_add(seed.wrapping_mul(17))
        .wrapping_mul(374_761_393)
        ^ y.wrapping_add(seed.wrapping_mul(31))
            .wrapping_mul(668_265_263);
    n = (n ^ ((n as u32) >> 13) as i32).wrapping_mul(1_274_126_177);
    (((n ^ ((n as u32) >> 16) as i32) as u32) as f64 / 4_294_967_295.0) as f32
}

fn noise2(u: f32, v: f32, cells: i32, seed: i32) -> f32 {
    let x = u * cells as f32;
    let y = v * cells as f32;
    let ix = x.floor() as i32;
    let iy = y.floor() as i32;
    let fx = smooth(x - ix as f32);
    let fy = smooth(y - iy as f32);
    let wrap = |value: i32| value.rem_euclid(cells);
    let a = hash2(wrap(ix), wrap(iy), seed);
    let b = hash2(wrap(ix + 1), wrap(iy), seed);
    let c = hash2(wrap(ix), wrap(iy + 1), seed);
    let d = hash2(wrap(ix + 1), wrap(iy + 1), seed);
    (a + (b - a) * fx) * (1.0 - fy) + (c + (d - c) * fx) * fy
}

fn fractal_wear(u: f32, v: f32) -> f32 {
    let mut value = 0.0;
    let mut weight = 0.0;
    let mut amplitude = 1.0;
    let mut cells = 6;
    for octave in 0..6 {
        value += noise2(u, v, cells, 53 + octave * 19) * amplitude;
        weight += amplitude;
        amplitude *= 0.6;
        cells *= 2;
    }
    value / weight
}

/// `createConcreteTexture(size)`: seamless RGBA data, mottling in R, wear in
/// G, aggregate height in B and six-octave fractal wear in A.
pub fn concrete_texture(size: usize) -> Vec<u8> {
    let mut data = vec![0u8; size * size * 4];
    for y in 0..size {
        for x in 0..size {
            let u = x as f32 / size as f32;
            let v = y as f32 / size as f32;
            let cloud = noise2(u, v, 4, 11) * 0.55
                + noise2(u, v, 9, 13) * 0.3
                + noise2(u, v, 21, 17) * 0.15;
            let wear = noise2(u, v, 6, 23) * 0.65 + noise2(u, v, 17, 29) * 0.35;
            let aggregate = noise2(u, v, 55, 31);
            let fine = noise2(u, v, 143, 37);
            let pores = smooth(((noise2(u, v, 181, 41) - 0.65) / 0.25).clamp(0.0, 1.0));
            let i = (y * size + x) * 4;
            data[i] = ((0.5 + (cloud - 0.5) * 1.1 + (aggregate - 0.5) * 0.28 - pores * 0.14)
                .clamp(0.0, 1.0)
                * 255.0)
                .round() as u8;
            data[i + 1] = ((0.5 + (wear - 0.5) * 2.0).clamp(0.0, 1.0) * 255.0).round() as u8;
            data[i + 2] = ((0.5 + (aggregate - 0.5) * 0.42 + (fine - 0.5) * 0.2 - pores * 0.22)
                .clamp(0.0, 1.0)
                * 255.0)
                .round() as u8;
            data[i + 3] = (fractal_wear(u, v) * 255.0).round() as u8;
        }
    }
    data
}

/// `makeGrain()` in `studio.js`: 256x256 grey hash noise with a coarse
/// 8-pixel octave.
pub fn grain_texture(size: usize) -> Vec<u8> {
    let mut data = vec![0u8; size * size * 4];
    for y in 0..size {
        for x in 0..size {
            let value = 0.5
                + (hash_u32(x as i32, y as i32) - 0.5) * 0.52
                + (hash_u32((x / 8) as i32, (y / 8) as i32) - 0.5) * 0.24;
            let i = (y * size + x) * 4;
            let grey = (value * 255.0).round().clamp(0.0, 255.0) as u8;
            data[i] = grey;
            data[i + 1] = grey;
            data[i + 2] = grey;
            data[i + 3] = 255;
        }
    }
    data
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hypercube_has_sixteen_vertices_and_thirty_two_edges() {
        let v = vertices();
        let e = edges();
        assert_eq!(v.len(), 16);
        assert_eq!(e.len(), 32);
        for [a, b] in e {
            let differing = (0..4).filter(|&axis| v[a][axis] != v[b][axis]).count();
            assert_eq!(differing, 1, "edge {a}-{b} must differ in one axis");
        }
        // Every vertex has degree four.
        let mut degree = [0usize; 16];
        for [a, b] in e {
            degree[a] += 1;
            degree[b] += 1;
        }
        assert!(degree.iter().all(|&d| d == 4));
    }

    #[test]
    fn rotation4_stays_orthogonal_and_loops() {
        for mode in [
            MotionMode::MultiAxisPoses,
            MotionMode::CoupledRotation,
            MotionMode::DoubleRotation,
            MotionMode::InsideOut,
        ] {
            for time in [0.0, 3.7, 19.5, 40.0, 79.9] {
                let m = rotation4(time, mode, 0.3, -0.2);
                // Columns are orthonormal.
                for i in 0..4 {
                    for j in 0..4 {
                        let dot: f32 = (0..4).map(|k| m[k][i] * m[k][j]).sum();
                        let expected = if i == j { 1.0 } else { 0.0 };
                        assert!(
                            (dot - expected).abs() < 1e-4,
                            "mode {mode:?} t {time}: column dot {i},{j} = {dot}"
                        );
                    }
                }
            }
            let a = rotation4(0.0, mode, 0.0, 0.0);
            let b = rotation4(LOOP_SECONDS, mode, 0.0, 0.0);
            for i in 0..4 {
                for j in 0..4 {
                    assert!((a[i][j] - b[i][j]).abs() < 1e-4);
                }
            }
        }
    }

    #[test]
    fn projection_fits_the_complete_rotation_envelope_inside_the_room() {
        for time in [0.0, 17.0, 61.0, 120.0, 239.0] {
            for mode in [
                MotionMode::MultiAxisPoses,
                MotionMode::CoupledRotation,
                MotionMode::DoubleRotation,
                MotionMode::InsideOut,
            ] {
                let pose = pose_motion(time, mode);
                let matrix = pose_rotation(&pose, mode, 0.0, 0.0);
                let points = projected_installation(&matrix, 3.6);
                let padding = SURFACE_CLEARANCE + MAX_TUBE_RADIUS * 2.2;
                for [x, y, z] in points {
                    assert!(y - padding >= FLOOR_Y - 1e-3);
                    assert!(y + padding <= CEILING_Y - CEILING_FIXTURE_DEPTH + 1e-3);
                    assert!(x.abs() + padding <= ROOM_HALF_WIDTH + 1e-3);
                    assert!(z + padding >= ROOM_BACK_Z - 1e-3);
                }
            }
        }
    }

    #[test]
    fn pose_motion_wraps_and_eases_between_holds() {
        let hold = pose_motion(1.0, MotionMode::MultiAxisPoses);
        assert_eq!(hold.index, 0);
        assert_eq!(hold.progress, 0.0);
        assert!(!hold.moving);
        let mid = pose_motion(
            POSE_HOLD + (POSE_INTERVAL - POSE_HOLD) * 0.5,
            MotionMode::MultiAxisPoses,
        );
        assert_eq!(mid.index, 0);
        assert!(mid.moving);
        assert!((mid.eased - 0.5).abs() < 1e-5);
        let wrapped = pose_motion(POSE_LOOP_SECONDS + 2.0, MotionMode::MultiAxisPoses);
        let direct = pose_motion(2.0, MotionMode::MultiAxisPoses);
        assert_eq!(wrapped.index, direct.index);
        assert!((wrapped.travel - direct.travel).abs() < 1e-4);
        let negative = pose_motion(-3.0, MotionMode::MultiAxisPoses);
        assert_eq!(negative.index, POSE_COUNT - 1);
    }

    #[test]
    fn tube_colours_cover_the_palette_and_blink_stays_in_range() {
        let mut seen = [false; 3];
        for index in 0..32 {
            let color = tube_color(index, ColorMode::Multicolor);
            for (slot, neon) in NEON_COLORS.iter().enumerate() {
                let expected = linear_color(*neon);
                if (0..3).all(|c| (color[c] - expected[c]).abs() < 1e-6) {
                    seen[slot] = true;
                }
            }
        }
        assert!(
            seen.iter().all(|&s| s),
            "multicolor must use all three hues"
        );
        assert_eq!(tube_color(4, ColorMode::Green), linear_color(0x21ff00));
        for index in 0..32 {
            for step in 0..200 {
                let value = tube_blink(index, step as f32 * 0.13, 8.0);
                assert!((0.0..=1.0).contains(&value));
            }
        }
        // Deterministic for a given edge and time.
        assert_eq!(tube_blink(7, 3.0, 8.0), tube_blink(7, 3.0, 8.0));
    }

    #[test]
    fn concrete_and_grain_textures_are_seamless_and_deterministic() {
        let concrete = concrete_texture(64);
        assert_eq!(concrete.len(), 64 * 64 * 4);
        assert_eq!(concrete, concrete_texture(64));
        // Alpha (fractal wear) has variation; every texel is opaque.
        let alpha_min = (0..64 * 64).map(|i| concrete[i * 4 + 3]).min().unwrap();
        let alpha_max = (0..64 * 64).map(|i| concrete[i * 4 + 3]).max().unwrap();
        assert!(alpha_max > alpha_min + 20);
        let grain = grain_texture(32);
        assert_eq!(grain.len(), 32 * 32 * 4);
        assert!(
            grain
                .chunks(4)
                .all(|p| p[0] == p[1] && p[1] == p[2] && p[3] == 255)
        );
    }

    #[test]
    fn framing_preserves_the_reference_and_widens_on_narrow_screens() {
        let (wide_fov, wide_x) = framing(16.0 / 9.0, 0);
        assert!((wide_fov - REFERENCE_FOV).abs() < 1e-4);
        assert!((wide_x - TARGET_OFFSET[0]).abs() < 1e-4);
        let (narrow_fov, narrow_x) = framing(0.5, 0);
        assert!(narrow_fov > REFERENCE_FOV);
        assert!(narrow_x.abs() < TARGET_OFFSET[0].abs());
        let (view_fov, _) = framing(1.0, 3);
        assert!(view_fov > 0.0 && view_fov.is_finite());
    }

    #[test]
    fn camera_views_resolve_all_eight_presets() {
        for index in 0..8 {
            let view = camera_view(index);
            assert!(view.position.iter().all(|v| v.is_finite()));
            assert!(view.target.iter().all(|v| v.is_finite()));
            assert!(view.fov > 0.0);
        }
        // View 0 floats the camera and target with the installation.
        let view = camera_view(0);
        assert!((view.position[1] - (CAMERA_OFFSET[1] + FLOAT_HEIGHT)).abs() < 1e-5);
        assert!((view.target[1] - (TARGET_OFFSET[1] + FLOAT_HEIGHT)).abs() < 1e-5);
    }

    #[test]
    fn ceiling_bays_cover_the_camera_orbit() {
        let offsets = ceiling_bay_offsets();
        assert_eq!(offsets.len(), 25); // 5 x 5
        let max_x = offsets.iter().map(|o| o[0].abs()).fold(0.0, f32::max);
        assert!(max_x + CEILING_BAY_WIDTH / 2.0 >= CAMERA_MAX_DISTANCE);
    }
}
