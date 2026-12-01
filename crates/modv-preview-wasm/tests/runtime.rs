//! The browser preview runtime must mirror the engine's uniform contracts.
//!
//! These tests run on the host (no wasm-bindgen glue involved) so the byte
//! layout is checked against the same offsets the native renderer uses.

use modv_preview_wasm::runtime::PreviewRuntime;

fn f32_at(bytes: &[u8], offset: usize) -> f32 {
    f32::from_le_bytes(bytes[offset..offset + 4].try_into().unwrap())
}

fn u32_at(bytes: &[u8], offset: usize) -> u32 {
    u32::from_le_bytes(bytes[offset..offset + 4].try_into().unwrap())
}

#[test]
fn builtin_uniform_block_is_160_bytes_with_engine_offsets() {
    let mut runtime = PreviewRuntime::new(640, 360, 120.0);
    runtime.set_time(2.0);
    runtime.tick(0.0);

    let bytes = runtime.builtin_uniform_bytes();
    assert_eq!(bytes.len(), 160);
    assert_eq!(f32_at(&bytes, 0), 2.0, "iGlobalTime at offset 0");
    assert_eq!(u32_at(&bytes, 4), 1, "iFrame at offset 4 (one tick above)");
    assert_eq!(f32_at(&bytes, 8), 2.0, "iTime at offset 8 (JS drift)");
    assert_eq!(f32_at(&bytes, 12), 2.0, "iTimeDelta is not a delta");
    assert_eq!(f32_at(&bytes, 32), 640.0, "iResolution.x at offset 32");
    assert_eq!(f32_at(&bytes, 36), 360.0, "iResolution.y at offset 36");
    assert_eq!(f32_at(&bytes, 132), 2000.0, "u_time is milliseconds");
    assert_eq!(
        f32_at(&bytes, 136),
        512.0,
        "u_fftResolution is the FFT width"
    );
}

#[test]
fn simulated_audio_fires_a_kick_on_each_beat() {
    let mut runtime = PreviewRuntime::new(320, 180, 120.0);
    runtime.set_time(0.0);
    runtime.tick(0.0);
    assert!(runtime.kick(), "a beat starts at t=0");
    let kick_bass = runtime.bass();
    assert!(kick_bass > 0.5, "the kick should drive bass: {kick_bass}");

    runtime.set_time(0.25);
    runtime.tick(0.0);
    assert!(!runtime.kick(), "halfway between two beats is not a kick");
    assert!(runtime.bass() < kick_bass, "bass decays after the kick");

    runtime.set_time(0.5);
    runtime.tick(0.0);
    assert!(runtime.kick(), "the next beat is at t=0.5 for 120 BPM");
}

#[test]
fn isf_uniform_bytes_follow_the_layout_offsets() {
    let layout = r#"{
        "size": 32,
        "members": [
            {"name": "TIME", "kind": "float", "source": "time", "offset": 0},
            {"name": "RENDERSIZE", "kind": "vec2", "source": "renderSize", "offset": 8},
            {"name": "level", "kind": "float", "source": "input:level", "offset": 16}
        ]
    }"#;
    let props = r#"[{"name": "level", "default": 0.75}]"#;

    let mut runtime = PreviewRuntime::new(640, 360, 120.0);
    runtime.set_time(2.5);
    runtime.tick(0.0);

    let bytes = runtime.isf_uniform_bytes(layout, props).unwrap();
    assert_eq!(bytes.len(), 32);
    assert_eq!(f32_at(&bytes, 0), 2.5);
    assert_eq!(f32_at(&bytes, 8), 640.0);
    assert_eq!(f32_at(&bytes, 12), 360.0);
    assert_eq!(f32_at(&bytes, 16), 0.75);
}

#[test]
fn isf_time_delta_tracks_the_tick_not_the_absolute_clock() {
    let layout = r#"{
        "size": 8,
        "members": [
            {"name": "TIME", "kind": "float", "source": "time", "offset": 0},
            {"name": "TIMEDELTA", "kind": "float", "source": "timeDelta", "offset": 4}
        ]
    }"#;
    let mut runtime = PreviewRuntime::new(640, 360, 120.0);

    runtime.set_time(2.5);
    runtime.tick(0.25);
    let bytes = runtime.isf_uniform_bytes(layout, "[]").unwrap();
    assert_eq!(f32_at(&bytes, 0), 2.75, "time advances by the tick");
    assert_eq!(
        f32_at(&bytes, 4),
        0.25,
        "timeDelta is the tick, not the clock"
    );

    runtime.tick(0.0);
    let bytes = runtime.isf_uniform_bytes(layout, "[]").unwrap();
    assert_eq!(f32_at(&bytes, 4), 0.0);

    // A seek resets the delta, and non-finite ticks do not poison the clock.
    runtime.set_time(9.0);
    runtime.tick(f32::NAN);
    let bytes = runtime.isf_uniform_bytes(layout, "[]").unwrap();
    assert_eq!(f32_at(&bytes, 0), 9.0);
    assert_eq!(f32_at(&bytes, 4), 0.0);
}

#[test]
fn isf_uniform_sources_cover_the_engine_fields_and_reject_out_of_range_offsets() {
    let layout = r#"{
        "size": 48,
        "members": [
            {"name": "DATE", "kind": "vec4", "source": "date", "offset": 0},
            {"name": "IMAGE_SIZE", "kind": "vec2", "source": "imageSize:inputImage", "offset": 16},
            {"name": "IMAGE_RECT", "kind": "vec4", "source": "imageRect:inputImage", "offset": 24},
            {"name": "FLIP", "kind": "float", "source": "imageFlip:inputImage", "offset": 44}
        ]
    }"#;
    let mut runtime = PreviewRuntime::new(320, 180, 120.0);
    runtime.set_time(3.0);
    runtime.tick(0.0);

    let bytes = runtime.isf_uniform_bytes(layout, "[]").unwrap();
    assert_eq!(f32_at(&bytes, 0), 2026.0);
    assert_eq!(f32_at(&bytes, 4), 10.0);
    assert_eq!(f32_at(&bytes, 8), 2.0);
    assert_eq!(f32_at(&bytes, 12), 3.0);
    assert_eq!(f32_at(&bytes, 16), 320.0);
    assert_eq!(f32_at(&bytes, 20), 180.0);
    assert_eq!(f32_at(&bytes, 24), 0.0);
    assert_eq!(f32_at(&bytes, 32), 320.0);
    assert_eq!(f32_at(&bytes, 36), 180.0);
    assert_eq!(f32_at(&bytes, 44), 0.0);

    let outside = r#"{"size": 4, "members": [
        {"name": "BAD", "kind": "float", "source": "time", "offset": 4}
    ]}"#;
    assert!(runtime.isf_uniform_bytes(outside, "[]").is_err());
}

#[test]
fn prop_bytes_use_one_16_byte_slot_per_prop() {
    let props = r#"[{"name": "scale", "default": 1.5}, {"name": "colour", "default": [0.1, 0.2, 0.3, 1.0]}]"#;
    let runtime = PreviewRuntime::new(640, 360, 120.0);
    let bytes = runtime.prop_bytes(props).unwrap();
    assert_eq!(bytes.len(), 32);
    assert_eq!(f32_at(&bytes, 0), 1.5);
    assert_eq!(f32_at(&bytes, 16), 0.1);
    assert_eq!(f32_at(&bytes, 28), 1.0);
}

#[test]
fn prop_bytes_cover_bools_arrays_and_unknown_defaults() {
    let props = r#"[
        {"default": true},
        {"default": false},
        {"default": [0.5, 1.5]},
        {"default": [1.0, 2.0, 3.0, 4.0, 5.0]},
        {"default": null},
        {"default": "text"}
    ]"#;
    let runtime = PreviewRuntime::new(640, 360, 120.0);
    let bytes = runtime.prop_bytes(props).unwrap();
    assert_eq!(bytes.len(), 96);
    assert_eq!(u32_at(&bytes, 0), 1, "true is a u32 one");
    assert_eq!(u32_at(&bytes, 16), 0, "false is a u32 zero");
    assert_eq!(f32_at(&bytes, 32), 0.5);
    assert_eq!(f32_at(&bytes, 36), 1.5);
    // Only the first four lanes of a longer array are copied.
    assert_eq!(f32_at(&bytes, 48), 1.0);
    assert_eq!(f32_at(&bytes, 60), 4.0);
    assert_eq!(&bytes[64..96], &[0u8; 32], "unknown defaults stay zero");
    assert!(runtime.prop_bytes("{}").is_err());
    assert_eq!(runtime.prop_bytes("[]").unwrap().len(), 0);
}

#[test]
fn bad_layout_json_is_an_error_not_a_panic() {
    let runtime = PreviewRuntime::new(640, 360, 120.0);
    assert!(runtime.isf_uniform_bytes("{not json", "[]").is_err());
}
