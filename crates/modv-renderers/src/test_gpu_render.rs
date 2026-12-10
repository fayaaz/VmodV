//! GPU-executed smoke tests for the built-in shader registry.
//!
//! `shader::modules::tests` validates that every module's WGSL parses and
//! that its metadata matches the JS. This module goes one step further: it
//! renders every registered module on the shared adapter with a deterministic
//! group texture, reads back a float framebuffer and asserts behavioural
//! invariants (finite channels, opaque alpha on the mainImage wrapper path).
//! A driver-level regression in the emitted shader or wrapper therefore fails
//! here instead of only in the app.

#![cfg(test)]

use crate::shader::modules::ShaderModule;
use crate::shader::pipeline::{ShaderAudioUniforms, ShaderRenderer};
use crate::shader::uniforms::PropSlots;

/// Small enough for lavapipe, large enough that the full-screen triangle and
/// texture sampling are exercised.
const FRAME_SIZE: u32 = 32;

/// A float target so NaN/Inf in the shader math is visible to the assertion
/// (an RGBA8 target would quietly clamp it away).
const TARGET_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Rgba32Float;

/// The frame inputs a behavioural test varies while the group texture and
/// prop defaults stay fixed.
pub(crate) struct RenderInputs {
    pub time_seconds: f32,
    pub audio: ShaderAudioUniforms,
}

impl Default for RenderInputs {
    fn default() -> Self {
        Self {
            time_seconds: 12.5,
            audio: ShaderAudioUniforms {
                kick: false,
                bass: 0.4,
                mid: 0.3,
                treble: 0.2,
                beat_phase: 0.0,
            },
        }
    }
}

/// Render one built-in module to an RGBA32F framebuffer and return the pixels
/// as `r, g, b, a` floats in row-major order.
pub(crate) fn render_module(module: &ShaderModule, inputs: RenderInputs) -> Option<Vec<f32>> {
    let (device, queue) = crate::test_gpu::gpu()?;
    let size = wgpu::Extent3d {
        width: FRAME_SIZE,
        height: FRAME_SIZE,
        depth_or_array_layers: 1,
    };

    // Deterministic group texture: a gradient covering the whole domain, so
    // UV-dependent modules do not all sample one flat colour.
    let mut pixels = Vec::with_capacity((FRAME_SIZE * FRAME_SIZE * 4) as usize);
    for y in 0..FRAME_SIZE {
        for x in 0..FRAME_SIZE {
            pixels.extend_from_slice(&[
                ((x * 255) / FRAME_SIZE) as u8,
                ((y * 255) / FRAME_SIZE) as u8,
                128,
                255,
            ]);
        }
    }
    let group = device.create_texture(&wgpu::TextureDescriptor {
        label: Some("modV shader test group"),
        size,
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: wgpu::TextureFormat::Rgba8Unorm,
        usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
        view_formats: &[],
    });
    queue.write_texture(
        wgpu::TexelCopyTextureInfo {
            texture: &group,
            mip_level: 0,
            origin: wgpu::Origin3d::ZERO,
            aspect: wgpu::TextureAspect::All,
        },
        &pixels,
        wgpu::TexelCopyBufferLayout {
            offset: 0,
            bytes_per_row: Some(FRAME_SIZE * 4),
            rows_per_image: Some(FRAME_SIZE),
        },
        size,
    );
    let group_view = group.create_view(&wgpu::TextureViewDescriptor::default());
    let sampler = device.create_sampler(&wgpu::SamplerDescriptor {
        label: Some("modV shader test sampler"),
        address_mode_u: wgpu::AddressMode::Repeat,
        address_mode_v: wgpu::AddressMode::Repeat,
        address_mode_w: wgpu::AddressMode::Repeat,
        mag_filter: wgpu::FilterMode::Linear,
        min_filter: wgpu::FilterMode::Linear,
        mipmap_filter: wgpu::MipmapFilterMode::Nearest,
        lod_min_clamp: 0.0,
        lod_max_clamp: 0.0,
        compare: None,
        anisotropy_clamp: 1,
        border_color: None,
    });
    let target = device.create_texture(&wgpu::TextureDescriptor {
        label: Some("modV shader test target"),
        size,
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: TARGET_FORMAT,
        usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
        view_formats: &[],
    });
    let target_view = target.create_view(&wgpu::TextureViewDescriptor::default());

    let mut renderer = ShaderRenderer::new(device.clone(), queue.clone(), TARGET_FORMAT);
    let slot = renderer
        .setup_module(module, TARGET_FORMAT, false)
        .expect("built-in module must build a pipeline");
    let params = PropSlots {
        floats: module
            .props
            .iter()
            .map(|prop| prop.default as f32)
            .collect(),
    };
    renderer
        .render(
            slot,
            &group_view,
            &sampler,
            None,
            None,
            inputs.audio,
            inputs.time_seconds,
            750,
            [2026.0, 11.0, 19.0, 43_200.0],
            [FRAME_SIZE as f32, FRAME_SIZE as f32, 1.0],
            1.0,
            &params,
            &target_view,
        )
        .expect("built-in module must render");

    let bytes = crate::isf::runtime::read_texture(&device, &queue, &target)
        .expect("float framebuffer reads back");
    Some(
        bytes
            .as_chunks::<4>()
            .0
            .iter()
            .map(|chunk| f32::from_le_bytes(*chunk))
            .collect(),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::shader::default_shader::{
        DEFAULT_VERTEX, default_fragment, main_image_fragment,
        main_image_fragment_preserving_alpha, validate_wgsl,
    };

    /// How many framebuffer channels changed by a visible amount between two
    /// renders. A handful would be dithering; a full row means the shader
    /// actually repainted for the new input.
    fn changed_channels(left: &[f32], right: &[f32]) -> usize {
        assert_eq!(left.len(), right.len(), "frames must have the same size");
        left.iter()
            .zip(right)
            .filter(|(a, b)| (*a - *b).abs() > 1e-4)
            .count()
    }

    #[test]
    fn builtin_modules_respond_to_time_and_audio() {
        if crate::test_gpu::gpu().is_none() {
            eprintln!("skipping shader behaviour test: no GPU adapter in this environment");
            return;
        }
        let modules = crate::shader::all_modules();
        let find = |name: &str| {
            modules
                .iter()
                .find(|module| module.name.as_ref() == name)
                .unwrap_or_else(|| panic!("registry is missing {name}"))
        };

        // Plasma's four sine fields are driven by u_time (milliseconds,
        // divided by the default u_timeScale prop of 100): a different clock
        // must repaint the whole frame, with audio held constant.
        let plasma = find("Plasma");
        let plasma_early = render_module(
            plasma,
            RenderInputs {
                time_seconds: 12.5,
                ..RenderInputs::default()
            },
        )
        .expect("the shared test adapter is available");
        let plasma_late = render_module(
            plasma,
            RenderInputs {
                time_seconds: 87.0,
                ..RenderInputs::default()
            },
        )
        .expect("the shared test adapter is available");

        // Bands draws three rings at radii u_bass/u_mid/u_treble, so changing
        // only the audio bands at a fixed clock must move them.
        let bands = find("Bands");
        let quiet = ShaderAudioUniforms {
            kick: false,
            bass: 0.05,
            mid: 0.1,
            treble: 0.2,
            beat_phase: 0.0,
        };
        let loud = ShaderAudioUniforms {
            kick: true,
            bass: 0.85,
            mid: 0.65,
            treble: 0.45,
            beat_phase: 0.0,
        };
        let bands_quiet = render_module(
            bands,
            RenderInputs {
                time_seconds: 12.5,
                audio: quiet,
            },
        )
        .expect("the shared test adapter is available");
        let bands_loud = render_module(
            bands,
            RenderInputs {
                time_seconds: 12.5,
                audio: loud,
            },
        )
        .expect("the shared test adapter is available");

        for (label, frame) in [
            ("Plasma at 12.5s", &plasma_early),
            ("Plasma at 87s", &plasma_late),
            ("Bands with quiet audio", &bands_quiet),
            ("Bands with loud audio", &bands_loud),
        ] {
            assert_eq!(
                frame.len(),
                (FRAME_SIZE * FRAME_SIZE * 4) as usize,
                "{label}: wrong framebuffer size"
            );
            assert!(
                frame.iter().all(|channel| channel.is_finite()),
                "{label}: non-finite channel in the rendered frame"
            );
        }
        assert!(
            changed_channels(&plasma_early, &plasma_late) > FRAME_SIZE as usize,
            "Plasma ignored the changed time input"
        );
        assert!(
            changed_channels(&bands_quiet, &bands_loud) > FRAME_SIZE as usize,
            "Bands ignored the changed audio-band inputs"
        );
    }

    #[test]
    fn all_builtin_modules_render_finite_opaque_frames() {
        if crate::test_gpu::gpu().is_none() {
            eprintln!("skipping shader render test: no GPU adapter in this environment");
            return;
        }
        let modules = crate::shader::all_modules();
        assert_eq!(
            modules.len(),
            35,
            "the registry size this test sweeps changed"
        );
        let direct = [
            "Bands",
            "Caustic Observatory",
            "Fisheye",
            "MattiasCRT",
            "Plasma",
            "Wobble",
        ];
        for module in modules {
            let frame = render_module(&module, RenderInputs::default())
                .expect("the shared test adapter is available");
            assert_eq!(
                frame.len(),
                (FRAME_SIZE * FRAME_SIZE * 4) as usize,
                "{}: wrong framebuffer size",
                module.name
            );
            for (index, channel) in frame.iter().enumerate() {
                assert!(
                    channel.is_finite(),
                    "{}: non-finite channel {index} in the rendered frame",
                    module.name
                );
            }
            if !direct.contains(&module.name.as_ref()) {
                for (pixel, rgba) in frame.as_chunks::<4>().0.iter().enumerate() {
                    assert_eq!(
                        rgba[3], 1.0,
                        "{}: mainImage wrapper did not force opaque alpha at pixel {pixel}",
                        module.name
                    );
                }
            }
        }
    }

    /// A prop-less `mainImage` body with a known partial alpha. The two
    /// wrapper tests below differ only in which wrapper expands this body, so
    /// their alpha assertions pin the wrapper's runtime behaviour rather than
    /// just its source text.
    const PARTIAL_ALPHA_BODY: &str = r#"
fn mainImage(fragCoord: vec2<f32>) -> vec4<f32> {
  return vec4<f32>(0.2, 0.4, 0.6, 0.25);
}
"#;

    fn probe_module(name: &'static str, fragment_wgsl: String) -> ShaderModule {
        ShaderModule {
            name: name.into(),
            fragment_wgsl,
            meta_author: "modV GPU tests".into(),
            meta_version: "0.1.0".into(),
            category: None,
            audio: false,
            audio_features: &[],
            preview_with_output: false,
            props: Vec::new(),
        }
    }

    /// Validate exactly the source `ShaderRenderer::setup_module` hands to
    /// wgpu: the shared vertex entry plus the expanded fragment source.
    fn validate_probe(name: &str, module: &ShaderModule) {
        let source = format!("{}\n{}", DEFAULT_VERTEX, module.fragment_wgsl);
        validate_wgsl(&source)
            .unwrap_or_else(|error| panic!("{name}: synthetic WGSL failed validation: {error}"));
    }

    fn skip_if_no_gpu(test: &str) -> bool {
        if crate::test_gpu::gpu().is_none() {
            eprintln!("skipping {test}: no GPU adapter in this environment");
            true
        } else {
            false
        }
    }

    /// The GLSL `fWrap` shim (`image.a = 1.;`) must force alpha opaque even
    /// when `mainImage` returns 0.25 — on the GPU, not just in the source.
    #[test]
    fn mainimage_forced_wrapper_forces_opaque_alpha_on_gpu() {
        if skip_if_no_gpu("forced-alpha wrapper test") {
            return;
        }
        let module = probe_module(
            "Probe mainImage forced alpha",
            main_image_fragment(PARTIAL_ALPHA_BODY),
        );
        validate_probe("forced-alpha wrapper", &module);
        let frame = render_module(&module, RenderInputs::default())
            .expect("the shared test adapter is available");
        assert_eq!(frame.len(), (FRAME_SIZE * FRAME_SIZE * 4) as usize);
        for (pixel, rgba) in frame.as_chunks::<4>().0.iter().enumerate() {
            assert!(
                (rgba[0] - 0.2).abs() <= 1e-5
                    && (rgba[1] - 0.4).abs() <= 1e-5
                    && (rgba[2] - 0.6).abs() <= 1e-5,
                "forced-alpha wrapper: mainImage body did not run at pixel {pixel}: {rgba:?}"
            );
            assert_eq!(
                rgba[3], 1.0,
                "forced-alpha wrapper did not force opaque alpha at pixel {pixel}"
            );
        }
    }

    /// Chromatic Abberation's preserving wrapper must let the module's
    /// partial alpha through unchanged at every pixel.
    #[test]
    fn mainimage_preserving_wrapper_keeps_partial_alpha_on_gpu() {
        if skip_if_no_gpu("preserve-alpha wrapper test") {
            return;
        }
        let module = probe_module(
            "Probe mainImage preserved alpha",
            main_image_fragment_preserving_alpha(PARTIAL_ALPHA_BODY),
        );
        validate_probe("preserve-alpha wrapper", &module);
        let frame = render_module(&module, RenderInputs::default())
            .expect("the shared test adapter is available");
        assert_eq!(frame.len(), (FRAME_SIZE * FRAME_SIZE * 4) as usize);
        for (pixel, rgba) in frame.as_chunks::<4>().0.iter().enumerate() {
            assert!(
                (rgba[0] - 0.2).abs() <= 1e-5
                    && (rgba[1] - 0.4).abs() <= 1e-5
                    && (rgba[2] - 0.6).abs() <= 1e-5,
                "preserve-alpha wrapper: mainImage body did not run at pixel {pixel}: {rgba:?}"
            );
            assert!(
                (rgba[3] - 0.25).abs() <= 1e-5,
                "preserve-alpha wrapper lost the module's 0.25 alpha at pixel {pixel}: {}",
                rgba[3]
            );
        }
    }

    /// The `f` gradient fallback paints `vUv.x` in red and opaque alpha; the
    /// first pixel centre is (0.5, 0.5), so with a 32x32 target r = 0.5/32.
    #[test]
    fn default_gradient_fragment_paints_expected_first_pixel() {
        if skip_if_no_gpu("default gradient test") {
            return;
        }
        let module = probe_module("Probe default gradient", default_fragment());
        validate_probe("default gradient", &module);
        let frame = render_module(&module, RenderInputs::default())
            .expect("the shared test adapter is available");
        assert_eq!(frame.len(), (FRAME_SIZE * FRAME_SIZE * 4) as usize);
        let first = &frame[..4];
        assert!(
            (first[0] - 0.5 / FRAME_SIZE as f32).abs() <= 1e-4,
            "default gradient red at pixel (0,0) was {}, expected {}",
            first[0],
            0.5 / FRAME_SIZE as f32
        );
        assert_eq!(
            first[3], 1.0,
            "default gradient was not opaque at pixel (0,0)"
        );
    }
}

/// Render any registered module offscreen at a chosen size, clock and audio
/// state. Shared by the 1080p reference dumps and the behavioural regressions.
fn render_named_frame(
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    name: &str,
    width: u32,
    height: u32,
    time_seconds: f32,
    audio: ShaderAudioUniforms,
) -> Vec<u8> {
    render_named_frame_with_props(device, queue, name, width, height, time_seconds, audio, &[])
}

/// [`render_named_frame`] with prop overrides (the remaining props keep their
/// registry defaults).
#[allow(clippy::too_many_arguments)]
fn render_named_frame_with_props(
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    name: &str,
    width: u32,
    height: u32,
    time_seconds: f32,
    audio: ShaderAudioUniforms,
    overrides: &[(&str, f32)],
) -> Vec<u8> {
    let modules = crate::shader::all_modules();
    let module = modules
        .iter()
        .find(|module| module.name.as_ref() == name)
        .unwrap_or_else(|| panic!("registry is missing {name}"));

    let size = wgpu::Extent3d {
        width,
        height,
        depth_or_array_layers: 1,
    };

    // The same deterministic gradient group texture as `render_module`.
    let mut pixels = Vec::with_capacity((width * height * 4) as usize);
    for y in 0..height {
        for x in 0..width {
            pixels.extend_from_slice(&[
                ((x * 255) / width) as u8,
                ((y * 255) / height) as u8,
                128,
                255,
            ]);
        }
    }
    let group = device.create_texture(&wgpu::TextureDescriptor {
        label: Some("modV module test group"),
        size,
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: wgpu::TextureFormat::Rgba8Unorm,
        usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
        view_formats: &[],
    });
    queue.write_texture(
        wgpu::TexelCopyTextureInfo {
            texture: &group,
            mip_level: 0,
            origin: wgpu::Origin3d::ZERO,
            aspect: wgpu::TextureAspect::All,
        },
        &pixels,
        wgpu::TexelCopyBufferLayout {
            offset: 0,
            bytes_per_row: Some(width * 4),
            rows_per_image: Some(height),
        },
        size,
    );
    let group_view = group.create_view(&wgpu::TextureViewDescriptor::default());
    let sampler = device.create_sampler(&wgpu::SamplerDescriptor {
        label: Some("modV module test sampler"),
        address_mode_u: wgpu::AddressMode::Repeat,
        address_mode_v: wgpu::AddressMode::Repeat,
        address_mode_w: wgpu::AddressMode::Repeat,
        mag_filter: wgpu::FilterMode::Linear,
        min_filter: wgpu::FilterMode::Linear,
        mipmap_filter: wgpu::MipmapFilterMode::Nearest,
        lod_min_clamp: 0.0,
        lod_max_clamp: 0.0,
        compare: None,
        anisotropy_clamp: 1,
        border_color: None,
    });
    let target = device.create_texture(&wgpu::TextureDescriptor {
        label: Some("modV module test target"),
        size,
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: wgpu::TextureFormat::Rgba8Unorm,
        usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
        view_formats: &[],
    });
    let target_view = target.create_view(&wgpu::TextureViewDescriptor::default());

    let format = wgpu::TextureFormat::Rgba8Unorm;
    let mut renderer = ShaderRenderer::new(device.clone(), queue.clone(), format);
    let slot = renderer
        .setup_module(module, format, false)
        .unwrap_or_else(|error| panic!("{name} must build a pipeline: {error}"));
    let params = PropSlots {
        floats: {
            let mut floats: Vec<f32> = module
                .props
                .iter()
                .map(|prop| prop.default as f32)
                .collect();
            for (name, value) in overrides {
                let index = module
                    .props
                    .iter()
                    .position(|prop| prop.name == *name)
                    .unwrap_or_else(|| panic!("{name:?} is not a prop of {name}"));
                floats[index] = *value;
            }
            floats
        },
    };
    renderer
        .render(
            slot,
            &group_view,
            &sampler,
            None,
            None,
            audio,
            time_seconds,
            750,
            [2026.0, 11.0, 19.0, 43_200.0],
            [width as f32, height as f32, 1.0],
            1.0,
            &params,
            &target_view,
        )
        .unwrap_or_else(|error| panic!("{name} must render: {error}"));

    let bytes = crate::isf::runtime::read_texture(device, queue, &target)
        .unwrap_or_else(|error| panic!("{name} frame must read back: {error}"));
    assert_eq!(bytes.len(), (width * height * 4) as usize);
    bytes
}

/// Render the Caustic Observatory with explicit audio state.
fn render_caustic_frame(
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    width: u32,
    height: u32,
    time_seconds: f32,
    audio: ShaderAudioUniforms,
) -> Vec<u8> {
    render_named_frame(
        device,
        queue,
        "Caustic Observatory",
        width,
        height,
        time_seconds,
        audio,
    )
}

/// [`render_caustic_frame`] with prop overrides.
fn render_caustic_frame_with_props(
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    width: u32,
    height: u32,
    time_seconds: f32,
    audio: ShaderAudioUniforms,
    overrides: &[(&str, f32)],
) -> Vec<u8> {
    render_named_frame_with_props(
        device,
        queue,
        "Caustic Observatory",
        width,
        height,
        time_seconds,
        audio,
        overrides,
    )
}

/// Render Caustic Observatory at a configurable size and write a PNG for
/// manual inspection of the framing and palette.
///
/// `MODV_CAUSTIC_SIZE` is `WxH` (default `960x540`), `MODV_CAUSTIC_TIME` the
/// clock seconds (default `8.0`) and `MODV_CAUSTIC_DIR` the output directory
/// (default `/app/crates/target`, created when missing).
#[test]
#[ignore = "renders reference frames for manual inspection"]
fn dump_caustic_observatory_reference_frames() {
    let size_spec = std::env::var("MODV_CAUSTIC_SIZE").unwrap_or_else(|_| "960x540".to_string());
    let (width, height) = size_spec
        .split_once('x')
        .and_then(|(w, h)| Some((w.trim().parse::<u32>().ok()?, h.trim().parse::<u32>().ok()?)))
        .unwrap_or_else(|| panic!("MODV_CAUSTIC_SIZE must be WxH, got {size_spec:?}"));
    let time_seconds: f32 = std::env::var("MODV_CAUSTIC_TIME")
        .ok()
        .and_then(|value| value.parse().ok())
        .unwrap_or(8.0);
    let directory =
        std::env::var("MODV_CAUSTIC_DIR").unwrap_or_else(|_| "/app/crates/target".to_string());
    let view: f32 = std::env::var("MODV_CAUSTIC_VIEW")
        .ok()
        .and_then(|value| value.parse().ok())
        .unwrap_or(0.0);

    let Some((device, queue)) = crate::test_gpu::gpu() else {
        eprintln!("skipping Caustic Observatory reference frames: no GPU adapter");
        return;
    };
    let bytes = render_caustic_frame_with_props(
        &device,
        &queue,
        width,
        height,
        time_seconds,
        RenderInputs::default().audio,
        &[("u_view", view)],
    );

    std::fs::create_dir_all(&directory).expect("the output directory is created");
    let path = format!("{directory}/caustic-observatory-{time_seconds}s-view{view}.png");
    let image = image::RgbaImage::from_raw(width, height, bytes)
        .expect("the pixel count matches the frame size");
    image
        .save(&path)
        .unwrap_or_else(|error| panic!("{path}: {error}"));
    eprintln!("wrote {path}");
}

/// The port keeps the source's sunken rotunda and floating glass vessel (and
/// plus its algae and particles). This reads the rendered frame back and
/// checks the composition, then renders the same instant with quiet and loud
/// audio to prove the water and light react.
#[test]
fn caustic_observatory_frames_the_bowl_and_reacts_to_audio() {
    let Some((device, queue)) = crate::test_gpu::gpu() else {
        eprintln!("skipping Caustic Observatory checks: no GPU adapter");
        return;
    };
    let (width, height) = (480u32, 270u32);
    let quiet_audio = ShaderAudioUniforms {
        kick: false,
        bass: 0.02,
        mid: 0.02,
        treble: 0.02,
        beat_phase: 0.0,
    };
    let loud_audio = ShaderAudioUniforms {
        kick: true,
        bass: 0.95,
        mid: 0.90,
        treble: 0.80,
        beat_phase: 0.0,
    };
    let quiet = render_caustic_frame(&device, &queue, width, height, 8.0, quiet_audio);
    let loud = render_caustic_frame(&device, &queue, width, height, 8.0, loud_audio);

    let luma = |frame: &[u8], x: usize, y: usize| {
        let offset = (y * width as usize + x) * 4;
        0.299 * frame[offset] as f64
            + 0.587 * frame[offset + 1] as f64
            + 0.114 * frame[offset + 2] as f64
    };
    let mean_box = |frame: &[u8], x0: f64, x1: f64, y0: f64, y1: f64| {
        let mut sum = 0.0;
        let mut count = 0usize;
        for y in (y0 * height as f64) as usize..(y1 * height as f64) as usize {
            for x in (x0 * width as f64) as usize..(x1 * width as f64) as usize {
                sum += luma(frame, x, y);
                count += 1;
            }
        }
        sum / count as f64
    };

    // The bowl is the centre of the frame: the middle must carry real light,
    // and it must be brighter than the side columns.
    let centre = mean_box(&quiet, 0.38, 0.62, 0.28, 0.72);
    let left = mean_box(&quiet, 0.0, 0.12, 0.15, 0.85);
    let right = mean_box(&quiet, 0.88, 1.0, 0.15, 0.85);
    assert!(
        centre > 35.0,
        "the glass bowl is not lit (centre mean luma {centre:.1})"
    );
    assert!(
        centre > (left + right) * 0.5 + 8.0,
        "the camera is not focused on the bowl (centre {centre:.1}, edges {:.1}/{left:.1})",
        right
    );

    // The canopy opening is the brightest feature, above the bowl.
    let water_top = mean_box(&quiet, 0.30, 0.70, 0.0, 0.16);
    assert!(
        water_top > 70.0,
        "the sunlit water opening is missing (top mean luma {water_top:.1})"
    );

    // Same clock and camera, only the audio changes: the water and caustics
    // must visibly reshape the frame.
    let mut changed = 0usize;
    for (q, l) in quiet
        .as_chunks::<4>()
        .0
        .iter()
        .zip(loud.as_chunks::<4>().0.iter())
    {
        if (0..3).any(|c| (q[c] as i32 - l[c] as i32).abs() > 8) {
            changed += 1;
        }
    }
    let changed_fraction = changed as f64 / (width * height) as f64;
    assert!(
        changed_fraction > 0.05,
        "audio did not reshape the water/light (only {:.1}% of pixels changed)",
        changed_fraction * 100.0
    );
    let centre_loud = mean_box(&loud, 0.38, 0.62, 0.28, 0.72);
    assert!(
        centre_loud > centre + 1.0,
        "bass did not lift the bowl's light (quiet {centre:.1}, loud {centre_loud:.1})"
    );
}

/// Fraction of pixels whose RGB differs by more than `threshold` counts.
fn changed_fraction(before: &[u8], after: &[u8], threshold: i32) -> f64 {
    let mut changed = 0usize;
    let mut total = 0usize;
    for (a, b) in before
        .as_chunks::<4>()
        .0
        .iter()
        .zip(after.as_chunks::<4>().0.iter())
    {
        total += 1;
        if (0..3).any(|channel| (a[channel] as i32 - b[channel] as i32).abs() > threshold) {
            changed += 1;
        }
    }
    changed as f64 / total as f64
}

/// The particle grains cover the frame at every camera cut.
#[test]
fn caustic_observatory_particles_are_visible() {
    let Some((device, queue)) = crate::test_gpu::gpu() else {
        eprintln!("skipping Caustic Observatory particle check: no GPU adapter");
        return;
    };
    let (width, height) = (320u32, 180u32);
    let without = render_caustic_frame_with_props(
        &device,
        &queue,
        width,
        height,
        7.0,
        RenderInputs::default().audio,
        &[("u_particles", 0.0)],
    );
    let with = render_caustic_frame(
        &device,
        &queue,
        width,
        height,
        7.0,
        RenderInputs::default().audio,
    );
    let changed = changed_fraction(&without, &with, 3);
    assert!(
        changed > 0.005,
        "the particle layer added no pixels ({:.2}% changed)",
        changed * 100.0
    );
}

/// The eight upstream camera cuts are distinct and all lit.
#[test]
fn caustic_observatory_camera_views_are_distinct() {
    let Some((device, queue)) = crate::test_gpu::gpu() else {
        eprintln!("skipping Caustic Observatory view check: no GPU adapter");
        return;
    };
    let (width, height) = (192u32, 108u32);
    let mut previous: Option<Vec<u8>> = None;
    for view in [0.0f32, 1.0, 5.0, 7.0] {
        let frame = render_caustic_frame_with_props(
            &device,
            &queue,
            width,
            height,
            9.0,
            RenderInputs::default().audio,
            &[("u_view", view)],
        );
        assert!(
            frame
                .as_chunks::<4>()
                .0
                .iter()
                .any(|pixel| { pixel[0] as u32 + pixel[1] as u32 + pixel[2] as u32 > 60 }),
            "view {view} rendered an empty frame"
        );
        if let Some(previous) = previous.take() {
            let changed = changed_fraction(&previous, &frame, 8);
            assert!(
                changed > 0.2,
                "view {view} looks like the previous cut ({:.1}% changed)",
                changed * 100.0
            );
        }
        previous = Some(frame);
    }
}

/// Sync BPM takes the orbit off `Orbit Speed` and onto the beat clock: one
/// column passes the middle every other beat.
#[test]
fn caustic_observatory_sync_bpm_drives_the_orbit() {
    let Some((device, queue)) = crate::test_gpu::gpu() else {
        eprintln!("skipping Caustic Observatory sync check: no GPU adapter");
        return;
    };
    let (width, height) = (192u32, 108u32);
    let audio = |beat_phase: f32| ShaderAudioUniforms {
        beat_phase,
        ..ShaderAudioUniforms::default()
    };
    let render = |beat_phase: f32, sync: f32, orbit: f32| {
        render_caustic_frame_with_props(
            &device,
            &queue,
            width,
            height,
            8.0,
            audio(beat_phase),
            &[
                ("u_syncBpm", sync),
                ("u_orbitSpeed", orbit),
                ("u_view", 0.0),
            ],
        )
    };

    // Ticked: Orbit Speed does nothing.
    let slow = render(5.0, 1.0, 0.0);
    let fast = render(5.0, 1.0, 0.9);
    assert_eq!(
        slow, fast,
        "Sync BPM must ignore Orbit Speed while it is ticked"
    );

    // ...and the beat clock turns the orbit instead.
    let later = render(6.0, 1.0, 0.0);
    let changed = changed_fraction(&slow, &later, 8);
    assert!(
        changed > 0.2,
        "the beat clock did not move the orbit ({:.1}% changed)",
        changed * 100.0
    );

    // Unticked: Orbit Speed still turns the camera.
    let idle = render(5.0, 0.0, 0.0);
    let turning = render(5.0, 0.0, 0.9);
    let changed = changed_fraction(&idle, &turning, 8);
    assert!(
        changed > 0.2,
        "Orbit Speed stopped working without Sync BPM ({:.1}% changed)",
        changed * 100.0
    );
}

/// Lens magnifies the framing about each view's focus point: doubling it
/// crops most of the default frame away, and `1.0` keeps the vendor framing.
#[test]
fn caustic_observatory_lens_zooms_toward_the_focus_point() {
    let Some((device, queue)) = crate::test_gpu::gpu() else {
        eprintln!("skipping Caustic Observatory lens check: no GPU adapter");
        return;
    };
    let (width, height) = (192u32, 108u32);
    let render = |lens: f32| {
        render_caustic_frame_with_props(
            &device,
            &queue,
            width,
            height,
            8.0,
            RenderInputs::default().audio,
            &[("u_view", 0.0), ("u_lens", lens)],
        )
    };

    let identity = render(1.0);
    let zoomed = render(2.0);
    let changed = changed_fraction(&identity, &zoomed, 8);
    assert!(
        changed > 0.2,
        "Lens 2.0 did not zoom toward the focus point ({:.1}% changed)",
        changed * 100.0
    );

    let widened = render(0.5);
    let changed = changed_fraction(&identity, &widened, 8);
    assert!(
        changed > 0.2,
        "Lens 0.5 did not widen the framing ({:.1}% changed)",
        changed * 100.0
    );
}

/// The display grading props reach the final image.
#[test]
fn caustic_observatory_grading_changes_the_frame() {
    let Some((device, queue)) = crate::test_gpu::gpu() else {
        eprintln!("skipping Caustic Observatory grading check: no GPU adapter");
        return;
    };
    let (width, height) = (192u32, 108u32);
    let neutral = render_caustic_frame_with_props(
        &device,
        &queue,
        width,
        height,
        6.0,
        RenderInputs::default().audio,
        &[
            ("u_contrast", 0.6),
            ("u_saturation", 0.4),
            ("u_vignette", 0.0),
        ],
    );
    let graded = render_caustic_frame_with_props(
        &device,
        &queue,
        width,
        height,
        6.0,
        RenderInputs::default().audio,
        &[
            ("u_contrast", 1.8),
            ("u_saturation", 1.6),
            ("u_vignette", 2.0),
        ],
    );
    let changed = changed_fraction(&neutral, &graded, 8);
    assert!(
        changed > 0.2,
        "grading barely changed the frame ({:.1}% changed)",
        changed * 100.0
    );
}
