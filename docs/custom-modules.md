# Creating a new module

How to add a module to VmodV, and how a module becomes audio-reactive.
There are three routes, in increasing order of effort:

| Route | Where it lives | Needs a rebuild? | Use for |
| --- | --- | --- | --- |
| **User module** (drop-in JSON + WGSL) | user directories at runtime | no | custom shaders without touching the tree |
| **Built-in shader module** (Path A) | `crates/modv-renderers/src/shader/modules/` | yes | a standalone visual effect, e.g. an audio-reactive raymarched scene |
| **Built-in Point10 scene** (Path B) | `crates/modv-renderers/src/point10/scenes/` | yes | scenes that consume the rich `AudioBridge` (waveform, 16-cell spectrum, damped lanes) |

**All changes are test-first** (see `AGENTS.md`): write the failing test,
confirm it fails for the right reason, then implement. Guards below are the
tests that will fail until you update the counts.

## Path A — a built-in shader module (recommended for standalone effects)

A shader module is one Rust file that builds WGSL at compile time and returns
a `ShaderModule` struct. The canonical minimal example is
`crates/modv-renderers/src/shader/modules/bands.rs` (58 lines).

### 1. Write the module file

Create `crates/modv-renderers/src/shader/modules/<name>.rs`:

```rust
#![forbid(unsafe_code)]

use crate::shader::default_shader::direct_fragment;
use crate::shader::modules::{ShaderModule, fragment_with_props};
use crate::shader::uniforms::{PropKind, ShaderProp};

const BODY: &str = r#"
@fragment fn fs_main(@builtin(position) position: vec4<f32>) -> @location(0) vec4<f32> {
  let vUv = modv_uv(position.xy);
  // audio arrives on the shared uniform `u` (u.u_bass, u.u_mid, ...)
  // props arrive on `props` (props.u_speed.x — the prop name you declared)
  return vec4<f32>(vec3<f32>(u.u_bass), 1.0);
}
"#;

pub(crate) fn module() -> ShaderModule {
    let props = vec![ShaderProp {
        name: "u_speed".into(),
        kind: PropKind::Float,
        label: "Speed".into(),
        min: 0.0, max: 4.0, step: 0.01, default: 1.0,
    }];
    ShaderModule {
        name: "My Effect".into(),               // Gallery/preset name — unique
        fragment_wgsl: direct_fragment(&fragment_with_props(BODY, &props)),
        meta_author: "you".into(),
        meta_version: "1.0.0".into(),
        category: None,                          // None → "Effects" by type
        audio: true,                             // requests meyda features
        audio_features: &["bass", "mid", "treble"],
        preview_with_output: true,               // false only for Bands/Plasma-style no-output modules
        props,
    }
}
```

Two WGSL flavours (the rule from the JS original, `index.js:140`):

- **direct** — your body declares its own `@fragment fn fs_main`; wrap with
  `direct_fragment(...)`. (Bands, Fisheye, MattiasCRT, Plasma, Wobble.)
- **mainImage shim** — your body defines `mainImage(...)` instead; wrap with
  `main_image_fragment(...)` (`crates/modv-renderers/src/shader/default_shader.rs`).

`fragment_with_props` prepends the generated `ModuleProps` struct (binding 7)
derived from your prop list — never hand-write that declaration.

### 2. Register it

In `crates/modv-renderers/src/shader/modules/mod.rs`:

1. `mod <name>;` next to the other declarations.
2. `modules.push(<name>::module());` in `all_modules()`. Order = Gallery
   order; appending is the safe choice.
3. Bump `Vec::with_capacity(...)` and `pub const MODULE_COUNT` (currently 35).

### 3. The uniform contracts

**Shared uniforms** — every shader module gets a fixed 160-byte
`ShaderUniforms` block at `@group(0) @binding(0)` (Rust mirror and WGSL
contract in `crates/modv-renderers/src/shader/uniforms.rs`; guards assert
both stay 160 bytes). Audio-relevant members:

| Offset | Member | Meaning |
| --- | --- | --- |
| 128 | `u_delta` | frame delta, seconds |
| 132 | `u_time` | absolute time, **milliseconds** |
| 136 | `u_fft_resolution` | FFT texture width (1.0 while unbound) |
| 140 | `u_kick` | `u32` 0/1 — beat thresholded at 0.5 |
| 144 | `u_bass` | AGC-normalised bass band, 0..1 |
| 148 | `u_mid` | AGC-normalised mid band, 0..1 |
| 152 | `u_treble` | AGC-normalised treble band, 0..1 |

`u_kick` is a `u32` in WGSL (uniform buffers carry no bools): test with
`u.u_kick != 0u`, convert with `f32(u.u_kick)`. The engine fills the block
from `FrameInfo::shader_audio()` in `crates/modv-app/src/compositor.rs`.

**Props** — one 16-byte `vec4` slot per prop, in declaration order
(`PropLayout`, `PROP_SLOT_BYTES = 16`), read as `props.<name>.<xyzw>`.
`PropKind` covers `Float`, `Int`, `Bool`, `Enum`, `Vec2/3/4`, `Color`; the
slot's WGSL member type follows the kind (`vec4<f32>` / `vec4<i32>` /
`vec4<u32>`). In-tree modules only use `Float` so far — the metadata
(`label`/`min`/`max`/`step`/`default`) is what the Inspector's RangeControl
renders.

### 4. Make it "already respond to music"

Two independent mechanisms — you normally want both:

1. **In-shader reactivity (this route):** set `audio: true` and
   `audio_features: &["bass", "mid", "treble"]` (or any subset of the meyda
   features in `crates/modv-ui/src/state.rs` `AUDIO_FEATURES`) and read
   `u.u_bass` / `u.u_mid` / `u.u_treble` / `u.u_kick` in the shader. The
   engine feeds these every frame with no user setup — the module reacts out
   of the box, exactly like Bands.
2. **Seeded input links (optional, per Scene):** a default Scene can pin a
   prop or `alpha` to an audio feature via `inputLinks` in
   `crates/modv-engine/data/default-scenes.json`
   (`{"group": ..., "module": "<Module Name>", "control": "<prop>", "feature": "bass", "min": ..., "max": ...}`),
   expanded at load by `apply_default_scene_input_links` in
   `crates/modv-app/src/scene_ops.rs`. Users can also link any prop to any
   audio feature at runtime through the Link editor.

### 5. Update the guards (the failing-test checklist)

Every one of these pins the current module counts; run them one by one
(`make engine-test ARGS="-p <crate> <test>"`) and fix after adding:

| Guard | File | What changes |
| --- | --- | --- |
| `module_count_is_35` | `shader/modules/mod.rs` | rename/bump to the new count |
| `audio_features_match_js_meta` | `shader/modules/mod.rs` | add your module to the `match` with its feature list |
| `all_shader_modules_parse_and_validate_with_naga` | `shader/modules/mod.rs` | must pass — your WGSL is validated here |
| `preview_with_output_matches_js_meta`, `modules_register_unique_names` | `shader/modules/mod.rs` | extend the expectations |
| `registered_module_count_matches_the_parity_baseline`, `module_registry_matches_the_legacy_manifest` | `crates/modv-app/src/module_registry.rs` | bucket count + hardcoded totals (`35 + 16 + 63 + 450`) and `Some(564)` |
| parity manifest | `tests/fixtures/module-parity.json` | `counts.shader` 35→36, `counts.total` 564→565, append the name to the `shader` array |
| notices guards | `crates/modv-app/tests/notices.rs` | totals `564`→`565` (Point10-specific `63`s stay) |
| catalogue counts | `crates/modv-app/src/module_docs.rs` | published total (currently 469 = 564 − 95 dropped ISF transitions) |

Then regenerate the module catalogue docs (`make pages-data` →
`docs/modules/modules.json` + `previews.json`).

The registry itself (`ModuleRegistry`) lives in
`crates/modv-app/src/module_registry.rs` — it wraps the renderer rosters
(`modv_renderers::shader::modules::all_modules()`,
`modv_renderers::point10::all_scenes()`, …) into buckets; a new shader module
is picked up automatically once it is in `all_modules()`.

## Path B — a built-in Point10 scene

Use when the module needs the full `AudioBridge`
(`crates/modv-renderers/src/point10/audio_bridge.rs`): 1024-sample waveform,
16-cell spectrum, per-band damped lanes, AGC. Steps:

1. Implement `Point10Scene` (`point10/mod.rs`): `init`/`resize`/`update(dt,
   &AudioBridge)`/`render`/`dispose`, optional `props`/`meta`. WGSL lives in a
   sibling `.wgsl` file pulled in with `include_str!` (see
   `point10/chromatic/wave.rs` + `wave.wgsl` — the minimal complete
   audio→uniform→WGSL example). A scene that reads the Group canvas it inherits
   overrides `render_with_input`; `point10/scenes/glyph_rain.rs` is the
   reference (the compositor passes the live group texture, and the gallery
   preview passes `None` for the scene's procedural fallback).
2. Copy the bridge into your own `P10Audio` snapshot in `update` and use
   `band(channel, damping, bandnr, nomusic)`, `beat(fallback)`,
   `waveform(...)`, `spectrum(...)`, `bass()`, `has_audio()`.
3. `props()` **must** be built with `scene_props_with_levers(...)` — every
   Point10 scene declares the six responsiveness levers (`gain`,
   `smoothing`, `bassGain`, `midGain`, `trebleGain`, `useAgc`;
   `RESPONSIVENESS_PROPS`), enforced by
   `every_scene_declares_the_responsiveness_levers`.
4. Append to `all_scenes()` in `point10/mod.rs`.
5. Wire the `Point10SceneKind` enum in
   `crates/modv-app/src/module_registry.rs` — one variant plus arms in
   `create()`, `apply_props()` and every trait-delegation arm.
   `every_registered_scene_constructs` fails if the enum and `all_scenes()`
   drift. If the scene reads the inherited Group canvas, add it to the
   `render_with_input` special-case as well (Glyph Rain is the reference).
6. Update the same count guards as Path A, plus the Point10-specific ones:
   `registry_has_the_port_order_scenes` (per-index name assertions — append a
   new index), `point10_definitions_match_the_wrapper_modules`, the `63`s in
   `crates/modv-app/tests/notices.rs`, `crates/modv-ui/src/model.rs`
   (`checked.len(), 63`), the `PLANE9_SCENE_NAMES` tail assertions, and the
   per-scene RED-contract fixtures under `point10/scenes/*red_contract*.rs`.

Note: "Point10 scene" here means the *scene roster* (performance Scenes), not
the `Point10 <Name>` shader effects — those are Path A modules named with a
`Point10 ` prefix.

## User-authored modules (no rebuild)

Users can drop a descriptor JSON (+ optional sibling WGSL) into their module
directories; `crates/modv-renderers/src/user_module.rs`
(`parse_user_module` / `load_user_modules`) parses and validates them into a
`UserModuleDescriptor` with the same prop model as Path A
(`UserModuleProp`, declaration order = slot order). The user-module pipeline
shares `crates/modv-renderers/src/shader/pipeline.rs` with built-ins, so
shader-side constraints (WGSL validity, uniform contract) are identical —
only the registration path differs.

## Key files

- `crates/modv-renderers/src/shader/modules/mod.rs` — `ShaderModule`, `all_modules()`, `MODULE_COUNT`
- `crates/modv-renderers/src/shader/modules/bands.rs` — minimal audio-reactive example
- `crates/modv-renderers/src/shader/modules/caustic_observatory.rs` — full audio-reactive raymarched scene (props, quality, fixed camera)
- `crates/modv-renderers/src/shader/uniforms.rs` — 160-byte `ShaderUniforms`, `PropKind`/`ShaderProp`/`PropLayout`, `module_props_wgsl`
- `crates/modv-renderers/src/shader/default_shader.rs` — `direct_fragment`, `main_image_fragment`, `DEFAULT_VERTEX`, `validate_wgsl`
- `crates/modv-renderers/src/point10/mod.rs` — `Point10Scene`, `SceneProp`, `all_scenes()`
- `crates/modv-renderers/src/point10/scenes/glyph_rain.rs` — inherited-image 3D splat effect (PlayCanvas glyph-rain port; `render_with_input` reference)
- `crates/modv-renderers/src/point10/audio_bridge.rs` — `AudioBridge`, `P10Audio`, `RESPONSIVENESS_PROPS`
- `crates/modv-app/src/module_registry.rs` — `ModuleRegistry`, `Point10SceneKind`, parity guards
- `crates/modv-app/src/compositor.rs` — `FrameInfo::shader_audio()` (engine → shader uniforms)
- `crates/modv-engine/data/default-scenes.json` + `crates/modv-app/src/scene_ops.rs` — seeded input links
- `tests/fixtures/module-parity.json` — the parity manifest