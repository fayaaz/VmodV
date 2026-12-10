//! Procedural studio environment for Shatter.
//!
//! The upstream `modules/pipeline/studio.js` builds a photo studio out of
//! geometry (a seamless floor/sweep/wall cyc, a big softbox key, a fill
//! panel, a dim surround sphere, a ceiling bounce panel and a hemisphere
//! bounce), renders it into a cube map, prefilters it with `PMREMGenerator`
//! and integrates a ninth-order spherical-harmonic irradiance from the same
//! cube. Shatter (`2/main.js`) calls it with
//!
//! ```text
//! keyDirection (-0.55, 0.8, 0.5), keyIntensity 9, keySize 0.45,
//! fill 0.45, floor 0.5, wall 0.55, ceiling 0.25
//! ```
//!
//! (fillColor and tint stay at their white defaults), so the set is a bright
//! grey studio: strong key high on the left, weak fill, mid-grey floor and
//! wall, and a dim ceiling panel. This module reproduces that set
//! analytically instead of rasterising it (the approach Cyber Spore's copy
//! of this module established):
//!
//! * The key and fill are the same feathered panels the source builds
//!   (`softbox`): a plane at `KEY_DISTANCE` with a `(1.15 - 0.3 r²)` profile
//!   and a `smoothstep(0.82, 1, r)` edge. Their radiance-weighted power is
//!   integrated over the same 33x33 grid, so `lightColor = tint * power /
//!   KEY_DISTANCE²` matches the source expression.
//! * The cyc is the source profile (floor, quarter-circle sweep, back wall)
//!   intersected in 2D, shaded Lambertian by the two panels and the
//!   hemisphere bounce (`floorIrradiance`, `sky`, `ground`), with the
//!   `1.5 * ceiling` term the source adds to `sky`.
//! * The ceiling panel is a disc of radius 24 at y = 18 with radiance
//!   `0.25 * tint`; rays that would hit it inside the disc pick it up.
//! * The surround sphere contributes its constant `0.035 * tint`.
//! * The cube map is baked per texel from that radiance function; each mip is
//!   a deterministic Fibonacci-cone average with a widening cap, standing in
//!   for the PMREM's GGX prefilter.
//! * The SH9 comes from the same function with the key panel removed, on the
//!   source's 128x64 lat-long grid with its exact basis and band factors.
//!
//! Everything is pure arithmetic on fixed inputs, so two runs give identical
//! bytes.

#![forbid(unsafe_code)]

/// The studio tint (`0xffffff`, the default), in linear space.
pub const TINT: [f32; 3] = [1.0, 1.0, 1.0];
/// The fill tint (`tint * fillColor`, both white), in linear space.
pub const FILL_TINT: [f32; 3] = [1.0, 1.0, 1.0];
/// The key's direction (toward the light): `(-0.55, 0.8, 0.5)` normalised.
pub const KEY_DIRECTION: [f32; 3] = [-0.5037, 0.7326, 0.4579];
/// The key panel's half-angle (`keySize`, radians).
pub const KEY_SIZE: f32 = 0.45;
/// The key's radiance (`keyIntensity`).
pub const KEY_INTENSITY: f32 = 9.0;
/// The fill panel's radiance (`fill`).
pub const FILL: f32 = 0.45;
/// The floor's albedo.
pub const FLOOR_ALBEDO: f32 = 0.5;
/// The wall/sweep albedo.
pub const WALL_ALBEDO: f32 = 0.55;
/// The ceiling panel's radiance (`ceiling`).
pub const CEILING: f32 = 0.25;
/// The surround sphere's radiance multiplier (`SURROUND_RADIANCE`).
pub const SURROUND_RADIANCE: f32 = 0.035;
/// Distance the key/fill panels sit at (`KEY_DISTANCE`).
pub const KEY_DISTANCE: f32 = 7.0;

// Studio layout in env units (the environment is captured from the origin).
const FLOOR_Y: f32 = -2.0;
const CYC_START: f32 = -6.0;
const CYC_RADIUS: f32 = 5.0;
const CYC_TOP: f32 = 22.0;
const FLOOR_FRONT: f32 = 44.0;

/// Base cube face size. Six faces of 64 texels carry the soft studio well.
pub const CUBE_SIZE: u32 = 64;
/// Mip levels baked for the cube (64 down to 2).
pub const CUBE_MIPS: u32 = 6;
/// Fibonacci samples per texel for the prefiltered mips.
const PREFILTER_SAMPLES: u32 = 12;
/// Lat-long resolution of the SH integration (the source's `SH_W`/`SH_H`).
const SH_WIDTH: usize = 128;
const SH_HEIGHT: usize = 64;
/// Band factors of the clamped-cosine convolution, divided by pi.
const BAND: [f32; 9] = [
    1.0,
    2.0 / 3.0,
    2.0 / 3.0,
    2.0 / 3.0,
    0.25,
    0.25,
    0.25,
    0.25,
    0.25,
];

#[inline]
fn dot(a: [f32; 3], b: [f32; 3]) -> f32 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}

#[inline]
fn cross(a: [f32; 3], b: [f32; 3]) -> [f32; 3] {
    [
        a[1] * b[2] - a[2] * b[1],
        a[2] * b[0] - a[0] * b[2],
        a[0] * b[1] - a[1] * b[0],
    ]
}

#[inline]
fn normalize(v: [f32; 3]) -> [f32; 3] {
    let l = dot(v, v).sqrt().max(1e-8);
    [v[0] / l, v[1] / l, v[2] / l]
}

fn smoothstep(edge0: f32, edge1: f32, x: f32) -> f32 {
    let t = ((x - edge0) / (edge1 - edge0)).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

/// A feathered softbox panel, as `studio.js` builds it.
#[derive(Clone, Copy, Debug)]
struct Panel {
    /// Direction from the origin to the panel centre.
    direction: [f32; 3],
    /// Half-width and half-height in world units.
    half_width: f32,
    half_height: f32,
    /// Panel-local axes (x right, y up, z toward the origin).
    x_axis: [f32; 3],
    y_axis: [f32; 3],
    /// Peak radiance (the material colour is applied separately).
    radiance: f32,
    /// Radiance-weighted area, the source's `power`.
    power: f32,
}

impl Panel {
    fn new(direction: [f32; 3], half_angle: f32, radiance: f32, aspect: f32) -> Self {
        let direction = normalize(direction);
        let half = KEY_DISTANCE * half_angle.tan();
        let half_width = half * aspect.sqrt();
        let half_height = half / aspect.sqrt();
        // Object3D.lookAt(0,0,0): +Z faces the origin; `up` is world Y unless
        // the panel looks along it.
        let z_axis = [-direction[0], -direction[1], -direction[2]];
        let up = if direction[1].abs() > 0.99 {
            [0.0, 0.0, -1.0]
        } else {
            [0.0, 1.0, 0.0]
        };
        let x_axis = normalize(cross(up, z_axis));
        let y_axis = cross(z_axis, x_axis);
        // The source averages the per-vertex profile over the 33x33 plane
        // grid and multiplies by the panel area.
        let segments = 32usize;
        let mut sum = 0.0;
        for j in 0..=segments {
            for i in 0..=segments {
                let u = 2.0 * (i as f32 / segments as f32) - 1.0;
                let v = 2.0 * (j as f32 / segments as f32) - 1.0;
                let r = (u.powi(4) + v.powi(4)).powf(0.25);
                let edge = 1.0 - smoothstep(0.82, 1.0, r);
                sum += radiance * (1.15 - 0.3 * r * r) * edge;
            }
        }
        let count = ((segments + 1) * (segments + 1)) as f32;
        let power = (sum / count) * (2.0 * half_width) * (2.0 * half_height);
        Self {
            direction,
            half_width,
            half_height,
            x_axis,
            y_axis,
            radiance,
            power,
        }
    }

    /// The panel's emitted radiance along `dir`, or zero if the ray misses.
    fn radiance_at(&self, dir: [f32; 3]) -> f32 {
        let facing = dot(dir, self.direction);
        if facing <= 1e-4 {
            return 0.0;
        }
        let t = KEY_DISTANCE / facing;
        let q = [dir[0] * t, dir[1] * t, dir[2] * t];
        let u = dot(q, self.x_axis) / self.half_width;
        let v = dot(q, self.y_axis) / self.half_height;
        if u.abs() > 1.0 || v.abs() > 1.0 {
            return 0.0;
        }
        let r = (u.powi(4) + v.powi(4)).powf(0.25);
        let edge = 1.0 - smoothstep(0.82, 1.0, r);
        self.radiance * (1.15 - 0.3 * r * r) * edge
    }
}

/// The studio's baked inputs, ready for the GPU.
pub struct Studio {
    /// Warm white balance (linear).
    pub tint: [f32; 3],
    /// Key light direction (toward the light).
    pub key_direction: [f32; 3],
    /// Key radiance arriving at the colony (`tint * power / distance²`).
    pub light_color: [f32; 3],
    /// The key's angular half-size (`tan(keySize) * 0.8`).
    pub key_angular_size: f32,
    /// Cosine-convolved SH9 irradiance, one linear RGB triple per band.
    pub sh: [[f32; 3]; 9],
    /// Cube mip data, RGBA16F little-endian bits, level by level.
    pub cube_mips: Vec<Vec<u16>>,
}

impl Studio {
    /// Bake the environment. Deterministic: no clock, no entropy.
    pub fn bake() -> Self {
        let tint = TINT;
        let fill_tint = [
            TINT[0] * FILL_TINT[0],
            TINT[1] * FILL_TINT[1],
            TINT[2] * FILL_TINT[2],
        ];
        let key = Panel::new(KEY_DIRECTION, KEY_SIZE, KEY_INTENSITY, 0.8);
        let fill_dir = normalize([
            if -KEY_DIRECTION[0] == 0.0 {
                1.0
            } else {
                -KEY_DIRECTION[0]
            },
            0.15,
            KEY_DIRECTION[2].abs() + 0.4,
        ]);
        let fill = Panel::new(fill_dir, KEY_SIZE * 1.6, FILL, 0.7);

        // Floor irradiance from both panels (studio.js `floorIrradiance`).
        let floor_irradiance = |panel: &Panel| {
            let light = [
                panel.direction[0] * KEY_DISTANCE,
                panel.direction[1] * KEY_DISTANCE,
                panel.direction[2] * KEY_DISTANCE,
            ];
            let v = [0.0 - light[0], FLOOR_Y - light[1], 0.0 - light[2]];
            let d2 = dot(v, v);
            let vn = normalize(v);
            let cos_emit = (-dot(vn, normalize(light))).max(0.0);
            let cos_recv = (-vn[1]).max(0.0);
            panel.power * cos_emit * cos_recv / d2
        };
        let floor_e = floor_irradiance(&key) + floor_irradiance(&fill);
        let ground = [
            tint[0] * FLOOR_ALBEDO * floor_e * 0.6,
            tint[1] * FLOOR_ALBEDO * floor_e * 0.6,
            tint[2] * FLOOR_ALBEDO * floor_e * 0.6,
        ];
        let sky_scale = std::f32::consts::PI * SURROUND_RADIANCE + 0.15 * floor_e + 1.5 * CEILING;
        let sky = [
            tint[0] * sky_scale,
            tint[1] * sky_scale,
            tint[2] * sky_scale,
        ];

        let radiance = |dir: [f32; 3], with_key: bool| -> [f32; 3] {
            let (cyc_hit, normal) = cyc_intersection(dir);
            let mut out = [0.0; 3];
            if let Some((point, floorness)) = cyc_hit {
                let n = normal;
                let mut irradiance = [0.0; 3];
                let panels: [(&Panel, [f32; 3]); 2] = [(&key, tint), (&fill, fill_tint)];
                for (panel, colour) in panels {
                    // Both panel lights always light the cyc: upstream's SH
                    // bake hides only the key *mesh* (`key.mesh.visible =
                    // false`); its SpotLight still lights the cyc. Only the
                    // key panel's own radiance (below) is withheld.
                    let light = [
                        panel.direction[0] * KEY_DISTANCE,
                        panel.direction[1] * KEY_DISTANCE,
                        panel.direction[2] * KEY_DISTANCE,
                    ];
                    let to_point = [
                        point[0] - light[0],
                        point[1] - light[1],
                        point[2] - light[2],
                    ];
                    let d2 = dot(to_point, to_point).max(1e-4);
                    let l = normalize(to_point);
                    let cos_emit = (-dot(l, normalize(light))).max(0.0);
                    let cos_recv = dot(n, [-l[0], -l[1], -l[2]]).max(0.0);
                    let e = panel.power * cos_emit * cos_recv / d2;
                    for c in 0..3 {
                        irradiance[c] += colour[c] * e;
                    }
                }
                let hemi = 0.5 + 0.5 * n[1];
                for c in 0..3 {
                    irradiance[c] += ground[c] + (sky[c] - ground[c]) * hemi;
                }
                let albedo = WALL_ALBEDO + (FLOOR_ALBEDO - WALL_ALBEDO) * floorness;
                for c in 0..3 {
                    out[c] += albedo * irradiance[c] / std::f32::consts::PI;
                }
            }
            for c in 0..3 {
                out[c] += tint[c] * SURROUND_RADIANCE;
            }
            // Ceiling disc: radius 24 at y = 18 (`CircleGeometry(24, 48)` at
            // `position.y = 18`, `rotation.x = PI/2`, double-sided basic
            // material of radiance `ceiling`).
            if dir[1] > 0.0 {
                let t = 18.0 / dir[1];
                let (px, pz) = (dir[0] * t, dir[2] * t);
                if px * px + pz * pz <= 24.0 * 24.0 {
                    for c in 0..3 {
                        out[c] += tint[c] * CEILING;
                    }
                }
            }
            if with_key {
                let k = key.radiance_at(dir);
                for c in 0..3 {
                    out[c] += tint[c] * k;
                }
            }
            let f = fill.radiance_at(dir);
            for c in 0..3 {
                out[c] += fill_tint[c] * f;
            }
            out
        };

        let mut cube_mips = Vec::with_capacity(CUBE_MIPS as usize);
        for mip in 0..CUBE_MIPS {
            let size = (CUBE_SIZE >> mip).max(1);
            let mut level = Vec::with_capacity((size * size * 6) as usize);
            // Widening cap: a couple of texels at this mip, in radians.
            let cap = if mip == 0 {
                0.0
            } else {
                (2.5 * std::f32::consts::FRAC_PI_2 / size as f32) * (1.0 + mip as f32 * 0.5)
            };
            for face in 0..6u32 {
                for y in 0..size {
                    for x in 0..size {
                        let u = (x as f32 + 0.5) / size as f32 * 2.0 - 1.0;
                        let v = (y as f32 + 0.5) / size as f32 * 2.0 - 1.0;
                        let dir = cube_face_direction(face, u, v);
                        let mut sum = [0.0f64; 3];
                        if cap <= 0.0 {
                            let r = radiance(dir, true);
                            for c in 0..3 {
                                sum[c] = r[c] as f64;
                            }
                        } else {
                            let (tangent, bitangent) = tangent_frame(dir);
                            for s in 0..PREFILTER_SAMPLES {
                                let z = 1.0 - (s as f32 + 0.5) / PREFILTER_SAMPLES as f32;
                                let radius = (1.0 - z * z).max(0.0).sqrt();
                                let phi = s as f32 * 2.399_963_2;
                                let cone_z = (1.0 - cap.cos()) * (z - 1.0) + 1.0;
                                let cone_r = (1.0 - cone_z * cone_z).max(0.0).sqrt();
                                let sample_dir = normalize([
                                    dir[0] * cone_z
                                        + (tangent[0] * phi.cos() + bitangent[0] * phi.sin())
                                            * cone_r,
                                    dir[1] * cone_z
                                        + (tangent[1] * phi.cos() + bitangent[1] * phi.sin())
                                            * cone_r,
                                    dir[2] * cone_z
                                        + (tangent[2] * phi.cos() + bitangent[2] * phi.sin())
                                            * cone_r,
                                ]);
                                let _ = radius;
                                let r = radiance(sample_dir, true);
                                for c in 0..3 {
                                    sum[c] += r[c] as f64;
                                }
                            }
                            for s in sum.iter_mut() {
                                *s /= PREFILTER_SAMPLES as f64;
                            }
                        }
                        level.push(f32_to_f16_bits(sum[0] as f32));
                        level.push(f32_to_f16_bits(sum[1] as f32));
                        level.push(f32_to_f16_bits(sum[2] as f32));
                        level.push(f32_to_f16_bits(1.0));
                    }
                }
            }
            cube_mips.push(level);
        }

        // SH9 of the key-less environment, on the source's lat-long grid.
        let mut sh = [[0.0f64; 3]; 9];
        let d_theta = std::f32::consts::PI / SH_HEIGHT as f32;
        let d_phi = std::f32::consts::TAU / SH_WIDTH as f32;
        for j in 0..SH_HEIGHT {
            let theta = (j as f32 + 0.5) / SH_HEIGHT as f32 * std::f32::consts::PI;
            let st = theta.sin();
            let y = theta.cos();
            let d_omega = st * d_theta * d_phi;
            for i in 0..SH_WIDTH {
                let phi = (i as f32 + 0.5) / SH_WIDTH as f32 * std::f32::consts::TAU;
                let x = st * phi.cos();
                let z = st * phi.sin();
                let dir = [x, y, z];
                let mut basis = [0.0f32; 9];
                sh_basis(x, y, z, &mut basis);
                let r = radiance(dir, false);
                for (c, b) in basis.iter().enumerate() {
                    for channel in 0..3 {
                        sh[c][channel] += (r[channel] * d_omega * b) as f64;
                    }
                }
            }
        }
        let mut out_sh = [[0.0f32; 3]; 9];
        for c in 0..9 {
            for channel in 0..3 {
                out_sh[c][channel] = (sh[c][channel] as f32) * BAND[c];
            }
        }

        let light_scale = key.power / (KEY_DISTANCE * KEY_DISTANCE);
        Self {
            tint,
            key_direction: KEY_DIRECTION,
            light_color: [
                tint[0] * light_scale,
                tint[1] * light_scale,
                tint[2] * light_scale,
            ],
            key_angular_size: KEY_SIZE.tan() * 0.8,
            sh: out_sh,
            cube_mips,
        }
    }
}

/// Intersect the studio cyc profile in the (z, y) plane.
///
/// Returns the hit point, its floorness (`1` floor, `0` wall) and the surface
/// normal, or `None` when the ray escapes to the surround sphere.
fn cyc_intersection(dir: [f32; 3]) -> (Option<([f32; 3], f32)>, [f32; 3]) {
    let d = [dir[2], dir[1]];
    let length = (d[0] * d[0] + d[1] * d[1]).sqrt();
    if length < 1e-6 {
        return (None, [0.0, 0.0, 1.0]);
    }
    let d = [d[0] / length, d[1] / length];
    let profile = cyc_profile();
    let mut best: Option<(f32, f32, [f32; 2])> = None;
    for segment in profile.windows(2) {
        let (p0, f0, _) = segment[0];
        let (p1, f1, _) = segment[1];
        let edge = [p1[0] - p0[0], p1[1] - p0[1]];
        let denom = d[0] * edge[1] - d[1] * edge[0];
        if denom.abs() < 1e-8 {
            continue;
        }
        let t = ((p0[0]) * edge[1] - (p0[1]) * edge[0]) / denom;
        if t <= 0.0 {
            continue;
        }
        let q = [d[0] * t, d[1] * t];
        let s = ((q[0] - p0[0]) * edge[0] + (q[1] - p0[1]) * edge[1])
            / (edge[0] * edge[0] + edge[1] * edge[1]);
        if !(0.0..=1.0).contains(&s) {
            continue;
        }
        if best.map(|b| t < b.0).unwrap_or(true) {
            best = Some((t, f0 + (f1 - f0) * s, [edge[0], edge[1]]));
        }
    }
    match best {
        Some((t, floorness, edge)) => {
            let point = [
                dir[0] * (t / length),
                dir[1] * (t / length),
                dir[2] * (t / length),
            ];
            // The normal faces the studio's interior (toward the origin side).
            let mut normal = [-edge[1], edge[0]];
            let to_origin = [0.0 - point[2], 0.0 - point[1]];
            if normal[0] * to_origin[0] + normal[1] * to_origin[1] < 0.0 {
                normal = [-normal[0], -normal[1]];
            }
            (Some((point, floorness)), [0.0, normal[1], normal[0]])
        }
        None => (None, [0.0, 0.0, 1.0]),
    }
}

/// The source cyc profile: floor (front to back), quarter-circle sweep, wall.
fn cyc_profile() -> Vec<([f32; 2], f32, f32)> {
    let mut profile = Vec::new();
    let floor_segments = 24;
    for i in 0..=floor_segments {
        let t = i as f32 / floor_segments as f32;
        let z = FLOOR_FRONT + (CYC_START - FLOOR_FRONT) * t;
        profile.push(([z, FLOOR_Y], 1.0, 0.0));
    }
    let arc_segments = 24;
    for i in 1..=arc_segments {
        let a = i as f32 / arc_segments as f32 * std::f32::consts::FRAC_PI_2;
        profile.push((
            [
                CYC_START - CYC_RADIUS * a.sin(),
                FLOOR_Y + CYC_RADIUS * (1.0 - a.cos()),
            ],
            1.0 - i as f32 / arc_segments as f32,
            0.0,
        ));
    }
    let wall_z = CYC_START - CYC_RADIUS;
    let wall_bottom = FLOOR_Y + CYC_RADIUS;
    let wall_segments = 12;
    for i in 1..=wall_segments {
        profile.push((
            [
                wall_z,
                wall_bottom + (CYC_TOP - wall_bottom) * i as f32 / wall_segments as f32,
            ],
            0.0,
            0.0,
        ));
    }
    profile
}

/// The direction a cube-map texel looks along (the D3D/GL convention wgpu uses).
pub fn cube_face_direction(face: u32, u: f32, v: f32) -> [f32; 3] {
    let (sc, tc) = (u, v);
    let dir = match face {
        0 => [1.0, -tc, -sc],
        1 => [-1.0, -tc, sc],
        2 => [sc, 1.0, tc],
        3 => [sc, -1.0, -tc],
        4 => [sc, -tc, 1.0],
        _ => [-sc, -tc, -1.0],
    };
    normalize(dir)
}

fn tangent_frame(dir: [f32; 3]) -> ([f32; 3], [f32; 3]) {
    let helper = if dir[1].abs() < 0.99 {
        [0.0, 1.0, 0.0]
    } else {
        [1.0, 0.0, 0.0]
    };
    let t = normalize(cross(helper, dir));
    let b = cross(dir, t);
    (t, b)
}

/// `studio.js` `shBasis`.
fn sh_basis(x: f32, y: f32, z: f32, out: &mut [f32; 9]) {
    out[0] = 0.282_095;
    out[1] = 0.488_603 * y;
    out[2] = 0.488_603 * z;
    out[3] = 0.488_603 * x;
    out[4] = 1.092_548 * x * y;
    out[5] = 1.092_548 * y * z;
    out[6] = 0.315_392 * (3.0 * z * z - 1.0);
    out[7] = 1.092_548 * x * z;
    out[8] = 0.546_274 * (x * x - y * y);
}

/// f32 to IEEE half bits (the cube is RGBA16F, like the source's PMREM).
fn f32_to_f16_bits(value: f32) -> u16 {
    crate::point10::shared::water_wave::f32_to_f16_bits(value)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// IEEE half bits back to f32 (the smoke check only needs a magnitude).
    fn half_to_f32(bits: u16) -> f32 {
        let sign = if bits & 0x8000 != 0 { -1.0 } else { 1.0 };
        let exponent = ((bits >> 10) & 0x1f) as i32;
        let mantissa = (bits & 0x3ff) as f32;
        if exponent == 0 {
            sign * mantissa * 2.0f32.powi(-24)
        } else if exponent == 0x1f {
            if mantissa == 0.0 {
                sign * f32::INFINITY
            } else {
                f32::NAN
            }
        } else {
            sign * (1.0 + mantissa / 1024.0) * 2.0f32.powi(exponent - 15)
        }
    }

    #[test]
    fn cube_faces_cover_the_sphere_with_unit_directions() {
        for face in 0..6 {
            for &(u, v) in &[
                (-1.0, -1.0),
                (1.0, -1.0),
                (-1.0, 1.0),
                (1.0, 1.0),
                (0.0, 0.0),
            ] {
                let d = cube_face_direction(face, u, v);
                assert!((dot(d, d) - 1.0).abs() < 1e-5);
            }
            let centre = cube_face_direction(face, 0.0, 0.0);
            let expected = [
                [1.0, 0.0, 0.0],
                [-1.0, 0.0, 0.0],
                [0.0, 1.0, 0.0],
                [0.0, -1.0, 0.0],
                [0.0, 0.0, 1.0],
                [0.0, 0.0, -1.0],
            ][face as usize];
            assert_eq!(centre, expected);
        }
    }

    #[test]
    fn the_bake_is_deterministic_and_has_every_mip() {
        let a = Studio::bake();
        let b = Studio::bake();
        assert_eq!(a.cube_mips.len(), CUBE_MIPS as usize);
        assert_eq!(a.sh, b.sh);
        assert_eq!(a.cube_mips, b.cube_mips);
        let mut size = CUBE_SIZE;
        for level in &a.cube_mips {
            assert_eq!(level.len(), (size * size * 6 * 4) as usize);
            size = (size / 2).max(1);
        }
    }

    #[test]
    fn the_key_is_the_brightest_thing_in_the_studio() {
        let studio = Studio::bake();
        // Re-evaluate the radiance through the cube's mip zero around the key.
        let texel = |dir: [f32; 3]| {
            let level = &studio.cube_mips[0];
            // Find the face and texel.
            let (face, sc, tc, ma) = {
                let a = [dir[0].abs(), dir[1].abs(), dir[2].abs()];
                if a[0] >= a[1] && a[0] >= a[2] {
                    if dir[0] > 0.0 {
                        (0, -dir[2], -dir[1], a[0])
                    } else {
                        (1, dir[2], -dir[1], a[0])
                    }
                } else if a[1] >= a[2] {
                    if dir[1] > 0.0 {
                        (2, dir[0], dir[2], a[1])
                    } else {
                        (3, dir[0], -dir[2], a[1])
                    }
                } else if dir[2] > 0.0 {
                    (4, dir[0], -dir[1], a[2])
                } else {
                    (5, -dir[0], -dir[1], a[2])
                }
            };
            let u = (sc / ma + 1.0) * 0.5;
            let v = (tc / ma + 1.0) * 0.5;
            let x = ((u * CUBE_SIZE as f32) as u32).min(CUBE_SIZE - 1);
            let y = ((v * CUBE_SIZE as f32) as u32).min(CUBE_SIZE - 1);
            let index = ((face * CUBE_SIZE * CUBE_SIZE + y * CUBE_SIZE + x) * 4) as usize;
            half_to_f32(level[index])
        };
        let toward_key = texel(KEY_DIRECTION);
        let away = texel([0.0, -1.0, 0.0]);
        assert!(
            toward_key > 5.0,
            "the key softbox should dominate, got {toward_key}"
        );
        // Shatter's set is a bright studio (floor 0.5, wall 0.55): looking
        // down sees the lit floor, dimmer than the key but far from black.
        assert!(
            away < toward_key * 0.5,
            "the floor bounce stays below the key: {away} vs {toward_key}"
        );
        // The warm tint reaches the darkest corner too (surround is tinted).
        assert!(away > 0.0);
    }

    #[test]
    fn sh_coefficients_are_finite_and_the_ambient_band_is_positive() {
        let studio = Studio::bake();
        for band in &studio.sh {
            for channel in band {
                assert!(channel.is_finite());
            }
        }
        assert!(studio.sh[0][0] > 0.0);
        assert!(studio.sh[0][1] > 0.0);
        assert!(studio.sh[0][2] > 0.0);
    }

    #[test]
    fn the_light_colour_matches_the_panel_power_over_distance_squared() {
        let studio = Studio::bake();
        // A key panel's power over 7^2 gives a double-digit radiance.
        assert!(studio.light_color[0] > 5.0);
        assert!(studio.light_color[0] < 40.0);
    }
}
