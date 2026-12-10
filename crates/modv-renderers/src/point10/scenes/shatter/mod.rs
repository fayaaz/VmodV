//! Shatter — a faithful port of Jaume Sanchez's Codevember 2026 day 2
//! "Shatter" (MIT; <https://spite.github.io/codevember-2026/2/>), as a
//! Point10 scene.
//!
//! The object behaviour is upstream's, ported line by line: a surface torn
//! into curved pieces with real thickness along wandering Voronoi tears
//! (`peel.rs`, from `2/fruit.js`), chunks of filling, liquid drops and shell
//! chips sprayed through the tears, and everything frozen at
//! `position = start + velocity * t` (`2/main.js` `build()`/`place()`).
//! The look is the upstream pipeline's: the procedural studio environment
//! (`studio.rs`, from `modules/pipeline/studio.js` with `2/main.js`'s
//! parameters), the `PipelineMaterial` PBR model with `2/materials.js`
//! surfaces (`mesh.wgsl`), PCF key-light shadows, and the display chain
//! (depth of field, bloom, AgX, vignette, grain, FXAA) in `post.wgsl`.
//!
//! Departures from the page, all in service of the modV contract:
//! * **No auto change.** Upstream bursts each new object and replaces it
//!   after 10 s (`autoChange`); here the burst is frozen at the `progress`
//!   prop (the transport scrubber's 0..1 `explosion` value, `2/transport.js`)
//!   and nothing ever re-randomizes itself. Change `seed`/`subject`/`shape`
//!   to get a new object.
//! * The camera still auto-orbits at the `rotation` prop's speed, as with
//!   upstream's OrbitControls `autoRotate`; there is no pointer orbit.
//! * Direct shadows use upstream's half-res shadow mask (PCSS trace →
//!   8-frame temporal accumulation → à-trous blur, `ShadowMaskPass`), but
//!   with shadowNormalBias 0.06 instead of 0.02: without the screen-space
//!   GI bounce that fills grazing self-shadow upstream, the upstream bias
//!   leaves a hard wedge shadow along torn-edge walls at progress 0. DOF
//!   gathers at full resolution
//!   instead of upstream's tiled half-res + lens averaging, and occlusion is
//!   a compact bent-cone SAO (12 hemisphere samples, `aoMin` floor
//!   0.2 as in `2/main.js`) instead of the temporal GTAO/GI system. The
//!   environment prefilter is a Fibonacci-cone average instead of PMREM
//!   (Cyber Spore's approach).
//! * The modV responsiveness levers (gain/band gains/smoothing) modulate
//!   the spray amount only, upward from the `spray` prop value; at their
//!   defaults the factor is 1 with no audio. The original page has no
//!   audio behaviour.

#![forbid(unsafe_code)]

pub mod geometry;
pub mod peel;
pub mod studio;
pub mod subjects;

use std::collections::HashMap;

use crate::point10::audio_bridge::{AudioBridge, P10Audio};
use crate::point10::scenes::cube_mesh::{Mat4, look_at, mat4_mul, perspective};
use crate::point10::{
    Point10Scene, SceneContext, SceneMeta, SceneProp, frame_dt, read_scene_props,
    scene_props_with_levers,
};
use geometry::ShapeData;
use peel::{Mulberry32, PeelVertex, chip_geometry, flesh_geometry, random_direction, sac_geometry};
use subjects::Subject;

/// Registry name.
pub const NAME: &str = "Shatter";
/// Upstream author (MIT).
pub const AUTHOR: &str = "thespite";

/// The scene's own prop schema (after the responsiveness levers).
/// `subject`/`shape` index the tables in `subjects.rs` (panel order);
/// `progress` is the transport scrubber value (`explosion`, 0..1).
pub const SHATTER_PROPS: &[SceneProp] = &[
    SceneProp::float("progress", "Progress", 0.5, 0.0, 1.0, 0.001),
    SceneProp::float("spray", "Spray", 0.7, 0.0, 1.0, 0.01),
    SceneProp::float("subject", "Subject", 0.0, 0.0, 7.0, 1.0),
    SceneProp::float("shape", "Shape", 0.0, 0.0, 5.0, 1.0),
    SceneProp::float("seed", "Seed", 1.0, 0.0, 2147483647.0, 1.0),
    SceneProp::float("rotation", "Rotation", 0.8, 0.0, 2.0, 0.01),
    SceneProp::float("focus", "Focus", 0.15, -0.5, 1.5, 0.01),
    SceneProp::float("aperture", "Aperture", 0.2, 0.0, 1.0, 0.01),
];

#[derive(Clone, Copy, Debug, PartialEq)]
struct Levers {
    gain: f32,
    smoothing: f32,
    bass_gain: f32,
    mid_gain: f32,
    treble_gain: f32,
}

impl Default for Levers {
    fn default() -> Self {
        Self {
            gain: 1.0,
            smoothing: 0.0,
            bass_gain: 1.0,
            mid_gain: 1.0,
            treble_gain: 1.0,
        }
    }
}

/// Resolved prop values for one activation.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ShatterParams {
    pub progress: f32,
    pub spray: f32,
    pub subject: usize,
    pub shape: usize,
    pub seed: i32,
    pub rotation: f32,
    pub focus: f32,
    pub aperture: f32,
}

impl Default for ShatterParams {
    fn default() -> Self {
        // `2/main.js` defaults; `explosion` starts at the 0.5 signal value.
        Self {
            progress: 0.5,
            spray: 0.7,
            subject: 0,
            shape: 0,
            seed: 1,
            rotation: 0.8,
            focus: 0.15,
            aperture: 0.2,
        }
    }
}

// ------------------------------------------------------------- vec helpers

type V3 = [f32; 3];

fn add(a: V3, b: V3) -> V3 {
    [a[0] + b[0], a[1] + b[1], a[2] + b[2]]
}
fn sub(a: V3, b: V3) -> V3 {
    [a[0] - b[0], a[1] - b[1], a[2] - b[2]]
}
fn scale(v: V3, s: f32) -> V3 {
    [v[0] * s, v[1] * s, v[2] * s]
}
fn dot(a: V3, b: V3) -> f32 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}
fn cross(a: V3, b: V3) -> V3 {
    [
        a[1] * b[2] - a[2] * b[1],
        a[2] * b[0] - a[0] * b[2],
        a[0] * b[1] - a[1] * b[0],
    ]
}
fn length(v: V3) -> f32 {
    dot(v, v).sqrt()
}
fn normalize(v: V3) -> V3 {
    let l = length(v);
    if l > 0.0 { scale(v, 1.0 / l) } else { [0.0; 3] }
}

// ------------------------------------------------------------ quaternions

type Quat = [f32; 4]; // xyzw

fn quat_axis_angle(axis: V3, angle: f32) -> Quat {
    let (s, c) = (angle * 0.5).sin_cos();
    [axis[0] * s, axis[1] * s, axis[2] * s, c]
}

fn quat_mul(a: Quat, b: Quat) -> Quat {
    // three Quaternion.multiply: this = this * q (q applied first).
    let (ax, ay, az, aw) = (a[0], a[1], a[2], a[3]);
    let (bx, by, bz, bw) = (b[0], b[1], b[2], b[3]);
    [
        aw * bx + ax * bw + ay * bz - az * by,
        aw * by - ax * bz + ay * bw + az * bx,
        aw * bz + ax * by - ay * bx + az * bw,
        aw * bw - ax * bx - ay * by - az * bz,
    ]
}

/// three `Quaternion.setFromUnitVectors` (assumes normalized inputs).
fn quat_from_unit_vectors(from: V3, to: V3) -> Quat {
    let mut r = dot(from, to) + 1.0;
    let q = if r < 1e-8 {
        r = 0.0;
        if from[0].abs() > from[2].abs() {
            [-from[1], from[0], 0.0, r]
        } else {
            [0.0, -from[2], from[1], r]
        }
    } else {
        [
            from[1] * to[2] - from[2] * to[1],
            from[2] * to[0] - from[0] * to[2],
            from[0] * to[1] - from[1] * to[0],
            r,
        ]
    };
    let l = (q[0] * q[0] + q[1] * q[1] + q[2] * q[2] + q[3] * q[3]).sqrt();
    if l > 0.0 {
        [q[0] / l, q[1] / l, q[2] / l, q[3] / l]
    } else {
        q
    }
}

/// `Matrix4.compose(position, quaternion, scale)` (column-major).
fn compose(position: V3, q: Quat, scale_v: V3) -> Mat4 {
    let (x, y, z, w) = (q[0], q[1], q[2], q[3]);
    let x2 = x + x;
    let y2 = y + y;
    let z2 = z + z;
    let xx = x * x2;
    let xy = x * y2;
    let xz = x * z2;
    let yy = y * y2;
    let yz = y * z2;
    let zz = z * z2;
    let wx = w * x2;
    let wy = w * y2;
    let wz = w * z2;
    [
        [
            (1.0 - (yy + zz)) * scale_v[0],
            (xy + wz) * scale_v[0],
            (xz - wy) * scale_v[0],
            0.0,
        ],
        [
            (xy - wz) * scale_v[1],
            (1.0 - (xx + zz)) * scale_v[1],
            (yz + wx) * scale_v[1],
            0.0,
        ],
        [
            (xz + wy) * scale_v[2],
            (yz - wx) * scale_v[2],
            (1.0 - (xx + yy)) * scale_v[2],
            0.0,
        ],
        [position[0], position[1], position[2], 1.0],
    ]
}

const IDENTITY4: Mat4 = [
    [1.0, 0.0, 0.0, 0.0],
    [0.0, 1.0, 0.0, 0.0],
    [0.0, 0.0, 1.0, 0.0],
    [0.0, 0.0, 0.0, 1.0],
];

// ------------------------------------------------------------- built state

const MAX_DROPS: usize = 3000;
const MAX_CHIPS: usize = 4500;
const MAX_FLECKS: usize = 1000;
const MAX_CHUNKS: usize = 30;
const FRAME_RADIUS: f32 = 2.6;
const CAMERA_NEAR: f32 = 0.2;
const CAMERA_FAR: f32 = 60.0;
const BASE_FOV: f32 = 35.0;
const SHADOW_SIZE: u32 = 2048;

#[derive(Clone, Debug)]
struct PieceDyn {
    centre: V3,
    velocity: V3,
    axis: V3,
    spin: f32,
    bound_radius: f32,
}

#[derive(Clone, Debug)]
struct ChunkDyn {
    on: bool,
    start: V3,
    velocity: V3,
    scale: V3,
    axis: V3,
    spin: f32,
    turn: V3,
}

#[derive(Clone, Debug)]
struct SprayDyn {
    start: V3,
    velocity: V3,
    size: f32,
    axis: V3,
    spin: f32,
}

#[derive(Clone, Debug)]
struct ChipDyn {
    start: V3,
    velocity: V3,
    size: f32,
    big: bool,
    axis: V3,
    spin: f32,
    turn: V3,
}

/// The CPU-side burst: everything determined by (subject, shape, seed).
struct BuiltCpu {
    pieces: Vec<PieceDyn>,
    piece_soup: Vec<PeelVertex>,
    core_soup: Option<Vec<PeelVertex>>,
    chunks: Vec<ChunkDyn>,
    spray: Vec<SprayDyn>,
    chips: Vec<ChipDyn>,
    chunk_radius: f32,
}

/// Instance matrices for one placement (the `place()` output).
#[derive(Default)]
struct Placements {
    piece_mats: Vec<Mat4>,
    chunk_mats: [Vec<Mat4>; 3],
    drop_mats: Vec<Mat4>,
    fleck_mats: Vec<Mat4>,
    chip_mats: [Vec<Mat4>; 3],
    big_chip_mats: [Vec<Mat4>; 3],
    bounds_centre: V3,
    bounds_radius: f32,
}

fn energy_at(subject: &Subject, d: V3, side: V3) -> f32 {
    if subject.burst_radial {
        return 1.0;
    }
    let c = dot(d, side);
    ((c + 0.1) / 0.8).clamp(0.0, 1.0).powf(1.6)
}

fn launch(subject: &Subject, d: V3, side: V3, rand: &mut Mulberry32, speed: f32) -> V3 {
    if subject.burst_radial {
        return add(scale(d, speed), scale(random_direction(rand), speed * 0.2));
    }
    let dir = normalize(add(add(scale(d, 0.5), side), [0.15, -0.35, 0.0]));
    add(
        scale(dir, speed),
        scale(random_direction(rand), speed * 0.25),
    )
}

/// `nearestOnShape`: the shape vertex furthest out along a direction.
fn nearest_on_shape(shape: &ShapeData, direction: V3) -> V3 {
    let mut best = 0usize;
    let mut bd = f32::NEG_INFINITY;
    for (i, p) in shape.positions.iter().enumerate() {
        let d = dot(*p, direction);
        if d > bd {
            bd = d;
            best = i;
        }
    }
    shape.positions[best]
}

/// `clearance`: distance from a point to the shape's surface (every 3rd vertex).
fn clearance(shape: &ShapeData, from: V3) -> f32 {
    let mut best = f32::INFINITY;
    let mut i = 0;
    while i < shape.positions.len() {
        let d = sub(shape.positions[i], from);
        best = best.min(dot(d, d));
        i += 3;
    }
    best.sqrt()
}

/// three `computeBoundingSphere` for the chunk radius: |bbox centre| + max dist.
fn bounding_value(verts: &[PeelVertex]) -> f32 {
    let mut min = [f32::INFINITY; 3];
    let mut max = [f32::NEG_INFINITY; 3];
    for v in verts {
        for c in 0..3 {
            min[c] = min[c].min(v.position[c]);
            max[c] = max[c].max(v.position[c]);
        }
    }
    let centre = scale(add(min, max), 0.5);
    let radius = verts
        .iter()
        .map(|v| length(sub(v.position, centre)))
        .fold(0.0f32, f32::max);
    length(centre) + radius
}

/// `build()` from `2/main.js`: the whole frozen burst for one seed.
fn build_burst(params: &ShatterParams, shape: &ShapeData) -> BuiltCpu {
    let subject = subjects::subject_by_index(params.subject);
    let seed = params.seed;
    // aimSide(mulberry32(seed ^ 0x5bd1e995))
    let side_base = normalize([0.75, 0.35, 0.55]);
    let cone = 40.0f32.to_radians();
    let side = {
        let mut rand = Mulberry32::new(seed ^ 0x5bd1e995u32 as i32);
        let cos = 1.0 - rand.next_f64() as f32 * (1.0 - cone.cos());
        let sin = (1.0 - cos * cos).max(0.0).sqrt();
        let a = rand.next_f64() as f32 * std::f32::consts::TAU;
        let u = normalize(cross(side_base, [0.0, 1.0, 0.0]));
        let v = cross(side_base, u);
        add(
            add(scale(side_base, cos), scale(u, a.cos() * sin)),
            scale(v, a.sin() * sin),
        )
    };
    let mut rand = Mulberry32::new(seed);
    let impact = if subject.fracture_stretch.is_some() {
        Some(nearest_on_shape(shape, side))
    } else {
        None
    };
    let peeled = peel::peel_pieces(
        seed,
        subject.pieces,
        shape,
        subject.thickness,
        subject.fracture_warp,
        subject.fracture_stretch.unwrap_or(1.0),
        impact,
    );
    let mut pieces: Vec<PieceDyn> = Vec::with_capacity(peeled.len());
    let mut piece_soup: Vec<PeelVertex> = Vec::new();
    for piece in &peeled {
        let e = energy_at(subject, piece.direction, side);
        let speed = (2.0 + 2.0 * rand.next_f64() as f32) * e;
        let velocity = launch(subject, piece.direction, side, &mut rand, speed);
        let axis = random_direction(&mut rand);
        let spin = (2.0 + 7.0 * rand.next_f64() as f32) * e;
        let bound_radius = piece
            .vertices
            .iter()
            .map(|v| length(v.position))
            .fold(0.0f32, f32::max);
        pieces.push(PieceDyn {
            centre: piece.centre,
            velocity,
            axis,
            spin,
            bound_radius,
        });
    }
    for (idx, piece) in peeled.iter().enumerate() {
        for v in &piece.vertices {
            let mut v = *v;
            v.piece = idx as f32;
            piece_soup.push(v);
        }
    }

    // Core: the shape pushed in by thickness + 0.004 (only drawn with a core).
    let core_soup = if subject.core.is_some() {
        let offset = geometry::offset_positions(shape, subject.thickness + 0.004);
        let mut soup = Vec::with_capacity(shape.indices.len());
        for tri in shape.indices.as_chunks::<3>().0 {
            for &vi in tri {
                let i = vi as usize;
                soup.push(PeelVertex {
                    position: offset[i],
                    normal: shape.normals[i],
                    shell: 1.0,
                    home: offset[i],
                    piece: 0.0,
                });
            }
        }
        Some(soup)
    } else {
        None
    };

    // A point somewhere inside, below the surface, and the way out from it.
    let inside = |rand: &mut Mulberry32, depth: f32| -> (V3, V3, V3, V3) {
        let (p, n) = shape.sample(rand);
        let start = add(p, scale(n, -depth * shape.depth));
        let out = normalize(add(n, normalize(start)));
        (start, out, p, n)
    };

    // Chunks (flesh shapes 1..3 for the radius bound).
    let chunk_shapes: Vec<Vec<PeelVertex>> = (1..=3).map(flesh_geometry).collect();
    let chunk_radius = chunk_shapes
        .iter()
        .map(|g| bounding_value(g))
        .fold(0.0f32, f32::max);
    let chunk_count = subject.fill.map(|f| f.chunks).unwrap_or(0);
    let mut chunks: Vec<ChunkDyn> = Vec::with_capacity(MAX_CHUNKS * 3);
    for i in 0..MAX_CHUNKS * 3 {
        let inside_depth = 0.3 + 0.7 * rand.next_f64() as f32;
        let (start, out, _, _) = inside(&mut rand, inside_depth);
        let lumpy = subject.fill.map(|f| f.lumpy).unwrap_or(1.0);
        let scale_v = [
            1.0 + 0.3 * lumpy,
            1.0 - 0.5 * lumpy * rand.next_f64() as f32,
            1.0 - 0.5 * lumpy * rand.next_f64() as f32,
        ];
        let room = (clearance(shape, start) - subject.thickness - 0.01).max(0.0)
            / (chunk_radius * scale_v[0]);
        let velocity = add(
            scale(out, 0.4 + 1.2 * rand.next_f64() as f32),
            scale(random_direction(&mut rand), 0.15),
        );
        let s = (0.16 + 0.22 * rand.next_f64() as f32).min(room);
        chunks.push(ChunkDyn {
            on: i < chunk_count,
            start,
            velocity,
            scale: scale(scale_v, s),
            axis: random_direction(&mut rand),
            spin: 1.0 + 4.0 * rand.next_f64() as f32,
            turn: random_direction(&mut rand),
        });
    }

    // Drops + flecks out through the tears.
    let tears: Vec<(V3, V3)> = peeled.iter().flat_map(|p| p.tear.iter().copied()).collect();
    let mut spray: Vec<SprayDyn> = Vec::with_capacity(MAX_DROPS + MAX_FLECKS);
    for _ in 0..MAX_DROPS + MAX_FLECKS {
        let tear = tears[(rand.next_f64() as f32 * tears.len() as f32).floor() as usize];
        let start = add(
            tear.0,
            scale(
                tear.1,
                -(subject.thickness + 0.02 + 0.08 * rand.next_f64() as f32),
            ),
        );
        let speed = 1.0 + 6.5 * (rand.next_f64() as f32).powf(2.2);
        let dir = normalize(add(tear.1, scale(random_direction(&mut rand), 0.08)));
        let size = (0.0025 + 0.03 * (rand.next_f64() as f32).powf(4.0)) / (speed / 2.0).sqrt();
        spray.push(SprayDyn {
            start,
            velocity: scale(dir, speed),
            size,
            axis: random_direction(&mut rand),
            spin: 4.0 + 12.0 * rand.next_f64() as f32,
        });
    }

    // Chips from the shell where the burst is.
    let mut chips: Vec<ChipDyn> = Vec::with_capacity(MAX_CHIPS);
    for _ in 0..MAX_CHIPS {
        let (mut _start, mut out, mut p, mut n) = inside(&mut rand, 0.0);
        let mut k = 0;
        while k < 8 && rand.next_f64() as f32 > energy_at(subject, out, side) {
            let got = inside(&mut rand, 0.0);
            _start = got.0;
            out = got.1;
            p = got.2;
            n = got.3;
            k += 1;
        }
        let d = out;
        let e = energy_at(subject, d, side).max(0.15);
        let start = add(p, scale(n, -subject.thickness * 0.5));
        let speed = (1.0 + 6.0 * (rand.next_f64() as f32).powf(1.5)) * e;
        let big = (rand.next_f64() as f32) < 0.012 * subject.spray.big_chips;
        let size = (if big {
            0.12 + 0.12 * rand.next_f64() as f32
        } else {
            0.012 + 0.07 * (rand.next_f64() as f32).powf(2.2)
        }) * subject.spray.chip_size;
        let velocity = launch(
            subject,
            d,
            side,
            &mut rand,
            if big { speed * 1.6 + 2.0 } else { speed },
        );
        chips.push(ChipDyn {
            start,
            velocity,
            size,
            big,
            axis: random_direction(&mut rand),
            spin: 3.0 + 14.0 * rand.next_f64() as f32,
            turn: random_direction(&mut rand),
        });
    }

    BuiltCpu {
        pieces,
        piece_soup,
        core_soup,
        chunks,
        spray,
        chips,
        chunk_radius,
    }
}

/// `place()` from `2/main.js` (pure CPU part): every instance matrix plus the
/// shadow-fit bounds, for one `progress` (the transport value) and spray.
fn compute_placements(
    built: &BuiltCpu,
    subject: &Subject,
    progress: f32,
    spray_amount: f32,
) -> Placements {
    let t = progress * 0.6;
    let mut out = Placements {
        piece_mats: Vec::with_capacity(built.pieces.len()),
        ..Default::default()
    };
    let mut min = [f32::INFINITY; 3];
    let mut max = [f32::NEG_INFINITY; 3];
    let mut grow = |centre: V3, radius: f32| {
        for c in 0..3 {
            min[c] = min[c].min(centre[c] - radius);
            max[c] = max[c].max(centre[c] + radius);
        }
    };
    for p in &built.pieces {
        let pos = add(p.centre, scale(p.velocity, t));
        let q = quat_axis_angle(p.axis, p.spin * t);
        out.piece_mats.push(compose(pos, q, [1.0, 1.0, 1.0]));
        grow(pos, p.bound_radius);
    }
    for (i, c) in built.chunks.iter().enumerate() {
        if !c.on {
            continue;
        }
        let pos = add(c.start, scale(c.velocity, t));
        let q = quat_mul(
            quat_axis_angle(c.axis, c.spin * t),
            quat_from_unit_vectors([0.0, 0.0, 1.0], c.turn),
        );
        out.chunk_mats[i % 3].push(compose(pos, q, c.scale));
        let r = c.scale[0].abs().max(c.scale[1].abs()).max(c.scale[2].abs()) * built.chunk_radius;
        grow(pos, r);
    }
    let drop_count = (MAX_DROPS as f32 * spray_amount * subject.spray.drops).round() as usize;
    for d in built.spray.iter().take(drop_count.min(MAX_DROPS)) {
        let pos = add(d.start, scale(d.velocity, t));
        let speed = length(d.velocity);
        let q = quat_from_unit_vectors([0.0, 0.0, 1.0], normalize(d.velocity));
        let stretch = 1.0 + speed * speed * 0.35 * (t * 8.0).min(1.0);
        let thin = d.size / stretch.powf(0.25);
        out.drop_mats
            .push(compose(pos, q, [thin, thin, d.size * stretch]));
        grow(pos, d.size * stretch);
    }
    let fleck_count = if subject.spray.flecks > 0.0 {
        (MAX_FLECKS as f32 * spray_amount).round() as usize
    } else {
        0
    };
    for d in built
        .spray
        .iter()
        .skip(MAX_DROPS)
        .take(fleck_count.min(MAX_FLECKS))
    {
        let pos = add(d.start, scale(d.velocity, t * 0.8));
        let q = quat_axis_angle(d.axis, d.spin * t);
        out.fleck_mats
            .push(compose(pos, q, [d.size * 0.9, d.size * 0.9, d.size * 2.6]));
        grow(pos, d.size * 2.6);
    }
    let chip_count = if t > 0.0 {
        (MAX_CHIPS as f32 * spray_amount * subject.spray.chips).round() as usize
    } else {
        0
    };
    for (i, c) in built
        .chips
        .iter()
        .take(chip_count.min(MAX_CHIPS))
        .enumerate()
    {
        let pos = add(c.start, scale(c.velocity, t));
        let q = quat_mul(
            quat_axis_angle(c.axis, c.spin * t),
            quat_from_unit_vectors([0.0, 0.0, 1.0], c.turn),
        );
        let m = compose(
            pos,
            q,
            [
                c.size * subject.spray.chip_stretch,
                c.size,
                c.size * subject.spray.chip_thin,
            ],
        );
        if c.big {
            out.big_chip_mats[i % 3].push(m);
        } else {
            out.chip_mats[i % 3].push(m);
        }
        grow(pos, c.size * 2.0);
    }
    if min[0] == f32::INFINITY {
        min = [-1.0; 3];
        max = [1.0; 3];
    }
    out.bounds_centre = scale(add(min, max), 0.5);
    let diag = sub(max, min);
    out.bounds_radius = length(diag) * 0.5;
    out
}

// --------------------------------------------------------------- GPU structs

const FRAME_SLOT: u64 = 512;
const FRAME_SLOTS: u64 = 4; // 0 pieces, 1 core, 2 instanced, 3 shadow

#[repr(C)]
#[derive(Clone, Copy, bytemuck::Pod, bytemuck::Zeroable)]
struct FrameUbo {
    view_proj: Mat4,
    shadow_vp: Mat4,
    shadow_matrix: Mat4,
    camera_pos: [f32; 4],
    light_dir: [f32; 4],
    light_color: [f32; 4],
    sh: [[f32; 4]; 9],
    misc: [f32; 4],
}

#[repr(C)]
#[derive(Clone, Copy, bytemuck::Pod, bytemuck::Zeroable)]
struct MatUbo {
    outer_color: [f32; 4],
    inner_color: [f32; 4],
    glow_color: [f32; 4],
    rim_color: [f32; 4],
    film: [f32; 4],
    fill_color: [f32; 4],
    plain_color: [f32; 4],
    p1: [f32; 4],
    p2: [f32; 4],
    p3: [f32; 4],
    p4: [f32; 4],
    p5: [f32; 4],
}

#[repr(C)]
#[derive(Clone, Copy, Default, bytemuck::Pod, bytemuck::Zeroable)]
struct PostUbo {
    focus: f32,
    aperture_px: f32,
    max_coc: f32,
    near: f32,
    far: f32,
    density: f32,
    bloom_karis: f32,
    bloom_clamp: f32,
    resolution: [f32; 2],
    bloom_texel: [f32; 2],
    bloom_radius: f32,
    frame: f32,
    exposure: f32,
    vignette: f32,
    grain: f32,
    saturation: f32,
    contrast: f32,
    bloom_strength: f32,
    bloom_scale: f32,
    pad: f32,
    proj00: f32,
    proj11: f32,
    ao_radius: f32,
    ao_pad: f32,
}

fn instance_layout() -> wgpu::VertexBufferLayout<'static> {
    wgpu::VertexBufferLayout {
        array_stride: 64,
        step_mode: wgpu::VertexStepMode::Instance,
        attributes: &[
            wgpu::VertexAttribute {
                format: wgpu::VertexFormat::Float32x4,
                offset: 0,
                shader_location: 5,
            },
            wgpu::VertexAttribute {
                format: wgpu::VertexFormat::Float32x4,
                offset: 16,
                shader_location: 6,
            },
            wgpu::VertexAttribute {
                format: wgpu::VertexFormat::Float32x4,
                offset: 32,
                shader_location: 7,
            },
            wgpu::VertexAttribute {
                format: wgpu::VertexFormat::Float32x4,
                offset: 48,
                shader_location: 8,
            },
        ],
    }
}

struct Target {
    // The view keeps the texture alive; no other access is needed.
    view: wgpu::TextureView,
}

impl Target {
    fn new(
        device: &wgpu::Device,
        label: &str,
        w: u32,
        h: u32,
        format: wgpu::TextureFormat,
        usage: wgpu::TextureUsages,
    ) -> Self {
        let texture = device.create_texture(&wgpu::TextureDescriptor {
            label: Some(label),
            size: wgpu::Extent3d {
                width: w.max(1),
                height: h.max(1),
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format,
            usage,
            view_formats: &[],
        });
        let view = texture.create_view(&wgpu::TextureViewDescriptor::default());
        Self { view }
    }
}

struct BloomLevel {
    down: Target,
    up: Target,
    width: u32,
    height: u32,
}

struct Targets {
    hdr: Target,
    ao: Target,
    depth: Target,
    dof: Target,
    ldr: Target,
    bloom: Vec<BloomLevel>,
    width: u32,
    height: u32,
}

struct GpuBuffers {
    piece_vbo: wgpu::Buffer,
    piece_count: u32,
    core_vbo: Option<wgpu::Buffer>,
    core_count: u32,
    chunk_vbos: [wgpu::Buffer; 3],
    drop_vbo: wgpu::Buffer,
    sac_vbo: wgpu::Buffer,
    chip_vbos: [wgpu::Buffer; 3],
}

struct Gpu {
    device: wgpu::Device,
    queue: wgpu::Queue,
    mesh_pipeline: wgpu::RenderPipeline,
    shadow_pipeline: wgpu::RenderPipeline,
    depth_pipeline: wgpu::RenderPipeline,
    mesh_layout: wgpu::BindGroupLayout,
    env_view: wgpu::TextureView,
    env_sampler: wgpu::Sampler,
    cmp_sampler: wgpu::Sampler,
    mask_layout: wgpu::BindGroupLayout,
    mask_pipelines: MaskPipelines,
    mask_uniforms: [wgpu::Buffer; 4],
    mask: Option<MaskState>,
    prev_vp: Mat4,
    bind_groups: [wgpu::BindGroup; 5], // shell, chip-lite, fill, plain-core, plain-drop
    shadow_bind_group: wgpu::BindGroup,
    frame_buffer: wgpu::Buffer,
    pieces_storage: wgpu::Buffer,
    dummy_instance: wgpu::Buffer,
    chunk_instances: [wgpu::Buffer; 3],
    drop_instances: wgpu::Buffer,
    fleck_instances: wgpu::Buffer,
    chip_instances: [wgpu::Buffer; 3],
    big_chip_instances: [wgpu::Buffer; 3],
    material_buffers: [wgpu::Buffer; 5],
    shadow_target: Target,
    targets: Option<Targets>,
    built: Option<GpuBuffers>,
    post_layout: wgpu::BindGroupLayout,
    post_pipelines: PostPipelines,
    ssao_buffer: wgpu::Buffer,
    dof_buffer: wgpu::Buffer,
    bloom_down_buffers: Vec<wgpu::Buffer>,
    bloom_up_buffers: Vec<wgpu::Buffer>,
    final_buffer: wgpu::Buffer,
    linear_sampler: wgpu::Sampler,
    dummy_color: Target,
    dummy_depth: Target,
    sh_irradiance: [[f32; 4]; 9],
    light_color: [f32; 3],
}

/// Uniform for the shadow-mask passes (`mask.wgsl`).
#[repr(C)]
#[derive(Clone, Copy, bytemuck::Pod, bytemuck::Zeroable)]
struct MaskUbo {
    view_inverse: Mat4,
    prev_vp: Mat4,
    shadow_matrix: Mat4,
    view: Mat4,
    proj: [f32; 4],
    misc0: [f32; 4],
    misc1: [f32; 4],
    res: [f32; 4],
    misc3: [f32; 4],
}

struct MaskPipelines {
    trace: wgpu::RenderPipeline,
    temporal: wgpu::RenderPipeline,
    blur: wgpu::RenderPipeline,
}

struct HistTarget {
    accum: Target,
    geo: Target,
}

struct MaskState {
    trace: Target,
    geo: Target,
    history: [HistTarget; 2],
    blur: [Target; 2],
    trace_bg: wgpu::BindGroup,
    temporal_bg: [wgpu::BindGroup; 2],
    blur_bg0: [wgpu::BindGroup; 2],
    blur_bg1: wgpu::BindGroup,
    history_index: usize,
    history_valid: bool,
}

struct PostPipelines {
    ssao: wgpu::RenderPipeline,
    dof: wgpu::RenderPipeline,
    bloom_down: wgpu::RenderPipeline,
    bloom_up: wgpu::RenderPipeline,
    final_pass: wgpu::RenderPipeline,
    fxaa: wgpu::RenderPipeline,
}

const SLOT_PIECES: u64 = 0;
const SLOT_CORE: u64 = 1;
const SLOT_INSTANCED: u64 = 2;

fn uniform_entry(
    binding: u32,
    visibility: wgpu::ShaderStages,
    dynamic: bool,
) -> wgpu::BindGroupLayoutEntry {
    wgpu::BindGroupLayoutEntry {
        binding,
        visibility,
        ty: wgpu::BindingType::Buffer {
            ty: wgpu::BufferBindingType::Uniform,
            has_dynamic_offset: dynamic,
            min_binding_size: None,
        },
        count: None,
    }
}

fn buffer(
    device: &wgpu::Device,
    label: &str,
    _size: u64,
    usage: wgpu::BufferUsages,
    data: &[u8],
) -> wgpu::Buffer {
    use wgpu::util::DeviceExt;
    device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
        label: Some(label),
        contents: data,
        usage,
    })
}

fn empty_buffer(
    device: &wgpu::Device,
    label: &str,
    size: u64,
    usage: wgpu::BufferUsages,
) -> wgpu::Buffer {
    device.create_buffer(&wgpu::BufferDescriptor {
        label: Some(label),
        size,
        usage,
        mapped_at_creation: false,
    })
}

fn ortho_wgpu(left: f32, right: f32, bottom: f32, top: f32, near: f32, far: f32) -> Mat4 {
    // wgpu clip z in [0, 1] (view forward is -z).
    [
        [2.0 / (right - left), 0.0, 0.0, 0.0],
        [0.0, 2.0 / (top - bottom), 0.0, 0.0],
        [0.0, 0.0, -1.0 / (far - near), 0.0],
        [
            -(right + left) / (right - left),
            -(top + bottom) / (top - bottom),
            -near / (far - near),
            1.0,
        ],
    ]
}

fn ortho_gl(left: f32, right: f32, bottom: f32, top: f32, near: f32, far: f32) -> Mat4 {
    // GL clip z in [-1, 1], as the upstream shadow chunk expects.
    [
        [2.0 / (right - left), 0.0, 0.0, 0.0],
        [0.0, 2.0 / (top - bottom), 0.0, 0.0],
        [0.0, 0.0, -2.0 / (far - near), 0.0],
        [
            -(right + left) / (right - left),
            -(top + bottom) / (top - bottom),
            -(far + near) / (far - near),
            1.0,
        ],
    ]
}

/// `ShadowPass.updateCamera`: quantised radius, texel-snapped centre.
fn shadow_camera(bounds_centre: V3, bounds_radius: f32) -> (Mat4, Mat4) {
    let light = studio::KEY_DIRECTION;
    let r = 2.0f32.powf((bounds_radius.max(1e-3).log2() * 8.0).ceil() / 8.0);
    let texel = 2.0 * r / SHADOW_SIZE as f32;
    let up: V3 = if light[1].abs() > 0.99 {
        [0.0, 0.0, 1.0]
    } else {
        [0.0, 1.0, 0.0]
    };
    let z_axis = normalize(light);
    let x_axis = normalize(cross(up, z_axis));
    let y_axis = cross(z_axis, x_axis);
    let c = [
        (dot(bounds_centre, x_axis) / texel).round() * texel,
        (dot(bounds_centre, y_axis) / texel).round() * texel,
        dot(bounds_centre, z_axis),
    ];
    let snapped = add(
        add(scale(x_axis, c[0]), scale(y_axis, c[1])),
        scale(z_axis, c[2]),
    );
    let eye = add(snapped, scale(light, 2.0 * r));
    let view = look_at(eye, snapped, up);
    let far = 3.0 * r + texel;
    let proj_wgpu = ortho_wgpu(-r, r, -r, r, 0.0, far);
    let proj_gl = ortho_gl(-r, r, -r, r, 0.0, far);
    (mat4_mul(&proj_wgpu, &view), mat4_mul(&proj_gl, &view))
}

fn material_ubos(subject: &Subject) -> [MatUbo; 5] {
    let sh = subject.shell;
    let rim_color = scale(sh.rim_color, sh.rim_light);
    let film = sh.film.unwrap_or([1.38, 2.6, 260.0, 620.0]);
    let mut shell = MatUbo {
        outer_color: [sh.outer[0], sh.outer[1], sh.outer[2], 1.0],
        inner_color: [sh.inner[0], sh.inner[1], sh.inner[2], 1.0],
        glow_color: [sh.glow_color[0], sh.glow_color[1], sh.glow_color[2], 1.0],
        rim_color: [rim_color[0], rim_color[1], rim_color[2], 1.0],
        film: [film[0], film[1], film[2], film[3]],
        fill_color: [0.0; 4],
        plain_color: [0.0; 4],
        p1: [sh.outer_rough, sh.inner_rough, sh.rim, sh.pattern],
        p2: [sh.specular, sh.through, sh.metal, sh.glow],
        p3: [0.0; 4],
        p4: [0.0, 0.0, 0.0, 0.0],
        p5: [0.0, 0.5, 0.6, 0.0],
    };
    let mut chip = shell;
    chip.p4[3] = 1.0; // CHIP_LITE

    let (fill_color, fill_rough, fill_through, sacs, f_glow_c, f_glow, f_molten, f_burn) =
        match subject.fill {
            Some(f) => (
                f.color,
                f.rough,
                f.through,
                f.sacs,
                f.glow_color,
                f.glow,
                f.molten,
                f.burn,
            ),
            None => ([1.0; 3], 0.1, 1.0, 0.0, [0.0; 3], 0.0, 0.0, 0.0),
        };
    let fill = MatUbo {
        glow_color: [f_glow_c[0], f_glow_c[1], f_glow_c[2], 1.0],
        fill_color: [fill_color[0], fill_color[1], fill_color[2], 1.0],
        p3: [fill_rough, fill_through, sacs, f_molten],
        p2: [0.0, 0.0, 0.0, f_glow],
        p4: [0.0, 0.0, f_burn, 0.0],
        p5: [1.0, 0.2, 0.4, 0.0],
        ..MatUbo {
            outer_color: [0.0; 4],
            inner_color: [0.0; 4],
            glow_color: [0.0; 4],
            rim_color: [0.0; 4],
            film: [0.0; 4],
            fill_color: [0.0; 4],
            plain_color: [0.0; 4],
            p1: [0.0; 4],
            p2: [0.0; 4],
            p3: [0.0; 4],
            p4: [0.0; 4],
            p5: [0.0; 4],
        }
    };

    let plain =
        |color: V3, specular: f32, through: f32, base_rough: f32, glow: (V3, f32, f32, f32)| {
            MatUbo {
                glow_color: [glow.0[0], glow.0[1], glow.0[2], 1.0],
                plain_color: [color[0], color[1], color[2], 1.0],
                p2: [0.0, 0.0, 0.0, glow.1],
                p3: [0.0, 0.0, 0.0, glow.2],
                p4: [specular, through, glow.3, 0.0],
                p5: [2.0, base_rough, 0.5, 0.0],
                ..MatUbo {
                    outer_color: [0.0; 4],
                    inner_color: [0.0; 4],
                    glow_color: [0.0; 4],
                    rim_color: [0.0; 4],
                    film: [0.0; 4],
                    fill_color: [0.0; 4],
                    plain_color: [0.0; 4],
                    p1: [0.0; 4],
                    p2: [0.0; 4],
                    p3: [0.0; 4],
                    p4: [0.0; 4],
                    p5: [0.0; 4],
                }
            }
        };
    let core = match subject.core {
        Some(c) => plain(
            c.color,
            c.specular,
            0.0,
            c.rough,
            (c.glow_color, c.glow, c.molten, c.burn),
        ),
        None => plain([1.0; 3], 1.6, 0.0, 0.35, ([0.0; 3], 0.0, 0.0, 0.0)),
    };
    let drop = plain(
        subject.spray.drop_color.unwrap_or([1.0; 3]),
        1.0,
        1.2,
        0.18,
        (
            subject.spray.drop_glow_color,
            subject.spray.drop_glow,
            0.0,
            0.0,
        ),
    );
    shell.p5[0] = 0.0;
    chip.p5[0] = 0.0;
    [shell, chip, fill, core, drop]
}

// --------------------------------------------------------------------- scene

/// The Shatter scene.
pub struct Shatter {
    params: ShatterParams,
    levers: Levers,
    audio: P10Audio,
    spray_factor: f32,
    size: (u32, u32),
    // Camera (OrbitControls state: spherical about the origin).
    theta: f32,
    phi: f32,
    radius: f32,
    fitted: f32,
    frame: u32,
    gpu: Option<Gpu>,
    shapes: HashMap<usize, ShapeData>,
    built_key: Option<(usize, usize, i32)>,
    built: Option<BuiltCpu>,
    placed_key: Option<(u32, u32, u32)>, // (progress bits, spray bits, seed-key hash)
    placements: Option<Placements>,
    focus_distance: f32,
}

impl Default for Shatter {
    fn default() -> Self {
        Self::new()
    }
}

impl Shatter {
    pub fn new() -> Self {
        // camera.position.set(0.8, 0.5, 6.5); controls.target origin.
        let offset = [0.8f32, 0.5, 6.5];
        let r = length(offset);
        Self {
            params: ShatterParams::default(),
            levers: Levers::default(),
            audio: P10Audio::new(),
            spray_factor: 1.0,
            size: (1, 1),
            theta: offset[0].atan2(offset[2]),
            phi: (offset[1] / r).clamp(-1.0, 1.0).acos(),
            radius: r,
            fitted: 0.0,
            frame: 0,
            gpu: None,
            shapes: HashMap::new(),
            built_key: None,
            built: None,
            placed_key: None,
            placements: None,
            focus_distance: 5.0,
        }
    }

    pub fn apply_props(&mut self, mut props: impl FnMut(&str) -> Option<f32>) {
        let values = read_scene_props(SHATTER_PROPS, &mut props);
        let get = |key: &str| values.iter().find(|(k, _)| *k == key).map(|(_, v)| *v);
        let r = |key: &str| {
            SHATTER_PROPS
                .iter()
                .find(|p| p.name == key)
                .unwrap()
                .read(get(key))
        };
        let subject = (r("subject").round() as i32).clamp(0, 7) as usize;
        let shape = (r("shape").round() as i32).clamp(0, 5) as usize;
        self.params = ShatterParams {
            progress: r("progress"),
            spray: r("spray"),
            subject,
            shape,
            seed: r("seed").round().clamp(0.0, 2147483647.0) as i32,
            rotation: r("rotation"),
            focus: r("focus"),
            aperture: r("aperture"),
        };
        let mut lever = |key: &str, def: &SceneProp| def.read(props(key));
        self.levers = Levers {
            gain: lever(
                "gain",
                &crate::point10::audio_bridge::RESPONSIVENESS_PROPS[0],
            ),
            smoothing: lever(
                "smoothing",
                &crate::point10::audio_bridge::RESPONSIVENESS_PROPS[1],
            ),
            bass_gain: lever(
                "bassGain",
                &crate::point10::audio_bridge::RESPONSIVENESS_PROPS[2],
            ),
            mid_gain: lever(
                "midGain",
                &crate::point10::audio_bridge::RESPONSIVENESS_PROPS[3],
            ),
            treble_gain: lever(
                "trebleGain",
                &crate::point10::audio_bridge::RESPONSIVENESS_PROPS[4],
            ),
        };
    }

    /// Current camera eye position.
    pub fn camera_eye(&self) -> V3 {
        let (sp, cp) = self.phi.sin_cos();
        [
            self.radius * sp * self.theta.sin(),
            self.radius * cp,
            self.radius * sp * self.theta.cos(),
        ]
    }

    /// The `fit` distance for this aspect (`onResize` in `2/main.js`).
    fn fit_distance(aspect: f32) -> f32 {
        // `half` is 17.5 degrees for every aspect (the portrait fov
        // adjustment and the min(1, aspect) cancel), but keep the formula.
        let fov = if aspect < 1.0 {
            2.0 * ((BASE_FOV * 0.5).to_radians().tan() / aspect).atan()
        } else {
            BASE_FOV.to_radians()
        };
        let half = ((fov * 0.5).tan() * aspect.min(1.0)).atan();
        (FRAME_RADIUS / half.sin()).min(14.0)
    }

    fn fov_y(aspect: f32) -> f32 {
        if aspect < 1.0 {
            2.0 * ((BASE_FOV * 0.5).to_radians().tan() / aspect).atan()
        } else {
            BASE_FOV.to_radians()
        }
    }

    fn shape_for(&mut self, shape_idx: usize) -> &ShapeData {
        self.shapes
            .entry(shape_idx)
            .or_insert_with(|| match shape_idx {
                0 => geometry::build_sphere(1),
                1 => geometry::build_torus(),
                2 => geometry::build_rounded_cube(),
                3 => geometry::build_icosahedron(),
                4 => geometry::build_dodecahedron(),
                _ => geometry::build_suzanne(),
            })
    }

    fn ensure_built(&mut self) {
        let key = (self.params.subject, self.params.shape, self.params.seed);
        if self.built_key == Some(key) && self.built.is_some() {
            return;
        }
        let shape = self.shape_for(self.params.shape).clone();
        let built = build_burst(&self.params, &shape);
        self.built_key = Some(key);
        self.built = Some(built);
        self.placed_key = None;
        // Upload GPU buffers + material uniforms for the new subject.
        if let Some(gpu) = self.gpu.as_mut() {
            gpu.upload_built(
                self.built.as_ref().unwrap(),
                subjects::subject_by_index(self.params.subject),
            );
        }
    }

    fn place_if_dirty(&mut self) {
        let subject = subjects::subject_by_index(self.params.subject);
        let key = (
            self.params.progress.to_bits(),
            (self.params.spray * self.spray_factor).to_bits(),
            self.built_key
                .map(|(a, b, c)| ((a * 31 + b) as i32 * 31 + c) as u32)
                .unwrap_or(0),
        );
        if self.placed_key == Some(key) && self.placements.is_some() {
            return;
        }
        let Some(built) = self.built.as_ref() else {
            return;
        };
        let placements = compute_placements(
            built,
            subject,
            self.params.progress,
            self.params.spray * self.spray_factor,
        );
        self.placements = Some(placements);
        self.placed_key = Some(key);
        if let Some(gpu) = self.gpu.as_mut() {
            gpu.upload_placements(self.placements.as_ref().unwrap());
        }
    }
}

impl Point10Scene for Shatter {
    fn name(&self) -> &'static str {
        NAME
    }

    fn init(&mut self, ctx: &mut SceneContext) {
        self.size = (ctx.width.max(1), ctx.height.max(1));
        self.fit_camera(self.size);
        self.gpu = Some(Gpu::new(ctx));
        self.built_key = None;
        self.placed_key = None;
        let subject = subjects::subject_by_index(self.params.subject);
        if let Some(gpu) = self.gpu.as_mut() {
            gpu.upload_materials(material_ubos(subject));
        }
        self.ensure_built();
    }

    fn resize(&mut self, width: u32, height: u32) {
        self.size = (width.max(1), height.max(1));
        self.fit_camera(self.size);
        if let Some(gpu) = self.gpu.as_mut() {
            gpu.resize(self.size.0, self.size.1);
        }
    }

    fn update(&mut self, dt: f32, audio: &AudioBridge) {
        let dt = frame_dt(dt);
        self.audio.update(dt, audio);
        self.frame = self.frame.wrapping_add(1);
        // OrbitControls autoRotate: theta -= (2PI/60 * speed) * dt.
        let angle = (2.0 * std::f32::consts::PI / 60.0 * self.params.rotation) * dt;
        self.theta -= angle;
        // Responsiveness levers -> spray factor. The page itself has no
        // audio behaviour, so at the default levers the factor is 1: with
        // no audio it is exactly `gain`; with audio, AGC band levels
        // (centred by the ×2) can only thicken the spray above the prop
        // amount, never thin it below.
        let damping = (self.levers.smoothing * 3.0).round() as i32;
        let bass = self.audio.band(0, damping, 0, 1.0);
        let mid = self.audio.band(0, damping, 1, 1.0);
        let treble = self.audio.band(0, damping, 2, 1.0);
        let gain_sum = self.levers.bass_gain + self.levers.mid_gain + self.levers.treble_gain;
        let level = if gain_sum > 0.0 {
            (self.levers.bass_gain * bass
                + self.levers.mid_gain * mid
                + self.levers.treble_gain * treble)
                / gain_sum
        } else {
            1.0
        };
        let audio_boost = if self.audio.has_audio() {
            (2.0 * level).max(1.0)
        } else {
            1.0
        };
        self.spray_factor = (self.levers.gain * audio_boost).clamp(0.0, 4.0);
        self.ensure_built();
        self.place_if_dirty();
        // Focus from the nearest/farthest piece (`depthRange` + the panel).
        if let Some(built) = self.built.as_ref() {
            let eye = self.camera_eye();
            let t = self.params.progress * 0.6;
            let (mut near, mut far) = (f32::INFINITY, 0.0f32);
            for p in &built.pieces {
                let pos = add(p.centre, scale(p.velocity, t));
                let d = length(sub(pos, eye));
                near = near.min(d);
                far = far.max(d);
            }
            if near.is_finite() {
                self.focus_distance =
                    (CAMERA_NEAR * 2.0).max(near + (far - near) * self.params.focus);
            }
        }
    }

    fn render(&mut self, encoder: &mut wgpu::CommandEncoder, target: &wgpu::TextureView) {
        let ready = matches!(&self.gpu, Some(g) if g.built.is_some())
            && self.built.is_some()
            && self.placements.is_some();
        if !ready {
            return;
        }
        let subject = subjects::subject_by_index(self.params.subject);
        let (bg, vignette, exposure, bloom) = subjects::set_values(subject.set);
        let (w, h) = self.size;
        let aspect = w as f32 / h.max(1) as f32;
        let eye = self.camera_eye();
        let view = look_at(eye, [0.0, 0.0, 0.0], [0.0, 1.0, 0.0]);
        let proj = perspective(Self::fov_y(aspect), aspect, CAMERA_NEAR, CAMERA_FAR);
        let view_proj = mat4_mul(&proj, &view);
        let placements = self.placements.as_ref().unwrap();
        let (shadow_vp, shadow_matrix) =
            shadow_camera(placements.bounds_centre, placements.bounds_radius);
        let focus_distance = self.focus_distance;
        let aperture = self.params.aperture;
        let frame_no = self.frame;
        let gpu = self.gpu.as_mut().unwrap();
        let sh = gpu.sh_irradiance;
        let light_color = gpu.light_color;
        let base_frame = FrameUbo {
            view_proj,
            shadow_vp,
            shadow_matrix,
            camera_pos: [eye[0], eye[1], eye[2], 0.0],
            light_dir: [
                studio::KEY_DIRECTION[0],
                studio::KEY_DIRECTION[1],
                studio::KEY_DIRECTION[2],
                0.0,
            ],
            light_color: [light_color[0], light_color[1], light_color[2], 0.0],
            sh,
            misc: [0.0, studio::CUBE_MIPS as f32 - 1.0, frame_no as f32, 0.0],
        };
        gpu.ensure_targets(w, h);
        gpu.write_frame(&base_frame);
        gpu.write_post(
            (w, h),
            focus_distance,
            aperture,
            frame_no,
            vignette,
            exposure,
            bloom,
        );
        // view_inverse for the shadow mask (look_at inverse: axes as
        // columns, eye as translation).
        let zaxis = normalize(eye);
        let xaxis = normalize(cross([0.0, 1.0, 0.0], zaxis));
        let yaxis = cross(zaxis, xaxis);
        let view_inverse: Mat4 = [
            [xaxis[0], xaxis[1], xaxis[2], 0.0],
            [yaxis[0], yaxis[1], yaxis[2], 0.0],
            [zaxis[0], zaxis[1], zaxis[2], 0.0],
            [eye[0], eye[1], eye[2], 1.0],
        ];
        gpu.render_frame(
            encoder,
            target,
            placements,
            aperture,
            subject,
            bg,
            &view,
            &view_inverse,
            &view_proj,
            &shadow_matrix,
            proj[0][0],
            proj[1][1],
            frame_no,
        );
    }

    fn dispose(&mut self) {
        self.gpu = None;
        self.built_key = None;
        self.placed_key = None;
    }

    fn props(&self) -> Vec<SceneProp> {
        scene_props_with_levers(SHATTER_PROPS)
    }

    fn meta(&self) -> SceneMeta {
        SceneMeta::for_scene_with_author(NAME, AUTHOR, "3d-scenes")
    }
}

impl Shatter {
    fn fit_camera(&mut self, size: (u32, u32)) {
        let aspect = size.0 as f32 / size.1.max(1) as f32;
        let fit = Self::fit_distance(aspect);
        let distance = if self.fitted > 0.0 {
            self.radius * fit / self.fitted
        } else {
            fit
        };
        self.fitted = fit;
        self.radius = distance.clamp(3.0, 14.0);
    }
}

// ------------------------------------------------------------------------ GPU

impl Gpu {
    fn new(ctx: &SceneContext) -> Self {
        let device = ctx.device.clone();
        let queue = ctx.queue.clone();
        let mesh_shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("shatter-mesh"),
            source: wgpu::ShaderSource::Wgsl(std::borrow::Cow::Borrowed(include_str!("mesh.wgsl"))),
        });
        let post_shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("shatter-post"),
            source: wgpu::ShaderSource::Wgsl(std::borrow::Cow::Borrowed(include_str!("post.wgsl"))),
        });

        let fs = wgpu::ShaderStages::FRAGMENT;
        let vsfs = wgpu::ShaderStages::VERTEX_FRAGMENT;
        let mesh_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("shatter-mesh-layout"),
            entries: &[
                wgpu::BindGroupLayoutEntry {
                    binding: 0,
                    visibility: vsfs,
                    ty: wgpu::BindingType::Buffer {
                        ty: wgpu::BufferBindingType::Uniform,
                        has_dynamic_offset: true,
                        min_binding_size: None,
                    },
                    count: None,
                },
                uniform_entry(1, fs, false),
                wgpu::BindGroupLayoutEntry {
                    binding: 2,
                    visibility: fs,
                    ty: wgpu::BindingType::Texture {
                        sample_type: wgpu::TextureSampleType::Float { filterable: true },
                        view_dimension: wgpu::TextureViewDimension::Cube,
                        multisampled: false,
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 3,
                    visibility: fs,
                    ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 4,
                    visibility: fs,
                    ty: wgpu::BindingType::Texture {
                        sample_type: wgpu::TextureSampleType::Depth,
                        view_dimension: wgpu::TextureViewDimension::D2,
                        multisampled: false,
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 5,
                    visibility: fs,
                    ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Comparison),
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 6,
                    visibility: wgpu::ShaderStages::VERTEX,
                    ty: wgpu::BindingType::Buffer {
                        ty: wgpu::BufferBindingType::Storage { read_only: true },
                        has_dynamic_offset: false,
                        min_binding_size: None,
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 7,
                    visibility: fs,
                    ty: wgpu::BindingType::Texture {
                        sample_type: wgpu::TextureSampleType::Float { filterable: true },
                        view_dimension: wgpu::TextureViewDimension::D2,
                        multisampled: false,
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 8,
                    visibility: fs,
                    ty: wgpu::BindingType::Texture {
                        sample_type: wgpu::TextureSampleType::Float { filterable: false },
                        view_dimension: wgpu::TextureViewDimension::D2,
                        multisampled: false,
                    },
                    count: None,
                },
            ],
        });

        // Studio cube (baked once).
        let bake = studio::Studio::bake();
        let env = {
            let texture = device.create_texture(&wgpu::TextureDescriptor {
                label: Some("shatter-env"),
                size: wgpu::Extent3d {
                    width: studio::CUBE_SIZE,
                    height: studio::CUBE_SIZE,
                    depth_or_array_layers: 6,
                },
                mip_level_count: studio::CUBE_MIPS,
                sample_count: 1,
                dimension: wgpu::TextureDimension::D2,
                format: wgpu::TextureFormat::Rgba16Float,
                usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
                view_formats: &[],
            });
            let mut size = studio::CUBE_SIZE;
            for (mip, level) in bake.cube_mips.iter().enumerate() {
                for face in 0..6u32 {
                    let start = (face * size * size * 4) as usize;
                    let end = start + (size * size * 4) as usize;
                    queue.write_texture(
                        wgpu::TexelCopyTextureInfo {
                            texture: &texture,
                            mip_level: mip as u32,
                            origin: wgpu::Origin3d {
                                x: 0,
                                y: 0,
                                z: face,
                            },
                            aspect: wgpu::TextureAspect::All,
                        },
                        bytemuck::cast_slice(&level[start..end]),
                        wgpu::TexelCopyBufferLayout {
                            offset: 0,
                            bytes_per_row: Some(size * 8),
                            rows_per_image: Some(size),
                        },
                        wgpu::Extent3d {
                            width: size,
                            height: size,
                            depth_or_array_layers: 1,
                        },
                    );
                }
                size = (size / 2).max(1);
            }
            texture.create_view(&wgpu::TextureViewDescriptor {
                label: Some("shatter-env-view"),
                dimension: Some(wgpu::TextureViewDimension::Cube),
                base_mip_level: 0,
                mip_level_count: Some(studio::CUBE_MIPS),
                base_array_layer: 0,
                array_layer_count: Some(6),
                ..Default::default()
            })
        };
        let env_sampler = device.create_sampler(&wgpu::SamplerDescriptor {
            label: Some("shatter-env-sampler"),
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            mipmap_filter: wgpu::MipmapFilterMode::Linear,
            ..Default::default()
        });
        let cmp_sampler = device.create_sampler(&wgpu::SamplerDescriptor {
            label: Some("shatter-shadow-sampler"),
            compare: Some(wgpu::CompareFunction::LessEqual),
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            ..Default::default()
        });
        let linear_sampler = device.create_sampler(&wgpu::SamplerDescriptor {
            label: Some("shatter-linear-sampler"),
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            mipmap_filter: wgpu::MipmapFilterMode::Linear,
            ..Default::default()
        });

        let shadow_target = Target::new(
            &device,
            "shatter-shadow",
            SHADOW_SIZE,
            SHADOW_SIZE,
            wgpu::TextureFormat::Depth32Float,
            wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::TEXTURE_BINDING,
        );
        let dummy_color = Target::new(
            &device,
            "shatter-dummy",
            1,
            1,
            wgpu::TextureFormat::Rgba16Float,
            wgpu::TextureUsages::TEXTURE_BINDING,
        );
        let dummy_depth = Target::new(
            &device,
            "shatter-dummy-depth",
            1,
            1,
            wgpu::TextureFormat::Depth32Float,
            wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::RENDER_ATTACHMENT,
        );
        let frame_buffer = empty_buffer(
            &device,
            "shatter-frame",
            FRAME_SLOTS * FRAME_SLOT,
            wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
        );
        let pieces_storage = empty_buffer(
            &device,
            "shatter-pieces",
            128 * 64,
            wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_DST,
        );
        let dummy_instance = buffer(
            &device,
            "shatter-dummy-instance",
            64,
            wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_DST,
            bytemuck::cast_slice(std::slice::from_ref(&IDENTITY4)),
        );
        let inst_buf = |label: &str, count: u64| {
            empty_buffer(
                &device,
                label,
                count * 64,
                wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_DST,
            )
        };
        let material_buffers: [wgpu::Buffer; 5] = std::array::from_fn(|i| {
            empty_buffer(
                &device,
                &format!("shatter-mat-{i}"),
                std::mem::size_of::<MatUbo>() as u64,
                wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            )
        });
        let bind_groups: [wgpu::BindGroup; 5] = std::array::from_fn(|i| {
            device.create_bind_group(&wgpu::BindGroupDescriptor {
                label: Some("shatter-mesh-bindgroup"),
                layout: &mesh_layout,
                entries: &[
                    wgpu::BindGroupEntry {
                        binding: 0,
                        resource: wgpu::BindingResource::Buffer(wgpu::BufferBinding {
                            buffer: &frame_buffer,
                            offset: 0,
                            size: std::num::NonZeroU64::new(std::mem::size_of::<FrameUbo>() as u64),
                        }),
                    },
                    wgpu::BindGroupEntry {
                        binding: 1,
                        resource: material_buffers[i].as_entire_binding(),
                    },
                    wgpu::BindGroupEntry {
                        binding: 2,
                        resource: wgpu::BindingResource::TextureView(&env),
                    },
                    wgpu::BindGroupEntry {
                        binding: 3,
                        resource: wgpu::BindingResource::Sampler(&env_sampler),
                    },
                    wgpu::BindGroupEntry {
                        binding: 4,
                        resource: wgpu::BindingResource::TextureView(&shadow_target.view),
                    },
                    wgpu::BindGroupEntry {
                        binding: 5,
                        resource: wgpu::BindingResource::Sampler(&cmp_sampler),
                    },
                    wgpu::BindGroupEntry {
                        binding: 6,
                        resource: pieces_storage.as_entire_binding(),
                    },
                    wgpu::BindGroupEntry {
                        binding: 7,
                        resource: wgpu::BindingResource::TextureView(&dummy_color.view),
                    },
                    wgpu::BindGroupEntry {
                        binding: 8,
                        resource: wgpu::BindingResource::TextureView(&dummy_color.view),
                    },
                ],
            })
        });

        let pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("shatter-mesh-pl"),
            bind_group_layouts: &[Some(&mesh_layout)],
            immediate_size: 0,
        });
        let mesh_pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("shatter-mesh-pipeline"),
            layout: Some(&pipeline_layout),
            vertex: wgpu::VertexState {
                module: &mesh_shader,
                entry_point: Some("vs_main"),
                compilation_options: Default::default(),
                buffers: &[Some(PeelVertex::layout()), Some(instance_layout())],
            },
            primitive: wgpu::PrimitiveState {
                topology: wgpu::PrimitiveTopology::TriangleList,
                cull_mode: None,
                ..Default::default()
            },
            depth_stencil: Some(wgpu::DepthStencilState {
                format: wgpu::TextureFormat::Depth32Float,
                depth_write_enabled: Some(true),
                depth_compare: Some(wgpu::CompareFunction::LessEqual),
                stencil: wgpu::StencilState::default(),
                bias: wgpu::DepthBiasState::default(),
            }),
            multisample: wgpu::MultisampleState::default(),
            fragment: Some(wgpu::FragmentState {
                module: &mesh_shader,
                entry_point: Some("fs_main"),
                compilation_options: Default::default(),
                targets: &[Some(wgpu::ColorTargetState {
                    format: wgpu::TextureFormat::Rgba16Float,
                    blend: None,
                    write_mask: wgpu::ColorWrites::ALL,
                })],
            }),
            multiview_mask: None,
            cache: None,
        });
        let shadow_pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("shatter-shadow-pipeline"),
            layout: Some(&pipeline_layout),
            vertex: wgpu::VertexState {
                module: &mesh_shader,
                entry_point: Some("vs_shadow"),
                compilation_options: Default::default(),
                buffers: &[Some(PeelVertex::layout()), Some(instance_layout())],
            },
            primitive: wgpu::PrimitiveState {
                topology: wgpu::PrimitiveTopology::TriangleList,
                // Front faces only, as upstream's shadow variant
                // (`shadowSide` defaults to the material's FrontSide):
                // inner shell surfaces must not shadow from inside.
                cull_mode: Some(wgpu::Face::Back),
                ..Default::default()
            },
            depth_stencil: Some(wgpu::DepthStencilState {
                format: wgpu::TextureFormat::Depth32Float,
                depth_write_enabled: Some(true),
                depth_compare: Some(wgpu::CompareFunction::Less),
                stencil: wgpu::StencilState::default(),
                bias: wgpu::DepthBiasState::default(),
            }),
            multisample: wgpu::MultisampleState::default(),
            fragment: None,
            multiview_mask: None,
            cache: None,
        });

        // Depth prepass (for the shadow mask trace), same layout/bindings.
        let depth_pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("shatter-depth-pipeline"),
            layout: Some(&pipeline_layout),
            vertex: wgpu::VertexState {
                module: &mesh_shader,
                entry_point: Some("vs_depth"),
                compilation_options: Default::default(),
                buffers: &[Some(PeelVertex::layout()), Some(instance_layout())],
            },
            primitive: wgpu::PrimitiveState {
                topology: wgpu::PrimitiveTopology::TriangleList,
                cull_mode: None,
                ..Default::default()
            },
            depth_stencil: Some(wgpu::DepthStencilState {
                format: wgpu::TextureFormat::Depth32Float,
                depth_write_enabled: Some(true),
                depth_compare: Some(wgpu::CompareFunction::LessEqual),
                stencil: wgpu::StencilState::default(),
                bias: wgpu::DepthBiasState::default(),
            }),
            multisample: wgpu::MultisampleState::default(),
            fragment: None,
            multiview_mask: None,
            cache: None,
        });

        // Shadow-mask pipelines (trace / temporal / blur).
        let mask_shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("shatter-mask"),
            source: wgpu::ShaderSource::Wgsl(std::borrow::Cow::Borrowed(include_str!("mask.wgsl"))),
        });
        let mask_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("shatter-mask-layout"),
            entries: &[
                wgpu::BindGroupLayoutEntry {
                    binding: 0,
                    visibility: fs,
                    ty: wgpu::BindingType::Buffer {
                        ty: wgpu::BufferBindingType::Uniform,
                        has_dynamic_offset: false,
                        min_binding_size: None,
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 1,
                    visibility: fs,
                    ty: wgpu::BindingType::Texture {
                        sample_type: wgpu::TextureSampleType::Depth,
                        view_dimension: wgpu::TextureViewDimension::D2,
                        multisampled: false,
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 2,
                    visibility: fs,
                    ty: wgpu::BindingType::Texture {
                        sample_type: wgpu::TextureSampleType::Float { filterable: false },
                        view_dimension: wgpu::TextureViewDimension::D2,
                        multisampled: false,
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 3,
                    visibility: fs,
                    ty: wgpu::BindingType::Texture {
                        sample_type: wgpu::TextureSampleType::Float { filterable: false },
                        view_dimension: wgpu::TextureViewDimension::D2,
                        multisampled: false,
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 4,
                    visibility: fs,
                    ty: wgpu::BindingType::Texture {
                        sample_type: wgpu::TextureSampleType::Float { filterable: false },
                        view_dimension: wgpu::TextureViewDimension::D2,
                        multisampled: false,
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 5,
                    visibility: fs,
                    ty: wgpu::BindingType::Texture {
                        sample_type: wgpu::TextureSampleType::Float { filterable: false },
                        view_dimension: wgpu::TextureViewDimension::D2,
                        multisampled: false,
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 6,
                    visibility: fs,
                    ty: wgpu::BindingType::Texture {
                        sample_type: wgpu::TextureSampleType::Depth,
                        view_dimension: wgpu::TextureViewDimension::D2,
                        multisampled: false,
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 7,
                    visibility: fs,
                    ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Comparison),
                    count: None,
                },
            ],
        });
        let mask_pl = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("shatter-mask-pl"),
            bind_group_layouts: &[Some(&mask_layout)],
            immediate_size: 0,
        });
        let mask_target = |label: &str, entry: &str, formats: &[wgpu::TextureFormat]| {
            let targets: Vec<Option<wgpu::ColorTargetState>> = formats
                .iter()
                .map(|&format| {
                    Some(wgpu::ColorTargetState {
                        format,
                        blend: None,
                        write_mask: wgpu::ColorWrites::ALL,
                    })
                })
                .collect();
            device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
                label: Some(label),
                layout: Some(&mask_pl),
                vertex: wgpu::VertexState {
                    module: &mask_shader,
                    entry_point: Some("vs_main"),
                    compilation_options: Default::default(),
                    buffers: &[],
                },
                primitive: wgpu::PrimitiveState::default(),
                depth_stencil: None,
                multisample: wgpu::MultisampleState::default(),
                fragment: Some(wgpu::FragmentState {
                    module: &mask_shader,
                    entry_point: Some(entry),
                    compilation_options: Default::default(),
                    targets: &targets,
                }),
                multiview_mask: None,
                cache: None,
            })
        };
        let mask_pipelines = MaskPipelines {
            trace: mask_target(
                "shatter-mask-trace",
                "fs_trace",
                &[
                    wgpu::TextureFormat::Rgba16Float,
                    wgpu::TextureFormat::Rgba32Float,
                ],
            ),
            temporal: mask_target(
                "shatter-mask-temporal",
                "fs_temporal",
                &[
                    wgpu::TextureFormat::Rgba16Float,
                    wgpu::TextureFormat::Rgba32Float,
                ],
            ),
            blur: mask_target(
                "shatter-mask-blur",
                "fs_blur",
                &[wgpu::TextureFormat::Rgba16Float],
            ),
        };
        let mask_uniforms: [wgpu::Buffer; 4] = std::array::from_fn(|i| {
            empty_buffer(
                &device,
                &format!("shatter-mask-u{i}"),
                std::mem::size_of::<MaskUbo>() as u64,
                wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            )
        });

        // Post layout + pipelines.
        let post_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("shatter-post-layout"),
            entries: &[
                wgpu::BindGroupLayoutEntry {
                    binding: 0,
                    visibility: fs,
                    ty: wgpu::BindingType::Buffer {
                        ty: wgpu::BufferBindingType::Uniform,
                        has_dynamic_offset: false,
                        min_binding_size: None,
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 1,
                    visibility: fs,
                    ty: wgpu::BindingType::Texture {
                        sample_type: wgpu::TextureSampleType::Float { filterable: true },
                        view_dimension: wgpu::TextureViewDimension::D2,
                        multisampled: false,
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 2,
                    visibility: fs,
                    ty: wgpu::BindingType::Texture {
                        sample_type: wgpu::TextureSampleType::Depth,
                        view_dimension: wgpu::TextureViewDimension::D2,
                        multisampled: false,
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 3,
                    visibility: fs,
                    ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 4,
                    visibility: fs,
                    ty: wgpu::BindingType::Texture {
                        sample_type: wgpu::TextureSampleType::Float { filterable: true },
                        view_dimension: wgpu::TextureViewDimension::D2,
                        multisampled: false,
                    },
                    count: None,
                },
            ],
        });
        let post_pl = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("shatter-post-pl"),
            bind_group_layouts: &[Some(&post_layout)],
            immediate_size: 0,
        });
        let mk_post = |label: &str, entry: &str, format: wgpu::TextureFormat| {
            device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
                label: Some(label),
                layout: Some(&post_pl),
                vertex: wgpu::VertexState {
                    module: &post_shader,
                    entry_point: Some("vs_main"),
                    compilation_options: Default::default(),
                    buffers: &[],
                },
                primitive: wgpu::PrimitiveState::default(),
                depth_stencil: None,
                multisample: wgpu::MultisampleState::default(),
                fragment: Some(wgpu::FragmentState {
                    module: &post_shader,
                    entry_point: Some(entry),
                    compilation_options: Default::default(),
                    targets: &[Some(wgpu::ColorTargetState {
                        format,
                        blend: None,
                        write_mask: wgpu::ColorWrites::ALL,
                    })],
                }),
                multiview_mask: None,
                cache: None,
            })
        };
        let hdr = wgpu::TextureFormat::Rgba16Float;
        let post_pipelines = PostPipelines {
            ssao: mk_post("shatter-ssao", "fs_ssao", hdr),
            dof: mk_post("shatter-dof", "fs_dof", hdr),
            bloom_down: mk_post("shatter-bloom-down", "fs_bloom_down", hdr),
            bloom_up: mk_post("shatter-bloom-up", "fs_bloom_up", hdr),
            final_pass: mk_post("shatter-final", "fs_final", wgpu::TextureFormat::Rgba8Unorm),
            fxaa: mk_post("shatter-fxaa", "fs_fxaa", ctx.target_format),
        };

        // The shadow pass cannot bind the main groups: they sample the very
        // shadow texture the pass renders into. This group swaps in a dummy
        // depth view; `vs_shadow` only reads bindings 0 and 6.
        let shadow_bind_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("shatter-shadow-bindgroup"),
            layout: &mesh_layout,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: wgpu::BindingResource::Buffer(wgpu::BufferBinding {
                        buffer: &frame_buffer,
                        offset: 0,
                        size: std::num::NonZeroU64::new(std::mem::size_of::<FrameUbo>() as u64),
                    }),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: material_buffers[0].as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 2,
                    resource: wgpu::BindingResource::TextureView(&env),
                },
                wgpu::BindGroupEntry {
                    binding: 3,
                    resource: wgpu::BindingResource::Sampler(&env_sampler),
                },
                wgpu::BindGroupEntry {
                    binding: 4,
                    resource: wgpu::BindingResource::TextureView(&dummy_depth.view),
                },
                wgpu::BindGroupEntry {
                    binding: 5,
                    resource: wgpu::BindingResource::Sampler(&cmp_sampler),
                },
                wgpu::BindGroupEntry {
                    binding: 6,
                    resource: pieces_storage.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 7,
                    resource: wgpu::BindingResource::TextureView(&dummy_color.view),
                },
                wgpu::BindGroupEntry {
                    binding: 8,
                    resource: wgpu::BindingResource::TextureView(&dummy_color.view),
                },
            ],
        });

        Self {
            device: device.clone(),
            queue,
            mesh_pipeline,
            shadow_pipeline,
            depth_pipeline,
            mesh_layout,
            env_view: env,
            env_sampler,
            cmp_sampler,
            mask_layout,
            mask_pipelines,
            mask_uniforms,
            mask: None,
            prev_vp: IDENTITY4,
            bind_groups,
            shadow_bind_group,
            frame_buffer,
            pieces_storage,
            dummy_instance,
            chunk_instances: std::array::from_fn(|i| {
                inst_buf(&format!("shatter-chunk-inst-{i}"), MAX_CHUNKS as u64)
            }),
            drop_instances: inst_buf("shatter-drop-inst", MAX_DROPS as u64),
            fleck_instances: inst_buf("shatter-fleck-inst", MAX_FLECKS as u64),
            chip_instances: std::array::from_fn(|i| {
                inst_buf(&format!("shatter-chip-inst-{i}"), 1500)
            }),
            big_chip_instances: std::array::from_fn(|i| {
                inst_buf(&format!("shatter-bigchip-inst-{i}"), 1500)
            }),
            material_buffers,
            shadow_target,
            targets: None,
            built: None,
            post_layout,
            post_pipelines,
            ssao_buffer: empty_buffer(
                &device,
                "shatter-ssao-u",
                std::mem::size_of::<PostUbo>() as u64,
                wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            ),
            dof_buffer: empty_buffer(
                &device,
                "shatter-dof-u",
                std::mem::size_of::<PostUbo>() as u64,
                wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            ),
            bloom_down_buffers: (0..7)
                .map(|i| {
                    empty_buffer(
                        &device,
                        &format!("shatter-bloom-down-u{i}"),
                        std::mem::size_of::<PostUbo>() as u64,
                        wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
                    )
                })
                .collect(),
            bloom_up_buffers: (0..7)
                .map(|i| {
                    empty_buffer(
                        &device,
                        &format!("shatter-bloom-up-u{i}"),
                        std::mem::size_of::<PostUbo>() as u64,
                        wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
                    )
                })
                .collect(),
            final_buffer: empty_buffer(
                &device,
                "shatter-final-u",
                std::mem::size_of::<PostUbo>() as u64,
                wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            ),
            linear_sampler,
            dummy_color,
            dummy_depth,
            sh_irradiance: std::array::from_fn(|i| {
                [bake.sh[i][0], bake.sh[i][1], bake.sh[i][2], 0.0]
            }),
            light_color: bake.light_color,
        }
    }

    fn resize(&mut self, width: u32, height: u32) {
        self.targets = None;
        let _ = (width, height);
    }

    fn ensure_targets(&mut self, w: u32, h: u32) {
        let stale = self
            .targets
            .as_ref()
            .is_none_or(|t| t.width != w || t.height != h);
        if !stale {
            return;
        }
        let mut bloom = Vec::new();
        let (mut lw, mut lh) = (w, h);
        for _ in 0..7 {
            lw = (lw / 2).max(1);
            lh = (lh / 2).max(1);
            bloom.push(BloomLevel {
                down: Target::new(
                    &self.device,
                    "shatter-bloom-down",
                    lw,
                    lh,
                    wgpu::TextureFormat::Rgba16Float,
                    wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::RENDER_ATTACHMENT,
                ),
                up: Target::new(
                    &self.device,
                    "shatter-bloom-up",
                    lw,
                    lh,
                    wgpu::TextureFormat::Rgba16Float,
                    wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::RENDER_ATTACHMENT,
                ),
                width: lw,
                height: lh,
            });
            if lw.min(lh) <= 8 {
                break;
            }
        }
        let color_usage =
            wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::RENDER_ATTACHMENT;
        self.targets = Some(Targets {
            hdr: Target::new(
                &self.device,
                "shatter-hdr",
                w,
                h,
                wgpu::TextureFormat::Rgba16Float,
                color_usage,
            ),
            ao: Target::new(
                &self.device,
                "shatter-ao",
                w,
                h,
                wgpu::TextureFormat::Rgba16Float,
                color_usage,
            ),
            depth: Target::new(
                &self.device,
                "shatter-depth",
                w,
                h,
                wgpu::TextureFormat::Depth32Float,
                wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::RENDER_ATTACHMENT,
            ),
            dof: Target::new(
                &self.device,
                "shatter-dof",
                w,
                h,
                wgpu::TextureFormat::Rgba16Float,
                color_usage,
            ),
            ldr: Target::new(
                &self.device,
                "shatter-ldr",
                w,
                h,
                wgpu::TextureFormat::Rgba8Unorm,
                color_usage,
            ),
            bloom,
            width: w,
            height: h,
        });

        // Shadow-mask targets at half res (ceil(w/2), like GIPass.setSize),
        // ping-pong history, and the bind groups that sample them. The mesh
        // bind groups are rebuilt against the blurred mask output.
        let (hw, hh) = (w.div_ceil(2), h.div_ceil(2));
        let mk = |label: &str| {
            Target::new(
                &self.device,
                label,
                hw,
                hh,
                wgpu::TextureFormat::Rgba16Float,
                color_usage,
            )
        };
        let trace = mk("shatter-mask-trace");
        // Geo targets are Rgba32Float: the packed normal reaches ~1.7e7,
        // past Rgba16Float's range (upstream's geo target is FloatType too).
        let mk_geo = |label: &str| {
            Target::new(
                &self.device,
                label,
                hw,
                hh,
                wgpu::TextureFormat::Rgba32Float,
                color_usage,
            )
        };
        let geo = mk_geo("shatter-mask-geo");
        let history: [HistTarget; 2] = std::array::from_fn(|i| HistTarget {
            accum: mk(&format!("shatter-mask-hist{i}")),
            geo: mk_geo(&format!("shatter-mask-histgeo{i}")),
        });
        let blur: [Target; 2] = std::array::from_fn(|i| mk(&format!("shatter-mask-blur{i}")));
        let depth_view = self.targets.as_ref().unwrap().depth.view.clone();
        let dummy_c = self.dummy_color.view.clone();
        let dummy_d = self.dummy_depth.view.clone();
        let mk_bg = |uniform: &wgpu::Buffer,
                     depth: &wgpu::TextureView,
                     a: &wgpu::TextureView,
                     b: &wgpu::TextureView,
                     c: &wgpu::TextureView,
                     d: &wgpu::TextureView,
                     shadow: &wgpu::TextureView| {
            self.device.create_bind_group(&wgpu::BindGroupDescriptor {
                label: Some("shatter-mask-bg"),
                layout: &self.mask_layout,
                entries: &[
                    wgpu::BindGroupEntry {
                        binding: 0,
                        resource: uniform.as_entire_binding(),
                    },
                    wgpu::BindGroupEntry {
                        binding: 1,
                        resource: wgpu::BindingResource::TextureView(depth),
                    },
                    wgpu::BindGroupEntry {
                        binding: 2,
                        resource: wgpu::BindingResource::TextureView(a),
                    },
                    wgpu::BindGroupEntry {
                        binding: 3,
                        resource: wgpu::BindingResource::TextureView(b),
                    },
                    wgpu::BindGroupEntry {
                        binding: 4,
                        resource: wgpu::BindingResource::TextureView(c),
                    },
                    wgpu::BindGroupEntry {
                        binding: 5,
                        resource: wgpu::BindingResource::TextureView(d),
                    },
                    wgpu::BindGroupEntry {
                        binding: 6,
                        resource: wgpu::BindingResource::TextureView(shadow),
                    },
                    wgpu::BindGroupEntry {
                        binding: 7,
                        resource: wgpu::BindingResource::Sampler(&self.cmp_sampler),
                    },
                ],
            })
        };
        let trace_bg = mk_bg(
            &self.mask_uniforms[0],
            &depth_view,
            &dummy_c,
            &dummy_c,
            &dummy_c,
            &dummy_c,
            &self.shadow_target.view,
        );
        let temporal_bg: [wgpu::BindGroup; 2] = std::array::from_fn(|write| {
            let read = 1 - write;
            mk_bg(
                &self.mask_uniforms[1],
                &dummy_d,
                &trace.view,
                &geo.view,
                &history[read].accum.view,
                &history[read].geo.view,
                &dummy_d,
            )
        });
        let blur_bg0: [wgpu::BindGroup; 2] = std::array::from_fn(|write| {
            mk_bg(
                &self.mask_uniforms[2],
                &dummy_d,
                &history[write].accum.view,
                &geo.view,
                &dummy_c,
                &dummy_c,
                &dummy_d,
            )
        });
        let blur_bg1 = mk_bg(
            &self.mask_uniforms[3],
            &dummy_d,
            &blur[0].view,
            &geo.view,
            &dummy_c,
            &dummy_c,
            &dummy_d,
        );
        self.bind_groups = std::array::from_fn(|i| {
            self.device.create_bind_group(&wgpu::BindGroupDescriptor {
                label: Some("shatter-mesh-bindgroup"),
                layout: &self.mesh_layout,
                entries: &[
                    wgpu::BindGroupEntry {
                        binding: 0,
                        resource: wgpu::BindingResource::Buffer(wgpu::BufferBinding {
                            buffer: &self.frame_buffer,
                            offset: 0,
                            size: std::num::NonZeroU64::new(std::mem::size_of::<FrameUbo>() as u64),
                        }),
                    },
                    wgpu::BindGroupEntry {
                        binding: 1,
                        resource: self.material_buffers[i].as_entire_binding(),
                    },
                    wgpu::BindGroupEntry {
                        binding: 2,
                        resource: wgpu::BindingResource::TextureView(&self.env_view),
                    },
                    wgpu::BindGroupEntry {
                        binding: 3,
                        resource: wgpu::BindingResource::Sampler(&self.env_sampler),
                    },
                    wgpu::BindGroupEntry {
                        binding: 4,
                        resource: wgpu::BindingResource::TextureView(&self.shadow_target.view),
                    },
                    wgpu::BindGroupEntry {
                        binding: 5,
                        resource: wgpu::BindingResource::Sampler(&self.cmp_sampler),
                    },
                    wgpu::BindGroupEntry {
                        binding: 6,
                        resource: self.pieces_storage.as_entire_binding(),
                    },
                    wgpu::BindGroupEntry {
                        binding: 7,
                        resource: wgpu::BindingResource::TextureView(&blur[1].view),
                    },
                    wgpu::BindGroupEntry {
                        binding: 8,
                        resource: wgpu::BindingResource::TextureView(&geo.view),
                    },
                ],
            })
        });
        self.mask = Some(MaskState {
            trace,
            geo,
            history,
            blur,
            trace_bg,
            temporal_bg,
            blur_bg0,
            blur_bg1,
            history_index: 0,
            history_valid: false,
        });
        self.prev_vp = IDENTITY4;
    }

    fn upload_materials(&self, ubos: [MatUbo; 5]) {
        for (buf, ubo) in self.material_buffers.iter().zip(&ubos) {
            self.queue
                .write_buffer(buf, 0, bytemuck::cast_slice(std::slice::from_ref(ubo)));
        }
    }

    fn upload_built(&mut self, built: &BuiltCpu, subject: &Subject) {
        let device = self.device.clone();
        let vbo = |label: &str, verts: &[PeelVertex]| {
            buffer(
                &device,
                label,
                verts.len() as u64 * std::mem::size_of::<PeelVertex>() as u64,
                wgpu::BufferUsages::VERTEX,
                bytemuck::cast_slice(verts),
            )
        };
        let chunk_shapes: Vec<Vec<PeelVertex>> = (1..=3).map(flesh_geometry).collect();
        let chip_shapes: Vec<Vec<PeelVertex>> = [3usize, 4, 5]
            .iter()
            .enumerate()
            .map(|(i, &n)| chip_geometry(i as i32 + 7, n))
            .collect();
        // Drops: mergeVertices(Icosahedron(1,2)) + computeVertexNormals.
        let (dpos, _, didx) = geometry::icosahedron_welded(1.0, 2);
        let dnorm = geometry::smooth_normals(&dpos, &didx);
        let drop_soup: Vec<PeelVertex> = didx
            .iter()
            .map(|&i| PeelVertex {
                position: dpos[i as usize],
                normal: dnorm[i as usize],
                shell: 1.0,
                home: dpos[i as usize],
                piece: 0.0,
            })
            .collect();
        let drop_vbo = vbo("shatter-drop-geo", &drop_soup);
        let sac_vbo = vbo("shatter-sac-geo", &sac_geometry());
        let chunk_vbos: [wgpu::Buffer; 3] =
            std::array::from_fn(|i| vbo("shatter-chunk-geo", &chunk_shapes[i]));
        let chip_vbos: [wgpu::Buffer; 3] =
            std::array::from_fn(|i| vbo("shatter-chip-geo", &chip_shapes[i]));
        let (core_vbo, core_count) = match &built.core_soup {
            Some(soup) => (Some(vbo("shatter-core-geo", soup)), soup.len() as u32),
            None => (None, 0),
        };
        self.built = Some(GpuBuffers {
            piece_vbo: vbo("shatter-piece-geo", &built.piece_soup),
            piece_count: built.piece_soup.len() as u32,
            core_vbo,
            core_count,
            chunk_vbos,
            drop_vbo,
            sac_vbo,
            chip_vbos,
        });
        self.upload_materials(material_ubos(subject));
    }

    fn upload_placements(&self, p: &Placements) {
        let write_mats = |buf: &wgpu::Buffer, mats: &[Mat4]| {
            if !mats.is_empty() {
                let flat: Vec<[f32; 4]> = mats.iter().flat_map(|m| m.iter().copied()).collect();
                self.queue.write_buffer(buf, 0, bytemuck::cast_slice(&flat));
            }
        };
        write_mats(&self.pieces_storage, &p.piece_mats);
        for i in 0..3 {
            write_mats(&self.chunk_instances[i], &p.chunk_mats[i]);
            write_mats(&self.chip_instances[i], &p.chip_mats[i]);
            write_mats(&self.big_chip_instances[i], &p.big_chip_mats[i]);
        }
        write_mats(&self.drop_instances, &p.drop_mats);
        write_mats(&self.fleck_instances, &p.fleck_mats);
    }

    fn write_frame(&self, base: &FrameUbo) {
        // One slot per transform mode (pieces / core / instanced). The shadow
        // pass reuses the same slots: `vs_shadow` reads `shadow_vp` from the
        // same struct, and the mode selects the same transform source.
        for slot in 0..3u64 {
            let mut f = *base;
            f.misc[0] = [1.0, 2.0, 0.0][slot as usize];
            self.queue.write_buffer(
                &self.frame_buffer,
                slot * FRAME_SLOT,
                bytemuck::cast_slice(std::slice::from_ref(&f)),
            );
        }
    }

    fn post_bindgroup(
        &self,
        uniform: &wgpu::Buffer,
        color: &wgpu::TextureView,
        depth: &wgpu::TextureView,
        bloom: &wgpu::TextureView,
    ) -> wgpu::BindGroup {
        self.device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("shatter-post-bg"),
            layout: &self.post_layout,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: uniform.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: wgpu::BindingResource::TextureView(color),
                },
                wgpu::BindGroupEntry {
                    binding: 2,
                    resource: wgpu::BindingResource::TextureView(depth),
                },
                wgpu::BindGroupEntry {
                    binding: 3,
                    resource: wgpu::BindingResource::Sampler(&self.linear_sampler),
                },
                wgpu::BindGroupEntry {
                    binding: 4,
                    resource: wgpu::BindingResource::TextureView(bloom),
                },
            ],
        })
    }

    #[allow(clippy::too_many_arguments)]
    fn write_post(
        &self,
        size: (u32, u32),
        focus_distance: f32,
        aperture: f32,
        frame_no: u32,
        vignette: f32,
        exposure: f32,
        bloom_strength: f32,
    ) {
        let (w, h) = size;
        let aperture_px = aperture * 0.024 * h as f32;
        let max_coc = aperture_px.min(0.04 * h as f32).max(1.0);
        let dof = PostUbo {
            focus: focus_distance,
            aperture_px,
            max_coc,
            near: CAMERA_NEAR,
            far: CAMERA_FAR,
            density: 0.6,
            resolution: [w as f32, h as f32],
            ..Default::default()
        };
        self.queue.write_buffer(
            &self.dof_buffer,
            0,
            bytemuck::cast_slice(std::slice::from_ref(&dof)),
        );

        let aspect = w as f32 / h.max(1) as f32;
        let proj_f = 1.0 / (Shatter::fov_y(aspect) * 0.5).tan();
        let ssao = PostUbo {
            proj00: proj_f / aspect,
            proj11: proj_f,
            ao_radius: 0.0,
            near: CAMERA_NEAR,
            far: CAMERA_FAR,
            ..Default::default()
        };
        self.queue.write_buffer(
            &self.ssao_buffer,
            0,
            bytemuck::cast_slice(std::slice::from_ref(&ssao)),
        );

        let Some(targets) = self.targets.as_ref() else {
            return;
        };
        let mut iw = w as f32;
        let mut ih = h as f32;
        for (i, level) in targets.bloom.iter().enumerate() {
            let down = PostUbo {
                bloom_texel: [1.0 / iw, 1.0 / ih],
                bloom_karis: if i == 0 { 1.0 } else { 0.0 },
                bloom_clamp: 64.0,
                resolution: [level.width as f32, level.height as f32],
                ..Default::default()
            };
            self.queue.write_buffer(
                &self.bloom_down_buffers[i],
                0,
                bytemuck::cast_slice(std::slice::from_ref(&down)),
            );
            iw = level.width as f32;
            ih = level.height as f32;
        }
        // Up pass radius = 0.6 (Pipeline bloomRadius default); norm folds in.
        let radius = 0.6f32;
        let mut norm = 1.0f32;
        for i in (0..targets.bloom.len().saturating_sub(1)).rev() {
            let low = &targets.bloom[i + 1];
            let up = PostUbo {
                bloom_texel: [1.0 / low.width as f32, 1.0 / low.height as f32],
                bloom_radius: radius,
                resolution: [
                    targets.bloom[i].width as f32,
                    targets.bloom[i].height as f32,
                ],
                ..Default::default()
            };
            self.queue.write_buffer(
                &self.bloom_up_buffers[i],
                0,
                bytemuck::cast_slice(std::slice::from_ref(&up)),
            );
            norm = 1.0 + radius * norm;
        }
        let fin = PostUbo {
            exposure,
            vignette,
            grain: 0.02,
            saturation: 1.2,
            contrast: 1.0,
            frame: frame_no as f32,
            bloom_strength,
            bloom_scale: 1.0 / norm,
            ..Default::default()
        };
        self.queue.write_buffer(
            &self.final_buffer,
            0,
            bytemuck::cast_slice(std::slice::from_ref(&fin)),
        );
    }

    fn write_mask_uniforms(
        &self,
        view: &Mat4,
        view_inverse: &Mat4,
        shadow_matrix: &Mat4,
        proj00: f32,
        proj11: f32,
        frame_no: u32,
    ) {
        let (Some(targets), Some(mask)) = (self.targets.as_ref(), self.mask.as_ref()) else {
            return;
        };
        let (w, h) = (targets.width, targets.height);
        let (hw, hh) = (w.div_ceil(2), h.div_ceil(2));
        let base = MaskUbo {
            view_inverse: *view_inverse,
            prev_vp: self.prev_vp,
            shadow_matrix: *shadow_matrix,
            view: *view,
            proj: [proj00, proj11, CAMERA_NEAR, CAMERA_FAR],
            misc0: [frame_no as f32, 0.0, mask.history_valid as u32 as f32, 8.0],
            // depthTolerance, normalThreshold, historyClamp, planeSigma (GIPass defaults)
            misc1: [0.03, 0.8, 2.0, 0.01],
            res: [w as f32, h as f32, hw as f32, hh as f32],
            // normalPower, lightSize (tan(keySize)*0.8), shadowBias, shadowNormalBias.
            // The bias is 0.06 rather than upstream's 0.02 (see module docs).
            misc3: [16.0, studio::KEY_SIZE.tan() * 0.8, 0.0005, 0.06],
        };
        let write = |buf: &wgpu::Buffer, ubo: &MaskUbo| {
            self.queue
                .write_buffer(buf, 0, bytemuck::cast_slice(std::slice::from_ref(ubo)));
        };
        write(&self.mask_uniforms[0], &base);
        write(&self.mask_uniforms[1], &base);
        let mut blur0 = base;
        blur0.misc0[1] = 1.0;
        write(&self.mask_uniforms[2], &blur0);
        let mut blur1 = base;
        blur1.misc0[1] = 2.0;
        write(&self.mask_uniforms[3], &blur1);
    }

    /// Every mesh draw of the burst, with the shadow/depth bind group
    /// (single group, dummy mask) or the per-material groups for the main
    /// pass. `vs_shadow`/`vs_depth` read only bindings 0 and 6.
    fn draw_scene(
        &self,
        pass: &mut wgpu::RenderPass,
        p: &Placements,
        built: &GpuBuffers,
        subject: &Subject,
        shadow_bg: bool,
    ) {
        let glow_chips = subject.shell.glow > 0.0;
        let draw = |pass: &mut wgpu::RenderPass,
                    vbo: &wgpu::Buffer,
                    inst: &wgpu::Buffer,
                    verts: u32,
                    instances: u32,
                    slot: u64,
                    mat: usize| {
            pass.set_vertex_buffer(0, vbo.slice(..));
            pass.set_vertex_buffer(1, inst.slice(..));
            if shadow_bg {
                pass.set_bind_group(0, &self.shadow_bind_group, &[(slot * FRAME_SLOT) as u32]);
            } else {
                pass.set_bind_group(0, &self.bind_groups[mat], &[(slot * FRAME_SLOT) as u32]);
            }
            pass.draw(0..verts, 0..instances);
        };
        draw(
            pass,
            &built.piece_vbo,
            &self.dummy_instance,
            built.piece_count,
            1,
            SLOT_PIECES,
            0,
        );
        if let Some(core) = &built.core_vbo {
            draw(
                pass,
                core,
                &self.dummy_instance,
                built.core_count,
                1,
                SLOT_CORE,
                3,
            );
        }
        for i in 0..3 {
            if !p.chunk_mats[i].is_empty() {
                draw(
                    pass,
                    &built.chunk_vbos[i],
                    &self.chunk_instances[i],
                    chunk_vert_count(&built.chunk_vbos[i]),
                    p.chunk_mats[i].len() as u32,
                    SLOT_INSTANCED,
                    2,
                );
            }
            let chip_mat = if glow_chips { 0 } else { 1 };
            if !p.chip_mats[i].is_empty() {
                draw(
                    pass,
                    &built.chip_vbos[i],
                    &self.chip_instances[i],
                    chip_vert_count(i),
                    p.chip_mats[i].len() as u32,
                    SLOT_INSTANCED,
                    chip_mat,
                );
            }
            if !p.big_chip_mats[i].is_empty() {
                draw(
                    pass,
                    &built.chip_vbos[i],
                    &self.big_chip_instances[i],
                    chip_vert_count(i),
                    p.big_chip_mats[i].len() as u32,
                    SLOT_INSTANCED,
                    0,
                );
            }
        }
        if !p.drop_mats.is_empty() {
            draw(
                pass,
                &built.drop_vbo,
                &self.drop_instances,
                DROP_VERTS,
                p.drop_mats.len() as u32,
                SLOT_INSTANCED,
                4,
            );
        }
        if !p.fleck_mats.is_empty() {
            draw(
                pass,
                &built.sac_vbo,
                &self.fleck_instances,
                SAC_VERTS,
                p.fleck_mats.len() as u32,
                SLOT_INSTANCED,
                2,
            );
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn render_frame(
        &mut self,
        encoder: &mut wgpu::CommandEncoder,
        target: &wgpu::TextureView,
        p: &Placements,
        aperture: f32,
        subject: &Subject,
        bg: V3,
        view: &Mat4,
        view_inverse: &Mat4,
        view_proj: &Mat4,
        shadow_matrix: &Mat4,
        proj00: f32,
        proj11: f32,
        frame_no: u32,
    ) {
        let Some(targets) = self.targets.as_ref() else {
            return;
        };
        let Some(built) = self.built.as_ref() else {
            return;
        };

        // --- shadow pass
        {
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("shatter-shadow"),
                color_attachments: &[],
                depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
                    view: &self.shadow_target.view,
                    depth_ops: Some(wgpu::Operations {
                        load: wgpu::LoadOp::Clear(1.0),
                        store: wgpu::StoreOp::Store,
                    }),
                    stencil_ops: None,
                }),
                timestamp_writes: None,
                occlusion_query_set: None,
                multiview_mask: None,
            });
            pass.set_pipeline(&self.shadow_pipeline);
            self.draw_scene(&mut pass, p, built, subject, true);
        }

        // --- depth prepass (feeds the shadow mask trace)
        {
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("shatter-depth"),
                color_attachments: &[],
                depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
                    view: &targets.depth.view,
                    depth_ops: Some(wgpu::Operations {
                        load: wgpu::LoadOp::Clear(1.0),
                        store: wgpu::StoreOp::Store,
                    }),
                    stencil_ops: None,
                }),
                timestamp_writes: None,
                occlusion_query_set: None,
                multiview_mask: None,
            });
            pass.set_pipeline(&self.depth_pipeline);
            self.draw_scene(&mut pass, p, built, subject, true);
        }

        // --- shadow mask: trace -> temporal -> blur x2 (ShadowMaskPass)
        let write_idx = self.mask.as_ref().map_or(1, |m| 1 - m.history_index);
        if let Some(mask) = self.mask.as_ref() {
            self.write_mask_uniforms(view, view_inverse, shadow_matrix, proj00, proj11, frame_no);
            // Trace (writes trace + geo).
            {
                let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                    label: Some("shatter-mask-trace"),
                    color_attachments: &[
                        Some(fullscreen_attachment(&mask.trace.view)),
                        Some(fullscreen_attachment(&mask.geo.view)),
                    ],
                    depth_stencil_attachment: None,
                    timestamp_writes: None,
                    occlusion_query_set: None,
                    multiview_mask: None,
                });
                pass.set_pipeline(&self.mask_pipelines.trace);
                pass.set_bind_group(0, &mask.trace_bg, &[]);
                pass.draw(0..3, 0..1);
            }
            // Temporal accumulation into history[write].
            {
                let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                    label: Some("shatter-mask-temporal"),
                    color_attachments: &[
                        Some(fullscreen_attachment(&mask.history[write_idx].accum.view)),
                        Some(fullscreen_attachment(&mask.history[write_idx].geo.view)),
                    ],
                    depth_stencil_attachment: None,
                    timestamp_writes: None,
                    occlusion_query_set: None,
                    multiview_mask: None,
                });
                pass.set_pipeline(&self.mask_pipelines.temporal);
                pass.set_bind_group(0, &mask.temporal_bg[write_idx], &[]);
                pass.draw(0..3, 0..1);
            }
            // A-trous blur: pass 0 (step 1) then pass 1 (step 2).
            {
                let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                    label: Some("shatter-mask-blur0"),
                    color_attachments: &[Some(fullscreen_attachment(&mask.blur[0].view))],
                    depth_stencil_attachment: None,
                    timestamp_writes: None,
                    occlusion_query_set: None,
                    multiview_mask: None,
                });
                pass.set_pipeline(&self.mask_pipelines.blur);
                pass.set_bind_group(0, &mask.blur_bg0[write_idx], &[]);
                pass.draw(0..3, 0..1);
            }
            {
                let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                    label: Some("shatter-mask-blur1"),
                    color_attachments: &[Some(fullscreen_attachment(&mask.blur[1].view))],
                    depth_stencil_attachment: None,
                    timestamp_writes: None,
                    occlusion_query_set: None,
                    multiview_mask: None,
                });
                pass.set_pipeline(&self.mask_pipelines.blur);
                pass.set_bind_group(0, &mask.blur_bg1, &[]);
                pass.draw(0..3, 0..1);
            }
        }
        if let Some(mask) = self.mask.as_mut() {
            mask.history_index = write_idx;
            mask.history_valid = true;
        }
        self.prev_vp = *view_proj;

        // --- main HDR pass
        {
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("shatter-hdr"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: &targets.hdr.view,
                    depth_slice: None,
                    resolve_target: None,
                    ops: wgpu::Operations {
                        load: wgpu::LoadOp::Clear(wgpu::Color {
                            r: bg[0] as f64,
                            g: bg[1] as f64,
                            b: bg[2] as f64,
                            a: 1.0,
                        }),
                        store: wgpu::StoreOp::Store,
                    },
                })],
                depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
                    view: &targets.depth.view,
                    depth_ops: Some(wgpu::Operations {
                        // Depth prepass already filled this; the main pass
                        // re-renders the same geometry against it.
                        load: wgpu::LoadOp::Load,
                        store: wgpu::StoreOp::Store,
                    }),
                    stencil_ops: None,
                }),
                timestamp_writes: None,
                occlusion_query_set: None,
                multiview_mask: None,
            });
            pass.set_pipeline(&self.mesh_pipeline);
            self.draw_scene(&mut pass, p, built, subject, false);
        }

        // --- AO (bent-cone SAO standing in for the temporal GTAO)
        {
            let bg = self.post_bindgroup(
                &self.ssao_buffer,
                &targets.hdr.view,
                &targets.depth.view,
                &self.dummy_color.view,
            );
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("shatter-ssao"),
                color_attachments: &[Some(fullscreen_attachment(&targets.ao.view))],
                depth_stencil_attachment: None,
                timestamp_writes: None,
                occlusion_query_set: None,
                multiview_mask: None,
            });
            pass.set_pipeline(&self.post_pipelines.ssao);
            pass.set_bind_group(0, &bg, &[]);
            pass.draw(0..3, 0..1);
        }

        // --- DOF (skipped at aperture 0, as upstream's `active`)
        let dof_view = if aperture > 0.0 {
            let bg = self.post_bindgroup(
                &self.dof_buffer,
                &targets.ao.view,
                &targets.depth.view,
                &self.dummy_color.view,
            );
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("shatter-dof"),
                color_attachments: &[Some(fullscreen_attachment(&targets.dof.view))],
                depth_stencil_attachment: None,
                timestamp_writes: None,
                occlusion_query_set: None,
                multiview_mask: None,
            });
            pass.set_pipeline(&self.post_pipelines.dof);
            pass.set_bind_group(0, &bg, &[]);
            pass.draw(0..3, 0..1);
            targets.dof.view.clone()
        } else {
            targets.ao.view.clone()
        };

        // --- bloom chain
        let bloom_view = if !targets.bloom.is_empty() {
            let mut input = dof_view.clone();
            for (i, level) in targets.bloom.iter().enumerate() {
                let bg = self.post_bindgroup(
                    &self.bloom_down_buffers[i],
                    &input,
                    &self.dummy_depth.view,
                    &self.dummy_color.view,
                );
                let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                    label: Some("shatter-bloom-down"),
                    color_attachments: &[Some(fullscreen_attachment(&level.down.view))],
                    depth_stencil_attachment: None,
                    timestamp_writes: None,
                    occlusion_query_set: None,
                    multiview_mask: None,
                });
                pass.set_pipeline(&self.post_pipelines.bloom_down);
                pass.set_bind_group(0, &bg, &[]);
                pass.draw(0..3, 0..1);
                input = level.down.view.clone();
            }
            let mut low = targets.bloom.last().unwrap().down.view.clone();
            for i in (0..targets.bloom.len().saturating_sub(1)).rev() {
                let bg = self.post_bindgroup(
                    &self.bloom_up_buffers[i],
                    &low,
                    &self.dummy_depth.view,
                    &targets.bloom[i].down.view,
                );
                let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                    label: Some("shatter-bloom-up"),
                    color_attachments: &[Some(fullscreen_attachment(&targets.bloom[i].up.view))],
                    depth_stencil_attachment: None,
                    timestamp_writes: None,
                    occlusion_query_set: None,
                    multiview_mask: None,
                });
                pass.set_pipeline(&self.post_pipelines.bloom_up);
                pass.set_bind_group(0, &bg, &[]);
                pass.draw(0..3, 0..1);
                low = targets.bloom[i].up.view.clone();
            }
            low
        } else {
            self.dummy_color.view.clone()
        };

        // --- final (AgX etc.) to LDR, then FXAA to the caller's target
        {
            let bg = self.post_bindgroup(
                &self.final_buffer,
                &dof_view,
                &self.dummy_depth.view,
                &bloom_view,
            );
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("shatter-final"),
                color_attachments: &[Some(fullscreen_attachment(&targets.ldr.view))],
                depth_stencil_attachment: None,
                timestamp_writes: None,
                occlusion_query_set: None,
                multiview_mask: None,
            });
            pass.set_pipeline(&self.post_pipelines.final_pass);
            pass.set_bind_group(0, &bg, &[]);
            pass.draw(0..3, 0..1);
        }
        {
            let bg = self.post_bindgroup(
                &self.final_buffer,
                &targets.ldr.view,
                &self.dummy_depth.view,
                &self.dummy_color.view,
            );
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("shatter-fxaa"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: target,
                    depth_slice: None,
                    resolve_target: None,
                    ops: wgpu::Operations {
                        load: wgpu::LoadOp::Load,
                        store: wgpu::StoreOp::Store,
                    },
                })],
                depth_stencil_attachment: None,
                timestamp_writes: None,
                occlusion_query_set: None,
                multiview_mask: None,
            });
            pass.set_pipeline(&self.post_pipelines.fxaa);
            pass.set_bind_group(0, &bg, &[]);
            pass.draw(0..3, 0..1);
        }
    }
}

fn fullscreen_attachment(view: &wgpu::TextureView) -> wgpu::RenderPassColorAttachment<'_> {
    wgpu::RenderPassColorAttachment {
        view,
        depth_slice: None,
        resolve_target: None,
        ops: wgpu::Operations {
            load: wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT),
            store: wgpu::StoreOp::Store,
        },
    }
}

// Vertex counts of the shared instanced geometries (icosphere soups).
const DROP_VERTS: u32 = 20 * 3 * 3 * 3; // detail 2: 20 * 3^2 tris * 3 verts = 540? (see below)
const SAC_VERTS: u32 = 540;

fn chunk_vert_count(_vbo: &wgpu::Buffer) -> u32 {
    // fleshGeometry: Icosahedron(1,4) -> 20 * 5^2 tris * 3 = 1500 soup verts.
    1500
}

fn chip_vert_count(i: usize) -> u32 {
    // chipGeometry(seed, sides): (sides-2)*2 + sides*2 triangles.
    let sides = [3usize, 4, 5][i] as u32;
    ((sides - 2) * 2 + sides * 2) * 3
}

#[cfg(test)]
mod tests {
    use super::*;

    fn wgsl_ok(source: &str) -> Result<(), String> {
        let module = naga::front::wgsl::parse_str(source).map_err(|e| e.emit_to_string(source))?;
        naga::valid::Validator::new(
            naga::valid::ValidationFlags::all(),
            naga::valid::Capabilities::all(),
        )
        .validate(&module)
        .map_err(|e| format!("{e:?}"))?;
        Ok(())
    }

    #[test]
    fn mesh_and_post_wgsl_validate() {
        wgsl_ok(include_str!("mesh.wgsl")).expect("mesh.wgsl must validate");
        wgsl_ok(include_str!("post.wgsl")).expect("post.wgsl must validate");
        wgsl_ok(include_str!("mask.wgsl")).expect("mask.wgsl must validate");
    }

    #[test]
    fn default_params_match_upstream_defaults() {
        let p = ShatterParams::default();
        assert_eq!(p.subject, 0); // "shell"
        assert_eq!(p.shape, 0); // "sphere"
        assert_eq!(p.spray, 0.7);
        assert_eq!(p.rotation, 0.8);
        assert_eq!(p.focus, 0.15);
        assert_eq!(p.aperture, 0.2);
        assert_eq!(p.seed, 1);
        // explosion signal initial value (2/main.js:29)
        assert_eq!(p.progress, 0.5);
        let subject = subjects::subject_by_index(p.subject);
        assert_eq!(subject.pieces, 70);
        assert_eq!(subject.thickness, 0.07);
        assert!(!subject.burst_radial);
        assert_eq!(subject.set, "grey");
    }

    #[test]
    fn apply_props_reads_progress_like_the_seek_bar() {
        let mut scene = Shatter::new();
        scene.apply_props(|k| match k {
            "progress" => Some(0.25),
            "spray" => Some(1.5), // clamps to 1
            "subject" => Some(7.0),
            "shape" => Some(5.0),
            _ => None,
        });
        assert_eq!(scene.params.progress, 0.25);
        assert_eq!(scene.params.spray, 1.0);
        assert_eq!(scene.params.subject, 7);
        assert_eq!(scene.params.shape, 5);
        // Missing keys fall back to schema defaults.
        assert_eq!(scene.params.rotation, 0.8);
        assert_eq!(scene.params.seed, 1);
    }

    #[test]
    fn prop_schema_has_progress_and_the_upstream_controls() {
        let names: Vec<&str> = SHATTER_PROPS.iter().map(|p| p.name).collect();
        assert_eq!(
            names,
            [
                "progress", "spray", "subject", "shape", "seed", "rotation", "focus", "aperture"
            ]
        );
        let progress = SHATTER_PROPS.iter().find(|p| p.name == "progress").unwrap();
        assert_eq!(
            (progress.min, progress.max, progress.step),
            (0.0, 1.0, 0.001)
        );
        let full = Shatter::new().props();
        for lever in [
            "gain",
            "smoothing",
            "bassGain",
            "midGain",
            "trebleGain",
            "useAgc",
        ] {
            assert!(full.iter().any(|p| p.name == lever), "lever {lever}");
        }
    }

    #[test]
    fn camera_fit_matches_frame_radius_over_sin_half_fov() {
        // FRAME_RADIUS 2.6, half-fov 17.5deg: fit = 8.647..., clamped [3, 14].
        let mut scene = Shatter::new();
        scene.fit_camera((800, 800));
        let fit = 2.6f32 / (17.5f32.to_radians().sin());
        assert!(
            (scene.radius - fit).abs() < 1e-3,
            "{} vs {fit}",
            scene.radius
        );
        assert!((scene.fitted - fit).abs() < 1e-3);
        // Initial spherical from (0.8, 0.5, 6.5).
        assert!((scene.theta - 0.8f32.atan2(6.5)).abs() < 1e-6);
        let r = (0.8f32 * 0.8 + 0.25 + 42.25).sqrt();
        assert!((scene.phi - (0.5 / r).acos()).abs() < 1e-6);
        // A resize preserves the user's zoom proportion.
        scene.radius = 5.0;
        scene.resize(1600, 800);
        assert!((scene.radius - 5.0).abs() < 1e-3, "{}", scene.radius);
    }

    #[test]
    fn placements_at_zero_progress_rebuild_the_intact_object() {
        let shape = geometry::build_sphere_detail(6);
        let params = ShatterParams {
            seed: 3,
            ..Default::default()
        };
        let built = build_burst(&params, &shape);
        let subject = subjects::subject_by_index(0);
        let placed = compute_placements(&built, subject, 0.0, 0.7);
        assert_eq!(placed.piece_mats.len(), built.pieces.len());
        for (piece, m) in built.pieces.iter().zip(&placed.piece_mats) {
            // t = 0: translation = centre, rotation identity.
            assert_eq!([m[3][0], m[3][1], m[3][2]], piece.centre);
            assert_eq!(m[0], [1.0, 0.0, 0.0, 0.0]);
            assert_eq!(m[1], [0.0, 1.0, 0.0, 0.0]);
            assert_eq!(m[2], [0.0, 0.0, 1.0, 0.0]);
        }
        // Chips are suppressed at t = 0 (place(): chipCount = t > 0 ? ... : 0).
        assert_eq!(placed.chip_mats.iter().map(|v| v.len()).sum::<usize>(), 0);
        assert_eq!(
            placed.big_chip_mats.iter().map(|v| v.len()).sum::<usize>(),
            0
        );
        // Drops still place (upstream places them at t=0 near the tears).
        assert!(placed.drop_mats.is_empty(), "shell subject has drops: 0");
    }

    #[test]
    fn placements_mid_burst_move_pieces_along_velocity_times_t() {
        let shape = geometry::build_sphere_detail(6);
        let params = ShatterParams {
            seed: 3,
            ..Default::default()
        };
        let built = build_burst(&params, &shape);
        let subject = subjects::subject_by_index(0);
        let placed = compute_placements(&built, subject, 0.5, 0.7);
        // t = progress * 0.6 = 0.3
        for (piece, m) in built.pieces.iter().zip(&placed.piece_mats) {
            let expect = add(piece.centre, scale(piece.velocity, 0.3));
            assert!(
                (m[3][0] - expect[0]).abs() < 1e-5
                    && (m[3][1] - expect[1]).abs() < 1e-5
                    && (m[3][2] - expect[2]).abs() < 1e-5,
                "{:?} vs {expect:?}",
                [m[3][0], m[3][1], m[3][2]]
            );
        }
        // spray 0.7 * chips 1 => round(4500 * 0.7) = 3150 chips total.
        let chips: usize = placed.chip_mats.iter().map(|v| v.len()).sum::<usize>()
            + placed.big_chip_mats.iter().map(|v| v.len()).sum::<usize>();
        assert_eq!(chips, 3150, "place() chip count at spray 0.7");
    }

    #[test]
    fn build_is_deterministic_and_seed_sensitive() {
        let shape = geometry::build_sphere_detail(6);
        let a = build_burst(
            &ShatterParams {
                seed: 11,
                ..Default::default()
            },
            &shape,
        );
        let b = build_burst(
            &ShatterParams {
                seed: 11,
                ..Default::default()
            },
            &shape,
        );
        assert_eq!(a.pieces.len(), b.pieces.len());
        assert_eq!(a.pieces[0].centre, b.pieces[0].centre);
        assert_eq!(a.pieces[0].velocity, b.pieces[0].velocity);
        assert_eq!(a.chips.len(), MAX_CHIPS);
        let c = build_burst(
            &ShatterParams {
                seed: 12,
                ..Default::default()
            },
            &shape,
        );
        assert_ne!(a.pieces[0].velocity, c.pieces[0].velocity);
    }

    #[test]
    fn side_burst_leaves_the_far_side_slow() {
        // shell subject is a side burst: pieces facing away from SIDE barely
        // move (energyAt fades to 0), pieces on the burst side fly.
        let shape = geometry::build_sphere_detail(8);
        let built = build_burst(&ShatterParams::default(), &shape);
        let speeds: Vec<f32> = built.pieces.iter().map(|p| length(p.velocity)).collect();
        let max_speed = speeds.iter().cloned().fold(0.0f32, f32::max);
        let min_speed = speeds.iter().cloned().fold(f32::INFINITY, f32::min);
        assert!(max_speed > 1.5, "burst side flies: {max_speed}");
        assert!(min_speed < 0.6, "far side holds: {min_speed}");
    }

    #[test]
    fn shadow_camera_quantises_and_snaps() {
        let (vp, gm) = shadow_camera([0.1, -0.2, 0.05], 2.3);
        // Radius quantised to 1/8 octave: 2^ceil(log2(2.3)*8)/8 = 2^1.125 ~ 2.18? ceil(1.201*8)=ceil(9.61)=10 -> 2^1.25=2.378
        let r = 2.0f32.powf((2.3f32.log2() * 8.0).ceil() / 8.0);
        assert!((r - 2.3784142).abs() < 1e-5);
        // The bounds centre projects inside the shadow frustum.
        let c = crate::point10::scenes::cube_mesh::transform_point(&vp, [0.1, -0.2, 0.05]);
        let (x, y, z) = (c[0] / c[3], c[1] / c[3], c[2] / c[3]);
        assert!(
            (-1.0..=1.0).contains(&x) && (-1.0..=1.0).contains(&y),
            "{x} {y}"
        );
        assert!((0.0..=1.0).contains(&z), "wgpu depth {z}");
        let g = crate::point10::scenes::cube_mesh::transform_point(&gm, [0.1, -0.2, 0.05]);
        let gz = g[2] / g[3];
        assert!((-1.0..=1.0).contains(&gz), "gl depth {gz}");
        assert!((gz * 0.5 + 0.5 - z).abs() < 1e-5, "z agreement {gz} vs {z}");
    }

    #[test]
    fn shadow_coords_sanity() {
        // The shadow camera must agree with the key light direction: a
        // point moved toward the light projects to (nearly) the same shadow
        // uv at a smaller depth, in both the wgpu and GL-style matrices.
        let (vp, gm) = shadow_camera([0.0, 0.0, 0.0], 2.18);
        let light = studio::KEY_DIRECTION;
        let p = [-0.5f32, -0.5, 0.7];
        let toward = add(p, scale(light, 0.5));
        let away = sub(p, scale(light, 0.5));
        let proj = |m: &Mat4, pt: V3| {
            let c = crate::point10::scenes::cube_mesh::transform_point(m, pt);
            (c[0] / c[3], c[1] / c[3], c[2] / c[3])
        };
        for (label, m) in [("wgpu", &vp), ("gl", &gm)] {
            let (x0, y0, z0) = proj(m, p);
            let (x1, y1, z1) = proj(m, toward);
            let (x2, y2, z2) = proj(m, away);
            eprintln!(
                "{label}: p=({x0:.3},{y0:.3},{z0:.3}) toward=({x1:.3},{y1:.3},{z1:.3}) away=({x2:.3},{y2:.3},{z2:.3})"
            );
            assert!(
                (x0 - x1).abs() < 0.02 && (y0 - y1).abs() < 0.02,
                "{label}: moving toward the light must keep shadow uv"
            );
            assert!(
                z1 < z0 && z0 < z2,
                "{label}: depth must decrease toward the light"
            );
        }
    }

    #[test]
    fn quat_from_unit_vectors_handles_opposites() {
        let q = quat_from_unit_vectors([0.0, 0.0, 1.0], [0.0, 0.0, -1.0]);
        let m = compose([0.0; 3], q, [1.0; 3]);
        // +x maps to -x (180 degrees about the branch axis 0,-z... three picks
        // (0,-from.z,from.y) = (0,-1,0) axis when |x|<=|z|).
        assert_eq!(m[0], [-1.0, 0.0, 0.0, 0.0], "{m:?}");
    }
}
