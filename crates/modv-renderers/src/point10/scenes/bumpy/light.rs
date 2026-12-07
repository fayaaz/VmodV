//! The environment's dominant light direction.
//!
//! Port of `modules/sh.js` (MIT, Jaume Sanchez / thespite): the first
//! spherical-harmonic band of the radiance map is the centroid of the light,
//! pointing where the sphere is brightest with a length that says how lopsided
//! it is. Better than the brightest texel, which locks onto one hot pixel and
//! jitters between neighbours as the map changes.

#![forbid(unsafe_code)]

use super::hdr::HdrImage;

/// The constant basis function, `sqrt(1/(4pi))`.
const Y0: f32 = 0.282_095;
/// The three linear basis functions, `sqrt(3/(4pi))`.
const Y1: f32 = 0.488_603;

/// A single infinitely small light puts the band ratio here, so dividing by it
/// rescales onto 0..1.
const MAX_RATIO: f32 = Y1 / Y0;

/// Band 1 converges long before the full image, and sampling every texel only
/// to average it back down would pause on every environment switch.
const MAX_SAMPLES: u32 = 256;

/// The dominant light direction (unit, world space) and how directional it is.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct EnvironmentLight {
    /// Unit direction the light comes from.
    pub direction: [f32; 3],
    /// 0 for a uniform sky, 1 for a single point light.
    pub directionality: f32,
}

impl Default for EnvironmentLight {
    fn default() -> Self {
        Self {
            direction: [0.0, 1.0, 0.0],
            directionality: 0.0,
        }
    }
}

fn luminance(pixel: [f32; 3]) -> f32 {
    0.2126 * pixel[0] + 0.7152 * pixel[1] + 0.0722 * pixel[2]
}

/// Compute the light from the equirectangular radiance image (row 0 = top).
pub fn environment_light(image: &HdrImage) -> EnvironmentLight {
    let width = image.width.max(1);
    let height = image.height.max(1);
    let x_step = (width / MAX_SAMPLES).max(1);
    let y_step = (height / MAX_SAMPLES).max(1);

    let mut l0 = 0.0_f32;
    let mut l1 = [0.0_f32; 3];
    let mut total = 0.0_f32;

    let mut y = 0;
    while y < height {
        // Row 0 of an RGBE scanline is the top of the image, where v is 1, so the
        // row counts down through v rather than up. Taken the other way round,
        // every environment reports its light arriving from under the floor.
        let v = 1.0 - (y as f32 + 0.5) / height as f32;
        let dir_y = ((v - 0.5) * std::f32::consts::PI).sin();
        let ring = (1.0 - dir_y * dir_y).max(0.0).sqrt();

        // Weighting by ring radius is what stops a bright pole counting as much
        // as a bright horizon many times its area.
        let weight = ring;

        let mut x = 0;
        while x < width {
            let u = (x as f32 + 0.5) / width as f32;
            let phi = (u - 0.5) * 2.0 * std::f32::consts::PI;
            let dir_x = ring * phi.cos();
            let dir_z = ring * phi.sin();

            let lum = luminance(image.pixel(x, y)) * weight;

            l0 += lum * Y0;
            l1[0] += lum * Y1 * dir_x;
            l1[1] += lum * Y1 * dir_y;
            l1[2] += lum * Y1 * dir_z;
            total += weight;
            x += x_step;
        }
        y += y_step;
    }

    if total > 0.0 {
        l0 /= total;
        for value in &mut l1 {
            *value /= total;
        }
    }

    let length = (l1[0] * l1[0] + l1[1] * l1[1] + l1[2] * l1[2]).sqrt();

    // Normalising a vector that short would amplify rounding into a confident
    // direction pointing nowhere.
    let direction = if length > 1e-6 {
        [l1[0] / length, l1[1] / length, l1[2] / length]
    } else {
        [0.0, 1.0, 0.0]
    };

    EnvironmentLight {
        direction,
        directionality: (length / (l0 * MAX_RATIO).max(1e-6)).min(1.0),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn image(width: u32, height: u32, pixel: impl Fn(u32, u32) -> [f32; 3]) -> HdrImage {
        let mut pixels = Vec::new();
        for y in 0..height {
            for x in 0..width {
                pixels.push(pixel(x, y));
            }
        }
        HdrImage {
            width,
            height,
            pixels,
        }
    }

    #[test]
    fn a_bright_top_points_up() {
        // Row 0 is the top of the image (+Y).
        let light = environment_light(&image(
            32,
            16,
            |_, y| {
                if y < 3 { [8.0; 3] } else { [0.01; 3] }
            },
        ));
        assert!(light.direction[1] > 0.9, "{:?}", light.direction);
        assert!(light.directionality > 0.3);
    }

    #[test]
    fn a_uniform_sky_is_not_directional() {
        let light = environment_light(&image(32, 16, |_, _| [1.0; 3]));
        assert!(light.directionality < 1e-3);
        assert_eq!(light.direction, [0.0, 1.0, 0.0]);
    }

    #[test]
    fn the_horizon_light_lies_flat() {
        let light = environment_light(&image(
            32,
            16,
            |x, _| {
                if x == 10 { [4.0; 3] } else { [0.0; 3] }
            },
        ));
        assert!(light.direction[1].abs() < 0.2, "{:?}", light.direction);
    }
}
