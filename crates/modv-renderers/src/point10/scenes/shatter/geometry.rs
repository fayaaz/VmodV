//! `2/shapes.js` — the objects that burst: evenly tessellated surfaces about
//! the size of a unit sphere, with smooth normals. The icosphere subdivision
//! (`PolyhedronGeometry.subdivideFace`), the `mergeVertices` weld hash
//! (tolerance 1e-4, `trunc(v * 10^4 + 0.5)` per component) and the box/torus
//! generators follow three.js r187 exactly, so the triangle order the
//! area-weighted sampler walks matches upstream's.

#![forbid(unsafe_code)]

use std::collections::HashMap;

use super::peel::Mulberry32;

/// A shape's surface: welded positions/normals, triangles, per-vertex room
/// (`shapes.js: loadShape` result).
#[derive(Clone, Debug)]
pub struct ShapeData {
    pub positions: Vec<[f32; 3]>,
    pub normals: Vec<[f32; 3]>,
    pub indices: Vec<u32>,
    /// How far inside the surface there is room for filling (`room`).
    pub room: Vec<f32>,
    pub depth: f32,
    /// Cumulative triangle areas (`area`), for the sampler's binary search.
    pub areas: Vec<f64>,
    pub total_area: f64,
}

impl ShapeData {
    /// `sample(rand, p, n)`: a random point on the surface and its normal.
    pub fn sample(&self, rand: &mut Mulberry32) -> ([f32; 3], [f32; 3]) {
        let x = rand.next_f64() * self.total_area;
        let (mut lo, mut hi) = (0usize, self.areas.len() - 1);
        while lo < hi {
            let mid = (lo + hi) >> 1;
            if self.areas[mid] < x {
                lo = mid + 1;
            } else {
                hi = mid;
            }
        }
        let mut u = rand.next_f64();
        let mut v = rand.next_f64();
        if u + v > 1.0 {
            u = 1.0 - u;
            v = 1.0 - v;
        }
        let w = 1.0 - u - v;
        let (i, j, k) = (
            self.indices[lo * 3] as usize,
            self.indices[lo * 3 + 1] as usize,
            self.indices[lo * 3 + 2] as usize,
        );
        let mix3 = |a: &[f32; 3], b: &[f32; 3], c: &[f32; 3]| {
            [
                (a[0] as f64 * w + b[0] as f64 * u + c[0] as f64 * v) as f32,
                (a[1] as f64 * w + b[1] as f64 * u + c[1] as f64 * v) as f32,
                (a[2] as f64 * w + b[2] as f64 * u + c[2] as f64 * v) as f32,
            ]
        };
        let p = mix3(&self.positions[i], &self.positions[j], &self.positions[k]);
        let n = normalize(mix3(&self.normals[i], &self.normals[j], &self.normals[k]));
        (p, n)
    }
    pub fn vertex_count(&self) -> usize {
        self.positions.len()
    }
    pub fn face_count(&self) -> usize {
        self.indices.len() / 3
    }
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

fn cross(a: [f32; 3], b: [f32; 3]) -> [f32; 3] {
    [
        a[1] * b[2] - a[2] * b[1],
        a[2] * b[0] - a[0] * b[2],
        a[0] * b[1] - a[1] * b[0],
    ]
}

/// Finish a welded shape: cumulative areas and (for thin shapes) room.
fn finish(
    mut positions: Vec<[f32; 3]>,
    normals: Vec<[f32; 3]>,
    indices: Vec<u32>,
    depth: f32,
    thin: bool,
) -> ShapeData {
    let mut areas = Vec::with_capacity(indices.len() / 3);
    let mut total = 0.0f64;
    for t in indices.as_chunks::<3>().0 {
        let a = positions[t[0] as usize];
        let b = sub(positions[t[1] as usize], a);
        let c = sub(positions[t[2] as usize], a);
        let cr = cross(b, c);
        total += ((cr[0] as f64) * (cr[0] as f64)
            + (cr[1] as f64) * (cr[1] as f64)
            + (cr[2] as f64) * (cr[2] as f64))
            .sqrt()
            * 0.5;
        areas.push(total);
    }
    let room = if thin {
        room_inside(&positions, &normals)
    } else {
        vec![1000.0; positions.len()]
    };
    // `loadShape` keeps the declared order; positions are already final.
    let _ = &mut positions;
    ShapeData {
        positions,
        normals,
        indices,
        room,
        depth,
        areas: areas.clone(),
        total_area: total,
    }
}

/// `mergeVertices` weld: hash `trunc(v * 10^4 + 0.5)` over the given
/// attributes (vectors of components), first occurrence wins, triangle order
/// preserved.
fn weld(
    soup: &[[f32; 3]],
    with_normals: bool,
    normals_soup: Option<&[[f32; 3]]>,
) -> (Vec<[f32; 3]>, Vec<[f32; 3]>, Vec<u32>) {
    let hash1 = |v: f32| -> i64 { (v * 10_000.0 + 0.5) as i64 };
    let mut lookup: HashMap<(i64, i64, i64, i64, i64, i64), u32> = HashMap::new();
    let mut positions: Vec<[f32; 3]> = Vec::new();
    let mut normals: Vec<[f32; 3]> = Vec::new();
    let mut indices: Vec<u32> = Vec::with_capacity(soup.len());
    for (idx, p) in soup.iter().enumerate() {
        let n = normals_soup.map(|ns| ns[idx]).unwrap_or(*p);
        let key = if with_normals {
            (
                hash1(p[0]),
                hash1(p[1]),
                hash1(p[2]),
                hash1(n[0]),
                hash1(n[1]),
                hash1(n[2]),
            )
        } else {
            (hash1(p[0]), hash1(p[1]), hash1(p[2]), 0, 0, 0)
        };
        let id = *lookup.entry(key).or_insert_with(|| {
            positions.push(*p);
            normals.push(n);
            (positions.len() - 1) as u32
        });
        indices.push(id);
    }
    (positions, normals, indices)
}

/// `PolyhedronGeometry` subdivision + `applyRadius`, as a triangle soup.
fn polyhedron_soup(
    vertices: &[[f32; 3]],
    faces: &[[u32; 3]],
    radius: f32,
    detail: usize,
) -> Vec<[f32; 3]> {
    let mut out: Vec<[f32; 3]> = Vec::new();
    let cols = detail + 1;
    for face in faces {
        let (a, b, c) = (
            vertices[face[0] as usize],
            vertices[face[1] as usize],
            vertices[face[2] as usize],
        );
        let lerp = |x: [f32; 3], y: [f32; 3], t: f32| {
            [
                x[0] + (y[0] - x[0]) * t,
                x[1] + (y[1] - x[1]) * t,
                x[2] + (y[2] - x[2]) * t,
            ]
        };
        // v[i][j] grid, exactly as subdivideFace builds it.
        let mut v: Vec<Vec<[f32; 3]>> = Vec::with_capacity(cols + 1);
        for i in 0..=cols {
            let aj = lerp(a, c, i as f32 / cols as f32);
            let bj = lerp(b, c, i as f32 / cols as f32);
            let rows = cols - i;
            let mut row = Vec::with_capacity(rows + 1);
            for j in 0..=rows {
                if j == 0 && i == cols {
                    row.push(aj);
                } else {
                    row.push(lerp(aj, bj, j as f32 / rows as f32));
                }
            }
            v.push(row);
        }
        for i in 0..cols {
            for j in 0..(2 * (cols - i) - 1) {
                let k = j / 2;
                if j % 2 == 0 {
                    out.push(v[i][k + 1]);
                    out.push(v[i + 1][k]);
                    out.push(v[i][k]);
                } else {
                    out.push(v[i][k + 1]);
                    out.push(v[i + 1][k + 1]);
                    out.push(v[i + 1][k]);
                }
            }
        }
    }
    // applyRadius
    out.iter_mut().for_each(|p| {
        *p = {
            let n = normalize(*p);
            [n[0] * radius, n[1] * radius, n[2] * radius]
        }
    });
    out
}

fn icosa_vertices() -> [[f32; 3]; 12] {
    let t = (1.0 + 5.0f32.sqrt()) / 2.0;
    [
        [-1.0, t, 0.0],
        [1.0, t, 0.0],
        [-1.0, -t, 0.0],
        [1.0, -t, 0.0],
        [0.0, -1.0, t],
        [0.0, 1.0, t],
        [0.0, -1.0, -t],
        [0.0, 1.0, -t],
        [t, 0.0, -1.0],
        [t, 0.0, 1.0],
        [-t, 0.0, -1.0],
        [-t, 0.0, 1.0],
    ]
}
const ICOSA_FACES: [[u32; 3]; 20] = [
    [0, 11, 5],
    [0, 5, 1],
    [0, 1, 7],
    [0, 7, 10],
    [0, 10, 11],
    [1, 5, 9],
    [5, 11, 4],
    [11, 10, 2],
    [10, 7, 6],
    [7, 1, 8],
    [3, 9, 4],
    [3, 4, 2],
    [3, 2, 6],
    [3, 6, 8],
    [3, 8, 9],
    [4, 9, 5],
    [2, 4, 11],
    [6, 2, 10],
    [8, 6, 7],
    [9, 8, 1],
];

fn dodeca_vertices() -> [[f32; 3]; 20] {
    let t = (1.0 + 5.0f32.sqrt()) / 2.0;
    let r = 1.0 / t;
    [
        [-1.0, -1.0, -1.0],
        [-1.0, -1.0, 1.0],
        [-1.0, 1.0, -1.0],
        [-1.0, 1.0, 1.0],
        [1.0, -1.0, -1.0],
        [1.0, -1.0, 1.0],
        [1.0, 1.0, -1.0],
        [1.0, 1.0, 1.0],
        [0.0, -r, -t],
        [0.0, -r, t],
        [0.0, r, -t],
        [0.0, r, t],
        [-r, -t, 0.0],
        [-r, t, 0.0],
        [r, -t, 0.0],
        [r, t, 0.0],
        [-t, 0.0, -r],
        [t, 0.0, -r],
        [-t, 0.0, r],
        [t, 0.0, r],
    ]
}
const DODECA_FACES: [[u32; 3]; 36] = [
    [3, 11, 7],
    [3, 7, 15],
    [3, 15, 13],
    [7, 19, 17],
    [7, 17, 6],
    [7, 6, 15],
    [17, 4, 8],
    [17, 8, 10],
    [17, 10, 6],
    [8, 0, 16],
    [8, 16, 2],
    [8, 2, 10],
    [0, 12, 1],
    [0, 1, 18],
    [0, 18, 16],
    [6, 10, 2],
    [6, 2, 13],
    [6, 13, 15],
    [2, 16, 18],
    [2, 18, 3],
    [2, 3, 13],
    [18, 1, 9],
    [18, 9, 11],
    [18, 11, 3],
    [4, 14, 12],
    [4, 12, 0],
    [4, 0, 8],
    [11, 9, 5],
    [11, 5, 19],
    [11, 19, 7],
    [19, 5, 14],
    [19, 14, 4],
    [19, 4, 17],
    [1, 12, 14],
    [1, 14, 5],
    [1, 5, 9],
];

/// Welded `(positions, normals, indices)` of a three polyhedron at `detail`
/// (normals: the normalized position, as `normalizeNormals` leaves them).
pub fn icosahedron_welded(radius: f32, detail: usize) -> (Vec<[f32; 3]>, Vec<[f32; 3]>, Vec<u32>) {
    let soup = polyhedron_soup(&icosa_vertices(), &ICOSA_FACES, radius, detail);
    weld(&soup, true, None)
}

/// `shapes.js sphere(detail)`: mergeVertices(IcosahedronGeometry(1, 40*detail)).
pub fn build_sphere(detail: u32) -> ShapeData {
    build_sphere_detail((40 * detail) as usize)
}

/// The sphere shape at an explicit three.js subdivision `detail` (tests use
/// small details; the shipped sphere is detail 40).
pub fn build_sphere_detail(detail: usize) -> ShapeData {
    let (positions, normals, indices) = icosahedron_welded(1.0, detail);
    finish(positions, normals, indices, 0.75, false)
}

/// `TorusGeometry(0.7, 0.32, 96, 200)` then mergeVertices (uv deleted upstream,
/// so the weld sees position+normal only).
pub fn build_torus() -> ShapeData {
    let (radius, tube, radial, tubular) = (0.7f32, 0.32f32, 96usize, 200usize);
    let mut soup: Vec<[f32; 3]> = Vec::new();
    let mut normals_soup: Vec<[f32; 3]> = Vec::new();
    // three builds an indexed grid (radial+1) x (tubular+1); mergeVertices
    // walks the index buffer in order, so expand through the same indices.
    let mut grid_pos: Vec<[f32; 3]> = Vec::with_capacity((radial + 1) * (tubular + 1));
    let mut grid_norm: Vec<[f32; 3]> = Vec::with_capacity((radial + 1) * (tubular + 1));
    for j in 0..=radial {
        let v = j as f32 / radial as f32 * std::f32::consts::TAU;
        for i in 0..=tubular {
            let u = i as f32 / tubular as f32 * std::f32::consts::TAU;
            let vertex = [
                (radius + tube * v.cos()) * u.cos(),
                (radius + tube * v.cos()) * u.sin(),
                tube * v.sin(),
            ];
            let center = [radius * u.cos(), radius * u.sin(), 0.0];
            grid_pos.push(vertex);
            grid_norm.push(normalize(sub(vertex, center)));
        }
    }
    let idx = |j: usize, i: usize| (tubular + 1) * j + i;
    for j in 1..=radial {
        for i in 1..=tubular {
            let (a, b, c, d) = (idx(j, i - 1), idx(j - 1, i - 1), idx(j - 1, i), idx(j, i));
            for vi in [a, b, d, b, c, d] {
                soup.push(grid_pos[vi]);
                normals_soup.push(grid_norm[vi]);
            }
        }
    }
    let (positions, normals, indices) = weld(&soup, true, Some(&normals_soup));
    finish(positions, normals, indices, 0.22, false)
}

/// `BoxGeometry(2, 2, 2, 56, 56, 56)` soup positions in three's face order.
fn box_soup(segments: usize) -> Vec<[f32; 3]> {
    // (u, v, w, u_dir, v_dir, width, height, depth, gridX, gridY) per face.
    type BoxPlane = (usize, usize, usize, f32, f32, f32, f32, f32);
    let planes: [BoxPlane; 6] = [
        (2, 1, 0, -1.0, -1.0, 2.0, 2.0, 2.0), // px: buildPlane('z','y','x',-1,-1,depth,height, width)
        (2, 1, 0, 1.0, -1.0, 2.0, 2.0, -2.0), // nx
        (0, 2, 1, 1.0, 1.0, 2.0, 2.0, 2.0),   // py: ('x','z','y', 1, 1, width,depth, height)
        (0, 2, 1, 1.0, -1.0, 2.0, 2.0, -2.0), // ny
        (0, 1, 2, 1.0, -1.0, 2.0, 2.0, 2.0),  // pz: ('x','y','z', 1,-1, width,height, depth)
        (0, 1, 2, -1.0, -1.0, 2.0, 2.0, -2.0), // nz
    ];
    let mut soup: Vec<[f32; 3]> = Vec::new();
    let mut grid: Vec<[f32; 3]> = Vec::new();
    for &(u, v, w, u_dir, v_dir, width, height, depth) in &planes {
        grid.clear();
        let (seg_w, seg_h) = (width / segments as f32, height / segments as f32);
        for iy in 0..=segments {
            let y = iy as f32 * seg_h - height / 2.0;
            for ix in 0..=segments {
                let x = ix as f32 * seg_w - width / 2.0;
                let mut vector = [0.0f32; 3];
                vector[u] = x * u_dir;
                vector[v] = y * v_dir;
                vector[w] = depth / 2.0;
                grid.push(vector);
            }
        }
        let g1 = segments + 1;
        for iy in 0..segments {
            for ix in 0..segments {
                let a = ix + g1 * iy;
                let b = ix + g1 * (iy + 1);
                let c = (ix + 1) + g1 * (iy + 1);
                let d = (ix + 1) + g1 * iy;
                for vi in [a, b, d, b, c, d] {
                    soup.push(grid[vi]);
                }
            }
        }
    }
    soup
}

/// `shapes.js roundedCube(half=0.78, radius=0.26, segments=56)`.
pub fn build_rounded_cube() -> ShapeData {
    let (half, radius, segments) = (0.78f32, 0.26f32, 56usize);
    let soup = box_soup(segments);
    // mergeVertices with uv+normal deleted: weld by position only.
    let (welded, _, indices) = weld(&soup, false, None);
    let inner = half - radius;
    let mut positions = Vec::with_capacity(welded.len());
    let mut normals = Vec::with_capacity(welded.len());
    for p in &welded {
        let v = [p[0] * half, p[1] * half, p[2] * half];
        let c = [
            v[0].clamp(-inner, inner),
            v[1].clamp(-inner, inner),
            v[2].clamp(-inner, inner),
        ];
        let dir = normalize(sub(v, c));
        normals.push(dir);
        positions.push([
            c[0] + dir[0] * radius,
            c[1] + dir[1] * radius,
            c[2] + dir[2] * radius,
        ]);
    }
    finish(positions, normals, indices, 0.55, false)
}

/// `corners(geometry)`: unit vectors to a polyhedron's corners, in first-seen
/// order of the detail-0 soup.
fn corners(vertices: &[[f32; 3]], faces: &[[u32; 3]]) -> Vec<[f32; 3]> {
    let soup = polyhedron_soup(vertices, faces, 1.0, 0);
    let mut seen: Vec<(String, [f32; 3])> = Vec::new();
    for p in &soup {
        let n = normalize(*p);
        let key = format!("{:.4},{:.4},{:.4}", n[0], n[1], n[2]);
        if !seen.iter().any(|(k, _)| *k == key) {
            seen.push((key, n));
        }
    }
    seen.into_iter().map(|(_, n)| n).collect()
}

/// `smoothPolyhedron(faceNormals, k=32)` over the detail-1 sphere.
fn smooth_polyhedron(face_normals: &[[f32; 3]]) -> (Vec<[f32; 3]>, Vec<[f32; 3]>, Vec<u32>) {
    let (mut positions, mut normals, indices) = icosahedron_welded(1.0, 40);
    let k = 32.0f32;
    let mut max = 0.0f32;
    for (p, n_out) in positions.iter_mut().zip(normals.iter_mut()) {
        let u = normalize(*p);
        let mut sum = 0.0f32;
        let mut n = [0.0f32; 3];
        for f in face_normals {
            let d = (f[0] * u[0] + f[1] * u[1] + f[2] * u[2]).max(0.0);
            sum += d.powf(k);
            let w = d.powf(k - 1.0);
            n[0] += f[0] * w;
            n[1] += f[1] * w;
            n[2] += f[2] * w;
        }
        let scaled = 1.0 / sum.powf(1.0 / k);
        *p = [u[0] * scaled, u[1] * scaled, u[2] * scaled];
        max = max.max((p[0] * p[0] + p[1] * p[1] + p[2] * p[2]).sqrt());
        *n_out = normalize(n);
    }
    let s = 1.05 / max;
    for p in positions.iter_mut() {
        p[0] *= s;
        p[1] *= s;
        p[2] *= s;
    }
    (positions, normals, indices)
}

/// `icosahedron = () => smoothPolyhedron(corners(new DodecahedronGeometry(1, 0)))`.
pub fn build_icosahedron() -> ShapeData {
    let (positions, normals, indices) =
        smooth_polyhedron(&corners(&dodeca_vertices(), &DODECA_FACES));
    finish(positions, normals, indices, 0.65, false)
}

/// `dodecahedron = () => smoothPolyhedron(corners(new IcosahedronGeometry(1, 0)))`.
pub fn build_dodecahedron() -> ShapeData {
    let (positions, normals, indices) =
        smooth_polyhedron(&corners(&icosa_vertices(), &ICOSA_FACES));
    finish(positions, normals, indices, 0.7, false)
}

// ---------------------------------------------------------------------------
// Suzanne: `modules/suzanne/suzanneMesh.js` + `subdivide.js` (Loop), ported.

/// The upstream `assets/suzanne.obj`, embedded (MIT; see THIRD_PARTY_NOTICES).
pub const SUZANNE_OBJ: &str = include_str!("suzanne.obj");

/// `parseOBJ`: fan-triangulated soup, duplicate triangles and fins dropped.
fn parse_obj(text: &str) -> Vec<[f32; 3]> {
    let key = |p: &[f32; 3]| -> String {
        format!(
            "{},{},{}",
            (p[0] / 1e-5).round() as i64,
            (p[1] / 1e-5).round() as i64,
            (p[2] / 1e-5).round() as i64
        )
    };
    let mut verts: Vec<[f32; 3]> = Vec::new();
    let mut tris: Vec<([f32; 3], [f32; 3], [f32; 3])> = Vec::new();
    let mut tri_keys: Vec<[String; 3]> = Vec::new();
    for line in text.lines() {
        let parts: Vec<&str> = line.split_whitespace().collect();
        if parts.is_empty() {
            continue;
        }
        if parts[0] == "v" {
            verts.push([
                parts[1].parse().unwrap_or(0.0),
                parts[2].parse().unwrap_or(0.0),
                parts[3].parse().unwrap_or(0.0),
            ]);
        } else if parts[0] == "f" {
            let idx: Vec<usize> = parts[1..]
                .iter()
                .map(|s| {
                    let raw: i32 = s.split('/').next().unwrap_or("0").parse().unwrap_or(0);
                    if raw < 0 {
                        (verts.len() as i32 + raw) as usize
                    } else {
                        (raw - 1) as usize
                    }
                })
                .collect();
            for k in 1..idx.len().saturating_sub(1) {
                let p = [verts[idx[0]], verts[idx[k]], verts[idx[k + 1]]];
                tri_keys.push([key(&p[0]), key(&p[1]), key(&p[2])]);
                tris.push((p[0], p[1], p[2]));
            }
        }
    }
    // De-duplicate by sorted corner keys.
    let mut seen = std::collections::HashSet::new();
    let mut unique: Vec<usize> = Vec::new();
    for (i, k) in tri_keys.iter().enumerate() {
        let mut sorted = k.clone();
        sorted.sort();
        if seen.insert(sorted.join("|")) {
            unique.push(i);
        }
    }
    // Fins: a vertex used once, on an edge shared by more than two triangles.
    let mut uses: HashMap<&str, usize> = HashMap::new();
    let mut edges: HashMap<String, usize> = HashMap::new();
    let edge = |a: &str, b: &str| -> String {
        if a < b {
            format!("{a}|{b}")
        } else {
            format!("{b}|{a}")
        }
    };
    for &i in &unique {
        let k = &tri_keys[i];
        for x in k {
            *uses.entry(x.as_str()).or_default() += 1;
        }
        for e in 0..3 {
            *edges.entry(edge(&k[e], &k[(e + 1) % 3])).or_default() += 1;
        }
    }
    let mut out = Vec::new();
    for &i in &unique {
        let k = &tri_keys[i];
        let fin = k.iter().any(|x| uses[x.as_str()] == 1)
            && (0..3).any(|e| edges[&edge(&k[e], &k[(e + 1) % 3])] > 2);
        if fin {
            continue;
        }
        let (a, b, c) = tris[i];
        out.push(a);
        out.push(b);
        out.push(c);
    }
    out
}

/// `weld` + `loopStep` from `subdivide.js`, on a flat soup.
fn loop_subdivide(soup: &[[f32; 3]], levels: usize) -> (Vec<[f32; 3]>, Vec<u32>) {
    // Weld by quantised position (eps 1e-5).
    let quant = |p: &[f32; 3]| -> (i64, i64, i64) {
        (
            (p[0] / 1e-5).round() as i64,
            (p[1] / 1e-5).round() as i64,
            (p[2] / 1e-5).round() as i64,
        )
    };
    let mut verts: Vec<[f32; 3]> = Vec::new();
    let mut lookup: HashMap<(i64, i64, i64), u32> = HashMap::new();
    let mut faces: Vec<[u32; 3]> = Vec::new();
    for tri in soup.as_chunks::<3>().0 {
        let mut ids = [0u32; 3];
        for (slot, p) in tri.iter().enumerate() {
            let id = *lookup.entry(quant(p)).or_insert_with(|| {
                verts.push(*p);
                (verts.len() - 1) as u32
            });
            ids[slot] = id;
        }
        if ids[0] == ids[1] || ids[1] == ids[2] || ids[2] == ids[0] {
            continue;
        }
        faces.push(ids);
    }

    for _ in 0..levels {
        // Edge -> opposite vertices.
        let mut edges: HashMap<(u32, u32), Vec<u32>> = HashMap::new();
        let mut edge_order: Vec<(u32, u32)> = Vec::new();
        let mut touch = |edges: &mut HashMap<(u32, u32), Vec<u32>>, a: u32, b: u32, opp: u32| {
            let key = if a < b { (a, b) } else { (b, a) };
            let entry = edges.entry(key).or_insert_with(|| {
                edge_order.push(key);
                Vec::new()
            });
            entry.push(opp);
        };
        for f in &faces {
            touch(&mut edges, f[0], f[1], f[2]);
            touch(&mut edges, f[1], f[2], f[0]);
            touch(&mut edges, f[2], f[0], f[1]);
        }
        let nv = verts.len();
        // Neighbours and boundary neighbours.
        let mut neighbours: Vec<Vec<u32>> = vec![Vec::new(); nv];
        let mut boundary_nb: Vec<Vec<u32>> = vec![Vec::new(); nv];
        for (&(a, b), opp) in &edges {
            if !neighbours[a as usize].contains(&b) {
                neighbours[a as usize].push(b);
            }
            if !neighbours[b as usize].contains(&a) {
                neighbours[b as usize].push(a);
            }
            if opp.len() < 2 {
                boundary_nb[a as usize].push(b);
                boundary_nb[b as usize].push(a);
            }
        }
        // Odd vertices, one per edge, in first-touch order.
        let mut odd: Vec<[f32; 3]> = Vec::with_capacity(edge_order.len());
        let mut edge_point: HashMap<(u32, u32), u32> = HashMap::new();
        for key in &edge_order {
            let (a, b) = *key;
            let opp = &edges[key];
            let p = if opp.len() >= 2 {
                let (o0, o1) = (verts[opp[0] as usize], verts[opp[1] as usize]);
                [
                    0.375 * (verts[a as usize][0] + verts[b as usize][0]) + 0.125 * (o0[0] + o1[0]),
                    0.375 * (verts[a as usize][1] + verts[b as usize][1]) + 0.125 * (o0[1] + o1[1]),
                    0.375 * (verts[a as usize][2] + verts[b as usize][2]) + 0.125 * (o0[2] + o1[2]),
                ]
            } else {
                [
                    0.5 * (verts[a as usize][0] + verts[b as usize][0]),
                    0.5 * (verts[a as usize][1] + verts[b as usize][1]),
                    0.5 * (verts[a as usize][2] + verts[b as usize][2]),
                ]
            };
            edge_point.insert(*key, (nv + odd.len()) as u32);
            odd.push(p);
        }
        // Even vertices, repositioned (Warren beta; boundary curve rule).
        let mut moved = verts.clone();
        for v in 0..nv {
            if boundary_nb[v].len() == 2 {
                let (b0, b1) = (
                    verts[boundary_nb[v][0] as usize],
                    verts[boundary_nb[v][1] as usize],
                );
                for c in 0..3 {
                    moved[v][c] = 0.75 * verts[v][c] + 0.125 * (b0[c] + b1[c]);
                }
                continue;
            }
            let nb = &neighbours[v];
            let n = nb.len();
            if n == 0 {
                continue;
            }
            let t = 0.375 + 0.25 * (2.0 * std::f32::consts::PI / n as f32).cos();
            let beta = (1.0 / n as f32) * (0.625 - t * t);
            for c in 0..3 {
                let sum: f32 = nb.iter().map(|&j| verts[j as usize][c]).sum();
                moved[v][c] = (1.0 - n as f32 * beta) * verts[v][c] + beta * sum;
            }
        }
        moved.extend(odd);
        let point = |a: u32, b: u32| edge_point[&(a.min(b), a.max(b))];
        let mut new_faces: Vec<[u32; 3]> = Vec::with_capacity(faces.len() * 4);
        for f in &faces {
            let (a, b, c) = (f[0], f[1], f[2]);
            let (ab, bc, ca) = (point(a, b), point(b, c), point(c, a));
            new_faces.push([a, ab, ca]);
            new_faces.push([ab, b, bc]);
            new_faces.push([ca, bc, c]);
            new_faces.push([ab, bc, ca]);
        }
        verts = moved;
        faces = new_faces;
    }
    let indices: Vec<u32> = faces.iter().flat_map(|f| f.iter().copied()).collect();
    (verts, indices)
}

/// Smooth (area-weighted, three `computeVertexNormals`) normals of an indexed mesh.
pub fn smooth_normals(positions: &[[f32; 3]], indices: &[u32]) -> Vec<[f32; 3]> {
    let mut normals = vec![[0.0f32; 3]; positions.len()];
    for tri in indices.as_chunks::<3>().0 {
        let (a, b, c) = (
            positions[tri[0] as usize],
            positions[tri[1] as usize],
            positions[tri[2] as usize],
        );
        // three: cb = C - B, ab = A - B, face = cb x ab.
        let n = cross(sub(c, b), sub(a, b));
        for &vi in tri {
            let m = &mut normals[vi as usize];
            m[0] += n[0];
            m[1] += n[1];
            m[2] += n[2];
        }
    }
    normals.iter().map(|&n| normalize(n)).collect()
}

/// `shapes.js suzanne`: fetch-level 2 Loop, centred on the bbox centre and
/// scaled so the bounding sphere radius is 1.15, then smooth normals.
pub fn build_suzanne() -> ShapeData {
    let soup = parse_obj(SUZANNE_OBJ);
    let (mut positions, indices) = loop_subdivide(&soup, 2);
    // Bounding box centre, translate, bounding-sphere radius, scale.
    let mut min = [f32::INFINITY; 3];
    let mut max = [f32::NEG_INFINITY; 3];
    for p in &positions {
        for c in 0..3 {
            min[c] = min[c].min(p[c]);
            max[c] = max[c].max(p[c]);
        }
    }
    let centre = [
        (min[0] + max[0]) / 2.0,
        (min[1] + max[1]) / 2.0,
        (min[2] + max[2]) / 2.0,
    ];
    for p in positions.iter_mut() {
        p[0] -= centre[0];
        p[1] -= centre[1];
        p[2] -= centre[2];
    }
    let radius = positions
        .iter()
        .map(|p| (p[0] * p[0] + p[1] * p[1] + p[2] * p[2]).sqrt())
        .fold(0.0f32, f32::max);
    let s = 1.15 / radius;
    for p in positions.iter_mut() {
        p[0] *= s;
        p[1] *= s;
        p[2] *= s;
    }
    let normals = smooth_normals(&positions, &indices);
    finish(positions, normals, indices, 0.3, true)
}

/// `roomInside(position, normal, REACH = 0.4)` (thin shapes only upstream).
fn room_inside(position: &[[f32; 3]], normal: &[[f32; 3]]) -> Vec<f32> {
    const REACH: f32 = 0.4;
    let cell = |x: f32| (x / REACH).floor() as i64;
    let mut grid: HashMap<(i64, i64, i64), Vec<u32>> = HashMap::new();
    for (i, p) in position.iter().enumerate() {
        grid.entry((cell(p[0]), cell(p[1]), cell(p[2])))
            .or_default()
            .push(i as u32);
    }
    let mut room = vec![REACH; position.len()];
    for i in 0..position.len() {
        let (p, n) = (position[i], normal[i]);
        let (cx, cy, cz) = (cell(p[0]), cell(p[1]), cell(p[2]));
        let mut best = REACH * REACH;
        for dz in -1..=1 {
            for dy in -1..=1 {
                for dx in -1..=1 {
                    let Some(list) = grid.get(&(cx + dx, cy + dy, cz + dz)) else {
                        continue;
                    };
                    for &j in list {
                        let pj = position[j as usize];
                        let e = [pj[0] - p[0], pj[1] - p[1], pj[2] - p[2]];
                        if e[0] * n[0] + e[1] * n[1] + e[2] * n[2] >= 0.0 {
                            continue;
                        }
                        let nj = normal[j as usize];
                        if n[0] * nj[0] + n[1] * nj[1] + n[2] * nj[2] > -0.3 {
                            continue;
                        }
                        let d2 = e[0] * e[0] + e[1] * e[1] + e[2] * e[2];
                        if d2 < best {
                            best = d2;
                        }
                    }
                }
            }
        }
        room[i] = best.sqrt() * 0.45;
    }
    room
}

/// `offsetGeometry(shape, distance)`: the surface pushed in along its normals
/// (capped by each vertex's room), as positions.
pub fn offset_positions(shape: &ShapeData, distance: f32) -> Vec<[f32; 3]> {
    shape
        .positions
        .iter()
        .zip(&shape.normals)
        .zip(&shape.room)
        .map(|((p, n), room)| {
            let d = distance.min(*room);
            [p[0] - n[0] * d, p[1] - n[1] * d, p[2] - n[2] * d]
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn icosphere_counts_match_three_detail_40() {
        // IcosahedronGeometry(1, 40): the edge is cut into 41, so each of the
        // 20 faces becomes 41^2 triangles; welded vertices 10*41^2+2.
        let s = build_sphere(1);
        assert_eq!(s.face_count(), 20 * 41 * 41);
        assert_eq!(s.vertex_count(), 10 * 41 * 41 + 2);
        for p in &s.positions {
            let r = (p[0] * p[0] + p[1] * p[1] + p[2] * p[2]).sqrt();
            assert!((r - 1.0).abs() < 1e-5, "{r}");
        }
        // depth from SHAPES.sphere
        assert_eq!(s.depth, 0.75);
    }

    #[test]
    fn small_sphere_sample_is_on_surface_and_deterministic() {
        let s = build_sphere_detail(8);
        let mut r1 = Mulberry32::new(99);
        let (p, n) = s.sample(&mut r1);
        // Barycentric on the flat triangles: inside the sphere by at most the
        // chord sagitta of a detail-8 edge (~0.002).
        let r = (p[0] * p[0] + p[1] * p[1] + p[2] * p[2]).sqrt();
        assert!((0.99..=1.0001).contains(&r), "sample radius {r}");
        let nl = (n[0] * n[0] + n[1] * n[1] + n[2] * n[2]).sqrt();
        assert!((nl - 1.0).abs() < 1e-5, "{nl}");
        let mut r2 = Mulberry32::new(99);
        let (p2, _) = s.sample(&mut r2);
        assert_eq!(p, p2);
    }

    #[test]
    fn torus_matches_three_dimensions() {
        // TorusGeometry(0.7, 0.32, 96, 200): 96*200 quads = 38400 triangles.
        let t = build_torus();
        assert_eq!(t.face_count(), 96 * 200 * 2);
        assert_eq!(t.depth, 0.22);
        // Outer radius 0.7+0.32 = 1.02 in the xy plane.
        let max_r = t
            .positions
            .iter()
            .map(|p| (p[0] * p[0] + p[1] * p[1]).sqrt())
            .fold(0.0f32, f32::max);
        assert!((max_r - 1.02).abs() < 1e-4, "{max_r}");
    }

    #[test]
    fn rounded_cube_spans_half_plus_radius() {
        // roundedCube(half=0.78, radius=0.26): the inner box half is
        // half-radius = 0.52, so the outer extent is 0.52+0.26 = half = 0.78.
        let c = build_rounded_cube();
        assert_eq!(c.depth, 0.55);
        let max_c = c
            .positions
            .iter()
            .flat_map(|p| [p[0].abs(), p[1].abs(), p[2].abs()])
            .fold(0.0f32, f32::max);
        assert!((max_c - 0.78).abs() < 1e-4, "{max_c}");
    }

    #[test]
    fn smooth_polyhedra_are_normalised_to_105() {
        // smoothPolyhedron scales so max radius = 1.05.
        for build in [build_icosahedron as fn() -> ShapeData, build_dodecahedron] {
            let s = build();
            let max_r = s
                .positions
                .iter()
                .map(|p| (p[0] * p[0] + p[1] * p[1] + p[2] * p[2]).sqrt())
                .fold(0.0f32, f32::max);
            assert!((max_r - 1.05).abs() < 1e-3, "{max_r}");
        }
        assert_eq!(build_icosahedron().depth, 0.65);
        assert_eq!(build_dodecahedron().depth, 0.7);
    }

    #[test]
    fn suzanne_is_scaled_to_bounding_radius_115() {
        let s = build_suzanne();
        assert_eq!(s.depth, 0.3);
        let max_r = s
            .positions
            .iter()
            .map(|p| (p[0] * p[0] + p[1] * p[1] + p[2] * p[2]).sqrt())
            .fold(0.0f32, f32::max);
        assert!((max_r - 1.15).abs() < 1e-3, "{max_r}");
        assert!(s.face_count() > 10_000, "loop level 2: {}", s.face_count());
    }

    #[test]
    fn offset_pushes_in_along_normals() {
        let s = build_sphere_detail(4);
        let off = offset_positions(&s, 0.074);
        assert_eq!(off.len(), s.positions.len());
        let r0 = (s.positions[0][0] * s.positions[0][0]
            + s.positions[0][1] * s.positions[0][1]
            + s.positions[0][2] * s.positions[0][2])
            .sqrt();
        let r1 = (off[0][0] * off[0][0] + off[0][1] * off[0][1] + off[0][2] * off[0][2]).sqrt();
        assert!((r1 - (r0 - 0.074)).abs() < 1e-5, "{r0} -> {r1}");
    }
}
