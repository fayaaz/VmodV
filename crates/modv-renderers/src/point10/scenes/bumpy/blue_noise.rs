//! Blue-noise texture generation.
//!
//! Port of `modules/blueNoise.js` (MIT, Jaume Sanchez / thespite): a void-and-
//! cluster generator. The surface shader uses one sample per pixel for the
//! occlusion kernel rotation and the glass scattering lobe, and blue noise is
//! the distribution that looks least like a pattern at one sample.

#![forbid(unsafe_code)]

const SIGMA: f32 = 1.9;

struct Kernel {
    weights: Vec<f32>,
    radius: i32,
    span: i32,
}

fn energy_kernel(size: u32) -> Kernel {
    let radius = (size as i32 / 2).min(9);
    let span = radius * 2 + 1;
    let mut weights = vec![0.0; (span * span) as usize];
    let denom = 2.0 * SIGMA * SIGMA;
    for y in -radius..=radius {
        for x in -radius..=radius {
            weights[((y + radius) * span + (x + radius)) as usize] =
                (-(x * x + y * y) as f32 / denom).exp();
        }
    }
    Kernel {
        weights,
        radius,
        span,
    }
}

fn splat(energy: &mut [f32], size: i32, kernel: &Kernel, index: i32, sign: f32) {
    let cx = index % size;
    let cy = index / size;
    for y in -kernel.radius..=kernel.radius {
        let row = ((cy + y + size) % size) * size;
        let krow = (y + kernel.radius) * kernel.span;
        for x in -kernel.radius..=kernel.radius {
            energy[(row + (cx + x + size) % size) as usize] +=
                sign * kernel.weights[(krow + x + kernel.radius) as usize];
        }
    }
}

fn extreme(energy: &[f32], pattern: &[u8], wanted: u8, largest: bool) -> i32 {
    let mut best = -1;
    let mut best_value = if largest {
        f32::NEG_INFINITY
    } else {
        f32::INFINITY
    };
    for (i, value) in energy.iter().enumerate() {
        if pattern[i] != wanted {
            continue;
        }
        if (largest && *value > best_value) || (!largest && *value < best_value) {
            best_value = *value;
            best = i as i32;
        }
    }
    best
}

/// Generate a `size * size` blue-noise tile of bytes.
pub fn generate(size: u32, seed: u32) -> Vec<u8> {
    assert!(size > 0);
    let total = (size * size) as usize;
    let kernel = energy_kernel(size);
    let mut energy = vec![0.0_f32; total];
    let mut pattern = vec![0u8; total];
    let mut rank = vec![-1_i32; total];

    let mut state = if seed == 0 { 1 } else { seed };
    let mut random = move || {
        state ^= state.wrapping_shl(13);
        state ^= state >> 17;
        state ^= state.wrapping_shl(5);
        (state % 0x00ff_ffff) as f32 / 0x00ff_ffff as f32
    };

    let initial = (total / 10).max(1);
    let mut ones = 0usize;
    while ones < initial {
        let i = (random() * total as f32) as usize % total;
        if pattern[i] != 0 {
            continue;
        }
        pattern[i] = 1;
        splat(&mut energy, size as i32, &kernel, i as i32, 1.0);
        ones += 1;
    }

    loop {
        let cluster = extreme(&energy, &pattern, 1, true);
        pattern[cluster as usize] = 0;
        splat(&mut energy, size as i32, &kernel, cluster, -1.0);
        let vd = extreme(&energy, &pattern, 0, false);
        if vd == cluster {
            pattern[cluster as usize] = 1;
            splat(&mut energy, size as i32, &kernel, cluster, 1.0);
            break;
        }
        pattern[vd as usize] = 1;
        splat(&mut energy, size as i32, &kernel, vd, 1.0);
    }

    let initial_pattern = pattern.clone();
    let initial_energy = energy.clone();

    let mut r = ones as i32 - 1;
    while r >= 0 {
        let cluster = extreme(&energy, &pattern, 1, true);
        pattern[cluster as usize] = 0;
        splat(&mut energy, size as i32, &kernel, cluster, -1.0);
        rank[cluster as usize] = r;
        r -= 1;
    }

    pattern.copy_from_slice(&initial_pattern);
    energy.copy_from_slice(&initial_energy);

    let mut r = ones;
    while r < total {
        let vd = extreme(&energy, &pattern, 0, false);
        pattern[vd as usize] = 1;
        splat(&mut energy, size as i32, &kernel, vd, 1.0);
        rank[vd as usize] = r as i32;
        r += 1;
    }

    rank.iter()
        .map(|value| ((*value as f32 / total as f32) * 256.0).floor().min(255.0) as u8)
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn deterministic_and_full_range() {
        let a = generate(64, 0x9e37_79b1);
        let b = generate(64, 0x9e37_79b1);
        assert_eq!(a, b);
        assert_eq!(a.len(), 64 * 64);
        assert!(a.contains(&0));
        assert!(a.contains(&255));
        // Every rank maps into its own bucket, so the histogram is flat.
        let mut counts = [0usize; 256];
        for value in &a {
            counts[*value as usize] += 1;
        }
        let expected = (64 * 64) as f32 / 256.0;
        for count in counts {
            assert!(
                (count as f32 - expected).abs() <= 2.0,
                "{count} vs {expected}"
            );
        }
    }

    #[test]
    fn a_different_seed_is_a_different_tile() {
        assert_ne!(generate(32, 1), generate(32, 2));
    }
}
