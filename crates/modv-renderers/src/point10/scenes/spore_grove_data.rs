//! Spore Grove data generation — the CPU half of the Codevember 2026 / 16
//! "Spore" port.
//!
//! Every generator here is a direct port of mrdoob's MIT-licensed
//! `codevember-2026/16` JavaScript (`random.js`, `terrain.js`, `mushrooms.js`,
//! `canopy-surface.js`, `spatial-grid.js`, `grove-light.js`,
//! `reflection-environment.js`, `tissue-noise.js`). The floating-point
//! arithmetic follows the JS expression order so the layouts, canopy
//! envelopes, emitter allocation and baked lighting match the upstream scene.

#![forbid(unsafe_code)]

use std::sync::OnceLock;

// ————————————————————————————— random / noise —————————————————————————————

/// `random.js: randomSeed` — the mulberry-style 32-bit PRNG.
#[derive(Clone, Copy, Debug)]
pub struct Random(u32);

impl Random {
    /// Seed the generator.
    pub const fn new(seed: u32) -> Self {
        Self(seed)
    }

    /// The next value in `[0, 1)`.
    ///
    /// Named like the JS `random()` closure; implementing [`Iterator`] would
    /// be wrong (the generator has no end).
    #[allow(clippy::should_implement_trait)]
    pub fn next(&mut self) -> f32 {
        self.0 = self.0.wrapping_add(0x6d2b_79f5);
        let mut t = (self.0 ^ (self.0 >> 15)).wrapping_mul(1 | self.0);
        t ^= t.wrapping_add((t ^ (t >> 7)).wrapping_mul(61 | t));
        ((t ^ (t >> 14)) as f64 / 4_294_967_296.0) as f32
    }
}

/// `random.js: clamp`.
pub fn clamp(x: f32, lo: f32, hi: f32) -> f32 {
    x.max(lo).min(hi)
}

/// `random.js: smoothstep`.
pub fn smoothstep(a: f32, b: f32, x: f32) -> f32 {
    let t = clamp((x - a) / (b - a), 0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

fn hash(x: i32, y: i32, z: i32) -> f32 {
    let mut h = (x as u32).wrapping_mul(374_761_393)
        ^ (y as u32).wrapping_mul(668_265_263)
        ^ (z as u32).wrapping_mul(2_147_483_647);
    h = (h ^ (h >> 13)).wrapping_mul(1_274_126_177);
    ((h ^ (h >> 16)) as f64 / 4_294_967_295.0) as f32
}

/// `random.js: noise` — trilinear value noise.
pub fn noise(x: f32, y: f32, z: f32) -> f32 {
    let ix = x.floor() as i32;
    let iy = y.floor() as i32;
    let iz = z.floor() as i32;
    let fx = x - ix as f32;
    let fy = y - iy as f32;
    let fz = z - iz as f32;
    let u = fx * fx * (3.0 - 2.0 * fx);
    let v = fy * fy * (3.0 - 2.0 * fy);
    let w = fz * fz * (3.0 - 2.0 * fz);
    let mut sum = 0.0;
    for k in 0..2 {
        for j in 0..2 {
            for i in 0..2 {
                sum += hash(ix + i, iy + j, iz + k)
                    * if i == 1 { u } else { 1.0 - u }
                    * if j == 1 { v } else { 1.0 - v }
                    * if k == 1 { w } else { 1.0 - w };
            }
        }
    }
    sum
}

// ————————————————————————————— mushroom layout —————————————————————————————

/// One mushroom of the grove (`MUSHROOMS` in `mushrooms.js`).
#[derive(Clone, Copy, Debug)]
pub struct Mushroom {
    /// World x of the cap centre.
    pub x: f32,
    /// World z of the cap centre.
    pub z: f32,
    /// Stem height to the cap underside.
    pub h: f32,
    /// Cap radius.
    pub r: f32,
    /// Stem bend (`bend * 1.3` after the layout map).
    pub bend: f32,
    /// Cap tilt.
    pub tilt: f32,
    /// Stable per-mushroom seed.
    pub seed: f32,
    /// Cap dome height.
    pub dome: f32,
}

/// The base layout before the `bend * 1.3` / `dome` map (`MUSHROOMS`).
const LAYOUT: [(f32, f32, f32, f32, f32, f32, f32); 25] = [
    (-0.64, -0.10, 1.65, 0.77, -0.35, -0.12, 16.0),
    (0.49, 0.03, 1.20, 0.66, 0.26, 0.12, 43.0),
    (-0.05, 0.58, 0.85, 0.49, -0.16, -0.09, 91.0),
    (0.65, -0.64, 0.67, 0.36, 0.19, 0.20, 112.0),
    (-1.04, 0.33, 0.44, 0.24, -0.04, -0.13, 63.0),
    (0.12, -0.82, 1.91, 0.68, -0.09, 0.08, 128.0),
    (1.52, -0.70, 1.64, 0.56, 0.15, 0.12, 151.0),
    (-1.25, -0.76, 1.10, 0.46, -0.13, -0.22, 173.0),
    (-0.60, -1.25, 0.89, 0.41, 0.09, 0.15, 191.0),
    (0.70, -1.35, 1.05, 0.43, 0.11, -0.10, 211.0),
    (-1.58, -0.13, 0.65, 0.35, -0.09, 0.18, 237.0),
    (-1.35, 0.72, 0.54, 0.31, -0.08, -0.18, 257.0),
    (-0.76, 1.03, 0.60, 0.38, 0.06, 0.06, 281.0),
    (0.54, 0.94, 0.57, 0.32, 0.09, 0.15, 307.0),
    (1.18, 0.47, 0.81, 0.39, 0.14, 0.22, 331.0),
    (1.55, -0.16, 0.57, 0.29, 0.05, -0.13, 353.0),
    (-1.79, 0.45, 0.28, 0.17, -0.04, 0.09, 379.0),
    (-0.30, 1.26, 0.35, 0.21, -0.02, -0.14, 401.0),
    (0.94, 1.13, 0.28, 0.19, 0.06, 0.09, 421.0),
    (1.64, 0.69, 0.37, 0.22, 0.07, 0.21, 443.0),
    (1.52, -1.06, 0.49, 0.25, -0.04, -0.18, 467.0),
    (-1.57, -1.20, 0.38, 0.22, -0.04, -0.06, 487.0),
    (-0.93, 1.40, 0.22, 0.14, 0.01, 0.18, 503.0),
    (0.19, 1.48, 0.24, 0.15, 0.04, -0.11, 521.0),
    (-0.22, -1.62, 0.43, 0.25, -0.05, 0.08, 547.0),
];

/// The 25-mushroom grove layout, with the upstream `bend`/`dome` mapping.
pub fn mushrooms() -> &'static [Mushroom; 25] {
    static MUSHROOMS: OnceLock<[Mushroom; 25]> = OnceLock::new();
    MUSHROOMS.get_or_init(|| {
        LAYOUT.map(|(x, z, h, r, bend, tilt, seed)| Mushroom {
            x,
            z,
            h,
            r,
            bend: bend * 1.3,
            tilt,
            seed,
            dome: if r < 0.3 {
                0.48
            } else if r < 0.45 {
                0.32
            } else {
                0.24
            },
        })
    })
}

/// `mushrooms.js: CAP_WAVE_SCALE`.
pub const CAP_WAVE_SCALE: f32 = 0.42;

/// `mushrooms.js: capWave` — the wavy cap rim.
pub fn cap_wave(m: &Mushroom, a: f32) -> f32 {
    (a * 5.0 + m.seed).sin() * 0.065
        + (a * 9.0 + m.seed * 0.3).sin() * 0.023
        + (a * 3.0 + m.seed * 0.8).sin() * 0.092
}

/// `mushrooms.js: stemRadius`.
pub fn stem_radius(m: &Mushroom, u: f32) -> f32 {
    m.r * (0.155 + 0.070 * (-u * 9.0).exp() + 0.018 * (u * 5.0 + m.seed).sin() + 0.080 * u.powi(8))
}

/// `mushrooms.js: GILL_RADIUS`.
pub const GILL_RADIUS: f32 = 0.97;

/// `mushrooms.js: gillEdgeTaper`.
pub fn gill_edge_taper(u: f32) -> f32 {
    1.0 - smoothstep(0.88, GILL_RADIUS, u)
}

/// `mushrooms.js: capPoint` — one point on the cap surface.
///
/// `underside` selects the lower (gill-facing) envelope.
pub fn cap_point(m: &Mushroom, radius: f32, angle: f32, underside: bool) -> [f32; 3] {
    let (u, a, s) = (radius, angle, m.seed);
    let wave = cap_wave(m, a);
    let rim = m.r * (1.0 + wave * u * u);
    let dome = m.dome * (1.0 - u * u).max(0.0).powf(0.68) - 0.06 * (-u * u * 18.0).exp();
    let lower = -0.27 * (1.0 - u).max(0.0).powf(1.2) - 0.008 - 0.024 * smoothstep(0.92, 1.0, u);
    let fold = (0.004 * (a * if m.r > 0.5 { 19.0 } else { 13.0 } + s * 0.2 + u * 6.0).sin()
        + 0.002 * (a * 11.0 + s + u * 9.0).sin())
        * u.powi(4);
    let y = m.h + m.r * if underside { lower } else { dome } + wave * m.r * u.powi(3) + fold * m.r;
    let x = a.cos() * u * rim;
    let z = a.sin() * u * rim * 0.91;
    [m.x + m.bend + x, y + x * m.tilt, m.z + z]
}

// ————————————————————————————— terrain / cushions —————————————————————————————

/// One moss cushion (`terrain.js: cushions`).
#[derive(Clone, Copy, Debug)]
pub struct Cushion {
    /// Centre x.
    pub x: f32,
    /// Centre z.
    pub z: f32,
    /// Radius.
    pub radius: f32,
    /// Height.
    pub height: f32,
}

/// The 96 moss cushions, seeded exactly like `terrain.js`.
pub fn cushions() -> &'static [Cushion; 96] {
    static CUSHIONS: OnceLock<[Cushion; 96]> = OnceLock::new();
    CUSHIONS.get_or_init(|| {
        let mut random = Random::new(160_016);
        std::array::from_fn(|_| {
            let a = random.next() * std::f32::consts::TAU;
            let r = 2.7 * random.next().sqrt();
            Cushion {
                x: a.cos() * r,
                z: a.sin() * r,
                radius: 0.16 + random.next() * 0.19,
                height: 0.07 + random.next() * 0.12,
            }
        })
    })
}

/// `terrain.js: mossHeight`.
pub fn moss_height(x: f32, z: f32) -> f32 {
    let mut h = 0.0_f32;
    for c in cushions() {
        let d2 = ((x - c.x).powi(2) + (z - c.z).powi(2)) / (c.radius * c.radius);
        if d2 < 4.0 {
            h = h.max(c.height * (-d2 * 1.5).exp());
        }
    }
    h
}

/// `terrain.js: groundHeight` — shared by the floor, plants and buried stems.
pub fn ground_height(x: f32, z: f32) -> f32 {
    -0.10
        + 0.14 * (-(x * x + z * z) * 0.55).exp()
        + 0.035 * (x * 3.0 + z).sin() * (z * 4.0).cos()
        + 0.025 * noise(x * 10.0, 2.0, z * 10.0)
        + moss_height(x, z)
}

// ————————————————————————————— canopy surface —————————————————————————————

/// `canopy-surface.js: canopySample` — the warped cap top and fin envelope at
/// one local `(x, z)`, in cap-local height, returned as
/// `[top, bottom, 0, u]`.
pub fn canopy_sample(m: &Mushroom, x: f32, z: f32) -> [f32; 4] {
    let radial = (x * x + z * z).sqrt();
    let angle = z.atan2(x);
    let wave = cap_wave(m, angle);
    let mut u = radial.min(1.0);
    if radial > 1.0 + wave {
        u = 1.0 + (radial - 1.0 - wave);
    } else {
        for _ in 0..5 {
            u = (u - (u * (1.0 + wave * u * u) - radial) / (1.0 + 3.0 * wave * u * u))
                .clamp(0.0, 1.0);
        }
    }
    let q = u.min(1.0);
    let top = cap_point(m, q, angle, false);
    let bottom = cap_point(m, q, angle, true);
    let depth = m.r * (0.026 + 0.135 * (std::f32::consts::PI * q).sin()) * gill_edge_taper(q);
    [top[1] - m.h, bottom[1] - m.h - depth - 0.002, 0.0, u]
}

/// The half-float payload of the canopy texture array, `[layer][y][x] * 4`.
pub const CANOPY_SIZE: usize = 96;

/// The canopy texture extent (`canopy-surface.js: extent`).
pub const CANOPY_EXTENT: f32 = 2.4;

/// Build the canopy surface array (`createCanopySurface`): one RGBA half-float
/// layer per mushroom.
pub fn canopy_surface() -> Vec<u16> {
    let layouts = mushrooms();
    let size = CANOPY_SIZE;
    let mut data = vec![0u16; size * size * layouts.len() * 4];
    for (layer, m) in layouts.iter().enumerate() {
        for y in 0..size {
            for x in 0..size {
                let bounds = canopy_sample(
                    m,
                    ((x as f32 + 0.5) / size as f32 - 0.5) * CANOPY_EXTENT,
                    ((y as f32 + 0.5) / size as f32 - 0.5) * CANOPY_EXTENT,
                );
                let offset = ((layer * size + y) * size + x) * 4;
                for k in 0..4 {
                    data[offset + k] = half_from_f32(bounds[k]);
                }
            }
        }
    }
    data
}

// ————————————————————————————— spatial grid / emitters —————————————————————————————

/// The static cap broad phase (`spatial-grid.js: createCapGrid`).
#[derive(Clone, Debug)]
pub struct CapGrid {
    /// Cells per axis.
    pub size: usize,
    /// Cell edge length.
    pub cell_size: f32,
    /// World coordinate of the grid's minimum corner.
    pub origin: f32,
    /// Indices per cell (padded to a multiple of four).
    pub stride: usize,
    /// Cap count per cell.
    pub counts: Vec<u32>,
    /// Flattened cap indices.
    pub indices: Vec<u32>,
}

/// `spatial-grid.js: createCapGrid` with the air field's obstacle padding.
///
/// Upstream builds two grids: the spore collision grid uses the default
/// `.025` and the shared air field uses `.23`. One grid serves both here;
/// `.23` is the exact air-field match, and the extra caps it puts in each
/// cell are inert for the spores because every hit is an exact shape test.
pub fn cap_grid() -> CapGrid {
    cap_grid_with(12, 0.55, 0.23)
}

/// `spatial-grid.js: createCapGrid` with explicit options.
pub fn cap_grid_with(size: usize, cell_size: f32, padding: f32) -> CapGrid {
    let layouts = mushrooms();
    let origin = -(size as f32) * cell_size / 2.0;
    let mut cells: Vec<Vec<usize>> = vec![Vec::new(); size * size];
    for z in 0..size {
        for x in 0..size {
            let x0 = origin + x as f32 * cell_size;
            let z0 = origin + z as f32 * cell_size;
            for (index, m) in layouts.iter().enumerate() {
                let cx = m.x + m.bend;
                let cz = m.z;
                let dx = (x0 - cx).max(0.0).max(cx - x0 - cell_size);
                let dz = (z0 - cz).max(0.0).max(cz - z0 - cell_size);
                if dx * dx + dz * dz < (m.r * 1.20 + padding).powi(2) {
                    cells[z * size + x].push(index);
                }
            }
        }
    }
    let stride = 4.max((cells.iter().map(Vec::len).max().unwrap_or(0).div_ceil(4)) * 4);
    CapGrid {
        size,
        cell_size,
        origin,
        stride,
        counts: cells.iter().map(|cell| cell.len() as u32).collect(),
        indices: cells
            .iter()
            .flat_map(|cell| (0..stride).map(|i| cell.get(i).copied().unwrap_or(0) as u32))
            .collect(),
    }
}

/// `spatial-grid.js: createEmitterTable` — 256 emission slots weighted 35%
/// equally and 65% by cap area.
pub fn emitter_table() -> [u32; 256] {
    let layouts = mushrooms();
    let total: f32 = layouts.iter().map(|m| m.r * m.r).sum();
    let weights: Vec<f32> = layouts
        .iter()
        .map(|m| 0.35 / layouts.len() as f32 + 0.65 * m.r * m.r / total)
        .collect();
    std::array::from_fn(|i| {
        let area = (i as f32 + 0.5) / 256.0;
        let mut sum = 0.0;
        for (j, weight) in weights.iter().enumerate() {
            sum += weight;
            if sum >= area {
                return j as u32;
            }
        }
        (layouts.len() - 1) as u32
    })
}

// ————————————————————————————— grove light volume —————————————————————————————

/// Grove irradiance volume dimensions (`grove-light.js`).
pub const GROVE_WIDTH: usize = 64;
/// Grove irradiance volume height.
pub const GROVE_HEIGHT: usize = 24;
/// Grove irradiance volume depth.
pub const GROVE_DEPTH: usize = 64;

/// The baked grove irradiance and dominant light direction, RGBA half floats.
pub struct GroveLight {
    /// Diffuse irradiance, `GROVE_WIDTH * GROVE_HEIGHT * GROVE_DEPTH * 4` halfs.
    pub energy: Vec<u16>,
    /// Dominant light direction, same layout.
    pub direction: Vec<u16>,
}

struct GroveLamp {
    color: [f32; 3],
    power: f32,
    range: f32,
    position: [f32; 3],
}

fn color(hex: &str) -> [f32; 3] {
    let value = u32::from_str_radix(hex.trim_start_matches('#'), 16).expect("hex colour");
    [
        ((value >> 16) & 0xff) as f32 / 255.0,
        ((value >> 8) & 0xff) as f32 / 255.0,
        (value & 0xff) as f32 / 255.0,
    ]
}

fn lerp3(a: [f32; 3], b: [f32; 3], t: f32) -> [f32; 3] {
    [
        a[0] + (b[0] - a[0]) * t,
        a[1] + (b[1] - a[1]) * t,
        a[2] + (b[2] - a[2]) * t,
    ]
}

/// `grove-light.js: createGroveLight` — bake the steady stem/fin bounce into a
/// 64x24x64 irradiance volume plus a direction volume.
pub fn grove_light() -> GroveLight {
    let layouts = mushrooms();
    let mut lights = vec![
        GroveLamp {
            color: color("#c7ff78"),
            power: 0.22,
            range: 1.1,
            position: [-0.9, 0.19, 0.45],
        },
        GroveLamp {
            color: color("#57ffd5"),
            power: 0.19,
            range: 1.1,
            position: [0.85, 0.16, 0.65],
        },
        GroveLamp {
            color: color("#76ffb0"),
            power: 0.12,
            range: 1.1,
            position: [-0.15, 0.22, -0.75],
        },
    ];
    for (index, m) in layouts.iter().enumerate() {
        let trait_value = ((index + 1) as f32 * 12.9898).sin() * 43_758.546;
        let individual = trait_value - trait_value.floor();
        let tint = lerp3(color("#c5ff72"), color("#65ffc5"), individual);
        lights.push(GroveLamp {
            color: tint,
            power: 0.018 + 0.10 * m.r * m.r,
            range: 0.35 + 0.60 * m.r,
            position: [m.x, 0.14, m.z],
        });
        lights.push(GroveLamp {
            color: color("#ffb74d"),
            power: 0.09 * m.r * m.r,
            range: 0.10 + 1.6 * m.r,
            position: [m.x + m.bend, m.h - m.r * 0.28, m.z],
        });
    }

    let count = GROVE_WIDTH * GROVE_HEIGHT * GROVE_DEPTH;
    let mut energy = vec![0u16; count * 4];
    let mut direction = vec![0u16; count * 4];
    for z in 0..GROVE_DEPTH {
        for y in 0..GROVE_HEIGHT {
            for x in 0..GROVE_WIDTH {
                let p = [
                    (x as f32 + 0.5) / GROVE_WIDTH as f32 * 6.0 - 3.0,
                    (y as f32 + 0.5) / GROVE_HEIGHT as f32 * 2.4 - 0.2,
                    (z as f32 + 0.5) / GROVE_DEPTH as f32 * 6.0 - 3.0,
                ];
                let mut sum = [0.0_f32; 3];
                let mut axis = [0.0_f32; 3];
                for light in &lights {
                    let offset = [
                        light.position[0] - p[0],
                        light.position[1] - p[1],
                        light.position[2] - p[2],
                    ];
                    let d2 = offset[0] * offset[0] + offset[1] * offset[1] + offset[2] * offset[2];
                    let fade = (1.0 - (d2 / (light.range * light.range)).powi(2))
                        .max(0.0)
                        .powi(2);
                    let flux = light.power * fade / (d2 + 0.025);
                    for k in 0..3 {
                        sum[k] += light.color[k] * flux;
                    }
                    let length = d2.sqrt().max(1e-9);
                    let luminance =
                        light.color[0] * 0.2126 + light.color[1] * 0.7152 + light.color[2] * 0.0722;
                    for k in 0..3 {
                        axis[k] += offset[k] / length * flux * luminance;
                    }
                }
                let length = (axis[0] * axis[0] + axis[1] * axis[1] + axis[2] * axis[2])
                    .sqrt()
                    .max(1e-9);
                let i = ((z * GROVE_HEIGHT + y) * GROVE_WIDTH + x) * 4;
                let energy_values = [sum[0], sum[1], sum[2], 1.0];
                let direction_values = [axis[0] / length, axis[1] / length, axis[2] / length, 1.0];
                for k in 0..4 {
                    energy[i + k] = half_from_f32(energy_values[k]);
                    direction[i + k] = half_from_f32(direction_values[k]);
                }
            }
        }
    }
    GroveLight { energy, direction }
}

// ————————————————————————————— reflection environment —————————————————————————————

/// The reflection environment size (`reflection-environment.js`).
pub const ENV_WIDTH: usize = 512;
/// The reflection environment height.
pub const ENV_HEIGHT: usize = 256;
/// Mip levels generated for roughness-dependent environment lookups.
pub const ENV_MIPS: u32 = 6;

/// `reflection-environment.js: createReflectionEnvironment` plus a box-filtered
/// mip chain for roughness-dependent specular lookups.
///
/// Returns `ENV_MIPS` RGBA half-float equirectangular levels.
pub fn reflection_environment() -> Vec<Vec<u16>> {
    let lobes: [([f32; 3], &str, f32, f32); 6] = [
        ([0.8, 0.45, -0.65], "#9bd8ff", 3.4, 9.0),
        ([-0.5, 0.9, 0.25], "#e1edff", 2.4, 4.0),
        ([-0.7, 0.3, 0.65], "#d6e3ef", 0.75, 3.0),
        ([-0.5, 0.3, -1.0], "#ffcea1", 2.6, 11.0),
        ([-0.65, -0.18, -0.5], "#d2ed99", 1.0, 5.0),
        ([0.5, -0.35, 0.4], "#7caa83", 0.22, 2.0),
    ];
    let lobes: Vec<([f32; 3], [f32; 3], f32, f32)> = lobes
        .iter()
        .map(|(direction, tint, power, width)| {
            let length = (direction[0] * direction[0]
                + direction[1] * direction[1]
                + direction[2] * direction[2])
                .sqrt();
            (
                [
                    direction[0] / length,
                    direction[1] / length,
                    direction[2] / length,
                ],
                color(tint),
                *power,
                *width,
            )
        })
        .collect();

    let base = ENV_WIDTH * ENV_HEIGHT;
    let mut level0 = vec![0f32; base * 4];
    for y in 0..ENV_HEIGHT {
        for x in 0..ENV_WIDTH {
            let theta = (y as f32 + 0.5) / ENV_HEIGHT as f32 * std::f32::consts::PI;
            let phi = ((x as f32 + 0.5) / ENV_WIDTH as f32 - 0.5) * std::f32::consts::TAU;
            let direction = [
                theta.sin() * phi.cos(),
                theta.cos(),
                theta.sin() * phi.sin(),
            ];
            let sky = direction[1].max(0.0);
            let mut value = [
                0.006 + sky * 0.018,
                0.009 + sky * 0.024,
                0.010 + sky * 0.035,
            ];
            for (lobe, tint, power, width) in &lobes {
                let dot = direction[0] * lobe[0] + direction[1] * lobe[1] + direction[2] * lobe[2];
                let energy = ((dot - 1.0) * width).exp() * power;
                for k in 0..3 {
                    value[k] += tint[k] * energy;
                }
            }
            let i = (y * ENV_WIDTH + x) * 4;
            level0[i..i + 3].copy_from_slice(&value);
            level0[i + 3] = 1.0;
        }
    }

    let mut levels: Vec<Vec<u16>> = Vec::new();
    let mut width = ENV_WIDTH;
    let mut height = ENV_HEIGHT;
    let mut current = level0;
    for mip in 0..ENV_MIPS {
        levels.push(current.iter().map(|value| half_from_f32(*value)).collect());
        if mip + 1 == ENV_MIPS {
            break;
        }
        let next_width = (width / 2).max(1);
        let next_height = (height / 2).max(1);
        let mut next = vec![0f32; next_width * next_height * 4];
        for y in 0..next_height {
            for x in 0..next_width {
                let mut sum = [0f32; 4];
                for dy in 0..2 {
                    for dx in 0..2 {
                        let sx = (x * 2 + dx).min(width - 1);
                        let sy = (y * 2 + dy).min(height - 1);
                        let i = (sy * width + sx) * 4;
                        for k in 0..4 {
                            sum[k] += current[i + k];
                        }
                    }
                }
                let i = (y * next_width + x) * 4;
                for k in 0..4 {
                    next[i + k] = sum[k] / 4.0;
                }
            }
        }
        current = next;
        width = next_width;
        height = next_height;
    }
    levels
}

// ————————————————————————————— tissue noise volume —————————————————————————————

/// `tissue-noise.js` volume edge length.
pub const TISSUE_NOISE_SIZE: usize = 64;

/// `tissue-noise.js: createTissueNoise` — a 64^3 periodic R8 value-noise volume
/// for continuous fungal tissue grain.
pub fn tissue_noise() -> Vec<u8> {
    let cells = 32usize;
    let size = TISSUE_NOISE_SIZE;
    let mut random = Random::new(160_326);
    let lattice: Vec<f32> = (0..cells * cells * cells).map(|_| random.next()).collect();
    let value =
        |x: usize, y: usize, z: usize| lattice[((z & 31) * cells + (y & 31)) * cells + (x & 31)];
    let smooth = |x: f32| x * x * (3.0 - 2.0 * x);
    let lerp = |a: f32, b: f32, t: f32| a + (b - a) * t;
    let mut data = vec![0u8; size * size * size];
    for z in 0..size {
        for y in 0..size {
            for x in 0..size {
                let px = (x as f32 + 0.5) * 0.5;
                let py = (y as f32 + 0.5) * 0.5;
                let pz = (z as f32 + 0.5) * 0.5;
                let ix = px.floor() as usize;
                let iy = py.floor() as usize;
                let iz = pz.floor() as usize;
                let fx = smooth(px - ix as f32);
                let fy = smooth(py - iy as f32);
                let fz = smooth(pz - iz as f32);
                let a = lerp(
                    lerp(value(ix, iy, iz), value(ix + 1, iy, iz), fx),
                    lerp(value(ix, iy + 1, iz), value(ix + 1, iy + 1, iz), fx),
                    fy,
                );
                let b = lerp(
                    lerp(value(ix, iy, iz + 1), value(ix + 1, iy, iz + 1), fx),
                    lerp(value(ix, iy + 1, iz + 1), value(ix + 1, iy + 1, iz + 1), fx),
                    fy,
                );
                data[(z * size + y) * size + x] = (lerp(a, b, fz) * 255.0).round() as u8;
            }
        }
    }
    data
}

// ————————————————————————————— half-float conversion —————————————————————————————

/// Convert an `f32` to an IEEE 754 binary16 bit pattern.
pub fn half_from_f32(value: f32) -> u16 {
    let bits = value.to_bits();
    let sign = ((bits >> 16) & 0x8000) as u16;
    let exponent = ((bits >> 23) & 0xff) as i32;
    let mantissa = bits & 0x7f_ffff;
    if exponent == 0xff {
        return sign | 0x7c00 | if mantissa != 0 { 0x200 } else { 0 };
    }
    let half_exponent = exponent - 127 + 15;
    if half_exponent >= 0x1f {
        return sign | 0x7c00;
    }
    if half_exponent <= 0 {
        if half_exponent < -10 {
            return sign;
        }
        let mantissa = (mantissa | 0x80_0000) >> (1 - half_exponent);
        return sign | ((mantissa + 0x1000) >> 13) as u16;
    }
    let mantissa = mantissa + 0x1000;
    let rounded = mantissa >> 13;
    if rounded == 0x400 {
        return sign | (((half_exponent + 1) as u16) << 10);
    }
    sign | ((half_exponent as u16) << 10) | rounded as u16
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_grove_has_the_upstream_mushroom_layout() {
        let layouts = mushrooms();
        assert_eq!(layouts.len(), 25);
        let tallest = layouts.iter().cloned().fold(f32::MIN, |a, m| a.max(m.h));
        assert!((tallest - 1.91).abs() < 1e-6, "tallest cap is {tallest}");
        // Upstream applies the 1.3 bend scale and the radius-based dome.
        assert!((layouts[0].bend + 0.455).abs() < 1e-6);
        assert!((layouts[0].dome - 0.24).abs() < 1e-6);
        assert!((layouts[16].dome - 0.48).abs() < 1e-6);
        assert!(
            layouts
                .iter()
                .all(|m| m.x.is_finite() && m.h > 0.0 && m.r > 0.0)
        );
    }

    #[test]
    fn cap_centres_stay_distinct() {
        // The upstream layout was adjusted until no cap/cap or stem/cap
        // intersection was detected; the centres are therefore separated by
        // more than the smallest cap radius.
        let layouts = mushrooms();
        for (i, a) in layouts.iter().enumerate() {
            for (j, b) in layouts.iter().enumerate().skip(i + 1) {
                let distance = ((a.x + a.bend) - (b.x + b.bend)).hypot(a.z - b.z);
                assert!(
                    distance > a.r.min(b.r),
                    "caps {i} and {j} are stacked at {distance}"
                );
            }
        }
    }

    #[test]
    fn terrain_and_canopy_are_finite() {
        // The floor is finite over the whole 18x18 plane and matches the
        // shared ground height the stems are buried into.
        for i in -10..=10 {
            for j in -10..=10 {
                let (x, z) = (i as f32 * 0.9, j as f32 * 0.9);
                let h = ground_height(x, z);
                assert!(h.is_finite());
                assert!(h > -0.6 && h < 0.6, "ground height {h} at {x},{z}");
            }
        }
        for m in mushrooms() {
            for point in [
                canopy_sample(m, 0.0, 0.0),
                canopy_sample(m, 0.5, 0.2),
                canopy_sample(m, 1.1, -0.7),
            ] {
                assert!(point.iter().all(|v| v.is_finite()));
                assert!(
                    point[0] >= point[1],
                    "cap top {} must be above the fin envelope {}",
                    point[0],
                    point[1]
                );
            }
        }
    }

    #[test]
    fn the_emitter_table_covers_every_mushroom() {
        let table = emitter_table();
        assert_eq!(table.len(), 256);
        assert!(table.iter().all(|index| (*index as usize) < 25));
        let mut seen = [false; 25];
        for index in table {
            seen[index as usize] = true;
        }
        assert!(
            seen.iter().all(|s| *s),
            "every mushroom must emit: {seen:?}"
        );
        // The allocation is area-weighted, so the large caps own more slots
        // than the smallest ones.
        let large = (table.iter().filter(|i| **i == 0).count()) as f32;
        let small = (table.iter().filter(|i| **i == 22).count()) as f32;
        assert!(large > small, "large cap {large} vs small {small}");
    }

    #[test]
    fn the_cap_grid_covers_each_cap() {
        let grid = cap_grid();
        assert_eq!(grid.size, 12);
        assert_eq!(grid.counts.len(), 144);
        assert_eq!(grid.indices.len(), 144 * grid.stride);
        for (index, m) in mushrooms().iter().enumerate() {
            let cx = m.x + m.bend;
            let cz = m.z;
            let x = ((cx - grid.origin) / grid.cell_size).floor() as usize;
            let z = ((cz - grid.origin) / grid.cell_size).floor() as usize;
            let x = x.min(grid.size - 1);
            let z = z.min(grid.size - 1);
            let cell = z * grid.size + x;
            assert!(grid.counts[cell] > 0, "cap {index} has no broad-phase cell");
            assert!(
                (0..grid.counts[cell] as usize)
                    .any(|i| { grid.indices[cell * grid.stride + i] as usize == index }),
                "cap {index} is missing from its centre cell"
            );
        }
    }

    #[test]
    fn the_grove_light_glows_near_the_stem_bases() {
        let light = grove_light();
        let count = GROVE_WIDTH * GROVE_HEIGHT * GROVE_DEPTH * 4;
        assert_eq!(light.energy.len(), count);
        assert_eq!(light.direction.len(), count);
        let energy_at = |x: usize, y: usize, z: usize| {
            let i = ((z * GROVE_HEIGHT + y) * GROVE_WIDTH + x) * 4;
            half_to_f32(light.energy[i])
        };
        let m = mushrooms()[0];
        let x = (((m.x + 3.0) / 6.0) * GROVE_WIDTH as f32) as usize;
        let z = (((m.z + 3.0) / 6.0) * GROVE_DEPTH as f32) as usize;
        let near = energy_at(x.min(GROVE_WIDTH - 1), 2, z.min(GROVE_DEPTH - 1));
        let far = energy_at(GROVE_WIDTH - 1, GROVE_HEIGHT - 1, GROVE_DEPTH - 1);
        assert!(near > far, "stem base {near} must out-glow a corner {far}");
        assert!(near > 0.0);
    }

    #[test]
    fn the_reflection_environment_has_sky_and_ground_tone() {
        let levels = reflection_environment();
        assert_eq!(levels.len(), ENV_MIPS as usize);
        assert_eq!(levels[0].len(), ENV_WIDTH * ENV_HEIGHT * 4);
        assert!(levels[0].iter().any(|v| *v != 0));
        // The top of the equirect map (sky) is bluer than the bottom (bounce).
        let top = half_to_f32(levels[0][(ENV_WIDTH / 2) * 4 + 2]);
        let bottom_row = ENV_HEIGHT - 2;
        let bottom = half_to_f32(levels[0][(bottom_row * ENV_WIDTH + ENV_WIDTH / 2) * 4 + 2]);
        assert!(top > bottom, "sky {top} should exceed the ground {bottom}");
    }

    #[test]
    fn the_tissue_noise_volume_is_varied() {
        let data = tissue_noise();
        assert_eq!(data.len(), TISSUE_NOISE_SIZE.pow(3));
        let min = *data.iter().min().unwrap();
        let max = *data.iter().max().unwrap();
        assert!(
            max - min > 100,
            "tissue noise range {min}..{max} is too flat"
        );
        // The upstream volume is a 32-cell lattice sampled at half-cell steps;
        // the average absolute step documents that it is value noise rather
        // than white noise.
        let mut steps = 0u64;
        let mut total = 0u64;
        for z in 0..TISSUE_NOISE_SIZE {
            for y in 0..TISSUE_NOISE_SIZE {
                for x in 0..TISSUE_NOISE_SIZE - 1 {
                    let a = data[(z * TISSUE_NOISE_SIZE + y) * TISSUE_NOISE_SIZE + x] as i32;
                    let b = data[(z * TISSUE_NOISE_SIZE + y) * TISSUE_NOISE_SIZE + x + 1] as i32;
                    steps += (a - b).unsigned_abs() as u64;
                    total += 1;
                }
            }
        }
        let mean = steps as f64 / total as f64;
        assert!(
            (4.0..48.0).contains(&mean),
            "mean tissue-noise step {mean} is not in the interpolated range"
        );
    }

    #[test]
    fn half_conversion_matches_known_values() {
        assert_eq!(half_from_f32(0.0), 0);
        assert_eq!(half_from_f32(1.0), 0x3c00);
        assert_eq!(half_from_f32(-2.0), 0xc000);
        assert_eq!(half_from_f32(65_504.0), 0x7bff);
        assert!((half_to_f32(half_from_f32(0.37)) - 0.37).abs() < 0.001);
    }

    fn half_to_f32(bits: u16) -> f32 {
        let sign = ((bits & 0x8000) as u32) << 16;
        let exponent = ((bits >> 10) & 0x1f) as u32;
        let mantissa = (bits & 0x3ff) as u32;
        let value = if exponent == 0 {
            (mantissa as f32) * 2f32.powi(-24)
        } else if exponent == 31 {
            f32::INFINITY
        } else {
            (1.0 + mantissa as f32 / 1024.0) * 2f32.powi(exponent as i32 - 15)
        };
        f32::from_bits(sign | value.to_bits())
    }
}
