//! `2/fruit.js` — random, noise, and the peel: a surface torn into curved
//! shells. Each point belongs to the nearest of `count` centres spread over
//! the surface, measured with noise so the tears wander; triangles that
//! straddle a tear are cut along it, so the edges are smooth. Each piece is
//! pushed in along the normals for thickness, with walls along its torn edge.
//! `shell` runs from 1 on the outside to 0 on the inside; `home` is where the
//! vertex was on the whole shape, so patterns run on across the cracks.

#![forbid(unsafe_code)]

use std::collections::HashMap;

use super::geometry::{ShapeData, icosahedron_welded, smooth_normals};

/// One vertex of a peel piece / chip / flesh soup (`position`, `normal`,
/// `shell`, `home`, `piece`).
#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq, bytemuck::Pod, bytemuck::Zeroable)]
pub struct PeelVertex {
    pub position: [f32; 3],
    pub normal: [f32; 3],
    pub shell: f32,
    pub home: [f32; 3],
    pub piece: f32,
}

impl PeelVertex {
    /// GPU vertex layout: locations 0..3 (position, normal, shell, home) and
    /// 4 (piece id, from the piece storage buffer in the vertex shader).
    pub fn layout() -> wgpu::VertexBufferLayout<'static> {
        wgpu::VertexBufferLayout {
            array_stride: std::mem::size_of::<Self>() as u64,
            step_mode: wgpu::VertexStepMode::Vertex,
            attributes: &[
                wgpu::VertexAttribute {
                    format: wgpu::VertexFormat::Float32x3,
                    offset: 0,
                    shader_location: 0,
                },
                wgpu::VertexAttribute {
                    format: wgpu::VertexFormat::Float32x3,
                    offset: 12,
                    shader_location: 1,
                },
                wgpu::VertexAttribute {
                    format: wgpu::VertexFormat::Float32,
                    offset: 24,
                    shader_location: 2,
                },
                wgpu::VertexAttribute {
                    format: wgpu::VertexFormat::Float32x3,
                    offset: 28,
                    shader_location: 3,
                },
                wgpu::VertexAttribute {
                    format: wgpu::VertexFormat::Float32,
                    offset: 40,
                    shader_location: 4,
                },
            ],
        }
    }
}

/// A torn piece: soup centred on `centre`, plus its tear points.
#[derive(Clone, Debug)]
pub struct PeelPiece {
    pub vertices: Vec<PeelVertex>,
    pub centre: [f32; 3],
    pub direction: [f32; 3],
    pub tear: Vec<([f32; 3], [f32; 3])>,
}

/// `fruit.js: mulberry32`. The integer ops are exact in i32; `next_f64`
/// returns the same `u32 / 2^32` value JS produces.
#[derive(Clone, Debug)]
pub struct Mulberry32 {
    state: i32,
}

impl Mulberry32 {
    pub fn new(seed: i32) -> Self {
        Self { state: seed }
    }
    pub fn next_f64(&mut self) -> f64 {
        self.state = self.state.wrapping_add(0x6d2b79f5);
        let a = self.state;
        let mut t = (a ^ ((a as u32) >> 15) as i32).wrapping_mul(a | 1);
        t = t.wrapping_add((t ^ ((t as u32) >> 7) as i32).wrapping_mul(t | 61)) ^ t;
        ((t ^ ((t as u32) >> 14) as i32) as u32) as f64 / 4294967296.0
    }
    pub fn next_f32(&mut self) -> f32 {
        self.next_f64() as f32
    }
}

/// `fruit.js: hash3`.
pub fn hash3(x: i32, y: i32, z: i32) -> f32 {
    let mut h = x
        .wrapping_mul(374761393)
        .wrapping_add(y.wrapping_mul(668265263))
        .wrapping_add(z.wrapping_mul(1274126177));
    h = (h ^ ((h as u32) >> 13) as i32).wrapping_mul(1274126177);
    ((h ^ ((h as u32) >> 16) as i32) as u32) as f32 / 4294967296.0
}

/// `fruit.js: noise3` — value noise in [-1, 1].
pub fn noise3(x: f32, y: f32, z: f32) -> f32 {
    let (ix, iy, iz) = (x.floor() as i32, y.floor() as i32, z.floor() as i32);
    let (fx, fy, fz) = (x - ix as f32, y - iy as f32, z - iz as f32);
    let s = |t: f32| t * t * (3.0 - 2.0 * t);
    let (ux, uy, uz) = (s(fx), s(fy), s(fz));
    let l = |a: f32, b: f32, t: f32| a + (b - a) * t;
    let c = |dx: i32, dy: i32, dz: i32| hash3(ix + dx, iy + dy, iz + dz);
    l(
        l(
            l(c(0, 0, 0), c(1, 0, 0), ux),
            l(c(0, 1, 0), c(1, 1, 0), ux),
            uy,
        ),
        l(
            l(c(0, 0, 1), c(1, 0, 1), ux),
            l(c(0, 1, 1), c(1, 1, 1), ux),
            uy,
        ),
        uz,
    ) * 2.0
        - 1.0
}

fn normalize(v: [f32; 3]) -> [f32; 3] {
    let len = (v[0] * v[0] + v[1] * v[1] + v[2] * v[2]).sqrt();
    if len > 0.0 {
        [v[0] / len, v[1] / len, v[2] / len]
    } else {
        [0.0; 3]
    }
}

fn sub(a: [f32; 3], b: [f32; 3]) -> [f32; 3] {
    [a[0] - b[0], a[1] - b[1], a[2] - b[2]]
}

fn add(a: [f32; 3], b: [f32; 3]) -> [f32; 3] {
    [a[0] + b[0], a[1] + b[1], a[2] + b[2]]
}

fn scale(v: [f32; 3], s: f32) -> [f32; 3] {
    [v[0] * s, v[1] * s, v[2] * s]
}

fn dot(a: [f32; 3], b: [f32; 3]) -> f32 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}

fn cross(a: [f32; 3], b: [f32; 3]) -> [f32; 3] {
    [
        a[1] * b[2] - a[2] * b[1],
        a[2] * b[0] - a[0] * b[2],
        a[0] * b[1] - a[1] * b[0],
    ]
}

/// `fruit.js: randomDirection`.
pub fn random_direction(rand: &mut Mulberry32) -> [f32; 3] {
    let z = rand.next_f64() as f32 * 2.0 - 1.0;
    let a = rand.next_f64() as f32 * std::f32::consts::TAU;
    let r = (1.0 - z * z).max(0.0).sqrt();
    [a.cos() * r, a.sin() * r, z]
}

/// A shape vertex as the peel carries it (`{p, n, room}`).
#[derive(Clone, Copy, Debug)]
struct PeelIn {
    p: [f32; 3],
    n: [f32; 3],
    room: f32,
}

/// `fruit.js: peelPieces`. `warp` is `fracture.warp` (default 0.22);
/// `stretch` < 1 draws pieces into splinters pointing away from `impact`.
#[allow(clippy::too_many_arguments)]
pub fn peel_pieces(
    seed: i32,
    count: usize,
    shape: &ShapeData,
    thickness: f32,
    warp: Option<f32>,
    stretch: f32,
    impact: Option<[f32; 3]>,
) -> Vec<PeelPiece> {
    let wander = warp.unwrap_or(0.22);
    let mut rand = Mulberry32::new(seed);
    // Centres spread evenly: the farthest of a few random candidates each time.
    let candidates: Vec<[f32; 3]> = (0..count * 12).map(|_| shape.sample(&mut rand).0).collect();
    let mut centres = vec![candidates[0]];
    let dist2 = |a: [f32; 3], b: [f32; 3]| {
        let d = sub(a, b);
        dot(d, d)
    };
    let mut nearest: Vec<f32> = candidates.iter().map(|c| dist2(*c, centres[0])).collect();
    while centres.len() < count {
        let mut best = 0usize;
        for i in 1..candidates.len() {
            if nearest[i] > nearest[best] {
                best = i;
            }
        }
        centres.push(candidates[best]);
        for i in 0..candidates.len() {
            nearest[i] = nearest[i].min(dist2(candidates[i], candidates[best]));
        }
    }

    let warp_fn = |p: [f32; 3]| -> [f32; 3] {
        [
            p[0] + noise3(p[0] * 4.0 + 11.0, p[1] * 4.0, p[2] * 4.0) * wander,
            p[1] + noise3(p[0] * 4.0, p[1] * 4.0 + 23.0, p[2] * 4.0) * wander,
            p[2] + noise3(p[0] * 4.0, p[1] * 4.0, p[2] * 4.0 + 37.0) * wander,
        ]
    };
    // Distance with the part along each centre's way out from the impact
    // shrunk, so cells run long that way.
    let outward: Vec<Option<[f32; 3]>> = centres
        .iter()
        .map(|c| impact.map(|im| normalize(sub(*c, im))))
        .collect();
    let squeeze = 1.0 - stretch * stretch;
    let distance = |q: [f32; 3], k: usize| -> f32 {
        let d = sub(q, centres[k]);
        let d2 = dot(d, d);
        match outward[k] {
            None => d2,
            Some(out) => {
                let along = dot(d, out);
                d2 - squeeze * along * along
            }
        }
    };
    let score = |p: [f32; 3], k: usize| -distance(warp_fn(p), k);
    let owner = |p: [f32; 3]| -> usize {
        let q = warp_fn(p);
        let mut best = 0usize;
        let mut bd = f32::INFINITY;
        for (k, _) in centres.iter().enumerate() {
            let d = distance(q, k);
            if d < bd {
                bd = d;
                best = k;
            }
        }
        best
    };
    let key = |v: &PeelIn| -> (i64, i64, i64) {
        (
            (v.p[0] * 1e5).round() as i64,
            (v.p[1] * 1e5).round() as i64,
            (v.p[2] * 1e5).round() as i64,
        )
    };
    // Where the tear between pieces a and b crosses an edge, computed the
    // same way from either side (canonical endpoint order by key).
    let crossing = |u: &PeelIn, v: &PeelIn, a: usize, b: usize| -> PeelIn {
        let (p, q) = if key(u) < key(v) { (u, v) } else { (v, u) };
        let fp = score(p.p, a) - score(p.p, b);
        let fq = score(q.p, a) - score(q.p, b);
        let t = fp / (fp - fq);
        let lerp3 = |x: [f32; 3], y: [f32; 3]| {
            [
                x[0] + (y[0] - x[0]) * t,
                x[1] + (y[1] - x[1]) * t,
                x[2] + (y[2] - x[2]) * t,
            ]
        };
        PeelIn {
            p: lerp3(p.p, q.p),
            n: normalize(lerp3(p.n, q.n)),
            room: p.room + (q.room - p.room) * t,
        }
    };

    let vertices: Vec<PeelIn> = shape
        .positions
        .iter()
        .zip(&shape.normals)
        .zip(&shape.room)
        .map(|((p, n), room)| PeelIn {
            p: *p,
            n: *n,
            room: *room,
        })
        .collect();
    let owners: Vec<usize> = vertices.iter().map(|v| owner(v.p)).collect();

    let mut polygons: Vec<Vec<Vec<PeelIn>>> = centres.iter().map(|_| Vec::new()).collect();
    for tri_idx in shape.indices.as_chunks::<3>().0 {
        let tri: Vec<PeelIn> = tri_idx.iter().map(|&i| vertices[i as usize]).collect();
        let o = [
            owners[tri_idx[0] as usize],
            owners[tri_idx[1] as usize],
            owners[tri_idx[2] as usize],
        ];
        let mut distinct: Vec<usize> = Vec::new();
        for v in o {
            if !distinct.contains(&v) {
                distinct.push(v);
            }
        }
        if distinct.len() == 1 {
            polygons[o[0]].push(tri);
        } else if distinct.len() == 2 {
            let (a, b) = (distinct[0], distinct[1]);
            let f: [f32; 3] = [
                score(tri[0].p, a) - score(tri[0].p, b),
                score(tri[1].p, a) - score(tri[1].p, b),
                score(tri[2].p, a) - score(tri[2].p, b),
            ];
            for (cell, sign) in [(a, 1.0f32), (b, -1.0f32)] {
                let mut poly: Vec<PeelIn> = Vec::new();
                for e in 0..3 {
                    let u = &tri[e];
                    let v = &tri[(e + 1) % 3];
                    let fu = f[e] * sign;
                    let fv = f[(e + 1) % 3] * sign;
                    if fu >= 0.0 {
                        poly.push(*u);
                    }
                    if (fu >= 0.0) != (fv >= 0.0) {
                        poly.push(crossing(u, v, a, b));
                    }
                }
                if poly.len() >= 3 {
                    polygons[cell].push(poly);
                }
            }
        } else {
            // Three pieces meet: the whole triangle goes to whichever owns its middle.
            let mid = scale(add(add(tri[0].p, tri[1].p), tri[2].p), 1.0 / 3.0);
            polygons[owner(mid)].push(tri);
        }
    }

    let mut pieces: Vec<PeelPiece> = Vec::new();
    for polys in &polygons {
        if let Some(piece) = peel_one(polys, thickness) {
            pieces.push(piece);
        }
    }
    pieces
}

/// The inner `peel(polys)` of `peelSteps`.
fn peel_one(polys: &[Vec<PeelIn>], thickness: f32) -> Option<PeelPiece> {
    if polys.is_empty() {
        return None;
    }
    let mut positions: Vec<[f32; 3]> = Vec::new();
    let mut normals: Vec<[f32; 3]> = Vec::new();
    let mut shells: Vec<f32> = Vec::new();
    let mut facing = [0.0f32; 3];
    let inner = |v: &PeelIn| -> [f32; 3] {
        let d = thickness.min(v.room);
        [
            v.p[0] - v.n[0] * d,
            v.p[1] - v.n[1] * d,
            v.p[2] - v.n[2] * d,
        ]
    };
    let push = |p: [f32; 3],
                n: [f32; 3],
                sh: f32,
                positions: &mut Vec<[f32; 3]>,
                normals: &mut Vec<[f32; 3]>,
                shells: &mut Vec<f32>| {
        positions.push(p);
        normals.push(n);
        shells.push(sh);
    };
    // Edge -> (first-seen a, b, count), keyed by the sorted endpoint keys.
    let key_of = |p: [f32; 3]| -> (i64, i64, i64) {
        (
            (p[0] * 1e5).round() as i64,
            (p[1] * 1e5).round() as i64,
            (p[2] * 1e5).round() as i64,
        )
    };
    type EdgeKey = ((i64, i64, i64), (i64, i64, i64));
    let mut edges: HashMap<EdgeKey, (PeelIn, PeelIn, usize)> = HashMap::new();
    let mut edge_order: Vec<EdgeKey> = Vec::new();

    for poly in polys {
        for i in 1..poly.len().saturating_sub(1) {
            let tri = [poly[0], poly[i], poly[i + 1]];
            for v in &tri {
                push(v.p, v.n, 1.0, &mut positions, &mut normals, &mut shells);
                facing = add(facing, v.n);
            }
            for v in [tri[0], tri[2], tri[1]] {
                push(
                    inner(&v),
                    [-v.n[0], -v.n[1], -v.n[2]],
                    0.0,
                    &mut positions,
                    &mut normals,
                    &mut shells,
                );
            }
        }
        for e in 0..poly.len() {
            let a = poly[e];
            let b = poly[(e + 1) % poly.len()];
            let (ka, kb) = (key_of(a.p), key_of(b.p));
            let id = if ka < kb { (ka, kb) } else { (kb, ka) };
            match edges.get_mut(&id) {
                Some(seen) => seen.2 += 1,
                None => {
                    edges.insert(id, (a, b, 1));
                    edge_order.push(id);
                }
            }
        }
    }

    // Walls along the torn edge: edges used by one polygon only.
    let mut tear: Vec<([f32; 3], [f32; 3])> = Vec::new();
    for id in &edge_order {
        let (a, b, count) = edges[id];
        if count != 1 {
            continue;
        }
        tear.push((scale(add(a.p, b.p), 0.5), normalize(add(a.n, b.n))));
        let n = normalize(cross(sub(b.p, a.p), add(a.n, b.n)));
        push(a.p, n, 1.0, &mut positions, &mut normals, &mut shells);
        push(inner(&b), n, 0.0, &mut positions, &mut normals, &mut shells);
        push(b.p, n, 1.0, &mut positions, &mut normals, &mut shells);
        push(a.p, n, 1.0, &mut positions, &mut normals, &mut shells);
        push(inner(&a), n, 0.0, &mut positions, &mut normals, &mut shells);
        push(inner(&b), n, 0.0, &mut positions, &mut normals, &mut shells);
    }

    // Where each vertex was on the whole shape, so patterns run on across the cracks.
    let home = positions.clone();
    // Centred on the piece, which turns about its middle.
    let mut centre = [0.0f32; 3];
    for p in &positions {
        centre = add(centre, *p);
    }
    centre = scale(centre, 1.0 / positions.len() as f32);
    for p in positions.iter_mut() {
        *p = sub(*p, centre);
    }
    let vertices: Vec<PeelVertex> = (0..positions.len())
        .map(|i| PeelVertex {
            position: positions[i],
            normal: normals[i],
            shell: shells[i],
            home: home[i],
            piece: 0.0,
        })
        .collect();
    // Flies out along the way it faced, leaning away from the middle.
    let direction = normalize(add(normalize(facing), scale(normalize(centre), 0.5)));
    Some(PeelPiece {
        vertices,
        centre,
        direction,
        tear,
    })
}

// ---------------------------------------------------------------------------
// Flesh / sac / chip geometries.

fn soup_from_welded(
    positions: &[[f32; 3]],
    normals: &[[f32; 3]],
    indices: &[u32],
) -> Vec<PeelVertex> {
    indices
        .iter()
        .map(|&i| PeelVertex {
            position: positions[i as usize],
            normal: normals[i as usize],
            shell: 1.0,
            home: positions[i as usize],
            piece: 0.0,
        })
        .collect()
}

/// `fruit.js: fleshGeometry(seed)` — lumpy icosphere, detail 4.
pub fn flesh_geometry(seed: i32) -> Vec<PeelVertex> {
    let (mut positions, _, indices) = icosahedron_welded(1.0, 4);
    let o = seed as f32 * 7.31;
    for p in positions.iter_mut() {
        let n = noise3(p[0] * 1.6 + o, p[1] * 1.6, p[2] * 1.6) * 0.35
            + noise3(p[0] * 4.0 + o, p[1] * 4.0, p[2] * 4.0) * 0.1;
        let s = 1.0 + n;
        *p = [p[0] * s, p[1] * s, p[2] * s];
    }
    let normals = smooth_normals(&positions, &indices);
    soup_from_welded(&positions, &normals, &indices)
}

/// `fruit.js: sacGeometry` — a juice sac: a spindle, pointed at both ends.
pub fn sac_geometry() -> Vec<PeelVertex> {
    let (mut positions, _, indices) = icosahedron_welded(1.0, 2);
    for p in positions.iter_mut() {
        let z = p[2];
        let taper = (1.0 - z * z).max(0.0).sqrt() * (1.0 - 0.4 * z.abs());
        let r = (p[0] * p[0] + p[1] * p[1]).sqrt();
        let r = if r == 0.0 { 1.0 } else { r };
        *p = [(p[0] / r) * taper, (p[1] / r) * taper, z];
    }
    let normals = smooth_normals(&positions, &indices);
    soup_from_welded(&positions, &normals, &indices)
}

/// `fruit.js: chipGeometry(seed, sides)` — a thin irregular slab; top
/// (shell 1) is the outer layer, bottom (0) the inner.
pub fn chip_geometry(seed: i32, sides: usize) -> Vec<PeelVertex> {
    let mut rand = Mulberry32::new(seed);
    let mut ring: Vec<[f32; 2]> = Vec::with_capacity(sides);
    for i in 0..sides {
        let a = ((i as f32 + (rand.next_f64() as f32 - 0.5) * 0.6) / sides as f32)
            * std::f32::consts::TAU;
        let r = 0.6 + 0.5 * rand.next_f64() as f32;
        ring.push([a.cos() * r, a.sin() * r]);
    }
    let h = 0.12 + 0.1 * rand.next_f64() as f32;
    let mut out: Vec<PeelVertex> = Vec::new();
    let tri = |a: [f32; 3], b: [f32; 3], c: [f32; 3], sh: [f32; 3], out: &mut Vec<PeelVertex>| {
        let ab = sub(b, a);
        let ac = sub(c, a);
        let n = normalize(cross(ab, ac));
        for (p, s) in [(a, sh[0]), (b, sh[1]), (c, sh[2])] {
            out.push(PeelVertex {
                position: p,
                normal: n,
                shell: s,
                home: p,
                piece: 0.0,
            });
        }
    };
    for i in 1..sides.saturating_sub(1) {
        tri(
            [ring[0][0], ring[0][1], h],
            [ring[i][0], ring[i][1], h],
            [ring[i + 1][0], ring[i + 1][1], h],
            [1.0, 1.0, 1.0],
            &mut out,
        );
        tri(
            [ring[0][0], ring[0][1], -h],
            [ring[i + 1][0], ring[i + 1][1], -h],
            [ring[i][0], ring[i][1], -h],
            [0.0, 0.0, 0.0],
            &mut out,
        );
    }
    for i in 0..sides {
        let a = ring[i];
        let b = ring[(i + 1) % sides];
        tri(
            [a[0], a[1], h],
            [a[0], a[1], -h],
            [b[0], b[1], -h],
            [1.0, 0.0, 0.0],
            &mut out,
        );
        tri(
            [a[0], a[1], h],
            [b[0], b[1], -h],
            [b[0], b[1], h],
            [1.0, 0.0, 1.0],
            &mut out,
        );
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::point10::scenes::shatter::geometry::build_sphere_detail;

    #[test]
    fn mulberry32_matches_js_sequence() {
        // Golden values from the JS mulberry32 (integer ops are exact in i32):
        // seed 1 -> 0.6270739405881613, 0.002735721180215478, ...
        let mut rand = Mulberry32::new(1);
        let first: Vec<f32> = (0..5).map(|_| rand.next_f32()).collect();
        let expected: [f32; 5] = [
            0.6270739405881613_f64 as f32,
            0.002735721180215478_f64 as f32,
            0.5274470399599522_f64 as f32,
            0.9810509674716741_f64 as f32,
            0.9683778982143849_f64 as f32,
        ];
        for (got, want) in first.iter().zip(expected) {
            assert!((got - want).abs() < 1e-6, "{got} != {want}");
        }
        let mut rand = Mulberry32::new(12345);
        assert!((rand.next_f32() - 0.9797282677609473_f64 as f32).abs() < 1e-6);
    }

    #[test]
    fn noise3_matches_js_value_noise() {
        // Golden values computed from the JS hash3/noise3 definitions.
        assert!((noise3(0.5, 0.5, 0.5) - 0.06680146).abs() < 1e-6);
        assert!((noise3(1.0, 2.0, 3.0) - 0.18644399).abs() < 1e-6);
        assert!((noise3(-3.7, 0.25, 10.9) - (-0.16984325)).abs() < 1e-6);
        for i in 0..50 {
            let v = noise3(i as f32 * 0.37, i as f32 * -0.11, i as f32 * 0.91);
            assert!((-1.0..=1.0).contains(&v), "{v}");
        }
    }

    #[test]
    fn random_direction_is_unit_and_matches_js() {
        let mut rand = Mulberry32::new(7);
        let d = random_direction(&mut rand);
        let len = (d[0] * d[0] + d[1] * d[1] + d[2] * d[2]).sqrt();
        assert!((len - 1.0).abs() < 1e-6, "{len}");
        // JS with seed 7: z = r()*2-1, a = r()*2PI from the same stream.
        assert!(
            (d[0] - 0.19901197226205614_f64 as f32).abs() < 1e-5,
            "{d:?}"
        );
        assert!(
            (d[1] - 0.08164093656357634_f64 as f32).abs() < 1e-5,
            "{d:?}"
        );
        assert!(
            (d[2] - (-0.9765904936939478_f64 as f32)).abs() < 1e-5,
            "{d:?}"
        );
    }

    #[test]
    fn peel_of_sphere_yields_pieces_with_shell_range_on_the_shape() {
        // `shell` subject: 70 pieces, thickness 0.07, default warp 0.22. The
        // shipped sphere is detail 40; a detail-12 sphere exercises the same
        // code path fast (the shapes differ only in tessellation).
        let shape = build_sphere_detail(12);
        let pieces = peel_pieces(1, 70, &shape, 0.07, None, 1.0, None);
        assert!(pieces.len() > 50, "peel returned {} pieces", pieces.len());
        assert!(pieces.len() <= 70);
        let mut total = 0usize;
        for piece in &pieces {
            assert!(!piece.vertices.is_empty());
            total += piece.vertices.len();
            for v in &piece.vertices {
                assert!((0.0..=1.0).contains(&v.shell), "shell {}", v.shell);
                // home is where the vertex was on the whole shape: outer verts
                // (shell 1) sit on the unit sphere (up to chord sagitta at
                // crossings); inner verts (shell 0) are pushed in by the
                // 0.07 thickness, so their home radius is ~0.93.
                let r =
                    (v.home[0] * v.home[0] + v.home[1] * v.home[1] + v.home[2] * v.home[2]).sqrt();
                if v.shell == 1.0 {
                    assert!((0.998..=1.0001).contains(&r), "outer home radius {r}");
                } else {
                    assert!((0.90..=0.96).contains(&r), "inner home radius {r}");
                }
            }
        }
        assert!(total > 6_000, "outer+inner+walls soup: {total}");
    }

    #[test]
    fn peel_at_full_detail_keeps_every_piece() {
        // The shipped sphere (detail 40) under the default subject keeps all
        // 70 pieces: every centre owns surface.
        let shape = crate::point10::scenes::shatter::geometry::build_sphere(1);
        let pieces = peel_pieces(1, 70, &shape, 0.07, None, 1.0, None);
        assert_eq!(pieces.len(), 70);
    }

    #[test]
    fn peel_is_deterministic_for_a_seed() {
        let shape = build_sphere_detail(6);
        let a = peel_pieces(42, 12, &shape, 0.07, None, 1.0, None);
        let b = peel_pieces(42, 12, &shape, 0.07, None, 1.0, None);
        assert_eq!(a.len(), b.len());
        for (pa, pb) in a.iter().zip(&b) {
            assert_eq!(pa.centre, pb.centre);
            assert_eq!(pa.vertices.len(), pb.vertices.len());
            assert_eq!(pa.vertices[0].position, pb.vertices[0].position);
        }
        let c = peel_pieces(43, 12, &shape, 0.07, None, 1.0, None);
        assert_ne!(a[0].centre, c[0].centre);
    }

    #[test]
    fn peel_piece_centre_is_the_vertex_mean() {
        // `peel()`: centre = mean of the (home-frame) soup positions; the
        // stored positions are centred, so position+centre lands back on the
        // home sphere after the thickness offset for outer verts (shell=1).
        let shape = build_sphere_detail(6);
        let pieces = peel_pieces(5, 8, &shape, 0.07, None, 1.0, None);
        for piece in &pieces {
            for v in &piece.vertices {
                if v.shell == 1.0 {
                    let home = add(v.position, piece.centre);
                    assert!(
                        (home[0] - v.home[0]).abs() < 1e-5
                            && (home[1] - v.home[1]).abs() < 1e-5
                            && (home[2] - v.home[2]).abs() < 1e-5,
                        "{home:?} vs {:?}",
                        v.home
                    );
                }
            }
        }
    }

    #[test]
    fn chip_geometry_has_top_bottom_and_walls() {
        // chipGeometry(seed, sides): (sides-2) fans x2 + sides x2 wall tris.
        let chip = chip_geometry(7, 3);
        let tris = chip.len() / 3;
        assert_eq!(tris, 8, "8 triangles = 24 vertices");
        assert!(chip.iter().any(|v| v.shell == 1.0));
        assert!(chip.iter().any(|v| v.shell == 0.0));
        // home == position for chips (fruit.js copies P into home).
        for v in &chip {
            assert_eq!(v.home, v.position);
        }
    }

    #[test]
    fn flesh_and_sac_are_closed_soups() {
        let flesh = flesh_geometry(1);
        assert_eq!(flesh.len() % 3, 0);
        // Icosahedron(1, 4): 20 * 5^2 triangles = 1500 soup vertices.
        assert_eq!(flesh.len(), 1500, "icosphere detail 4 soup");
        let sac = sac_geometry();
        assert_eq!(sac.len() % 3, 0);
        // Sac spindle is pointed at both z ends: max |z| <= 1, radius -> 0 at poles.
        let max_z = sac
            .iter()
            .map(|v| v.position[2].abs())
            .fold(0.0f32, f32::max);
        assert!(max_z <= 1.0 + 1e-6, "{max_z}");
    }
}
