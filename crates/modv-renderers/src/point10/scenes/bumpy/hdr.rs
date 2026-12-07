//! Radiance `.hdr` (RGBE) decoding for the Bumpy Metaballs environments.
//!
//! The reference loads its six light probes with three's `RGBELoader`, which
//! returns half-float RGBA. This decoder keeps the reference's data as `f32`
//! linear RGB: the same RGBE mantissa/exponent decode, no tone mapping and no
//! colour-space conversion (Radiance files are already linear). The PMREM
//! prefilter and the spherical-harmonic light fit consume the result directly.

#![forbid(unsafe_code)]

/// A decoded Radiance image in linear RGB, row 0 = the top of the picture.
#[derive(Clone, Debug, PartialEq)]
pub struct HdrImage {
    /// Width in pixels.
    pub width: u32,
    /// Height in pixels.
    pub height: u32,
    /// Tightly packed RGB triples, row-major from the top row.
    pub pixels: Vec<[f32; 3]>,
}

impl HdrImage {
    /// One pixel, or black outside the image.
    pub fn pixel(&self, x: u32, y: u32) -> [f32; 3] {
        if x >= self.width || y >= self.height {
            return [0.0; 3];
        }
        self.pixels[(y * self.width + x) as usize]
    }
}

/// Decode a Radiance RGBE file (`#?RADIANCE` / `#?RGBE`, new-style RLE).
///
/// Returns `None` for a file whose magic or resolution line is missing. Old
/// non-RLE scanlines, the `-Y/+Y ±X` orientation flips and the `EXPOSURE`
/// header are all handled; XYZE files are rejected because the reference only
/// ships RGBE.
#[allow(clippy::needless_range_loop)] // the RGBe decoder is index arithmetic on purpose
pub fn decode(bytes: &[u8]) -> Option<HdrImage> {
    let mut at = 0;
    let line = |at: &mut usize| -> Option<String> {
        let start = *at;
        while *at < bytes.len() && bytes[*at] != b'\n' {
            *at += 1;
        }
        let text = String::from_utf8_lossy(&bytes[start..*at])
            .trim_end_matches('\r')
            .to_string();
        if *at < bytes.len() {
            *at += 1;
        }
        Some(text)
    };

    let magic = line(&mut at)?;
    if magic != "#?RADIANCE" && magic != "#?RGBE" {
        return None;
    }

    let mut exposure = 1.0_f32;
    loop {
        let text = line(&mut at)?;
        if text.is_empty() {
            break;
        }
        if let Some(value) = text.strip_prefix("EXPOSURE=") {
            exposure = value.trim().parse().unwrap_or(1.0);
        }
        if text.starts_with("FORMAT=32-bit_rle_xyze") {
            return None;
        }
    }

    let resolution = line(&mut at)?;
    let mut parts = resolution.split_whitespace();
    let axis_y = parts.next()?;
    let height: u32 = parts.next()?.parse().ok()?;
    let axis_x = parts.next()?;
    let width: u32 = parts.next()?.parse().ok()?;
    if !(1..=32768).contains(&width) || !(1..=32768).contains(&height) {
        return None;
    }

    let mut rgbe = vec![[0u8; 4]; (width * height) as usize];
    let scanlines = height as usize;
    let row_size = width as usize;

    for row in 0..scanlines {
        if !(8..=0x7fff).contains(&row_size) {
            // Flat scanline: RGBe quadruples.
            for x in 0..row_size {
                let start = at;
                if at + 4 > bytes.len() {
                    return None;
                }
                rgbe[row * row_size + x].copy_from_slice(&bytes[start..start + 4]);
                at += 4;
            }
            continue;
        }

        if at + 4 > bytes.len() {
            return None;
        }
        let header = &bytes[at..at + 4];
        if header[0] != 2 || header[1] != 2 || header[2] & 0x80 != 0 {
            // Not new-style RLE after all: decode the rest as flat quadruples,
            // including this row.
            for i in row * row_size..(row + 1) * row_size {
                let start = at;
                if at + 4 > bytes.len() {
                    return None;
                }
                rgbe[i].copy_from_slice(&bytes[start..start + 4]);
                at += 4;
            }
            continue;
        }
        let scan_width = ((header[2] as usize) << 8) | header[3] as usize;
        if scan_width != row_size {
            return None;
        }
        at += 4;

        for channel in 0..4 {
            let mut x = 0;
            while x < row_size {
                if at >= bytes.len() {
                    return None;
                }
                let count = bytes[at] as usize;
                at += 1;
                if count > 128 {
                    let run = count - 128;
                    if at >= bytes.len() || x + run > row_size {
                        return None;
                    }
                    let value = bytes[at];
                    at += 1;
                    for _ in 0..run {
                        rgbe[row * row_size + x][channel] = value;
                        x += 1;
                    }
                } else {
                    if count == 0 || at + count > bytes.len() || x + count > row_size {
                        return None;
                    }
                    for _ in 0..count {
                        rgbe[row * row_size + x][channel] = bytes[at];
                        at += 1;
                        x += 1;
                    }
                }
            }
        }
    }

    let flip_y = axis_y == "+Y";
    let flip_x = axis_x == "-X";
    let mut pixels = Vec::with_capacity(rgbe.len());
    for y in 0..height {
        let source_y = if flip_y { height - 1 - y } else { y };
        for x in 0..width {
            let source_x = if flip_x { width - 1 - x } else { x };
            let [r, g, b, e] = rgbe[(source_y * width + source_x) as usize];
            // three's RGBELoader: scale = 2^(e - 128) / 255, then the mantissa.
            let scale = if e == 0 {
                0.0
            } else {
                (2.0_f32).powi(e as i32 - 128) / 255.0 / exposure
            };
            pixels.push([r as f32 * scale, g as f32 * scale, b as f32 * scale]);
        }
    }

    Some(HdrImage {
        width,
        height,
        pixels,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn flat_header(width: u32, height: u32) -> Vec<u8> {
        format!("#?RADIANCE\nFORMAT=32-bit_rle_rgbe\n\n-Y {height} +X {width}\n").into_bytes()
    }

    #[test]
    fn decodes_a_flat_scanline_image() {
        // Width < 8 forces the flat path: (128, 64, 32, 128) is 0.5 * 2^0.
        let mut bytes = flat_header(2, 2);
        bytes.extend_from_slice(&[128, 64, 32, 128, 0, 0, 0, 0]);
        bytes.extend_from_slice(&[0, 0, 0, 0, 255, 255, 255, 129]);
        let image = decode(&bytes).expect("flat image decodes");
        assert_eq!((image.width, image.height), (2, 2));
        assert!((image.pixel(0, 0)[0] - 128.0 / 255.0).abs() < 1e-5);
        assert!((image.pixel(0, 0)[1] - 64.0 / 255.0).abs() < 1e-5);
        assert_eq!(image.pixel(1, 0), [0.0; 3]);
        assert!((image.pixel(1, 1)[2] - 2.0).abs() < 1e-5);
    }

    #[test]
    fn decodes_new_style_rle() {
        // 8x1: header 2,2,0,8 then per channel one literal run of eight.
        let mut bytes = flat_header(8, 1);
        bytes.extend_from_slice(&[2, 2, 0, 8]);
        for channel in 0..4u8 {
            bytes.push(8);
            for i in 0..8u8 {
                bytes.push(if channel == 3 { 128 } else { i * 16 });
            }
        }
        let image = decode(&bytes).expect("rle image decodes");
        assert_eq!((image.width, image.height), (8, 1));
        let expected = 48.0 / 255.0;
        let pixel = image.pixel(3, 0);
        for channel in pixel {
            assert!((channel - expected).abs() < 1e-6);
        }
    }

    #[test]
    fn rejects_missing_magic() {
        assert!(decode(b"not an hdr\n\n-Y 1 +X 1\n").is_none());
    }
}
