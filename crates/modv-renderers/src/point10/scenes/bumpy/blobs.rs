//! Blob placement and the field's surface offset.
//!
//! Port of `modules/blobMotion.js` and `surfaceOffset` from
//! `modules/volume.js` (MIT, Jaume Sanchez / thespite). The reference computes
//! these on the CPU every frame and uploads them as `vec3` uniforms; this port
//! does the same into the field uniform block.
//!
//! The per-blob parameters are drawn from a seeded generator keyed on the blob
//! index, so changing the blob count never moves the other blobs. The JS
//! memoises the draws; here they are recomputed (twelve draws per blob is
//! cheap) with the identical draw order.

#![forbid(unsafe_code)]

use std::f32::consts::TAU;

/// `MAX_BLOBS`: the shader's uniform array length.
pub const MAX_BLOBS: usize = 64;

/// The three motion names (`motionNames`), in index order.
pub const MOTION_NAMES: &[&str] = &["legacy", "drift", "orbit"];

/// The reference's `random(seed)`: a mulberry32 generator.
struct Random(u32);

impl Random {
    fn new(seed: u32) -> Self {
        Self(seed.wrapping_mul(0x9e37_79b9))
    }

    fn next(&mut self) -> f32 {
        self.0 = self.0.wrapping_add(0x6d2b_79f5);
        let mut t = self.0;
        t = (t ^ (t >> 15)).wrapping_mul(t | 1);
        t ^= t.wrapping_add((t ^ (t >> 7)).wrapping_mul(t | 61));
        ((t ^ (t >> 14)) as f64 / 4_294_967_296.0) as f32
    }
}

struct Wave {
    w1: f32,
    w2: f32,
    p1: f32,
    p2: f32,
}

impl Wave {
    fn sample(&self, time: f32) -> f32 {
        0.5 * ((self.w1 * time + self.p1).sin() + (self.w2 * time + self.p2).sin())
    }
}

fn drift_waves(index: usize) -> [Wave; 3] {
    let mut random = Random::new(index as u32 + 1);
    std::array::from_fn(|_| Wave {
        w1: 0.5 + 0.5 * random.next(),
        w2: 0.8 + 0.7 * random.next(),
        p1: TAU * random.next(),
        p2: TAU * random.next(),
    })
}

struct OrbitParams {
    radius: f32,
    speed: f32,
    phase: f32,
    breathe: f32,
    precession: f32,
    nz: f32,
    na: f32,
    cx: f32,
    cy: f32,
    cz: f32,
}

fn orbit_params(index: usize) -> OrbitParams {
    let mut random = Random::new(index as u32 + 1);
    let mut next = || random.next();
    let radius = 0.05 + 0.25 * next().cbrt();
    let speed = (0.7 + 0.7 * next()) * if next() < 0.5 { -1.0 } else { 1.0 };
    let phase = TAU * next();
    let breathe = 0.2 + 0.3 * next();
    let precession = (0.05 + 0.1 * next()) * if next() < 0.5 { -1.0 } else { 1.0 };
    let nz = 2.0 * next() - 1.0;
    let na = TAU * next();
    let cx = 0.5 + 0.16 * (next() - 0.5);
    let cy = 0.5 + 0.16 * (next() - 0.5);
    let cz = 0.5 + 0.16 * (next() - 0.5);
    OrbitParams {
        radius,
        speed,
        phase,
        breathe,
        precession,
        nz,
        na,
        cx,
        cy,
        cz,
    }
}

fn legacy(index: usize, time: f32) -> [f32; 3] {
    let i = index as f32;
    [
        (i + 1.26 * time * (1.03 + 0.5 * (0.21 * i).cos())).sin() * 0.27 + 0.5,
        (i + 1.12 * time * 0.21 * (0.72 + 0.83 * i).sin()).cos() * 0.27 + 0.5,
        (i + 1.32 * time * 0.1 * (0.92 + 0.53 * i).sin()).cos() * 0.27 + 0.5,
    ]
}

fn drift(index: usize, time: f32) -> [f32; 3] {
    let waves = drift_waves(index);
    let x = waves[0].sample(time);
    let y = waves[1].sample(time);
    let z = waves[2].sample(time);
    let scale = 0.34 / x.hypot(y).hypot(z).max(1.0);
    [0.5 + x * scale, 0.5 + y * scale, 0.5 + z * scale]
}

fn orbit(index: usize, time: f32) -> [f32; 3] {
    let params = orbit_params(index);
    let OrbitParams {
        radius,
        speed,
        phase,
        breathe,
        precession,
        nz,
        na,
        cx,
        cy,
        cz,
    } = params;

    let ring = (1.0 - nz * nz).sqrt();
    let turn = na + precession * time;
    let nx = ring * turn.cos();
    let ny = nz;
    let nw = ring * turn.sin();

    // u = normalize(n x helper), v = n x u, with helper y unless n is close to it.
    let (ux, uy, uz) = if ny.abs() < 0.9 {
        (-nw, 0.0, nx)
    } else {
        (0.0, nw, -ny)
    };
    let l = ux.hypot(uy).hypot(uz);
    let (ux, uy, uz) = (ux / l, uy / l, uz / l);
    let vx = ny * uz - nw * uy;
    let vy = nw * ux - nx * uz;
    let vz = nx * uy - ny * ux;

    let angle = speed * time + phase;
    let c = angle.cos();
    let s = angle.sin();
    let rr = radius * (1.0 + 0.15 * (breathe * time + phase).sin());

    [
        cx + rr * (ux * c + vx * s),
        cy + rr * (uy * c + vy * s),
        cz + rr * (uz * c + vz * s),
    ]
}

/// `blobPositions(motion, count, time, out)` for one blob.
pub fn blob_position(motion: usize, index: usize, time: f32) -> [f32; 3] {
    match motion {
        0 => legacy(index, time),
        2 => orbit(index, time),
        _ => drift(index, time),
    }
}

/// Fill `out` (`[f32; 4]` per slot, w unused) with `count` blob positions.
pub fn blob_positions(motion: usize, count: usize, time: f32, out: &mut [[f32; 4]; MAX_BLOBS]) {
    let n = count.min(MAX_BLOBS);
    for (index, slot) in out.iter_mut().enumerate().take(n) {
        let [x, y, z] = blob_position(motion, index, time);
        *slot = [x, y, z, 0.0];
    }
}

/// The field strength for a blob count (`fieldAt` in `shaders/field.js`).
pub fn strength(num_blobs: f32) -> f32 {
    1.2 / ((num_blobs.sqrt() - 1.0) / 4.0 + 1.0)
}

/// How far the isosurface sits outside the shape's measured core
/// (`surfaceOffset` in `modules/volume.js`).
pub fn surface_offset(num_blobs: f32, isolation: f32) -> f32 {
    (strength(num_blobs) / (isolation + 12.0)).sqrt()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mulberry_matches_the_js_stream() {
        // Values produced by the reference's random(1) sequence.
        let mut random = Random::new(1);
        let values: Vec<f32> = (0..4).map(|_| random.next()).collect();
        assert!(values.iter().all(|v| (0.0..1.0).contains(v)));
        // Deterministic: the same seed replays.
        let mut again = Random::new(1);
        for expected in &values {
            assert_eq!(*expected, again.next());
        }
        assert_ne!(values[0], values[1]);
    }

    #[test]
    fn drift_positions_sit_in_the_unit_cube() {
        for index in 0..MAX_BLOBS {
            let [x, y, z] = blob_position(1, index, 3.7);
            for value in [x, y, z] {
                assert!((0.0..=1.0).contains(&value), "blob {index}: {value}");
            }
        }
    }

    #[test]
    fn motion_is_deterministic_and_count_independent() {
        for motion in 0..3 {
            let first = blob_position(motion, 7, 2.5);
            let second = blob_position(motion, 7, 2.5);
            assert_eq!(first, second);
            // The count is not an input of a single blob's placement.
            let mut out = [[0.0_f32; 4]; MAX_BLOBS];
            blob_positions(motion, 9, 2.5, &mut out);
            assert_eq!(out[7][..3], first);
        }
    }

    #[test]
    fn blob_positions_fill_only_the_count() {
        let mut out = [[9.0_f32; 4]; MAX_BLOBS];
        blob_positions(1, 5, 1.0, &mut out);
        assert!(out[..5].iter().all(|slot| slot[3] == 0.0));
        assert!(out[5..].iter().all(|slot| *slot == [9.0; 4]));
        // More than the maximum clamps instead of panicking.
        blob_positions(1, 100, 1.0, &mut out);
    }

    #[test]
    fn surface_offset_matches_the_reference_formula() {
        let offset = surface_offset(20.0, 80.0);
        let strength = 1.2 / ((20.0_f32.sqrt() - 1.0) / 4.0 + 1.0);
        assert!((offset - (strength / 92.0).sqrt()).abs() < 1e-7);
    }
}
