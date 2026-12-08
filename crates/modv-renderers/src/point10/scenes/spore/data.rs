//! Deterministic CPU data for Codevember 2026 / 16 "Spore".
//!
//! This is a direct port of `initialState` and `waveField` from
//! `16/spores.js`, and `mulberry32` from `modules/random.js`. JavaScript
//! performs the generator's arithmetic in double precision and rounds only
//! when assigning into a `Float32Array`; this port deliberately does the same.

#![forbid(unsafe_code)]

/// Edge length of each square RGBA data texture.
pub const SIZE: usize = 512;
/// Number of spores in the simulation (`SIZE * SIZE`).
pub const MAX_SPORES: usize = SIZE * SIZE;
/// Spore grain radius used by the reference scene.
pub const GRAIN: f64 = 0.011;
/// Number of cyclic clump bonds stored for each spore.
pub const BONDS: usize = 4;

/// `modules/random.js: mulberry32`.
///
/// All bitwise operations wrap to 32 bits exactly as they do in JavaScript.
/// The returned `f64` retains every bit of the JavaScript `Math.random`
/// replacement; rounding it to `f32` before generating the state would change
/// the reference layout.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Mulberry32 {
    state: u32,
}

impl Mulberry32 {
    /// Construct a stream from its unsigned 32-bit seed.
    pub const fn new(seed: u32) -> Self {
        Self { state: seed }
    }

    /// Return the next value in `[0, 1)`.
    #[allow(clippy::should_implement_trait)]
    pub fn next(&mut self) -> f64 {
        self.state = self.state.wrapping_add(0x6d2b_79f5);
        let a = self.state;
        let mut t = (a ^ (a >> 15)).wrapping_mul(1 | a);
        t = t.wrapping_add((t ^ (t >> 7)).wrapping_mul(61 | t)) ^ t;
        ((t ^ (t >> 14)) as f64) / 4_294_967_296.0
    }
}

/// A sum of random plane waves, returned by `waveField` in the reference.
#[derive(Clone, Debug)]
pub struct WaveField {
    waves: Vec<[f64; 4]>,
    normalization: f64,
}

impl WaveField {
    /// Evaluate the field at `(x, y, z)` in the reference summation order.
    pub fn sample(&self, x: f64, y: f64, z: f64) -> f64 {
        let mut sum = 0.0;
        for [a, b, c, phase] in &self.waves {
            sum += (a * x + b * y + c * z + phase).sin();
        }
        sum / self.normalization
    }
}

/// `16/spores.js: waveField(random, count, freq)`.
pub fn wave_field(random: &mut Mulberry32, count: usize, freq: f64) -> WaveField {
    let mut waves = Vec::with_capacity(count);
    for _ in 0..count {
        let mut direction = [
            random.next() - 0.5,
            random.next() - 0.5,
            random.next() - 0.5,
        ];

        // three's Vector3.normalize() divides by multiplying by the reciprocal
        // of Vector3.length(), and uses 1 when that length is zero.
        let length = (direction[0] * direction[0]
            + direction[1] * direction[1]
            + direction[2] * direction[2])
            .sqrt();
        let reciprocal = 1.0 / if length == 0.0 { 1.0 } else { length };
        let scale = freq * (0.7 + 0.6 * random.next());
        for component in &mut direction {
            *component = *component * reciprocal * scale;
        }

        // Keep the JS multiplication order: `(random() * Math.PI) * 2`.
        let phase = random.next() * std::f64::consts::PI * 2.0;
        waves.push([direction[0], direction[1], direction[2], phase]);
    }
    WaveField {
        waves,
        normalization: (count as f64).sqrt(),
    }
}

/// The three RGBA float textures consumed by the spore simulation.
///
/// Each vector has exactly `SIZE * SIZE * 4` elements. `pos` stores position
/// and a per-spore seed, `meta` stores clump start/size, dye and a random
/// channel, and `rest` stores the four initial cyclic bond lengths.
#[derive(Clone, Debug, PartialEq)]
pub struct InitialState {
    pub pos: Vec<f32>,
    pub meta: Vec<f32>,
    pub rest: Vec<f32>,
}

#[allow(dead_code)]
#[derive(Clone, Copy, Debug)]
struct ObservedClump {
    start: usize,
    size: usize,
    centre: [f64; 3],
    radius: f64,
    patch: f64,
}

/// A three-argument `Math.hypot`, including its scaled, compensated sum.
///
/// Scaling also keeps this faithful for inputs whose naive squared sum would
/// overflow, although all values produced by this scene are small.
fn hypot3(x: f64, y: f64, z: f64) -> f64 {
    let mut max = 0.0_f64;
    let mut sum = 0.0_f64;
    let mut compensation = 0.0_f64;
    for value in [x.abs(), y.abs(), z.abs()] {
        if value > max {
            if max != 0.0 {
                let normalized_max = max / value;
                sum = sum * normalized_max * normalized_max;
                compensation = compensation * normalized_max * normalized_max;
            }
            max = value;
            sum += 1.0;
        } else if value != 0.0 {
            let normalized = value / max;
            let summand = normalized * normalized;
            let preliminary = sum + summand;
            compensation = compensation + (sum - preliminary) + summand;
            sum = preliminary;
        }
    }
    (sum + compensation).sqrt() * max
}

fn generate_initial_state(
    random: &mut Mulberry32,
    grain: f64,
    mut observe_clump: impl FnMut(ObservedClump),
) -> InitialState {
    let mut pos = vec![0.0; MAX_SPORES * 4];
    let mut meta = vec![0.0; MAX_SPORES * 4];
    let mut rest = vec![0.0; MAX_SPORES * 4];

    // Patches a few to a side, with a little finer variation.
    let big = wave_field(random, 10, 2.8);
    let small = wave_field(random, 8, 6.0);
    let mut i = 0;
    while i < MAX_SPORES {
        // Math.round is equivalent to f64::round for these positive values.
        let size = (MAX_SPORES - i).min((4.0 + 36.0 * random.next().powi(2)).round() as usize);

        let (cx, cy, cz) = loop {
            let cx = random.next() * 2.0 - 1.0;
            let cy = random.next() * 2.0 - 1.0;
            let cz = random.next() * 2.0 - 1.0;
            if hypot3(cx, cy, cz) <= 1.0 {
                break (cx, cy, cz);
            }
        };
        let radius = grain * 1.9 * (size as f64).cbrt();
        let patch = 0.5 + 0.5 * (0.85 * big.sample(cx, cy, cz) + 0.35 * small.sample(cx, cy, cz));
        observe_clump(ObservedClump {
            start: i,
            size,
            centre: [cx, cy, cz],
            radius,
            patch,
        });

        for k in 0..size {
            let (x, y, z) = loop {
                let x = random.next() * 2.0 - 1.0;
                let y = random.next() * 2.0 - 1.0;
                let z = random.next() * 2.0 - 1.0;
                if x * x + y * y + z * z <= 1.0 {
                    break (x, y, z);
                }
            };
            let n = (i + k) * 4;
            pos[n] = (cx + x * radius) as f32;
            pos[n + 1] = (cy + y * radius) as f32;
            pos[n + 2] = (cz + z * radius) as f32;
            pos[n + 3] = (random.next() * 1000.0) as f32;
            meta[n] = i as f32;
            meta[n + 1] = size as f32;
            meta[n + 2] = (patch + (random.next() - 0.5) * 0.06) as f32;
            meta[n + 3] = random.next() as f32;
        }

        let offsets = [1, size as isize - 1, 2, size as isize - 2];
        for k in 0..size {
            let a = (i + k) * 4;
            for (bond, offset) in offsets.iter().enumerate() {
                // JS `%` is a signed remainder. Signed arithmetic matters for
                // a final one-spore clump, whose fourth offset is -1.
                let local = ((k as isize + offset) % size as isize) as usize;
                let j = (i + local) * 4;
                rest[a + bond] = hypot3(
                    pos[j] as f64 - pos[a] as f64,
                    pos[j + 1] as f64 - pos[a + 1] as f64,
                    pos[j + 2] as f64 - pos[a + 2] as f64,
                ) as f32;
            }
        }
        i += size;
    }

    InitialState { pos, meta, rest }
}

/// `16/spores.js: initialState(random, grain)`.
pub fn initial_state(random: &mut Mulberry32, grain: f64) -> InitialState {
    generate_initial_state(random, grain, |_| {})
}

#[cfg(test)]
fn observed_initial_state(
    random: &mut Mulberry32,
    grain: f64,
) -> (InitialState, Vec<ObservedClump>) {
    let mut clumps = Vec::new();
    let state = generate_initial_state(random, grain, |clump| clumps.push(clump));
    (state, clumps)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::OnceLock;

    const REFERENCE_SEED: u32 = 0x0016_0016;

    fn reference() -> &'static (InitialState, Vec<ObservedClump>) {
        static REFERENCE: OnceLock<(InitialState, Vec<ObservedClump>)> = OnceLock::new();
        REFERENCE
            .get_or_init(|| observed_initial_state(&mut Mulberry32::new(REFERENCE_SEED), GRAIN))
    }

    fn state() -> &'static InitialState {
        &reference().0
    }

    fn assert_rgba_bits(actual: &[f32], index: usize, expected: [u32; 4]) {
        let n = index * 4;
        let bits = [
            actual[n].to_bits(),
            actual[n + 1].to_bits(),
            actual[n + 2].to_bits(),
            actual[n + 3].to_bits(),
        ];
        assert_eq!(bits, expected, "RGBA texel {index}");
    }

    fn fnv1a_float32(values: &[f32]) -> u32 {
        let mut hash = 0x811c_9dc5_u32;
        for value in values {
            let mut bits = value.to_bits();
            for _ in 0..4 {
                hash ^= bits & 0xff;
                hash = hash.wrapping_mul(0x0100_0193);
                bits >>= 8;
            }
        }
        hash
    }

    #[test]
    fn mulberry32_matches_the_javascript_sequence_bit_for_bit() {
        let cases: [(u32, [u64; 8]); 4] = [
            (
                0,
                [
                    0x3fd1_0d2d_1880_0000,
                    0x3f35_9c37_0000_0000,
                    0x3fcc_942d_8400_0000,
                    0x3fc2_b6c0_8200_0000,
                    0x3fdd_e8b2_f500_0000,
                    0x3fe1_710a_c620_0000,
                    0x3fe3_b023_abe0_0000,
                    0x3fe4_c47c_fcc0_0000,
                ],
            ),
            (
                1,
                [
                    0x3fe4_10fd_5e60_0000,
                    0x3f66_6939_2000_0000,
                    0x3fe0_e0d8_9d60_0000,
                    0x3fef_64c4_ffa0_0000,
                    0x3fee_fcf3_a560_0000,
                    0x3fd1_fd99_8c00_0000,
                    0x3fe3_9c60_3e00_0000,
                    0x3fe7_1053_eb80_0000,
                ],
            ),
            (
                u32::MAX,
                [
                    0x3fec_af7e_7a60_0000,
                    0x3fc8_40d2_d200_0000,
                    0x3fe6_e6a0_7200_0000,
                    0x3fee_35bd_2080_0000,
                    0x3feb_0c2d_45e0_0000,
                    0x3fe1_40a2_86e0_0000,
                    0x3fe5_c6a3_31a0_0000,
                    0x3fde_6fc5_f240_0000,
                ],
            ),
            (
                REFERENCE_SEED,
                [
                    0x3fe1_9fa8_8720_0000,
                    0x3feb_68c9_f880_0000,
                    0x3fe2_856a_0340_0000,
                    0x3fe5_30b6_6020_0000,
                    0x3fdb_c21f_11c0_0000,
                    0x3fed_2be7_b260_0000,
                    0x3fe7_2066_0680_0000,
                    0x3feb_84c5_4f00_0000,
                ],
            ),
        ];

        for (seed, expected) in cases {
            let mut random = Mulberry32::new(seed);
            for bits in expected {
                let value = random.next();
                assert_eq!(value.to_bits(), bits, "seed {seed:#x}");
                assert!((0.0..1.0).contains(&value));
            }
        }
    }

    #[test]
    fn wave_field_matches_reference_samples_and_random_consumption() {
        let mut random = Mulberry32::new(REFERENCE_SEED);
        let field = wave_field(&mut random, 10, 2.8);
        assert_eq!(field.waves.len(), 10);
        for (point, expected) in [
            ([0.0, 0.0, 0.0], 0xbe8a_ba19),
            ([0.25, -0.5, 0.75], 0x3f4a_8045),
            ([-1.0, 0.3, 0.8], 0xbf2a_8b4e),
        ] {
            let value = field.sample(point[0], point[1], point[2]);
            assert_eq!((value as f32).to_bits(), expected, "point {point:?}");
        }

        // Five draws per wave: direction xyz, frequency scale and phase.
        let mut skipped = Mulberry32::new(REFERENCE_SEED);
        for _ in 0..50 {
            skipped.next();
        }
        assert_eq!(random.next().to_bits(), skipped.next().to_bits());

        let mut random = Mulberry32::new(1234);
        let small = wave_field(&mut random, 8, 6.0);
        assert_eq!(
            small.sample(0.0, 0.0, 0.0) as f32,
            f32::from_bits(0xbef4_1466)
        );
        assert_eq!(
            small.sample(0.25, -0.5, 0.75) as f32,
            f32::from_bits(0xbf29_f17c)
        );
        assert_eq!(
            small.sample(-1.0, 0.3, 0.8) as f32,
            f32::from_bits(0xbeca_4aec)
        );
    }

    #[test]
    fn initial_state_has_exact_reference_clump_sizes_and_distribution() {
        let state = state();
        assert_eq!(SIZE, 512);
        assert_eq!(MAX_SPORES, 262_144);
        assert_eq!(GRAIN.to_bits(), 0.011_f64.to_bits());
        assert_eq!(state.pos.len(), SIZE * SIZE * 4);
        assert_eq!(state.meta.len(), SIZE * SIZE * 4);
        assert_eq!(state.rest.len(), SIZE * SIZE * 4);

        let clumps = &reference().1;
        assert_eq!(clumps.len(), 16_298);
        let first_sizes: Vec<usize> = clumps.iter().take(32).map(|clump| clump.size).collect();
        assert_eq!(
            first_sizes,
            [
                18, 4, 5, 17, 4, 4, 4, 5, 5, 18, 16, 8, 10, 11, 17, 7, 9, 9, 21, 26, 18, 12, 5, 12,
                36, 7, 10, 5, 10, 4, 6, 11,
            ]
        );
        assert_eq!(clumps.last().unwrap().size, 24);

        let mut histogram = [0_usize; 41];
        let mut expected_start = 0;
        for clump in clumps {
            assert_eq!(clump.start, expected_start);
            assert!((4..=40).contains(&clump.size) || clump.start + clump.size == MAX_SPORES);
            assert!((1..=40).contains(&clump.size));
            histogram[clump.size] += 1;
            for index in clump.start..clump.start + clump.size {
                assert_eq!(state.meta[index * 4], clump.start as f32);
                assert_eq!(state.meta[index * 4 + 1], clump.size as f32);
            }
            expected_start += clump.size;
        }
        assert_eq!(expected_start, MAX_SPORES);
        assert_eq!(
            histogram,
            [
                0, 0, 0, 0, 1906, 1404, 977, 779, 704, 571, 536, 517, 496, 467, 423, 401, 395, 344,
                387, 353, 331, 312, 328, 329, 261, 273, 280, 273, 279, 285, 289, 299, 263, 279,
                250, 238, 236, 235, 227, 255, 116,
            ]
        );
    }

    #[test]
    fn every_clump_centre_and_member_comes_from_its_unit_ball() {
        let (state, clumps) = reference();
        // Stored positions are f32, so allow only their rounding at the boundary;
        // the rejected candidates never enter the generator at all.
        let rounding = 8.0 * f32::EPSILON as f64;
        for clump in clumps {
            assert!(hypot3(clump.centre[0], clump.centre[1], clump.centre[2]) <= 1.0);
            assert_eq!(
                clump.radius.to_bits(),
                (GRAIN * 1.9 * (clump.size as f64).cbrt()).to_bits()
            );
            for index in clump.start..clump.start + clump.size {
                let n = index * 4;
                let offset = [
                    (state.pos[n] as f64 - clump.centre[0]) / clump.radius,
                    (state.pos[n + 1] as f64 - clump.centre[1]) / clump.radius,
                    (state.pos[n + 2] as f64 - clump.centre[2]) / clump.radius,
                ];
                let length_squared =
                    offset[0] * offset[0] + offset[1] * offset[1] + offset[2] * offset[2];
                assert!(
                    length_squared <= 1.0 + rounding,
                    "spore {index} escaped its clump ball: {length_squared}"
                );
            }
        }
    }

    #[test]
    fn every_rest_length_matches_its_exact_cyclic_bond() {
        let (state, clumps) = reference();
        for clump in clumps {
            let offsets = [1, clump.size as isize - 1, 2, clump.size as isize - 2];
            for k in 0..clump.size {
                let a = (clump.start + k) * 4;
                for (bond, offset) in offsets.iter().enumerate() {
                    let local = ((k as isize + offset) % clump.size as isize) as usize;
                    let j = (clump.start + local) * 4;
                    let expected = hypot3(
                        state.pos[j] as f64 - state.pos[a] as f64,
                        state.pos[j + 1] as f64 - state.pos[a + 1] as f64,
                        state.pos[j + 2] as f64 - state.pos[a + 2] as f64,
                    ) as f32;
                    assert_eq!(
                        state.rest[a + bond].to_bits(),
                        expected.to_bits(),
                        "spore {}, bond {bond}",
                        clump.start + k
                    );
                }
            }
        }
    }

    #[test]
    fn dye_random_channels_and_all_generated_values_are_finite() {
        let (state, clumps) = reference();
        assert!(state.pos.iter().all(|value| value.is_finite()));
        assert!(state.meta.iter().all(|value| value.is_finite()));
        assert!(
            state
                .rest
                .iter()
                .all(|value| value.is_finite() && *value >= 0.0)
        );
        for spore in state.pos.as_chunks::<4>().0 {
            assert!((0.0..1000.0).contains(&spore[3]));
        }
        for spore in state.meta.as_chunks::<4>().0 {
            assert!(spore[2].is_finite());
            assert!((0.0..1.0).contains(&spore[3]));
        }
        for clump in clumps {
            assert!(clump.patch.is_finite());
            for index in clump.start..clump.start + clump.size {
                let dye = state.meta[index * 4 + 2] as f64;
                // No clamping or remapping: each exact reference dye is the
                // clump patch plus a uniform jitter in [-0.03, 0.03).
                assert!(dye >= clump.patch - 0.030_000_01);
                assert!(dye < clump.patch + 0.030_000_01);
            }
        }
    }

    #[test]
    fn representative_texels_match_javascript_float32_bits_exactly() {
        let state = state();
        let cases = [
            (
                0,
                [0x3eb7_4f2e, 0xbf03_2849, 0x3e73_3e69, 0x4440_f289],
                [0x0000_0000, 0x4190_0000, 0x3f41_6ae2, 0x3e61_1754],
                [0x3d80_5083, 0x3d31_76f1, 0x3d58_c547, 0x3d96_fa78],
            ),
            (
                1,
                [0x3ea1_18c3, 0xbefe_8742, 0x3e47_a77c, 0x4431_404f],
                [0x0000_0000, 0x4190_0000, 0x3f42_58b6, 0x3f73_90fb],
                [0x3d83_2743, 0x3d80_5083, 0x3cd9_8033, 0x3d58_c04e],
            ),
            (
                2,
                [0x3ebb_bed8, 0xbf08_bbcb, 0x3e42_a857, 0x42b1_2f66],
                [0x0000_0000, 0x4190_0000, 0x3f39_479f, 0x3eea_1567],
                [0x3db6_a7a4, 0x3d83_2743, 0x3d93_0eeb, 0x3d58_c547],
            ),
            (
                3,
                [0x3e96_eab2, 0xbef7_dd00, 0x3e53_c6c4, 0x421a_92f2],
                [0x0000_0000, 0x4190_0000, 0x3f3c_83f2, 0x3d81_bdb4],
                [0x3d2a_7092, 0x3db6_a7a4, 0x3d0e_6770, 0x3cd9_8033],
            ),
            (
                4,
                [0x3e98_3d80, 0xbf04_71f9, 0x3e3a_4d82, 0x42c7_189f],
                [0x0000_0000, 0x4190_0000, 0x3f37_0bd2, 0x3f54_4193],
                [0x3d3c_076d, 0x3d2a_7092, 0x3d58_45da, 0x3d93_0eeb],
            ),
            (
                5,
                [0x3e93_610c, 0xbf03_0c4b, 0x3e67_f3ea, 0x443d_9649],
                [0x0000_0000, 0x4190_0000, 0x3f39_9c3f, 0x3eef_e7c4],
                [0x3d34_657c, 0x3d3c_076d, 0x3d41_f29e, 0x3d0e_6770],
            ),
            (
                17,
                [0x3eaa_d546, 0xbf0a_9de9, 0x3e5d_e724, 0x442b_fc3d],
                [0x0000_0000, 0x4190_0000, 0x3f3c_93a5, 0x3db6_2b3e],
                [0x3d31_76f1, 0x3d87_8e67, 0x3d58_c04e, 0x3da1_af1a],
            ),
            (
                18,
                [0xbe85_1ff1, 0xbedf_4626, 0x3f27_782c, 0x440a_5a89],
                [0x4190_0000, 0x4080_0000, 0x3f5a_7eb2, 0x3e83_2966],
                [0x3cee_3d98, 0x3c9e_831d, 0x3c93_da94, 0x3c93_da94],
            ),
            (
                262_142,
                [0xbf0a_233e, 0x3f33_f802, 0x3ef5_086d, 0x41cd_282b],
                [0x487f_fa00, 0x41c0_0000, 0x3eb5_157d, 0x3e29_1102],
                [0x3d2c_063e, 0x3d79_6a9f, 0x3d93_a4bc, 0x3d47_1a27],
            ),
            (
                262_143,
                [0xbf0f_e52c, 0x3f3d_0b49, 0x3ef5_9d9e, 0x4415_89c3],
                [0x487f_fa00, 0x41c0_0000, 0x3ea7_1178, 0x3f77_51f8],
                [0x3dd5_d624, 0x3d2c_063e, 0x3d18_dbad, 0x3d7b_9547],
            ),
        ];
        for (index, pos, meta, rest) in cases {
            assert_rgba_bits(&state.pos, index, pos);
            assert_rgba_bits(&state.meta, index, meta);
            assert_rgba_bits(&state.rest, index, rest);
        }
    }

    #[test]
    fn complete_reference_arrays_match_their_javascript_fingerprints() {
        let state = state();
        assert_eq!(fnv1a_float32(&state.pos), 0x592a_17b0);
        assert_eq!(fnv1a_float32(&state.meta), 0xf9c2_1493);
        assert_eq!(fnv1a_float32(&state.rest), 0x09bb_03d9);
    }
}
