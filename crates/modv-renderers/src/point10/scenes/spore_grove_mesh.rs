//! Spore Grove geometry generation — the CPU mesh half of the Codevember
//! 2026 / 16 "Spore" port.
//!
//! Direct ports of `mushrooms.js` (`createCapGeometry`, `createGillGeometry`,
//! `createStemGeometry`, `geometryFrom`), `botany.js` (`createTuftGeometry`,
//! `createAccentGeometry`), `forest.js` (`leafGeometry`, the floor, the twig and
//! litter placement), `substrate.js` (mycelial cords and humus clods) and the
//! moss instance scatter. The meshlet LOD extraction is replaced by three
//! explicit `createTuftGeometry` detail levels (six, three and two segments);
//! the screen-door crossfade between them is unchanged.

#![forbid(unsafe_code)]

use super::spore_grove_data::{
    GILL_RADIUS, Mushroom, Random, cap_point, gill_edge_taper, ground_height, mushrooms, noise,
    smoothstep, stem_radius,
};

/// Column-major 4x4 matrix (three.js `Matrix4.elements` order).
pub type Mat4 = [f32; 16];

/// `Matrix4.identity`.
pub fn identity() -> Mat4 {
    let mut m = [0.0; 16];
    m[0] = 1.0;
    m[5] = 1.0;
    m[10] = 1.0;
    m[15] = 1.0;
    m
}

/// `Matrix4.multiplyMatrices(a, b)` (column-major, `a * b`).
pub fn multiply(a: &Mat4, b: &Mat4) -> Mat4 {
    let mut out = [0.0; 16];
    for column in 0..4 {
        for row in 0..4 {
            let mut sum = 0.0;
            for k in 0..4 {
                sum += a[k * 4 + row] * b[column * 4 + k];
            }
            out[column * 4 + row] = sum;
        }
    }
    out
}

/// `Object3D.updateMatrix` for a position, XYZ Euler rotation and scale.
pub fn compose(position: [f32; 3], rotation: [f32; 3], scale: [f32; 3]) -> Mat4 {
    let (sx, cx) = rotation[0].sin_cos();
    let (sy, cy) = rotation[1].sin_cos();
    let (sz, cz) = rotation[2].sin_cos();
    // R = Rx * Ry * Rz (three's Euler order XYZ).
    let r = [
        cy * cz,
        -cy * sz,
        sy,
        0.0,
        cx * sz + sx * sy * cz,
        cx * cz - sx * sy * sz,
        -sx * cy,
        0.0,
        sx * sz - cx * sy * cz,
        sx * cz + cx * sy * sz,
        cx * cy,
        0.0,
        0.0,
        0.0,
        0.0,
        1.0,
    ];
    let mut m = r;
    for row in 0..3 {
        m[row] *= scale[0];
        m[4 + row] *= scale[1];
        m[8 + row] *= scale[2];
    }
    m[12..15].copy_from_slice(&position);
    m
}

/// Transform one point by a matrix.
pub fn transform_point(m: &Mat4, p: [f32; 3]) -> [f32; 3] {
    [
        m[0] * p[0] + m[4] * p[1] + m[8] * p[2] + m[12],
        m[1] * p[0] + m[5] * p[1] + m[9] * p[2] + m[13],
        m[2] * p[0] + m[6] * p[1] + m[10] * p[2] + m[14],
    ]
}

// ————————————————————————————— tissue meshes —————————————————————————————

/// One vertex of the mushroom tissue meshes (`geometryFrom`).
#[derive(Clone, Copy, Debug, Default)]
pub struct TissueVertex {
    /// World position.
    pub position: [f32; 3],
    /// Smoothed vertex normal.
    pub normal: [f32; 3],
    /// `tissue` (radial u, part, cavity).
    pub tissue: [f32; 3],
    /// Cap-local anatomy coordinates.
    pub anatomy: [f32; 3],
    /// `optical` (radius, path length, part, individual id).
    pub optical: [f32; 4],
    /// Local tissue axis.
    pub axis: [f32; 3],
    /// Height above the local soil (stems only).
    pub soil_contact: f32,
}

/// An indexed tissue mesh.
#[derive(Clone, Debug, Default)]
pub struct TissueMesh {
    /// Vertices.
    pub vertices: Vec<TissueVertex>,
    /// Triangle indices.
    pub indices: Vec<u32>,
}

impl TissueMesh {
    /// Append `other`, offsetting its indices.
    pub fn append(&mut self, other: TissueMesh) {
        let offset = self.vertices.len() as u32;
        self.vertices.extend(other.vertices);
        self.indices
            .extend(other.indices.into_iter().map(|i| i + offset));
    }

    /// `BufferGeometry.computeVertexNormals` over the indexed triangles.
    pub fn compute_normals(&mut self) {
        for vertex in &mut self.vertices {
            vertex.normal = [0.0; 3];
        }
        for triangle in self.indices.as_chunks::<3>().0 {
            let [a, b, c] = [
                triangle[0] as usize,
                triangle[1] as usize,
                triangle[2] as usize,
            ];
            let pa = self.vertices[a].position;
            let pb = self.vertices[b].position;
            let pc = self.vertices[c].position;
            let ab = [pb[0] - pa[0], pb[1] - pa[1], pb[2] - pa[2]];
            let ac = [pc[0] - pa[0], pc[1] - pa[1], pc[2] - pa[2]];
            let n = [
                ab[1] * ac[2] - ab[2] * ac[1],
                ab[2] * ac[0] - ab[0] * ac[2],
                ab[0] * ac[1] - ab[1] * ac[0],
            ];
            for index in [a, b, c] {
                for (normal, delta) in self.vertices[index].normal.iter_mut().zip(n) {
                    *normal += delta;
                }
            }
        }
        for vertex in &mut self.vertices {
            let length =
                (vertex.normal[0].powi(2) + vertex.normal[1].powi(2) + vertex.normal[2].powi(2))
                    .sqrt()
                    .max(1e-12);
            for component in &mut vertex.normal {
                *component /= length;
            }
        }
    }
}

/// Detail divisor for the dense tissue meshes (`1` = upstream counts).
#[derive(Clone, Copy, Debug)]
pub struct Detail(pub u32);

impl Detail {
    fn scale(&self, value: u32, minimum: u32) -> u32 {
        (value / self.0.max(1)).max(minimum)
    }
}

/// `mushrooms.js: geometryFrom` plus the per-vertex anatomy/optical tables.
fn geometry_from(
    positions: Vec<[f32; 3]>,
    indices: Vec<u32>,
    tissue: Vec<[f32; 3]>,
    m: &Mushroom,
    lamellae: bool,
) -> TissueMesh {
    let id = mushrooms()
        .iter()
        .position(|other| std::ptr::eq(other, m))
        .unwrap_or(0) as f32
        + 1.0;
    let mut anatomy = Vec::with_capacity(positions.len());
    let mut optical = Vec::with_capacity(positions.len());
    let mut axes = Vec::with_capacity(positions.len());
    for (i, position) in positions.iter().enumerate() {
        anatomy.push([
            (position[0] - m.x - m.bend) / m.r,
            position[1] / m.h,
            (position[2] - m.z) / (m.r * 0.91),
        ]);
        let u = tissue[i][0];
        let part = if tissue[i][1] == 2.0 {
            2.0
        } else if lamellae {
            1.0
        } else {
            0.0
        };
        if part == 2.0 {
            let cx = m.x + m.bend * u * u + (u * std::f32::consts::PI).sin() * 0.027;
            let cz = m.z + (u * std::f32::consts::PI).sin() * 0.035;
            let radius = (position[0] - cx).hypot(position[2] - cz);
            optical.push([radius, radius * 2.0, 2.0, id]);
            let denominator = m.h - m.r * 0.10;
            axes.push([
                (m.bend * 2.0 * u
                    + 0.027 * std::f32::consts::PI * (u * std::f32::consts::PI).cos())
                    / denominator,
                1.0,
                0.035 * std::f32::consts::PI * (u * std::f32::consts::PI).cos() / denominator,
            ]);
        } else if lamellae {
            let angle = (position[2] - m.z)
                .atan2(0.91)
                .atan2((position[0] - m.x - m.bend) / 0.91)
                * 0.0
                + ((position[2] - m.z) / 0.91).atan2(position[0] - m.x - m.bend);
            let upper = cap_point(m, u, angle, false)[1];
            optical.push([m.r, (upper - position[1]).max(0.001), 1.0, id]);
            axes.push([-m.tilt, 1.0, 0.0]);
        } else {
            let angle = ((position[2] - m.z) / 0.91).atan2(position[0] - m.x - m.bend);
            let thickness = cap_point(m, u, angle, false)[1] - cap_point(m, u, angle, true)[1];
            optical.push([m.r, thickness, part, id]);
            axes.push([-m.tilt, 1.0, 0.0]);
        }
    }
    let mut mesh = TissueMesh {
        vertices: positions
            .into_iter()
            .enumerate()
            .map(|(i, position)| TissueVertex {
                position,
                normal: [0.0; 3],
                tissue: tissue[i],
                anatomy: anatomy[i],
                optical: optical[i],
                axis: axes[i],
                soil_contact: 0.0,
            })
            .collect(),
        indices,
    };
    mesh.compute_normals();
    mesh
}

/// `mushrooms.js: createCapGeometry`.
pub fn cap_geometry(m: &Mushroom, detail: Detail) -> TissueMesh {
    let segments = detail.scale(if m.r > 0.5 { 256 } else { 128 }, 16);
    let rings = detail.scale(if m.r > 0.5 { 40 } else { 24 }, 6);
    let stride = segments + 1;
    let half = 1 + rings * stride;
    let mut positions = Vec::new();
    let mut indices = Vec::new();
    let mut tissue = Vec::new();
    for side in 0..2 {
        let center = cap_point(m, 0.0, 0.0, side == 1);
        positions.push(center);
        tissue.push([0.0, side as f32, 0.5]);
        for j in 1..=rings {
            for i in 0..=segments {
                let u = j as f32 / rings as f32;
                let a = i as f32 / segments as f32 * std::f32::consts::TAU;
                let mut point = cap_point(m, u, a, side == 1);
                if side == 0 {
                    point[1] += 0.0006 * (a * 23.0 + u * 4.0).sin() * u * u;
                }
                positions.push(point);
                tissue.push([
                    u,
                    side as f32,
                    noise(point[0] * 18.0, m.seed, point[2] * 18.0),
                ]);
            }
        }
        let center_index = side * half;
        let first = center_index + 1;
        for i in 0..segments {
            if side == 0 {
                indices.extend([center_index, first + i + 1, first + i]);
            } else {
                indices.extend([center_index, first + i, first + i + 1]);
            }
        }
        for j in 0..rings - 1 {
            for i in 0..segments {
                let a = first + j * stride + i;
                let b = a + stride;
                if side == 0 {
                    indices.extend([a, a + 1, b, b, a + 1, b + 1]);
                } else {
                    indices.extend([a, b, a + 1, b, b + 1, a + 1]);
                }
            }
        }
    }
    for i in 0..segments {
        let a = 1 + (rings - 1) * stride + i;
        let b = a + half;
        indices.extend([a, a + 1, b, a + 1, b + 1, b]);
    }
    geometry_from(positions, indices, tissue, m, false)
}

/// `mushrooms.js: createGillGeometry`.
pub fn gill_geometry(m: &Mushroom, detail: Detail) -> TissueMesh {
    let count = ((64.0 * m.r / 0.77 / 8.0).round() as u32 * 8).max(32);
    let segments = detail.scale(count * if m.r > 0.3 { 20 } else { 16 }, 24);
    let rings = detail.scale(
        if m.r > 0.5 {
            56
        } else if m.r > 0.3 {
            40
        } else {
            24
        },
        8,
    );
    let mut positions = Vec::new();
    let mut indices = Vec::new();
    let mut tissue = Vec::new();
    for j in 0..=rings {
        for i in 0..=segments {
            let u = 0.115 + (GILL_RADIUS - 0.115) * j as f32 / rings as f32;
            let base_angle = i as f32 / segments as f32 * std::f32::consts::TAU;
            let a = base_angle
                + (1.5 * (u * 5.0 + base_angle * 3.0 + m.seed).sin()
                    + 0.35 * (u * 11.0 + base_angle * 7.0).sin())
                    / count as f32;
            let phase = base_angle * count as f32;
            let variation = 0.5 + 0.5 * (base_angle * 7.0 + m.seed).sin();
            let begin = 0.12 + 0.12 * variation;
            let taper = smoothstep(begin, begin + 0.16, u);
            let fork = smoothstep(0.29 + variation * 0.22, 0.85 + variation * 0.1, u);
            let primary = (0.5 + 0.5 * phase.cos()).powf(3.5);
            let branch = (0.5 + 0.5 * (phase - std::f32::consts::PI * fork).cos()).powf(4.5)
                * smoothstep(0.0, 0.22, fork);
            let ridge = primary.max(branch);
            let depth = m.r
                * (0.026 + 0.135 * (std::f32::consts::PI * u).sin())
                * (0.85 + 0.15 * (a * 7.0 + m.seed).sin())
                * gill_edge_taper(u);
            let mut q = cap_point(m, u, a, true);
            q[1] -= m.r * 0.002 + depth * ridge * taper;
            positions.push(q);
            tissue.push([u, 1.0, 0.25 + 0.75 * ridge.powf(0.35)]);
        }
    }
    for j in 0..rings {
        for i in 0..segments {
            let a = j * (segments + 1) + i;
            let b = a + segments + 1;
            indices.extend([a, b, a + 1, b, b + 1, a + 1]);
        }
    }
    geometry_from(positions, indices, tissue, m, true)
}

/// `mushrooms.js: createStemGeometry`.
pub fn stem_geometry(m: &Mushroom, detail: Detail) -> TissueMesh {
    let rings = detail.scale(56, 8);
    let sides = detail.scale(72, 10);
    let mut positions = Vec::new();
    let mut indices = Vec::new();
    let mut tissue = Vec::new();
    let mut contact = Vec::new();
    for j in 0..=rings {
        let u = j as f32 / rings as f32;
        let r = stem_radius(m, u);
        for i in 0..=sides {
            let a = i as f32 / sides as f32 * std::f32::consts::TAU;
            let grain = 1.0
                + 0.002 * (a * 23.0 + u * 2.0).sin()
                + 0.0015 * (a * 37.0 - u * 3.0).sin()
                + (0.012 * (a * 7.0 + m.seed).sin() + 0.008 * (a * 13.0 - m.seed).sin())
                    * (-u * 20.0).exp();
            let x = m.x
                + m.bend * u * u
                + (u * std::f32::consts::PI).sin() * 0.027
                + a.cos() * r * grain;
            let z = m.z + (u * std::f32::consts::PI).sin() * 0.035 + a.sin() * r * grain;
            let soil = ground_height(x, z);
            let buried = (soil - 0.05 - 0.015).min(0.0);
            let y = 0.015 + (m.h - m.r * 0.10) * u + buried * (1.0 - u).powi(12);
            positions.push([x, y, z]);
            contact.push(y - soil);
            tissue.push([u, 2.0, noise(a.cos() * 8.0, m.seed, a.sin() * 8.0)]);
        }
    }
    for j in 0..rings {
        for i in 0..sides {
            let a = j * (sides + 1) + i;
            let b = a + sides + 1;
            indices.extend([a, b, a + 1, b, b + 1, a + 1]);
        }
    }
    let mut mesh = geometry_from(positions, indices, tissue, m, false);
    for (vertex, value) in mesh.vertices.iter_mut().zip(contact) {
        vertex.soil_contact = value;
    }
    mesh
}

/// The merged cap, gill and stem meshes (`createMushrooms`).
#[derive(Clone, Debug, Default)]
pub struct MushroomMeshes {
    /// Every cap.
    pub caps: TissueMesh,
    /// Every lamella surface.
    pub gills: TissueMesh,
    /// Every stipe.
    pub stems: TissueMesh,
}

/// `mushrooms.js: createMushrooms`.
pub fn mushroom_meshes(detail: Detail) -> MushroomMeshes {
    let mut meshes = MushroomMeshes::default();
    for m in mushrooms() {
        meshes.caps.append(cap_geometry(m, detail));
        meshes.gills.append(gill_geometry(m, detail));
        meshes.stems.append(stem_geometry(m, detail));
    }
    meshes
}

// ————————————————————————————— plant meshes —————————————————————————————

/// One vertex of the plant/ground meshes.
#[derive(Clone, Copy, Debug, Default)]
pub struct PlantVertex {
    /// World position.
    pub position: [f32; 3],
    /// Vertex normal.
    pub normal: [f32; 3],
    /// Pigment RGB plus the material id in `w`.
    pub color: [f32; 4],
    /// `plant` (growth, tissue, cavity).
    pub plant: [f32; 3],
    /// Surface UV (fallen leaves).
    pub uv: [f32; 2],
}

/// An indexed plant/ground mesh.
#[derive(Clone, Debug, Default)]
pub struct PlantMesh {
    /// Vertices.
    pub vertices: Vec<PlantVertex>,
    /// Triangle indices.
    pub indices: Vec<u32>,
}

impl PlantMesh {
    /// Append `other`, offsetting its indices.
    pub fn append(&mut self, other: PlantMesh) {
        let offset = self.vertices.len() as u32;
        self.vertices.extend(other.vertices);
        self.indices
            .extend(other.indices.into_iter().map(|i| i + offset));
    }

    /// `BufferGeometry.computeVertexNormals`.
    pub fn compute_normals(&mut self) {
        for vertex in &mut self.vertices {
            vertex.normal = [0.0; 3];
        }
        for triangle in self.indices.as_chunks::<3>().0 {
            let [a, b, c] = [
                triangle[0] as usize,
                triangle[1] as usize,
                triangle[2] as usize,
            ];
            let pa = self.vertices[a].position;
            let pb = self.vertices[b].position;
            let pc = self.vertices[c].position;
            let ab = [pb[0] - pa[0], pb[1] - pa[1], pb[2] - pa[2]];
            let ac = [pc[0] - pa[0], pc[1] - pa[1], pc[2] - pa[2]];
            let n = [
                ab[1] * ac[2] - ab[2] * ac[1],
                ab[2] * ac[0] - ab[0] * ac[2],
                ab[0] * ac[1] - ab[1] * ac[0],
            ];
            for index in [a, b, c] {
                for (normal, delta) in self.vertices[index].normal.iter_mut().zip(n) {
                    *normal += delta;
                }
            }
        }
        for vertex in &mut self.vertices {
            let length =
                (vertex.normal[0].powi(2) + vertex.normal[1].powi(2) + vertex.normal[2].powi(2))
                    .sqrt()
                    .max(1e-12);
            for component in &mut vertex.normal {
                *component /= length;
            }
        }
    }
}

/// The material ids the plant/ground fragment switches on.
pub mod material {
    /// Moss leaves.
    pub const MOSS: u32 = 0;
    /// Sorrel/violet foliage.
    pub const FOLIAGE: u32 = 1;
    /// Fallen woodland leaf litter.
    pub const LITTER: u32 = 2;
    /// Forest floor.
    pub const GROUND: u32 = 3;
    /// Bark and twigs.
    pub const BARK: u32 = 4;
    /// Mycelial cords.
    pub const MYCELIUM: u32 = 5;
    /// Humus grains.
    pub const SUBSTRATE: u32 = 6;
}

fn hsl(h: f32, s: f32, l: f32) -> [f32; 3] {
    // THREE.Color.setHSL in the working (linear) colour space.
    if s == 0.0 {
        return [l, l, l];
    }
    let q = if l < 0.5 {
        l * (1.0 + s)
    } else {
        l + s - l * s
    };
    let p = 2.0 * l - q;
    let hue = |mut t: f32| {
        if t < 0.0 {
            t += 1.0;
        }
        if t > 1.0 {
            t -= 1.0;
        }
        if t < 1.0 / 6.0 {
            p + (q - p) * 6.0 * t
        } else if t < 0.5 {
            q
        } else if t < 2.0 / 3.0 {
            p + (q - p) * (2.0 / 3.0 - t) * 6.0
        } else {
            p
        }
    };
    [hue(h + 1.0 / 3.0), hue(h), hue(h - 1.0 / 3.0)]
}

fn lerp3(a: [f32; 3], b: [f32; 3], t: f32) -> [f32; 3] {
    [
        a[0] + (b[0] - a[0]) * t,
        a[1] + (b[1] - a[1]) * t,
        a[2] + (b[2] - a[2]) * t,
    ]
}

fn scale3(a: [f32; 3], s: f32) -> [f32; 3] {
    [a[0] * s, a[1] * s, a[2] * s]
}

/// sRGB hex to the linear working space (`THREE.Color('#…')`).
pub fn linear_color(hex: u32) -> [f32; 3] {
    let channel = |value: u32| {
        let c = (value & 0xff) as f32 / 255.0;
        if c <= 0.04045 {
            c / 12.92
        } else {
            ((c + 0.055) / 1.055).powf(2.4)
        }
    };
    [channel(hex >> 16), channel(hex >> 8), channel(hex)]
}

/// `botany.js: createTuftGeometry` for one detail level.
///
/// `segments` 6 is the close level, 3 the medium level and 2 the coarse level
/// (the upstream meshlet levels are extracted from a two-segment source).
pub fn tuft_geometry(seed: u32, shoot_count: usize, segments: usize) -> PlantMesh {
    let mut random = Random::new(seed);
    let mut positions = Vec::new();
    let mut colors = Vec::new();
    let mut plant = Vec::new();
    let mut indices = Vec::new();
    let olive = linear_color(0x123d24);
    let green = linear_color(0x30752c);
    let fresh = linear_color(0xa0c94a);
    let brown = linear_color(0x45371b);
    let vertex = |positions: &mut Vec<[f32; 3]>,
                  colors: &mut Vec<[f32; 3]>,
                  plant: &mut Vec<[f32; 3]>,
                  x: f32,
                  y: f32,
                  z: f32,
                  color: [f32; 3],
                  age: f32,
                  tissue: f32,
                  ao: f32| {
        let index = positions.len() as u32;
        positions.push([x, y, z]);
        colors.push(color);
        plant.push([age, tissue, ao]);
        index
    };
    for shoot in 0..shoot_count {
        let angle = shoot as f32 * 2.399963 + random.next() * 0.5;
        let radius = if shoot == 0 {
            0.0
        } else {
            0.037 * (shoot as f32 / (shoot_count - 1) as f32).sqrt()
        };
        let x = angle.cos() * radius;
        let z = angle.sin() * radius;
        let height = (0.038 + random.next() * 0.020) * (1.15 - radius * 9.0);
        let bend_x = (random.next() - 0.5) * 0.022;
        let bend_z = (random.next() - 0.5) * 0.022;
        let pigment = lerp3(olive, green, random.next());
        let stem = |t: f32| [x + bend_x * t * t, height * t, z + bend_z * t * t];
        let offset = positions.len() as u32;
        let (sides, rings) = (5usize, 4usize);
        for j in 0..=rings {
            let t = j as f32 / rings as f32;
            let p = stem(t);
            let r = 0.00115 * (1.0 - t * 0.77);
            let color = lerp3(brown, pigment, t);
            for k in 0..sides {
                let a = k as f32 * std::f32::consts::TAU / sides as f32;
                vertex(
                    &mut positions,
                    &mut colors,
                    &mut plant,
                    p[0] + a.cos() * r,
                    p[1],
                    p[2] + a.sin() * r,
                    color,
                    t,
                    0.0,
                    0.3 + t * 0.65,
                );
            }
        }
        for j in 0..rings {
            for k in 0..sides {
                let a = offset + (j * sides + k) as u32;
                let b = offset + (j * sides + (k + 1) % sides) as u32;
                indices.extend([
                    a,
                    a + sides as u32,
                    b,
                    b,
                    a + sides as u32,
                    b + sides as u32,
                ]);
            }
        }
        let bottom = vertex(
            &mut positions,
            &mut colors,
            &mut plant,
            x,
            0.0,
            z,
            brown,
            0.0,
            0.0,
            0.3,
        );
        let tip = stem(1.0);
        let top = vertex(
            &mut positions,
            &mut colors,
            &mut plant,
            tip[0],
            tip[1],
            tip[2],
            pigment,
            1.0,
            0.0,
            0.95,
        );
        for k in 0..sides {
            let next = (k + 1) % sides;
            indices.extend([bottom, offset + k as u32, offset + next as u32]);
            indices.extend([
                top,
                offset + (rings * sides) as u32 + next as u32,
                offset + (rings * sides) as u32 + k as u32,
            ]);
        }
        let count = 15 + (random.next() * 5.0) as usize;
        for leaf in 0..count {
            let t = 0.13 + 0.86 * leaf as f32 / (count - 1) as f32;
            let azimuth = leaf as f32 * 2.399963 + angle + random.next() * 0.28;
            let length =
                (0.021 + random.next() * 0.010) * (0.65 + (t * std::f32::consts::PI).sin() * 0.35);
            let width =
                length * (0.135 + random.next() * 0.045) * if segments == 2 { 1.12 } else { 1.0 };
            let rising = 0.17 + t * 0.64;
            let p = stem(t);
            let outward = [azimuth.cos(), 0.0, azimuth.sin()];
            let across = [-azimuth.sin(), 0.0, azimuth.cos()];
            let mut color = lerp3(
                pigment,
                fresh,
                smoothstep(0.45, 1.0, t) * (0.32 + random.next() * 0.24),
            );
            if t < 0.3 {
                color = lerp3(color, brown, (1.0 - t / 0.3) * 0.55);
            }
            let start = positions.len() as u32;
            let blade_point = |positions: &mut Vec<[f32; 3]>,
                               colors: &mut Vec<[f32; 3]>,
                               plant: &mut Vec<[f32; 3]>,
                               u: f32,
                               v: f32,
                               side: f32| {
                let profile = (std::f32::consts::PI * u.powf(0.66)).sin().powf(1.35);
                let extension = length * u * (1.0 - rising * rising).sqrt();
                let lift =
                    length * (u * rising + 0.20 * (std::f32::consts::PI * u).sin() - 0.14 * u * u);
                let keel = (1.0 - v.abs()) * width * profile * 0.32;
                let thickness = side * 0.00014 * profile;
                let point = [
                    p[0] + outward[0] * extension + across[0] * v * width * profile,
                    p[1] + lift + keel + thickness,
                    p[2] + outward[2] * extension + across[2] * v * width * profile,
                ];
                let leaf_color = scale3(color, if v == 0.0 { 1.06 } else { 0.94 });
                vertex(
                    positions,
                    colors,
                    plant,
                    point[0],
                    point[1],
                    point[2],
                    leaf_color,
                    t,
                    1.0,
                    0.18 + smoothstep(0.15, 0.95, t) * 0.82,
                )
            };
            let base = blade_point(&mut positions, &mut colors, &mut plant, 0.0, 0.0, 0.0);
            for j in 1..segments {
                let u = j as f32 / segments as f32;
                blade_point(&mut positions, &mut colors, &mut plant, u, -1.0, 0.0);
                blade_point(&mut positions, &mut colors, &mut plant, u, 0.0, 1.0);
                blade_point(&mut positions, &mut colors, &mut plant, u, 1.0, 0.0);
                blade_point(&mut positions, &mut colors, &mut plant, u, 0.0, -1.0);
            }
            let tip = blade_point(&mut positions, &mut colors, &mut plant, 1.0, 0.0, 0.0);
            let first = start + 1;
            let last = first + (segments - 2) as u32 * 4;
            for k in 0..4u32 {
                let next = (k + 1) % 4;
                indices.extend([base, first + next, first + k, tip, last + k, last + next]);
                for j in 0..(segments.saturating_sub(2)) as u32 {
                    let a = first + j * 4 + k;
                    let b = first + j * 4 + next;
                    let c = a + 4;
                    let d = b + 4;
                    indices.extend([a, b, c, b, d, c]);
                }
            }
        }
    }
    let mut mesh = PlantMesh {
        vertices: positions
            .into_iter()
            .zip(colors)
            .zip(plant)
            .map(|((position, color), plant)| PlantVertex {
                position,
                normal: [0.0; 3],
                color: [color[0], color[1], color[2], material::MOSS as f32],
                plant,
                uv: [0.0; 2],
            })
            .collect(),
        indices,
    };
    mesh.compute_normals();
    mesh
}

/// `botany.js: createAccentGeometry` — sorrel leaflets and violet shoots.
pub fn accent_geometry(seed: u32, kind: usize) -> PlantMesh {
    let mut random = Random::new(seed);
    let mut positions = Vec::new();
    let mut colors = Vec::new();
    let mut plant = Vec::new();
    let mut indices = Vec::new();
    let tint = linear_color(if kind == 1 { 0x488f96 } else { 0x67bf8b });
    let tip_tint = linear_color(0xc3b4ff);
    let vertex = |positions: &mut Vec<[f32; 3]>,
                  colors: &mut Vec<[f32; 3]>,
                  plant: &mut Vec<[f32; 3]>,
                  point: [f32; 3],
                  color: [f32; 3],
                  ao: f32,
                  thin: f32| {
        let index = positions.len() as u32;
        positions.push(point);
        colors.push(color);
        plant.push([0.5, thin, ao]);
        index
    };
    let blade = |positions: &mut Vec<[f32; 3]>,
                 colors: &mut Vec<[f32; 3]>,
                 plant: &mut Vec<[f32; 3]>,
                 indices: &mut Vec<u32>,
                 origin: [f32; 3],
                 angle: f32,
                 length: f32,
                 width: f32,
                 rise: f32,
                 col: [f32; 3]| {
        let along_length = (1.0 + rise * rise).sqrt();
        let along = [
            angle.cos() / along_length,
            rise / along_length,
            angle.sin() / along_length,
        ];
        let across = [-angle.sin(), 0.0, angle.cos()];
        let point = |u: f32, v: f32, lift: f32| {
            [
                origin[0] + along[0] * u * length + across[0] * v * width,
                origin[1] + along[1] * u * length + lift,
                origin[2] + along[2] * u * length + across[2] * v * width,
            ]
        };
        let top = vertex(
            positions,
            colors,
            plant,
            point(0.47, 0.0, 0.07 * length),
            scale3(col, 1.08),
            0.8,
            1.0,
        );
        let bottom = vertex(
            positions,
            colors,
            plant,
            point(0.47, 0.0, 0.07 * length - 0.0008),
            col,
            0.8,
            1.0,
        );
        let mut edge = Vec::new();
        for k in 0..12 {
            let a = k as f32 * std::f32::consts::PI / 6.0;
            let u = 0.5 + 0.5 * a.cos();
            let v = a.sin();
            let ao = 0.72 + 0.25 * u;
            edge.push(vertex(
                positions,
                colors,
                plant,
                point(u, v, 0.18 * length * (std::f32::consts::PI * u).sin()),
                scale3(col, 0.86),
                ao,
                1.0,
            ));
        }
        for k in 0..12 {
            let a = edge[k];
            let b = edge[(k + 1) % 12];
            indices.extend([top, b, a, bottom, a, b]);
        }
    };
    for shoot in 0..if kind == 1 { 3 } else { 4 } {
        let a = shoot as f32 * 2.39996 + random.next();
        let r = 0.035 * (shoot as f32).sqrt();
        let x = a.cos() * r;
        let z = a.sin() * r;
        let h = if kind == 1 { 0.19 } else { 0.135 } + random.next() * 0.065;
        let col = scale3(tint, 0.55);
        let start = positions.len() as u32;
        for j in 0..2 {
            for k in 0..5 {
                let angle = k as f32 * std::f32::consts::TAU / 5.0;
                vertex(
                    &mut positions,
                    &mut colors,
                    &mut plant,
                    [
                        x + angle.cos() * 0.0013,
                        j as f32 * h,
                        z + angle.sin() * 0.0013,
                    ],
                    col,
                    0.4 + j as f32 * 0.5,
                    0.0,
                );
            }
        }
        for k in 0..5 {
            let a = start + k as u32;
            let b = start + ((k + 1) % 5) as u32;
            indices.extend([a, a + 5, b, b, a + 5, b + 5]);
        }
        if kind == 1 {
            for j in 0..7 {
                let u = j as f32 / 7.0;
                let col = lerp3(tint, tip_tint, ((u - 0.3) / 0.7).max(0.0));
                for side in 0..2 {
                    blade(
                        &mut positions,
                        &mut colors,
                        &mut plant,
                        &mut indices,
                        [x, h * (0.22 + u * 0.78), z],
                        a + j as f32 * 0.65 + side as f32 * std::f32::consts::PI,
                        0.055 * (1.0 - u * 0.55),
                        0.009 * (1.0 - u * 0.3),
                        0.35 + u * 0.4,
                        col,
                    );
                }
            }
        } else {
            for j in 0..3 {
                blade(
                    &mut positions,
                    &mut colors,
                    &mut plant,
                    &mut indices,
                    [x, h, z],
                    a + j as f32 * std::f32::consts::TAU / 3.0,
                    0.06 + random.next() * 0.018,
                    0.030,
                    0.10,
                    scale3(tint, 0.8 + random.next() * 0.4),
                );
            }
        }
    }
    let mut mesh = PlantMesh {
        vertices: positions
            .into_iter()
            .zip(colors)
            .zip(plant)
            .map(|((position, color), plant)| PlantVertex {
                position,
                normal: [0.0; 3],
                color: [color[0], color[1], color[2], material::FOLIAGE as f32],
                plant,
                uv: [0.0; 2],
            })
            .collect(),
        indices,
    };
    mesh.compute_normals();
    mesh
}

/// `forest.js: leafGeometry` — one fallen leaf blade.
pub fn leaf_geometry(seed: u32) -> PlantMesh {
    let mut random = Random::new(seed);
    let dry = random.next() > 0.35;
    let tint = hsl(
        if dry {
            0.065 + random.next() * 0.045
        } else {
            0.19 + random.next() * 0.06
        },
        0.5 + random.next() * 0.2,
        if dry {
            0.19 + random.next() * 0.12
        } else {
            0.16 + random.next() * 0.08
        },
    );
    let mut positions = Vec::new();
    let mut colors = Vec::new();
    let mut uv = Vec::new();
    let mut indices = Vec::new();
    let segments = 20;
    for j in 0..=segments {
        for k in 0..3 {
            let u = j as f32 / segments as f32;
            let v = k as f32 - 1.0;
            let w = (u * std::f32::consts::PI).sin().powf(0.85)
                * (0.32 + if dry { 0.10 } else { 0.035 } * (u * 31.0).sin());
            positions.push([
                u,
                (u * std::f32::consts::PI).sin() * 0.13 - v.abs() * w * 0.20
                    + 0.025 * (u * 23.0 + seed as f32).sin() * v.abs()
                    + u * u * if dry { 0.2 } else { 0.0 },
                v * w,
            ]);
            uv.push([u, v]);
            let col = scale3(
                tint,
                if k == 1 {
                    1.15
                } else {
                    0.85 + random.next() * 0.15
                },
            );
            colors.push(col);
        }
    }
    for j in 0..segments {
        for k in 0..2 {
            let a = j * 3 + k;
            indices.extend([a, a + 3, a + 1, a + 1, a + 3, a + 4]);
        }
    }
    let mut mesh = PlantMesh {
        vertices: positions
            .into_iter()
            .zip(colors)
            .zip(uv)
            .map(|((position, color), uv)| PlantVertex {
                position,
                normal: [0.0; 3],
                color: [color[0], color[1], color[2], material::LITTER as f32],
                plant: [0.5, 1.0, 0.8],
                uv,
            })
            .collect(),
        indices,
    };
    mesh.compute_normals();
    mesh
}

/// The forest floor and the placement of moss tufts, accents, twigs and litter.
#[derive(Clone, Debug, Default)]
pub struct Forest {
    /// The terrain plane.
    pub ground: PlantMesh,
    /// Twig meshes.
    pub bark: PlantMesh,
    /// Fallen leaves.
    pub litter: PlantMesh,
    /// Sorrel/violet accents.
    pub accents: PlantMesh,
    /// Mycelial cords.
    pub mycelium: PlantMesh,
    /// Humus clods.
    pub substrate: PlantMesh,
    /// Tuft instance matrices per moss variant.
    pub moss_instances: Vec<Vec<Mat4>>,
    /// Tuft count.
    pub tufts: usize,
    /// Leaf count.
    pub leaves: usize,
}

fn add_plane(mesh: &mut PlantMesh, width: f32, height: f32, segments_x: u32, segments_z: u32) {
    let start = mesh.vertices.len() as u32;
    for j in 0..=segments_z {
        for i in 0..=segments_x {
            let x = (i as f32 / segments_x as f32 - 0.5) * width;
            let z = (j as f32 / segments_z as f32 - 0.5) * height;
            mesh.vertices.push(PlantVertex {
                position: [x, ground_height(x, z), z],
                normal: [0.0; 3],
                color: [0.0, 0.0, 0.0, material::GROUND as f32],
                plant: [0.5, 0.5, 1.0],
                uv: [i as f32 / segments_x as f32, j as f32 / segments_z as f32],
            });
        }
    }
    let stride = segments_x + 1;
    for j in 0..segments_z {
        for i in 0..segments_x {
            let a = start + j * stride + i;
            let b = a + stride;
            mesh.indices.extend([a, a + 1, b, b, a + 1, b + 1]);
        }
    }
}

/// A centripetal Catmull-Rom sample (`CatmullRomCurve3` default curve type).
fn catmull_rom(points: &[[f32; 3]], t: f32) -> [f32; 3] {
    let count = points.len();
    let p = (count - 1) as f32 * t;
    let i = (p.floor() as usize).min(count - 2);
    let local = p - i as f32;
    let p0 = points[i.saturating_sub(1)];
    let p1 = points[i];
    let p2 = points[i + 1];
    let p3 = points[(i + 2).min(count - 1)];
    let alpha = 0.5;
    let distance = |a: [f32; 3], b: [f32; 3]| {
        ((a[0] - b[0]).powi(2) + (a[1] - b[1]).powi(2) + (a[2] - b[2]).powi(2)).sqrt()
    };
    let t0 = 0.0;
    let t1 = t0 + distance(p0, p1).powf(alpha).max(1e-4);
    let t2 = t1 + distance(p1, p2).powf(alpha).max(1e-4);
    let t3 = t2 + distance(p2, p3).powf(alpha).max(1e-4);
    let tt = t1 + (t2 - t1) * local;
    let mix = |a: [f32; 3], b: [f32; 3], ta: f32, tb: f32| {
        let w = (tt - ta) / (tb - ta);
        [
            a[0] + (b[0] - a[0]) * w,
            a[1] + (b[1] - a[1]) * w,
            a[2] + (b[2] - a[2]) * w,
        ]
    };
    let a1 = mix(p0, p1, t0, t1);
    let a2 = mix(p1, p2, t1, t2);
    let a3 = mix(p2, p3, t2, t3);
    let b1 = mix(a1, a2, t0, t2);
    let b2 = mix(a2, a3, t1, t3);
    mix(b1, b2, t1, t2)
}

fn add_tube(
    mesh: &mut PlantMesh,
    points: &[[f32; 3]],
    segments: usize,
    sides: usize,
    radius_at: impl Fn(f32) -> f32,
    color_at: impl Fn(f32) -> [f32; 3],
    material: u32,
) {
    let start = mesh.vertices.len() as u32;
    let mut previous_normal = [0.0_f32, 1.0, 0.0];
    let mut frames = Vec::new();
    for j in 0..=segments {
        let u = j as f32 / segments as f32;
        let center = catmull_rom(points, u);
        let ahead = catmull_rom(points, (u + 0.001).min(1.0));
        let tangent = [
            ahead[0] - center[0],
            ahead[1] - center[1],
            ahead[2] - center[2],
        ];
        let length = (tangent[0] * tangent[0] + tangent[1] * tangent[1] + tangent[2] * tangent[2])
            .sqrt()
            .max(1e-9);
        let tangent = [
            tangent[0] / length,
            tangent[1] / length,
            tangent[2] / length,
        ];
        let dot = previous_normal[0] * tangent[0]
            + previous_normal[1] * tangent[1]
            + previous_normal[2] * tangent[2];
        let normal = [
            previous_normal[0] - tangent[0] * dot,
            previous_normal[1] - tangent[1] * dot,
            previous_normal[2] - tangent[2] * dot,
        ];
        let length = (normal[0] * normal[0] + normal[1] * normal[1] + normal[2] * normal[2])
            .sqrt()
            .max(1e-9);
        let normal = [normal[0] / length, normal[1] / length, normal[2] / length];
        previous_normal = normal;
        let binormal = [
            tangent[1] * normal[2] - tangent[2] * normal[1],
            tangent[2] * normal[0] - tangent[0] * normal[2],
            tangent[0] * normal[1] - tangent[1] * normal[0],
        ];
        frames.push((center, normal, binormal, u));
    }
    for (center, normal, binormal, u) in &frames {
        let radius = radius_at(*u);
        let col = color_at(*u);
        for k in 0..=sides {
            let angle = k as f32 / sides as f32 * std::f32::consts::TAU;
            let offset = [
                normal[0] * angle.cos() + binormal[0] * angle.sin(),
                normal[1] * angle.cos() + binormal[1] * angle.sin(),
                normal[2] * angle.cos() + binormal[2] * angle.sin(),
            ];
            mesh.vertices.push(PlantVertex {
                position: [
                    center[0] + offset[0] * radius,
                    center[1] + offset[1] * radius,
                    center[2] + offset[2] * radius,
                ],
                normal: offset,
                color: [col[0], col[1], col[2], material as f32],
                plant: [0.5, 1.0, 0.8],
                uv: [*u, k as f32 / sides as f32],
            });
        }
    }
    for j in 0..segments {
        for k in 0..sides {
            let a = start + (j * (sides + 1) + k) as u32;
            let b = a + sides as u32 + 1;
            mesh.indices.extend([a, b, a + 1, b, b + 1, a + 1]);
        }
    }
}

fn add_icosahedron(mesh: &mut PlantMesh, matrix: &Mat4, color: [f32; 3]) {
    let t = (1.0 + 5.0_f32.sqrt()) / 2.0;
    let base = [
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
    ];
    let faces = [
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
    let start = mesh.vertices.len() as u32;
    for point in base {
        let length = (point[0] * point[0] + point[1] * point[1] + point[2] * point[2]).sqrt();
        let p = [point[0] / length, point[1] / length, point[2] / length];
        let position = transform_point(matrix, p);
        let normal = [
            matrix[0] * p[0] + matrix[4] * p[1] + matrix[8] * p[2],
            matrix[1] * p[0] + matrix[5] * p[1] + matrix[9] * p[2],
            matrix[2] * p[0] + matrix[6] * p[1] + matrix[10] * p[2],
        ];
        let length = (normal[0] * normal[0] + normal[1] * normal[1] + normal[2] * normal[2])
            .sqrt()
            .max(1e-9);
        mesh.vertices.push(PlantVertex {
            position,
            normal: [normal[0] / length, normal[1] / length, normal[2] / length],
            color: [color[0], color[1], color[2], material::SUBSTRATE as f32],
            plant: [0.5, 1.0, 0.8],
            uv: [0.0; 2],
        });
    }
    for face in faces {
        mesh.indices.extend(face.map(|index| start + index as u32));
    }
}

/// Build the whole forest (`forest.js: createForest` + `substrate.js`).
///
/// `detail` scales the moss/accents/litter counts (1 = upstream).
pub fn forest(detail: u32) -> Forest {
    let mut forest = Forest::default();
    add_plane(&mut forest.ground, 18.0, 18.0, 240, 240);
    forest.ground.compute_normals();

    let mut random = Random::new(161_611);
    let mut buckets: Vec<Vec<Mat4>> = vec![Vec::new(); 5];
    let add_tuft = |random: &mut Random,
                    buckets: &mut Vec<Vec<Mat4>>,
                    x: f32,
                    z: f32,
                    scale: f32,
                    variant: usize| {
        let position = [x, ground_height(x, z) - 0.009, z];
        let rotation = [
            (random.next() - 0.5) * 0.5,
            random.next() * std::f32::consts::TAU,
            (random.next() - 0.5) * 0.5,
        ];
        let scale_y = scale * (0.65 + random.next() * 0.3);
        buckets[variant].push(compose(position, rotation, [scale, scale_y, scale]));
    };
    let cushions = super::spore_grove_data::cushions();
    let attempts = (5200 / detail.max(1)).max(300);
    for i in 0..attempts {
        let clustered = i < 1700;
        let colony_center = cushions[i as usize % cushions.len()];
        let a = random.next() * std::f32::consts::TAU;
        let r = (if clustered { colony_center.radius } else { 2.7 }) * random.next().sqrt();
        let x = a.cos() * r + if clustered { colony_center.x } else { 0.0 };
        let z = a.sin() * r + if clustered { colony_center.z } else { 0.0 };
        let colony = noise(x * 1.3, 7.0, z * 1.3);
        if !clustered && random.next() > colony * 0.95 + 0.15 {
            continue;
        }
        let scale = 1.2 + random.next() * 0.65;
        add_tuft(&mut random, &mut buckets, x, z, scale, (i % 5) as usize);
    }
    for m in mushrooms() {
        let radius = stem_radius(m, 0.0);
        for i in 0..12 {
            let a = random.next() * std::f32::consts::TAU;
            let r = radius + 0.013 + random.next() * 0.065;
            let scale = 0.52 + random.next() * 0.48;
            add_tuft(
                &mut random,
                &mut buckets,
                m.x + a.cos() * r,
                m.z + a.sin() * r,
                scale,
                i % 5,
            );
        }
    }
    forest.tufts = buckets.iter().map(Vec::len).sum();
    forest.leaves = forest.tufts * 118; // 15..19 leaves per shoot, 7 shoots
    forest.moss_instances = buckets;

    let accents_count = (155 / detail.max(1)).max(8);
    for i in 0..accents_count {
        let a = random.next() * std::f32::consts::TAU;
        let r = 0.25 + random.next().sqrt() * 2.05;
        let x = a.cos() * r;
        let z = a.sin() * r;
        let mut geometry = accent_geometry(4200 + i, i as usize % 2);
        let matrix = compose(
            [x, ground_height(x, z) + 0.012, z],
            [0.0, random.next() * std::f32::consts::TAU, 0.0],
            [0.65 + random.next() * 0.55; 3],
        );
        for vertex in &mut geometry.vertices {
            vertex.position = transform_point(&matrix, vertex.position);
        }
        forest.accents.append(geometry);
    }
    forest.accents.compute_normals();

    for _ in 0..28 / detail.max(1) {
        let x = (random.next() - 0.5) * 5.0;
        let z = (random.next() - 0.5) * 5.0;
        let points: Vec<[f32; 3]> = (0..6)
            .map(|j| {
                let t = j as f32 / 5.0;
                [
                    x + (t - 0.5) * (0.4 + random.next() * 0.5),
                    ground_height(x, z) + 0.012 + (j as f32).sin() * 0.02,
                    z + j as f32 * 0.025,
                ]
            })
            .collect();
        let radius = 0.008 + random.next() * 0.018;
        add_tube(
            &mut forest.bark,
            &points,
            25,
            7,
            |_| radius,
            |_| [0.02, 0.012, 0.006],
            material::BARK,
        );
    }
    forest.bark.compute_normals();

    let litter_count = 45 / detail.max(1);
    for i in 0..litter_count {
        let a = random.next() * std::f32::consts::TAU;
        let r = 0.75 + random.next() * 2.2;
        let x = a.cos() * r;
        let z = a.sin() * r;
        let mut leaf = leaf_geometry(i + 931);
        let angle = [0.0, random.next() * std::f32::consts::TAU, 0.0];
        let scale = 0.16 + random.next() * 0.20;
        let matrix = compose(
            [x, ground_height(x, z) + 0.06, z],
            [
                (random.next() - 0.5) * 0.6,
                angle[1],
                (random.next() - 0.5) * 0.8,
            ],
            [scale; 3],
        );
        for vertex in &mut leaf.vertices {
            vertex.position = transform_point(&matrix, vertex.position);
        }
        forest.litter.append(leaf);
    }
    forest.litter.compute_normals();

    // `substrate.js`: mycelial cords, downy fibres and adhering humus.
    let mut substrate_random = Random::new(1);
    for m in mushrooms() {
        let mut random = Random::new(m.seed as u32 + 9173);
        let soil = ground_height(m.x, m.z);
        let stipe_point = |a: f32, y: f32| {
            let u = ((y - 0.015) / (m.h - m.r * 0.10)).clamp(0.0, 1.0);
            let r = stem_radius(m, u);
            [
                m.x + m.bend * u * u + (u * std::f32::consts::PI).sin() * 0.027 + a.cos() * r,
                y,
                m.z + (u * std::f32::consts::PI).sin() * 0.035 + a.sin() * r,
            ]
        };
        let cords = (14.0 + m.r * 16.0) as usize / detail.max(1) as usize;
        for _i in 0..cords.max(2) {
            let a = random.next() * std::f32::consts::TAU;
            let start = stipe_point(a, soil + 0.018 + random.next() * 0.045);
            let length = 0.035 + random.next() * (0.045 + m.r * 0.16);
            let bend = (random.next() - 0.5) * 0.8;
            let points: Vec<[f32; 3]> = (0..7)
                .map(|j| {
                    let u = j as f32 / 6.0;
                    let angle = a + bend * u;
                    let x = start[0] + angle.cos() * length * u;
                    let z = start[2] + angle.sin() * length * u;
                    let ground = ground_height(x, z) + 0.001;
                    [
                        x,
                        ground
                            + (start[1] - ground) * (1.0 - u).powi(3)
                            + (u * std::f32::consts::PI).sin() * 0.003,
                        z,
                    ]
                })
                .collect();
            let tint = lerp3(
                linear_color(0xb7b699),
                linear_color(0xe2d6b5),
                random.next() * 0.5,
            );
            let radius = 0.0008 + random.next() * 0.0012 + m.r * 0.0008;
            add_tube(
                &mut forest.mycelium,
                &points,
                14,
                5,
                |u| radius * (0.10 + 0.90 * (1.0 - u).powf(0.9)),
                |u| lerp3(tint, [0.07, 0.07, 0.03], u * u * 0.65),
                material::MYCELIUM,
            );
        }
        let grains = (30.0 + m.r * 50.0) as usize / detail.max(1) as usize;
        for i in 0..grains.max(2) {
            let a = random.next() * std::f32::consts::TAU;
            let offset = random.next().powi(2) * (0.045 + m.r * 0.12);
            let base = stipe_point(a, soil + 0.012);
            let mut position = [base[0] + a.cos() * offset, 0.0, base[2] + a.sin() * offset];
            position[1] = ground_height(position[0], position[2]) + 0.001;
            let size = 0.002 + random.next().powi(2) * 0.010;
            if i % 4 == 0 {
                let stuck = stipe_point(a, soil + 0.007 + random.next() * 0.024);
                position = [
                    stuck[0] + a.cos() * size * 0.35,
                    stuck[1],
                    stuck[2] + a.sin() * size * 0.35,
                ];
            }
            let rotation = [
                random.next() * 3.0,
                random.next() * 6.0,
                random.next() * 3.0,
            ];
            let scale = [
                size * (0.6 + random.next()),
                size * (0.3 + random.next() * 0.6),
                size * (0.6 + random.next()),
            ];
            let matrix = compose(position, rotation, scale);
            let tint = lerp3(
                linear_color(0x17120b),
                linear_color(0x68513a),
                random.next() * 0.8,
            );
            add_icosahedron(&mut forest.substrate, &matrix, tint);
        }
    }
    forest.mycelium.compute_normals();
    forest.substrate.compute_normals();
    let _ = &mut substrate_random;
    forest
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cap_shells_are_closed() {
        let m = mushrooms()[0];
        let cap = cap_geometry(&m, Detail(1));
        assert!(!cap.vertices.is_empty());
        assert!(cap.vertices.iter().all(|v| {
            v.position.iter().all(|p| p.is_finite())
                && v.normal.iter().all(|n| n.is_finite())
                && v.optical.iter().all(|o| o.is_finite())
        }));
        // The seam ring is duplicated (u = 0 and u = 2pi are separate
        // vertices), so weld by position before counting edge use.
        let mut welded: std::collections::HashMap<[i64; 3], u32> = std::collections::HashMap::new();
        let mut remap = Vec::with_capacity(cap.vertices.len());
        for vertex in &cap.vertices {
            let key = [
                (vertex.position[0] * 1e4).round() as i64,
                (vertex.position[1] * 1e4).round() as i64,
                (vertex.position[2] * 1e4).round() as i64,
            ];
            let next = welded.len() as u32;
            remap.push(*welded.entry(key).or_insert(next));
        }
        let mut edges = std::collections::HashMap::new();
        for triangle in cap.indices.as_chunks::<3>().0 {
            for k in 0..3 {
                let a = remap[triangle[k] as usize];
                let b = remap[triangle[(k + 1) % 3] as usize];
                *edges.entry((a.min(b), a.max(b))).or_insert(0) += 1;
            }
        }
        let open = edges.values().filter(|count| **count != 2).count();
        assert_eq!(open, 0, "cap has {open} non-manifold edges after welding");
    }

    #[test]
    fn gills_cover_the_fin_edge_and_have_positive_thickness() {
        let m = mushrooms()[1];
        let gills = gill_geometry(&m, Detail(1));
        assert!(!gills.vertices.is_empty());
        assert!(
            gills
                .vertices
                .iter()
                .all(|v| v.optical[1] > 0.0 && v.optical[1].is_finite()),
            "every lamella vertex needs a positive slab path"
        );
        // The outer ring reaches the cap radius (GILL_RADIUS).
        let max_u = gills
            .vertices
            .iter()
            .map(|v| v.tissue[0])
            .fold(0.0, f32::max);
        assert!(
            (max_u - GILL_RADIUS).abs() < 1e-4,
            "outer fin ring at {max_u}"
        );
    }

    #[test]
    fn stems_are_buried_below_the_soil() {
        for m in mushrooms() {
            let stem = stem_geometry(m, Detail(1));
            assert!(stem.vertices.iter().any(|v| v.soil_contact < -0.04));
            assert!(stem.vertices.iter().all(|v| v.soil_contact.is_finite()));
            // The stipe reaches the cap underside.
            let max_y = stem
                .vertices
                .iter()
                .map(|v| v.position[1])
                .fold(f32::MIN, f32::max);
            assert!(
                max_y > m.h - m.r * 0.15,
                "stem stops at {max_y} below cap {}",
                m.h
            );
        }
    }

    #[test]
    fn merged_mushrooms_keep_every_cap() {
        let meshes = mushroom_meshes(Detail(4));
        assert!(meshes.caps.vertices.len() > 1000);
        assert!(meshes.gills.vertices.len() > 1000);
        assert!(meshes.stems.vertices.len() > 1000);
        assert_eq!(meshes.caps.indices.len() % 3, 0);
        // Individual ids span all 25 mushrooms.
        let mut ids = [false; 26];
        for vertex in &meshes.caps.vertices {
            ids[vertex.optical[3] as usize] = true;
        }
        assert!(ids[1..=25].iter().all(|seen| *seen));
    }

    #[test]
    fn tuft_detail_levels_follow_the_upstream_triangle_counts() {
        let near = tuft_geometry(170, 7, 6);
        let medium = tuft_geometry(170, 7, 3);
        let far = tuft_geometry(170, 7, 2);
        assert!(near.indices.len() > medium.indices.len());
        assert!(medium.indices.len() > far.indices.len());
        // Six segments give 40 triangles per blade and two give eight; the
        // fixed stem cost is small, so the close level is several times denser.
        let ratio = near.indices.len() as f32 / far.indices.len() as f32;
        assert!(ratio > 3.0, "near/far triangle ratio {ratio}");
        assert_eq!(near.indices.len() % 3, 0);
    }

    #[test]
    fn the_forest_scatters_tufts_and_ground() {
        let forest = forest(8);
        assert_eq!(forest.moss_instances.len(), 5);
        assert!(forest.tufts > 100, "only {} tufts", forest.tufts);
        assert!(!forest.ground.vertices.is_empty());
        assert!(!forest.accents.vertices.is_empty());
        assert!(!forest.litter.vertices.is_empty());
        assert!(!forest.mycelium.vertices.is_empty());
        assert!(!forest.substrate.vertices.is_empty());
        assert!(
            forest
                .moss_instances
                .iter()
                .flatten()
                .all(|m| m.iter().all(|v| v.is_finite()))
        );
        // The floor follows the shared ground height.
        for vertex in &forest.ground.vertices {
            let expected = ground_height(vertex.position[0], vertex.position[2]);
            assert!((vertex.position[1] - expected).abs() < 1e-5);
        }
    }

    #[test]
    fn the_ground_plane_is_18_units_wide() {
        let mut mesh = PlantMesh::default();
        add_plane(&mut mesh, 18.0, 18.0, 4, 4);
        let min = mesh
            .vertices
            .iter()
            .map(|v| v.position[0])
            .fold(f32::MAX, f32::min);
        let max = mesh
            .vertices
            .iter()
            .map(|v| v.position[0])
            .fold(f32::MIN, f32::max);
        assert!((max - min - 18.0).abs() < 1e-5);
    }
}
