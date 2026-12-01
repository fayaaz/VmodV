//! MilkDrop warp/comp shader → WGSL translation via naga (Layer 3).
//!
//! Mirrors [`crate::isf::translate`]: a `MilkDocument` shader body is wrapped in
//! a complete desktop GLSL 450 shader (uniform prelude + HLSL compatibility
//! macros + the body), fed through naga's GLSL front-end, validated, and
//! written out as WGSL. The result is owned so a wgpu pipeline builder can take
//! it without borrowing the parsed preset.
//!
//! # Pipeline
//!
//! ```text
//! prelude + body ──[wrap_milk_shader]──▶ desktop GLSL 450
//!                                        │
//!                  naga::front::glsl (stage = Fragment, __VERSION__ = 450)
//!                                        ▼
//!                          naga::valid::Validator (all flags/capabilities)
//!                                        ▼
//!                      naga::back::wgsl (WriterFlags::empty)
//!                                        ▼
//!                                   WGSL
//! ```
//!
//! # Runtime binding contract
//!
//! The generated WGSL is consumed by the Layer 5 wgpu pipeline builder:
//!
//! * `@group(0) @binding(0)` — a uniform buffer holding the MilkDrop prelude,
//!   padded to WGSL's 16-byte alignment (256-byte stride if dynamic offsets are
//!   used).
//! * Textures/samplers follow in fixed order: built-ins first
//!   (`sampler_main`, `sampler_fw_main`, `sampler_pw_main`, `sampler_fc_main`,
//!   `sampler_pc_main`, noise/blur samplers), then user samplers in declaration
//!   order.
//! * Entry point `main` returns `@location(0) vec4<f32>`; the full-screen
//!   triangle drives comp, while warp consumes the mesh's warped UVs.
//!
//! # Real MilkDrop 2 conventions bridged here
//!
//! Production v2 presets put more than uniform declarations in the `prelude`:
//!
//! * **Helper functions** (HLSL `float2/3/4` signatures and bodies) that
//!   `shader_body` calls. These are retained by `retained_prelude` with HLSL
//!   vector types rewritten to GLSL.
//! * **`static` globals** — legal in MilkDrop's HLSL-flavoured prelude but not
//!   at GLSL 450 global scope, so the qualifier is stripped while the
//!   declaration survives.
//! * **HLSL builtins** `lerp`/`saturate`/`frac`, defined in `HLSL_MACROS` as
//!   `mix`/`clamp`/`fract`.
//! * **`ret` of either width** — v2 bodies declare `float3 ret` or
//!   `float4 ret`; [`wrap_milk_shader`] writes `vec4(ret.xyz, 1.0)` so both
//!   compile.
//! * **bare `ret`** — many v2 bodies just assign `ret = ...;` without ever
//!   declaring it, because MilkDrop itself injects the output variable. Our
//!   wrapper cannot rely on that injection, so when the body mentions `ret`
//!   without declaring it, [`wrap_milk_shader`] declares a local `vec3 ret`
//!   for it (see [`body_declares_ret`]).
//!
//! Uniforms and samplers are owned by `uniform_block_glsl` /
//! `sampler_bindings_glsl`; `retained_prelude` skips those top-level
//! declarations (plus reserved sampler redeclarations) so nothing is emitted
//! twice, and tracks brace depth so lines *inside* helper bodies are never
//! mistaken for them.

#![forbid(unsafe_code)]

use std::fmt;

use crate::isf::translate::glsl_to_wgsl;
use crate::milkdrop::q_uniforms::{MILK_Q_BINDING, Q_UNIFORM_MEMBERS};

/// Which MilkDrop shader stage is being wrapped/translated.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MilkShaderStage {
    /// The warp shader — produces the warped UVs sampled by the comp pass.
    Warp,
    /// The composite shader — produces the final pixel colour.
    Comp,
}

/// An owned, translation result for one MilkDrop shader stage.
///
/// Owns every string so the caller can build a wgpu pipeline without keeping
/// the parsed `MilkDocument` alive.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CompiledMilkShader {
    /// The generated WGSL, ready for `wgpu::ShaderModuleDescriptor`.
    pub wgsl: String,
    /// The complete desktop-GLSL 450 source fed to naga (prelude + macros +
    /// `body` + the `main` wrapper).
    pub source: String,
    /// Which stage produced this module.
    pub stage: MilkShaderStage,
}

/// A typed translation failure that keeps the offending source and the naga
/// parse/validate diagnostics instead of silently falling back to a black
/// shader.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TranslateError {
    /// The source that failed to translate (wrapped GLSL plus the original
    /// body, so callers can point at the offending line).
    pub source: String,
    /// naga's parse and/or validation diagnostics.
    pub diagnostics: String,
}

impl fmt::Display for TranslateError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "MilkDrop shader translation failed: {}\n--- source ---\n{}",
            self.diagnostics, self.source
        )
    }
}

impl std::error::Error for TranslateError {}

/// Built-in sampler uniforms, in the fixed order the runtime binds them.
///
/// These are always declared by the wrapper (as split `texture2D`/`sampler`
/// pairs, mirroring ISF's `texture_declarations`) so MilkDrop bodies can call
/// `GetMain`, `GetBlur1`, … without declaring anything themselves.
const BUILTIN_SAMPLERS: &[&str] = &[
    "sampler_main",
    "sampler_fw_main",
    "sampler_pw_main",
    "sampler_fc_main",
    "sampler_pc_main",
    "sampler_blur1",
    "sampler_blur2",
    "sampler_blur3",
    "sampler_noise_lq",
    "sampler_noise_mq",
    "sampler_noise_hq",
    "sampler_pw_noise_lq",
    "sampler_pw_noise_hq",
];

/// Noise samplers the runtime binds positionally after the eight original
/// built-ins. A preset that redeclares one of these in its prelude is stripped
/// defensively so the split binding emitted below is the single declaration
/// naga sees.
const NOISE_SAMPLERS: &[&str] = &[
    "sampler_noise_lq",
    "sampler_noise_mq",
    "sampler_noise_hq",
    "sampler_pw_noise_lq",
    "sampler_pw_noise_hq",
];

/// The canonical MilkDrop uniform members emitted into the `@group(0)
/// @binding(0)` block. Scalars are `float`, `texsize` is a vec4 (MilkDrop 2:
/// x=width, y=height, z=1/width, w=1/height), other coordinates are `vec2`.
/// Every name a body can reference (per the runtime prelude) is present here.
const UNIFORM_MEMBERS: &[(&str, &str)] = &[
    ("float", "time"),
    ("float", "frame"),
    ("float", "fps"),
    ("float", "progress"),
    ("float", "decay"),
    ("float", "bass"),
    ("float", "mid"),
    ("float", "treb"),
    ("float", "bass_att"),
    ("float", "mid_att"),
    ("float", "treb_att"),
    ("float", "vol"),
    ("float", "rand_preset"),
    ("float", "rand_frame"),
    // Real v2 shaders use `aspect.xy`; the wrapper exposes a shadowable vec2
    // `aspect` alias built from this scalar at the same byte offset.
    ("float", "aspect_x"),
    ("float", "slow_roam_cos"),
    ("float", "slow_roam_sin"),
    ("float", "roam_cos"),
    ("float", "roam_sin"),
    ("float", "hue_shader"),
    ("float", "scale1"),
    ("float", "scale2"),
    ("float", "scale3"),
    ("float", "bias1"),
    ("float", "bias2"),
    ("float", "bias3"),
    ("float", "blur1_min"),
    ("float", "blur1_max"),
    ("float", "blur2_min"),
    ("float", "blur2_max"),
    ("float", "blur3_min"),
    ("float", "blur3_max"),
    ("vec4", "texsize"),
    ("vec2", "texsize_fw"),
    ("vec2", "texsize_pw"),
    ("vec2", "texsize_fc"),
    ("vec2", "texsize_pc"),
    // Kept as a uniform slot so the byte layout stays stable; shader bodies
    // read the per-pixel `uv_orig` varying declared by `wrap_milk_shader`.
    ("vec2", "uv_orig_u"),
    ("vec2", "rad"),
    ("vec2", "ang"),
];

/// A GLSL uniform block holding the scalar q variables exposed to shader
/// bodies, at the binding defined by [`MILK_Q_BINDING`].
///
/// The main `MilkUniforms` block stays at binding 0 with all of its existing
/// offsets; this block is purely additive so no preset layout changes. Both the
/// member names and the binding come from the shared layout in
/// `super::q_uniforms`, matching the wgpu bind group built by the runtime.
fn q_uniform_block_glsl() -> String {
    let mut out = format!("layout(binding = {MILK_Q_BINDING}) uniform MilkQUniforms {{\n");
    for name in Q_UNIFORM_MEMBERS {
        out.push_str(&format!("  float {name};\n"));
    }
    out.push_str("};\n\n");
    out
}

/// GLSL definitions of the HLSL/MilkDrop compatibility shorthands.
///
/// Samplers are declared as object-like macros expanding to naga's
/// `sampler2D(texture, sampler)` constructor (see [`sampler_bindings_glsl`]), so
/// the function-like sampling macros work unchanged. All of these are valid for
/// naga's preprocessor (no `##` token pasting — `pp-rs` does not support it).
///
/// The `GetMain`/`GetPixel`/`GetBlur1..3` colour samplers append `.rgb` so they
/// yield a `vec3`: real v2 presets assign them straight into `vec3` colour
/// locals, and GLSL/WGSL has no implicit `vec4` → `vec3` conversion. Chaining an
/// extra `.rgb` (as older preset bodies do) stays legal — swizzling a `vec3`
/// with `.rgb` simply yields the same `vec3`.
const HLSL_MACROS: &str = "\
#define tex2D(s, uv) texture(s, uv)
#define tex3D(s, uv) texture(s, uv)
#define GetMain(uv) texture(sampler_main, uv).rgb
#define GetPixel(uv) texture(sampler_fw_main, uv).rgb
#define GetBlur1(uv) texture(sampler_blur1, uv).rgb
#define GetBlur2(uv) texture(sampler_blur2, uv).rgb
#define GetBlur3(uv) texture(sampler_blur3, uv).rgb
#define lum(c) dot((c).rgb, vec3(0.2126, 0.7152, 0.0722))
#define lerp mix
#define saturate(x) clamp((x), 0.0, 1.0)
#define frac fract
#define ddx(x) dFdx(x)
#define ddy(x) dFdy(x)
#define atan2(y, x) atan(y, x)
#define tex2Dlod(s, uvl) textureLod(s, (uvl).xy, (uvl).w)
#define M_PI 3.14159265358979323846
#define M_PI_2 1.57079632679489661923
#define M_INV_PI_2 0.63661977236758134308
";

/// HLSL-style builtin overloads that GLSL's standard library does not offer.
///
/// `pow` is the only observed case: HLSL broadcasts a scalar exponent
/// (`pow(vec3, float)`), while GLSL declares `pow(genType, genType)` only.
/// `clamp`/`min`/`max` already have `(genType, float)` overloads in GLSL, so
/// they need nothing here. Emitted after [`HLSL_MACROS`] and before the uniform
/// block; the overloads forward to the built-in, so no macro is involved.
const HLSL_OVERLOADS: &str = "\
vec2 pow(vec2 base, float exponent) { return pow(base, vec2(exponent)); }
vec3 pow(vec3 base, float exponent) { return pow(base, vec3(exponent)); }
vec4 pow(vec4 base, float exponent) { return pow(base, vec4(exponent)); }
";

// --- Body rewriting --------------------------------------------------------

fn is_ident_char(c: char) -> bool {
    c.is_ascii_alphanumeric() || c == '_'
}

/// True when `needle` occurs in `source` as a whole identifier, i.e. not as a
/// substring of a longer identifier. Shared by the sampler-usage scan below and
/// by reserved-redeclaration detection so both agree on what "mentions a
/// sampler" means.
fn contains_ident(source: &str, needle: &str) -> bool {
    let mut rest = source;
    while let Some(index) = rest.find(needle) {
        let before_ok = rest[..index]
            .chars()
            .next_back()
            .is_none_or(|c| !is_ident_char(c));
        let after = &rest[index + needle.len()..];
        let after_ok = after.chars().next().is_none_or(|c| !is_ident_char(c));
        if before_ok && after_ok {
            return true;
        }
        rest = after;
    }
    false
}

/// Replace whole-identifier occurrences of `from` with `to` in `source`.
fn replace_ident(source: &str, from: &str, to: &str) -> String {
    let mut out = String::with_capacity(source.len());
    let mut rest = source;
    while let Some(position) = rest.find(from) {
        let (before, after_start) = rest.split_at(position);
        let after = &after_start[from.len()..];
        let before_ok = before.chars().next_back().is_none_or(|c| !is_ident_char(c));
        let after_ok = after.chars().next().is_none_or(|c| !is_ident_char(c));
        out.push_str(before);
        out.push_str(if before_ok && after_ok { to } else { from });
        rest = after;
    }
    out.push_str(rest);
    out
}

/// Rewrite HLSL `float2/3/4` constructors and declarations to GLSL vectors.
fn rewrite_hlsl_types(body: &str) -> String {
    let body = replace_ident(body, "float2", "vec2");
    let body = replace_ident(&body, "float3", "vec3");
    replace_ident(&body, "float4", "vec4")
}

/// Every scalar (`float`) uniform name a shader body can reference: the
/// `MilkUniforms` float members plus the q1..q32 block.
fn scalar_uniform_names() -> impl Iterator<Item = &'static str> {
    UNIFORM_MEMBERS
        .iter()
        .filter(|(ty, _)| *ty == "float")
        .map(|(_, name)| *name)
        .chain(Q_UNIFORM_MEMBERS.iter().copied())
}

/// True when `swizzle` is a run of 1–4 HLSL component names.
fn is_swizzle(swizzle: &str) -> bool {
    (1..=4).contains(&swizzle.len()) && swizzle.chars().all(|c| matches!(c, 'x' | 'y' | 'z' | 'w'))
}

/// Expand one scalar swizzle into a GLSL expression.
///
/// HLSL allows member access on a scalar (`float f; f.xy` is `(f, f)`); GLSL
/// rejects it, so `.x` becomes the scalar itself and longer swizzles become a
/// constructor. Bundled presets hit this through scalar uniforms, e.g. Kali
/// Nebula Flythrough's `rand_frame.xy`.
fn expand_swizzle(name: &str, swizzle: &str) -> String {
    let count = swizzle.chars().count();
    if count == 1 {
        return name.to_string();
    }
    format!("vec{count}({})", vec![name; count].join(", "))
}

/// Rewrite `<scalar-uniform>.<swizzle>` into a GLSL-legal expression.
///
/// Only the known scalar uniforms are rewritten, so vector swizzles
/// (`texsize.xy`, `uv_orig.xy`) and arbitrary identifiers pass through
/// untouched.
fn expand_scalar_swizzles(source: &str) -> String {
    let mut out = String::with_capacity(source.len());
    let mut rest = source;
    while let Some(first) = rest.chars().next() {
        if !is_ident_char(first) {
            out.push(first);
            rest = &rest[first.len_utf8()..];
            continue;
        }
        let end = rest
            .find(|character: char| !is_ident_char(character))
            .unwrap_or(rest.len());
        let ident = &rest[..end];
        let after = &rest[end..];

        if scalar_uniform_names().any(|scalar| scalar == ident)
            && let Some(tail) = after.strip_prefix('.')
        {
            let swizzle_end = tail
                .find(|character: char| !matches!(character, 'x' | 'y' | 'z' | 'w'))
                .unwrap_or(tail.len());
            let swizzle = &tail[..swizzle_end];
            let following = tail[swizzle_end..].chars().next();
            if is_swizzle(swizzle) && !following.is_some_and(is_ident_char) {
                out.push_str(&expand_swizzle(ident, swizzle));
                rest = &tail[swizzle_end..];
                continue;
            }
        }

        out.push_str(ident);
        rest = after;
    }
    out
}

/// True when `body` already declares a local `ret`, either with HLSL
/// (`float3/4 ret`) or GLSL (`vec3/4 ret`) types. Such bodies must not receive
/// an injected declaration, or naga rejects the duplicate identifier.
fn body_declares_ret(body: &str) -> bool {
    body.lines().any(|line| {
        let code = line.split("//").next().unwrap_or(line);
        // `rewrite_hlsl_types` has already run, so HLSL spellings are normally
        // GLSL by now; the `float*` forms stay for defensiveness. Passing the
        // `<type> ret` pair to `contains_ident` as one whole-identifier pattern
        // makes `vec3 ret` match while `vec3 retval` does not.
        ["vec3", "vec4", "float3", "float4"]
            .iter()
            .any(|ty| contains_ident(code, &format!("{ty} ret")))
    })
}

// --- Prelude parsing -------------------------------------------------------

/// Strip a leading `qualifier` that is followed by whitespace, returning the
/// trimmed remainder. The whitespace check avoids matching prefixes of longer
/// identifiers (e.g. `highp` in `highpressure`).
fn strip_qualifier<'a>(source: &'a str, qualifier: &str) -> Option<&'a str> {
    let rest = source.strip_prefix(qualifier)?;
    if rest.starts_with(|c: char| c.is_whitespace()) {
        Some(rest.trim_start())
    } else {
        None
    }
}

/// Every `(type, name)` uniform member declared on a single prelude line.
///
/// Handles multiple declarators (`uniform float a, b;`), a leading
/// `layout(...)`, precision qualifiers (`highp`/`mediump`/`lowp`) and trailing
/// `//` comments. Array/initializer suffixes are dropped from the name.
/// Non-uniform lines yield nothing, so comments and blank lines are ignored.
fn parse_uniform_line(line: &str) -> Vec<(&str, &str)> {
    let line = line.split("//").next().unwrap_or(line).trim();

    let after_layout = if let Some(rest) = line.strip_prefix("layout") {
        let rest = rest.trim_start();
        let Some(end) = rest.strip_prefix('(').and_then(|r| r.find(')')) else {
            return Vec::new();
        };
        rest[end + 1..].trim()
    } else {
        line
    };

    let Some(after_uniform) = after_layout.strip_prefix("uniform") else {
        return Vec::new();
    };
    if !after_uniform.is_empty() && !after_uniform.starts_with(|c: char| c.is_whitespace()) {
        return Vec::new();
    }

    let mut rest = after_uniform.trim_start();
    for qualifier in ["highp", "mediump", "lowp", "flat", "smooth"] {
        if let Some(next) = strip_qualifier(rest, qualifier) {
            rest = next;
        }
    }

    let declaration = rest.split(';').next().unwrap_or(rest);
    let mut parts = declaration.splitn(2, |c: char| c.is_whitespace());
    let ty = parts.next().unwrap_or("").trim();
    let declarators = parts.next().unwrap_or("").trim();
    if ty.is_empty() || declarators.is_empty() {
        return Vec::new();
    }

    declarators
        .split(',')
        .filter_map(|decl| {
            let name = decl.trim().split(['=', '[']).next()?.trim();
            (!name.is_empty()).then_some((ty, name))
        })
        .collect()
}

/// Every uniform member declared anywhere in `prelude`, in source order.
fn prelude_uniforms(prelude: &str) -> impl Iterator<Item = (&str, &str)> + '_ {
    prelude.lines().flat_map(parse_uniform_line)
}

/// True when `name` is bound unconditionally by the wrapper (a built-in or a
/// positional noise sampler) and must not be redeclared from the prelude.
fn is_reserved_sampler(name: &str) -> bool {
    BUILTIN_SAMPLERS.contains(&name) || NOISE_SAMPLERS.contains(&name)
}

/// One wrapper-owned sampler binding. `name` is `None` for a built-in noise
/// slot the body never references: the slot is still declared with an
/// anonymous name so every sampler keeps its fixed `BUILTIN_SAMPLERS` position
/// (and the runtime's matching bind-group slot) without leaking the reserved
/// identifier into the generated shader. See [`sampler_bindings_glsl`].
struct SamplerBinding {
    name: Option<String>,
}

/// The samplers a wrapper must bind: the 13 built-ins first (in fixed order),
/// then user samplers from the prelude in declaration order. Reserved/noise
/// samplers are skipped as user declarations so the wrapper stays the single
/// declaration naga sees. A noise sampler the body never uses is bound
/// anonymously at its reserved slot, keeping binding indices stable.
///
/// `retained` is the prelude text that actually survives into the shader (see
/// [`retained_prelude`]); passing it in lets a noise sampler referenced only
/// from a prelude helper earn a named binding instead of an anonymous slot the
/// helper cannot refer to. The raw `prelude` is still needed for user sampler
/// declarations.
fn samplers_for_prelude(prelude: &str, retained: &str, body: &str) -> Vec<SamplerBinding> {
    let mut samplers: Vec<SamplerBinding> = BUILTIN_SAMPLERS
        .iter()
        .map(|name| SamplerBinding {
            name: (!NOISE_SAMPLERS.contains(name)
                || contains_ident(body, name)
                || contains_ident(retained, name))
            .then(|| name.to_string()),
        })
        .collect();
    for (ty, name) in prelude_uniforms(prelude) {
        if ty != "sampler2D" || is_reserved_sampler(name) {
            continue;
        }
        if samplers
            .iter()
            .any(|existing| existing.name.as_deref() == Some(name))
        {
            continue;
        }
        samplers.push(SamplerBinding {
            name: Some(name.to_string()),
        });
    }
    samplers
}

/// Split `texture2D`/`sampler` bindings plus object-like macros aliasing each
/// sampler name to naga's `sampler2D(texture, sampler)` constructor.
///
/// Binding 0 is the uniform block, so textures/samplers occupy 1, 2, 3, …
/// Named bindings emit the alias macro; anonymous ones (unused noise slots)
/// only declare the `texture`/`sampler` pair, so the slot stays bound at a
/// fixed index without the reserved sampler name appearing in the shader.
fn sampler_bindings_glsl(samplers: &[SamplerBinding]) -> String {
    let mut out = String::new();
    for (index, binding) in samplers.iter().enumerate() {
        let texture_binding = (index as u32) * 2 + 1;
        let sampler_binding = texture_binding + 1;
        match &binding.name {
            Some(name) => {
                out.push_str(&format!(
                    "#define {name} sampler2D(isf_tex_{name}, isf_smp_{name})\n"
                ));
                out.push_str(&format!(
                    "layout(binding = {texture_binding}) uniform texture2D isf_tex_{name};\n"
                ));
                out.push_str(&format!(
                    "layout(binding = {sampler_binding}) uniform sampler isf_smp_{name};\n"
                ));
            }
            None => {
                out.push_str(&format!(
                    "layout(binding = {texture_binding}) uniform texture2D isf_tex_unused_{index};\n"
                ));
                out.push_str(&format!(
                    "layout(binding = {sampler_binding}) uniform sampler isf_smp_unused_{index};\n"
                ));
            }
        }
    }
    out.push('\n');
    out
}

/// The uniform block: canonical members plus any scalar/vector uniform declared
/// in the prelude that is not already covered. Sampler declarations (including
/// reserved noise samplers) are skipped — they become split bindings or are
/// bound by the wrapper instead.
fn uniform_block_glsl(prelude: &str) -> String {
    let mut members: Vec<(&str, &str)> = UNIFORM_MEMBERS.to_vec();
    for (ty, name) in prelude_uniforms(prelude) {
        if ty == "sampler2D" || is_reserved_sampler(name) {
            continue;
        }
        // q1..q32 live in their own `MilkQUniforms` block (`MILK_Q_BINDING`);
        // a prelude that redeclares one must not also add it to binding 0.
        if Q_UNIFORM_MEMBERS.contains(&name) {
            continue;
        }
        if !members.iter().any(|(_, existing)| *existing == name) {
            members.push((ty, name));
        }
    }
    let mut out = String::from("layout(binding = 0) uniform MilkUniforms {\n");
    for (ty, name) in members {
        out.push_str(&format!("  {ty} {name};\n"));
    }
    out.push_str("};\n\n");
    out
}

/// Net brace depth change of a line, ignoring `//` comments.
///
/// Prelude helpers can open a body on one line and close it on another; callers
/// use the running total to tell top-level declarations from lines *inside* a
/// helper body.
fn brace_delta(line: &str) -> i64 {
    let code = line.split("//").next().unwrap_or(line);
    code.chars().fold(0, |depth, c| match c {
        '{' => depth + 1,
        '}' => depth - 1,
        _ => depth,
    })
}

/// True when a prelude line merely declares (rather than uses) a sampler the
/// wrapper already binds — a built-in or a positional noise sampler. Such a
/// redeclaration would expand into a duplicate binding and break naga.
///
/// Deliberately conservative: it needs a trailing `;` and no `(`, so a call or
/// a use site with parentheses is never mistaken for a declaration. Callers
/// apply it only at top level (see [`retained_prelude`]) so a bare use site in a
/// helper body is kept too.
fn declares_reserved_sampler(line: &str) -> bool {
    let trimmed = line.trim();
    if !trimmed.ends_with(';') || trimmed.contains('(') {
        return false;
    }
    let lower = trimmed.to_lowercase();
    BUILTIN_SAMPLERS
        .iter()
        .chain(NOISE_SAMPLERS.iter())
        .any(|name| contains_ident(&lower, name))
}

/// The non-uniform prelude lines that must appear before `main`: helper
/// functions, `static` globals and other declarations. Uniform declarations are
/// folded into the uniform block / sampler bindings above, and reserved sampler
/// redeclarations are dropped, so neither is emitted twice.
///
/// Only *top-level* lines (brace depth zero) can be wrapper-owned declarations.
/// Lines inside a helper body are always kept verbatim: a local declaration or
/// a use site such as `foo = sampler_pw_noise_lq;` must not be mistaken for a
/// uniform/sampler redeclaration and dropped.
///
/// HLSL vector types are rewritten to GLSL and the HLSL-only `static` storage
/// qualifier is stripped (it is illegal at GLSL 450 global scope).
fn retained_prelude(prelude: &str) -> String {
    let mut out = String::new();
    let mut depth: i64 = 0;
    for line in prelude.lines() {
        let trimmed = line.trim();
        let at_top_level = depth == 0;

        if !trimmed.is_empty()
            && !(at_top_level && !parse_uniform_line(line).is_empty())
            && !(at_top_level && declares_reserved_sampler(line))
        {
            let indent_len = line.len() - trimmed.len();
            let content = strip_qualifier(trimmed, "static").unwrap_or(trimmed);
            out.push_str(&line[..indent_len]);
            out.push_str(content);
            out.push('\n');
        }

        // Update after emitting: the opening line of a helper is still
        // top-level, but everything up to and including its closing brace is
        // shielded by the new depth.
        depth = (depth + brace_delta(line)).max(0);
    }
    expand_scalar_swizzles(&rewrite_hlsl_types(&out))
}

/// Wrap a MilkDrop `prelude`/`body` pair in a complete desktop-GLSL 450 shader.
///
/// Emits the MilkDrop uniform prelude, HLSL compatibility macros, the retained
/// prelude declarations, the body, and a `main` entry point returning
/// `vec4(ret.xyz, 1.0)` (component-wise so both `float3` and `float4` bodies
/// work).
pub fn wrap_milk_shader(prelude: &str, body: &str, stage: MilkShaderStage) -> String {
    // Compute the retained prelude once: it is both emitted before `main` and
    // scanned for noise-sampler use sites inside helper functions. Scanning the
    // retained (rather than raw) text keeps top-level declarations from earning
    // a named binding while preserving use sites inside helper bodies.
    let retained = retained_prelude(prelude);
    let samplers = samplers_for_prelude(prelude, &retained, body);
    let body = expand_scalar_swizzles(&rewrite_hlsl_types(body));
    // Real v2 preset shaders assign to a bare `ret` that MilkDrop itself
    // injects. Inject a local declaration when the body uses `ret` without
    // declaring it, but leave already-declared bodies alone.
    let inject_ret = contains_ident(&body, "ret") && !body_declares_ret(&body);

    let mut out = String::with_capacity(body.len() + 4096 + retained.len());
    out.push_str("#version 450\n\n");
    out.push_str(&format!("// MilkDrop {stage:?} shader\n"));
    out.push_str(HLSL_MACROS);
    out.push('\n');
    out.push_str(HLSL_OVERLOADS);
    out.push('\n');
    out.push_str(&uniform_block_glsl(prelude));
    out.push_str(&q_uniform_block_glsl());
    // `uv_orig` is a per-pixel varying from the full-screen vertex stage
    // (`FULLSCREEN_VERTEX_WGSL`, @location(0)). Both warp and comp are fragment
    // stages, so this single declaration serves them and makes texture samples
    // vary across the frame. The uniform block keeps an `uv_orig_u` slot at the
    // same byte offset purely for layout stability; bodies read the varying.
    out.push_str("layout(location = 0) in vec2 uv_orig;\n");
    out.push_str(&sampler_bindings_glsl(&samplers));
    out.push_str("layout(location = 0) out vec4 milk_FragColor;\n\n");
    out.push_str(&retained);
    out.push_str("void main() {\n");
    // Real v2 presets reference bare `uv`. Expose it as a wrapper-scoped alias
    // of the per-pixel `uv_orig` varying. The body lives in an inner block so a
    // fixture that declares its own `float2 uv = uv_orig;` shadows this alias
    // instead of clashing with it (a plain `#define uv uv_orig` would rewrite
    // such declarations into `float2 uv_orig = uv_orig;` and break them).
    out.push_str("  vec2 uv = uv_orig;\n");
    // MilkDrop 2's `aspect` is a vec2 (x=w/h, y=1). Expose it as a shadowable
    // wrapper alias; the float uniform keeps its original byte offset as
    // `aspect_x`, so `aspect.xy` compiles without shifting any other member.
    out.push_str("  vec2 aspect = vec2(aspect_x, 1.0);\n");
    // Both aliases are locals of `main`, so prelude helper functions (which are
    // emitted above `main`) cannot reference bare `uv`/`aspect`. A real preset
    // whose helpers need them would require a varying/global-based approach;
    // that is intentionally out of scope for this shadowable-local wrapper.
    out.push_str("  {\n");
    if inject_ret {
        out.push_str("    vec3 ret = vec3(0.0);\n");
    }
    out.push_str(&body);
    if !body.ends_with('\n') {
        out.push('\n');
    }
    out.push_str("    milk_FragColor = vec4(ret.xyz, 1.0);\n");
    out.push_str("  }\n");
    out.push_str("}\n");
    out
}

/// Translate one MilkDrop shader stage into owned WGSL.
///
/// Both stages are fragment shaders: warp produces warped UVs, comp produces
/// the final colour. naga setup is shared with the ISF path via
/// [`crate::isf::translate::glsl_to_wgsl`].
pub fn translate_milk_shader(
    prelude: &str,
    body: &str,
    stage: MilkShaderStage,
) -> Result<CompiledMilkShader, TranslateError> {
    let source = wrap_milk_shader(prelude, body, stage);
    let wgsl =
        glsl_to_wgsl(&source, naga::ShaderStage::Fragment).map_err(|error| TranslateError {
            source: source.clone(),
            diagnostics: error.to_string(),
        })?;
    Ok(CompiledMilkShader {
        wgsl,
        source,
        stage,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A representative warp body: HLSL `float2`/`float3` types, built-in
    /// roam uniforms, a `tex2D` call and an assigned `ret`.
    const WARP_BODY: &str = "\
float2 uv = uv_orig + float2(roam_cos, roam_sin) * 0.01;\n\
float3 ret = tex2D(sampler_main, uv).rgb;\n";

    /// A representative comp body: `GetMain`/`GetBlur1` macros, `time`, and an
    /// accumulated `ret`.
    const COMP_BODY: &str = "\
float2 uv = uv_orig;\n\
uv.x += 0.05 * sin(uv.y * 10.0 + time);\n\
float3 ret = GetMain(uv).rgb;\n\
ret += GetBlur1(uv).rgb * 0.25;\n";

    /// Deliberately broken HLSL: an empty initialiser and garbage tokens. The
    /// GLSL front-end must reject it, and the error must carry the source.
    const MALFORMED_BODY: &str = "float2 uv = ;\nthis is not valid GLSL @@@\nret = uv;\n";

    /// A prelude that declares a user sampler plus the two built-in noise
    /// samplers the runtime binds positionally.
    const PRELUDE_WITH_SAMPLERS: &str = "\
uniform float time;\n\
uniform sampler2D sampler_user_flow;\n\
uniform sampler2D sampler_pw_noise_lq;\n\
uniform sampler2D sampler_pw_noise_hq;\n";

    #[test]
    fn warp_and_comp_bodies_translate_with_main_and_bindings() {
        for (stage, body) in [
            (MilkShaderStage::Warp, WARP_BODY),
            (MilkShaderStage::Comp, COMP_BODY),
        ] {
            let compiled = translate_milk_shader("", body, stage)
                .unwrap_or_else(|error| panic!("{stage:?} body must translate: {error}"));

            assert_eq!(compiled.stage, stage, "the stage is carried through");
            assert!(
                compiled.source.contains("#version 450"),
                "{stage:?}: wrapped GLSL must be desktop 450, got {:?}",
                compiled.source
            );
            assert!(
                compiled.wgsl.contains("fn main"),
                "{stage:?}: generated WGSL must have a `main` entry point, got {:?}",
                compiled.wgsl
            );
            assert!(
                compiled.wgsl.contains("@group(0) @binding(0)"),
                "{stage:?}: uniform must be at group 0 binding 0, got {:?}",
                compiled.wgsl
            );
            assert!(
                compiled.wgsl.contains("texture_2d"),
                "{stage:?}: WGSL must declare a texture binding, got {:?}",
                compiled.wgsl
            );
            assert!(
                compiled.wgsl.contains("sampler"),
                "{stage:?}: WGSL must declare a sampler binding, got {:?}",
                compiled.wgsl
            );
        }
    }

    #[test]
    fn malformed_hlsl_returns_typed_error_with_source_and_diagnostics() {
        let result = translate_milk_shader("", MALFORMED_BODY, MilkShaderStage::Comp);
        assert!(
            result.is_err(),
            "malformed HLSL must produce a typed error, got {result:?}"
        );
        let error = result.expect_err("checked above");
        assert!(
            error.source.contains("this is not valid GLSL"),
            "the error must carry the source that failed, got {:?}",
            error.source
        );
        assert!(
            !error.diagnostics.trim().is_empty(),
            "the error must carry naga diagnostics, got {:?}",
            error.diagnostics
        );
        assert!(
            !error.to_string().trim().is_empty(),
            "the error must implement Display"
        );
    }

    #[test]
    fn user_sampler_is_retained_and_noise_redeclarations_are_removed() {
        let body = "float3 ret = tex2D(sampler_user_flow, uv_orig).rgb;\n";
        let compiled = translate_milk_shader(PRELUDE_WITH_SAMPLERS, body, MilkShaderStage::Comp)
            .unwrap_or_else(|error| panic!("shader with a user sampler must translate: {error}"));

        assert!(
            compiled.wgsl.contains("sampler_user_flow"),
            "user-declared sampler must survive into WGSL, got {:?}",
            compiled.wgsl
        );
        assert!(
            !compiled.wgsl.contains("sampler_pw_noise_lq"),
            "built-in noise redeclarations must be stripped, got {:?}",
            compiled.wgsl
        );
        assert!(
            !compiled.wgsl.contains("sampler_pw_noise_hq"),
            "built-in noise redeclarations must be stripped, got {:?}",
            compiled.wgsl
        );

        let wrapped = wrap_milk_shader(PRELUDE_WITH_SAMPLERS, body, MilkShaderStage::Comp);
        assert!(
            wrapped.contains("sampler_user_flow"),
            "wrapper must keep the user sampler, got {wrapped:?}"
        );
        assert!(
            !wrapped.contains("sampler_pw_noise_lq"),
            "wrapper must strip noise redeclarations, got {wrapped:?}"
        );
        assert!(
            !wrapped.contains("sampler_pw_noise_hq"),
            "wrapper must strip noise redeclarations, got {wrapped:?}"
        );
    }

    #[test]
    fn tex2d_and_getmain_macro_usage_translates_to_a_sampling_shader() {
        let body = "\
float2 uv = uv_orig;\n\
float3 ret = tex2D(sampler_main, uv).rgb;\n\
ret += GetMain(uv).rgb;\n";
        let wrapped = wrap_milk_shader("", body, MilkShaderStage::Comp);
        assert!(
            wrapped.contains("tex2D"),
            "wrapper must define/expand the tex2D macro, got {wrapped:?}"
        );
        assert!(
            wrapped.contains("GetMain"),
            "wrapper must define/expand the GetMain macro, got {wrapped:?}"
        );

        let compiled = translate_milk_shader("", body, MilkShaderStage::Comp)
            .unwrap_or_else(|error| panic!("tex2D/GetMain body must translate: {error}"));
        assert!(
            compiled.wgsl.contains("textureSample"),
            "tex2D/GetMain must become a real texture sample in WGSL, got {:?}",
            compiled.wgsl
        );
    }

    // --- MilkDrop 2 real-format compatibility (RED) -------------------------

    /// A real v2 shader puts helper functions in the prelude, before
    /// `shader_body`. The wrapper must keep them (rewriting HLSL vector types)
    /// instead of dropping every non-uniform prelude line.
    #[test]
    fn prelude_helper_functions_are_preserved_and_rewritten() {
        let prelude = "\
float4 helper(float2 p) {\n\
  return float4(p, 0.0, 1.0);\n\
}\n";
        let body = "float3 ret = helper(uv_orig).rgb;\n";

        let wrapped = wrap_milk_shader(prelude, body, MilkShaderStage::Comp);
        assert!(
            wrapped.contains("vec4 helper(vec2 p)"),
            "wrapped GLSL must preserve and rewrite the helper signature, got {wrapped:?}"
        );
        assert!(
            wrapped.contains("return vec4(p, 0.0, 1.0);"),
            "wrapped GLSL must preserve and rewrite the helper body, got {wrapped:?}"
        );

        let compiled = translate_milk_shader(prelude, body, MilkShaderStage::Comp)
            .unwrap_or_else(|error| panic!("prelude helper must translate: {error}"));
        assert!(
            compiled.wgsl.contains("helper"),
            "WGSL must preserve the helper function, got {:?}",
            compiled.wgsl
        );
    }

    /// `static` globals are legal in MilkDrop's HLSL-flavoured prelude but not
    /// at GLSL 450 global scope, so the qualifier must be stripped while the
    /// declaration itself is retained.
    #[test]
    fn static_globals_are_preserved_without_static_qualifier() {
        let prelude = "static float yh = 0.66;\n";
        let body = "float3 ret = vec3(yh);\n";

        let wrapped = wrap_milk_shader(prelude, body, MilkShaderStage::Comp);
        assert!(
            wrapped.contains("float yh = 0.66;"),
            "wrapped GLSL must keep the static global declaration, got {wrapped:?}"
        );
        assert!(
            !wrapped.contains("static float yh"),
            "wrapped GLSL must strip the `static` qualifier, got {wrapped:?}"
        );

        let compiled = translate_milk_shader(prelude, body, MilkShaderStage::Comp)
            .unwrap_or_else(|error| panic!("static global prelude must translate: {error}"));
        assert!(
            compiled.wgsl.contains("fn main"),
            "WGSL must have a main entry point, got {:?}",
            compiled.wgsl
        );
    }

    /// HLSL builtins `lerp`/`saturate`/`frac` have no GLSL 450 spelling; the
    /// wrapper must define or rewrite them to `mix`/`clamp`/`fract`.
    #[test]
    fn hlsl_builtins_lerp_saturate_frac_are_rewritten_to_glsl() {
        let body = "\
float a = 0.1;\n\
float b = 0.9;\n\
float t = 0.5;\n\
float x = 0.75;\n\
float3 ret = vec3(lerp(a, b, t), saturate(x), frac(x));\n\
ret += vec3(smoothstep(0.0, 1.0, x), step(0.5, x), 0.0);\n";

        let wrapped = wrap_milk_shader("", body, MilkShaderStage::Comp);
        for expansion in ["mix", "clamp", "fract"] {
            assert!(
                wrapped.contains(expansion),
                "wrapped GLSL must contain HLSL builtin expansion `{expansion}`, got {wrapped:?}"
            );
        }

        let compiled = translate_milk_shader("", body, MilkShaderStage::Comp)
            .unwrap_or_else(|error| panic!("HLSL builtin body must translate: {error}"));
        assert!(
            compiled.wgsl.contains("fn main"),
            "WGSL must have a main entry point, got {:?}",
            compiled.wgsl
        );
    }

    /// Real v2 bodies declare `ret` either as `float4` or `float3`; the final
    /// assignment must accept both via a component-wise `ret.xyz` write.
    #[test]
    fn float4_and_float3_ret_both_translate_with_component_wise_assignment() {
        let float4_body = "float4 ret = float4(0.0);\n";
        let float3_body = "float3 ret = vec3(0.0);\n";

        let wrapped = wrap_milk_shader("", float4_body, MilkShaderStage::Comp);
        assert!(
            wrapped.contains("milk_FragColor = vec4(ret.xyz, 1.0);"),
            "wrapper final assignment must accept both float3 and float4 ret, got {wrapped:?}"
        );

        for (body, label) in [(float4_body, "float4"), (float3_body, "float3")] {
            translate_milk_shader("", body, MilkShaderStage::Comp)
                .unwrap_or_else(|error| panic!("{label} ret body must translate: {error}"));
        }
    }

    /// Regression fixture mirroring the structure of a real v2 warp preset:
    /// a multi-statement prelude helper with HLSL vector types, a `static`
    /// global, HLSL builtins in the body, `tex2D` sampling and a `float3 ret`.
    #[test]
    fn combined_real_world_warp_prelude_translates_with_helper_and_sampling() {
        let prelude = "\
static float yh = 0.66;\n\
float4 helper(float2 p) {\n\
  float2 q = p * 3.0;\n\
  q = q - floor(q);\n\
  return float4(q, 0.0, 1.0);\n\
}\n";
        let body = "\
float2 uv = uv_orig;\n\
float3 t = helper(uv).rgb;\n\
float3 ret = lerp(t, tex2D(sampler_main, uv).rgb, 0.5);\n\
ret = saturate(ret) * frac(t);\n";

        let compiled = translate_milk_shader(prelude, body, MilkShaderStage::Warp)
            .unwrap_or_else(|error| panic!("combined warp fixture must translate: {error}"));
        assert!(
            compiled.wgsl.contains("fn helper"),
            "WGSL must preserve the prelude helper function, got {:?}",
            compiled.wgsl
        );
        assert!(
            compiled.wgsl.contains("textureSample"),
            "tex2D must become a textureSample in WGSL, got {:?}",
            compiled.wgsl
        );
    }

    // --- MilkDrop 2 built-in noise samplers (RED) ---------------------------

    /// A real v2 comp shader that samples all five built-in noise textures by
    /// name. The wrapper must declare each one as a split texture/sampler pair
    /// so naga sees a valid identifier.
    const NOISE_SAMPLER_BODY: &str = "\
vec2 uv = uv_orig;\n\
float3 ret = tex2D(sampler_noise_lq, uv).rgb;\n\
ret += tex2D(sampler_noise_mq, uv).rgb;\n\
ret += tex2D(sampler_noise_hq, uv).rgb;\n\
ret += tex2D(sampler_pw_noise_lq, uv).rgb;\n\
ret += tex2D(sampler_pw_noise_hq, uv).rgb;\n";

    #[test]
    fn noise_samplers_are_declared_and_sampled_in_wgsl() {
        let wrapped = wrap_milk_shader("", NOISE_SAMPLER_BODY, MilkShaderStage::Comp);
        for name in [
            "sampler_noise_lq",
            "sampler_noise_mq",
            "sampler_noise_hq",
            "sampler_pw_noise_lq",
            "sampler_pw_noise_hq",
        ] {
            assert!(
                wrapped.contains(&format!("isf_tex_{name}")),
                "wrapped GLSL must declare a texture binding for {name}, got {wrapped:?}"
            );
            assert!(
                wrapped.contains(&format!("isf_smp_{name}")),
                "wrapped GLSL must declare a sampler binding for {name}, got {wrapped:?}"
            );
        }

        let compiled = translate_milk_shader("", NOISE_SAMPLER_BODY, MilkShaderStage::Comp)
            .unwrap_or_else(|error| {
                panic!("comp body sampling all five noise samplers must translate: {error}")
            });
        assert!(
            compiled.wgsl.contains("textureSample"),
            "noise sampler tex2D calls must become textureSample in WGSL, got {:?}",
            compiled.wgsl
        );
    }

    /// A noise sampler referenced only inside a prelude helper (not in the
    /// `shader_body`) must still get a real named binding. Otherwise the wrapper
    /// binds that slot anonymously (`isf_tex_unused_N`) and naga fails with
    /// "Unknown variable: sampler_noise_lq" when the helper calls `tex2D`.
    #[test]
    fn samplers_used_only_in_prelude_helpers_get_named_bindings() {
        let prelude = "\
float4 helper(float2 p) {\n\
  return tex2D(sampler_noise_lq, p);\n\
}\n";
        let body = "float3 ret = helper(uv_orig).rgb;\n";

        let wrapped = wrap_milk_shader(prelude, body, MilkShaderStage::Comp);
        assert!(
            wrapped.contains("isf_tex_sampler_noise_lq"),
            "a sampler used only inside a prelude helper must get a named texture binding, got {wrapped:?}"
        );
        assert!(
            wrapped.contains("isf_smp_sampler_noise_lq"),
            "a sampler used only inside a prelude helper must get a named sampler binding, got {wrapped:?}"
        );

        let compiled = translate_milk_shader(prelude, body, MilkShaderStage::Comp);
        assert!(
            compiled.is_ok(),
            "a shader whose sampler is used only in a prelude helper must translate, got {compiled:?}"
        );
    }

    /// An HLSL-style sampler declaration in the prelude must not leak into the
    /// generated GLSL as an invalid declaration, while the helper body that
    /// uses the same sampler must be retained and still translate.
    #[test]
    fn hlsl_sampler_redeclaration_in_prelude_is_stripped() {
        let prelude = "\
sampler sampler_pw_noise_lq;\n\
float4 helper(float2 p) {\n\
  return tex2D(sampler_pw_noise_lq, p);\n\
}\n";
        let body = "float3 ret = helper(uv_orig).rgb;\n";

        let wrapped = wrap_milk_shader(prelude, body, MilkShaderStage::Comp);
        assert!(
            !wrapped.contains("sampler sampler_pw_noise_lq;"),
            "the bare HLSL sampler redeclaration must be stripped from wrapped GLSL, got {wrapped:?}"
        );
        assert!(
            wrapped.contains("tex2D(sampler_pw_noise_lq, p)"),
            "the helper body's use of the sampler must be retained, got {wrapped:?}"
        );

        let compiled = translate_milk_shader(prelude, body, MilkShaderStage::Comp);
        assert!(
            compiled.is_ok(),
            "translation must succeed after the HLSL redeclaration is stripped, got {compiled:?}"
        );
    }

    #[test]
    fn builtin_sampler_count_matches_runtime_binding_pairs() {
        // 8 original built-ins (main, fw, pw, fc, pc, blur1-3) + 5 noise.
        const EXPECTED_BUILTINS: usize = 13;
        assert_eq!(
            BUILTIN_SAMPLERS.len(),
            EXPECTED_BUILTINS,
            "the wrapper must declare all 13 built-in samplers"
        );
        assert_eq!(
            crate::milkdrop::runtime::MILK_RUNTIME_SAMPLER_PAIRS,
            BUILTIN_SAMPLERS.len(),
            "the runtime must bind one (texture, sampler) pair per built-in sampler"
        );
    }

    // --- MilkDrop 2 real shader contract (RED) ------------------------------

    /// Real v2 presets (M0Rf30 - Aurora Cathedral / Nebula Forge) read
    /// `texsize.w` (the reciprocal of the frame height). MilkDrop's `texsize`
    /// is a **vec4** — x=width, y=height, z=1/width, w=1/height — but our
    /// wrapper currently declares it as `vec2`, which makes naga reject the
    /// `.w` swizzle. The uniform member must be `vec4 texsize;`.
    #[test]
    fn texsize_is_a_vec4_with_milkdrop_swizzles() {
        let body = "float3 ret = vec3(uv_orig.x * texsize.w);\n";

        let wrapped = wrap_milk_shader("", body, MilkShaderStage::Comp);
        assert!(
            wrapped.contains("vec4 texsize;"),
            "the uniform block must declare texsize as a vec4, got {wrapped:?}"
        );
        assert!(
            !wrapped.contains("vec2 texsize;"),
            "texsize must not be a vec2 (MilkDrop uses .z/.w), got {wrapped:?}"
        );

        let compiled = translate_milk_shader("", body, MilkShaderStage::Comp);
        assert!(
            compiled.is_ok(),
            "a v2 body reading texsize.w must translate, got {compiled:?}"
        );
    }

    /// Real v2 comp shaders (M0Rf30 - Bioluminescent Abyss) reference `uv`
    /// directly instead of `uv_orig`. The wrapper must expose a `uv` alias so
    /// the bare use compiles, without breaking existing fixtures that declare
    /// their own local `uv` (= `uv_orig`).
    #[test]
    fn uv_alias_is_available_without_declaring_it() {
        // The exact body shape from the diagnosed real preset.
        let body = "\
vec2 p = (uv - 0.5) * aspect.xy;\n\
float3 ret = vec3(p, 0.0);\n";

        let wrapped = wrap_milk_shader("", body, MilkShaderStage::Comp);
        let declares_uv = wrapped.contains("vec2 uv;")
            || wrapped.contains("vec2 uv =")
            || wrapped.contains("in vec2 uv;")
            || wrapped.contains("#define uv ");
        assert!(
            declares_uv,
            "wrapped GLSL must declare/alias `uv` so a bare use compiles, got {wrapped:?}"
        );

        let compiled = translate_milk_shader("", body, MilkShaderStage::Comp);
        assert!(
            compiled.is_ok(),
            "a v2 body referencing `uv` directly must translate, got {compiled:?}"
        );

        // Sampling through the alias must become a real WGSL texture sample.
        let sample_body = "float3 ret = tex2D(sampler_main, uv).rgb;\n";
        let sample = translate_milk_shader("", sample_body, MilkShaderStage::Comp)
            .unwrap_or_else(|error| panic!("sampling via the uv alias must translate: {error}"));
        assert!(
            sample.wgsl.contains("textureSample"),
            "a tex2D call through `uv` must become a textureSample in WGSL, got {:?}",
            sample.wgsl
        );

        // Regression: existing fixtures declare their own local `uv` and must
        // keep translating once a wrapper-owned alias is introduced.
        let local_uv_body = "float2 uv = uv_orig;\nfloat3 ret = vec3(uv, 0.0);\n";
        let local = translate_milk_shader("", local_uv_body, MilkShaderStage::Comp);
        assert!(
            local.is_ok(),
            "a fixture declaring its own local `uv` must still translate, got {local:?}"
        );
    }

    /// Real v2 presets read the EEL per-frame variables `q1..q32` directly in
    /// warp/comp shader bodies (`float t = q4;`, `vec3(q1, q4, q32)`, ...).
    /// Those are not declared by the current wrapper, so naga rejects the body
    /// with "Unknown variable". The wrapper must declare them as uniforms
    /// (e.g. in a `MilkQUniforms` block) without shifting the existing offsets.
    #[test]
    fn q_variables_are_declared_in_wrapper_uniforms() {
        let body = "float3 ret = vec3(q1, q4, q32);\n";

        let wrapped = wrap_milk_shader("", body, MilkShaderStage::Comp);
        for name in ["q1", "q4", "q32"] {
            assert!(
                wrapped.contains(&format!("float {name};")),
                "wrapped GLSL must declare `{name}` as a uniform so a v2 body can read it, got {wrapped:?}"
            );
        }

        let compiled = translate_milk_shader("", body, MilkShaderStage::Comp);
        assert!(
            compiled.is_ok(),
            "a v2 body reading q1/q4/q32 must translate, got {compiled:?}"
        );
    }

    /// The q uniforms must live at a binding distinct from the main
    /// `@group(0) @binding(0)` `MilkUniforms` block (bindings 1..26 are the
    /// 13 texture/sampler pairs). The next free binding is 27, so the generated
    /// WGSL must carry a `@binding(27)` for the q block alongside `q1`.
    #[test]
    fn q_variable_wgsl_binding_is_distinct_from_main_uniform() {
        let body = "float3 ret = vec3(q1, 0.0, 0.0);\n";
        let compiled = translate_milk_shader("", body, MilkShaderStage::Comp)
            .unwrap_or_else(|error| panic!("a body reading q1 must translate: {error}"));

        assert!(
            compiled.wgsl.contains("q1"),
            "WGSL must expose the q1 uniform, got {:?}",
            compiled.wgsl
        );
        assert!(
            compiled.wgsl.contains("@binding(27)") || compiled.wgsl.contains("@binding(27u)"),
            "the q uniform block must use the next free binding 27, distinct from binding 0, got {:?}",
            compiled.wgsl
        );
    }

    /// Count local `ret` declarations in wrapped GLSL. Bare assignments such
    /// as `ret = ...;` and `ret += ...;` do not count; declaration lines like
    /// `vec3 ret = ...;` / `float4 ret = ...;` do.
    fn count_ret_declarations(glsl: &str) -> usize {
        glsl.lines()
            .filter(|line| {
                let trimmed = line.trim();
                ["vec3 ret", "vec4 ret", "float3 ret", "float4 ret"]
                    .iter()
                    .any(|prefix| trimmed.starts_with(prefix) && trimmed.contains('='))
            })
            .count()
    }

    /// Real MilkDrop 2 preset shaders commonly write `ret = ...;` without ever
    /// declaring `ret` (MilkDrop injects the output variable). The wrapper must
    /// inject a local `vec3 ret` so the body compiles instead of naga rejecting
    /// it with "Unknown variable: ret".
    #[test]
    fn bare_ret_assignment_gets_an_injected_declaration() {
        let body = "ret = vec3(0.2, 0.4, 0.6);\n";

        let wrapped = wrap_milk_shader("", body, MilkShaderStage::Comp);
        assert_eq!(
            count_ret_declarations(&wrapped),
            1,
            "a bare `ret = ...;` body must get exactly one injected local declaration, got {wrapped:?}"
        );

        let compiled = translate_milk_shader("", body, MilkShaderStage::Comp);
        assert!(
            compiled.is_ok(),
            "a body with a bare `ret = ...;` assignment must translate, got {compiled:?}"
        );
    }

    /// When the body already declares `ret` (HLSL `float3`/`float4`), injecting
    /// a second declaration would produce a duplicate-declaration error. The
    /// wrapper must leave such bodies alone so they keep translating.
    #[test]
    fn declared_ret_is_not_redeclared() {
        let body = "float3 ret = vec3(0.1);\nret += vec3(0.2);\n";

        let wrapped = wrap_milk_shader("", body, MilkShaderStage::Comp);
        assert_eq!(
            count_ret_declarations(&wrapped),
            1,
            "an already-declared `ret` must appear exactly once (no injected duplicate), got {wrapped:?}"
        );

        let compiled = translate_milk_shader("", body, MilkShaderStage::Comp);
        assert!(
            compiled.is_ok(),
            "a body declaring `float3 ret` must keep translating, got {compiled:?}"
        );
    }

    /// A real v2 prelude helper can compute the colour while the body only does
    /// a bare `ret = helper();` assignment. Injection must still happen and the
    /// helper call must survive into the generated WGSL.
    #[test]
    fn mixed_ret_usage_in_prelude_helper() {
        let prelude = "float3 helper() { return vec3(0.5); }\n";
        let body = "ret = helper();\n";

        let wrapped = wrap_milk_shader(prelude, body, MilkShaderStage::Comp);
        assert!(
            wrapped.contains("vec3 helper()"),
            "the HLSL helper must be retained and rewritten, got {wrapped:?}"
        );
        assert_eq!(
            count_ret_declarations(&wrapped),
            1,
            "a bare `ret = helper();` body must get one injected declaration, got {wrapped:?}"
        );

        let compiled = translate_milk_shader(prelude, body, MilkShaderStage::Comp);
        assert!(
            compiled.is_ok(),
            "a prelude-helper body with bare `ret` must translate, got {compiled:?}"
        );
    }

    // --- Get* colour-sampler macros return vec3 (RED) ----------------------

    /// Real v2 presets (M0Rf30 - Bioluminescent Abyss / Nebula Forge) assign
    /// the `Get*` colour-sampler macros directly to a `vec3`:
    /// `vec3 b1 = GetBlur1(uvs);`. The macros currently expand to
    /// `texture(...)` (a vec4), which naga rejects with `InvalidStoreTypes`
    /// because GLSL/WGSL has no implicit vec4 -> vec3 conversion. Each of the
    /// five colour-sampler macros must expand to `texture(...).rgb` so direct
    /// assignment works.
    #[test]
    fn get_sampler_macros_return_vec3_for_direct_assignment() {
        let body = "\
vec3 m = GetMain(uv_orig);\n\
vec3 b1 = GetBlur1(uv_orig);\n\
vec3 b2 = GetBlur2(uv_orig);\n\
vec3 b3 = GetBlur3(uv_orig);\n\
vec3 ret = m + b1 + b2 + b3;\n";

        let compiled = translate_milk_shader("", body, MilkShaderStage::Comp);
        assert!(
            compiled.is_ok(),
            "assigning a Get* colour-sampler macro directly to vec3 must translate (real v2 preset pattern), got {compiled:?}"
        );

        let wrapped = wrap_milk_shader("", body, MilkShaderStage::Comp);
        for expected_macro in [
            "#define GetMain(uv) texture(sampler_main, uv).rgb",
            "#define GetPixel(uv) texture(sampler_fw_main, uv).rgb",
            "#define GetBlur1(uv) texture(sampler_blur1, uv).rgb",
            "#define GetBlur2(uv) texture(sampler_blur2, uv).rgb",
            "#define GetBlur3(uv) texture(sampler_blur3, uv).rgb",
        ] {
            assert!(
                wrapped.contains(expected_macro),
                "wrapped GLSL colour-sampler macro must return vec3 via `.rgb`, missing `{expected_macro}`, got {wrapped:?}"
            );
        }
    }

    /// HLSL derivative builtins. MilkDrop's fxc accepts `ddx`/`ddy` (used by
    /// screen-space anti-aliasing in the bundled M0Rf30 presets, e.g. Fractal
    /// Sanctum's `length(vec2(ddx(nc), ddy(nc)))`); GLSL spells them `dFdx`/
    /// `dFdy`, so the compatibility prelude must define them.
    #[test]
    fn hlsl_derivative_builtins_ddx_and_ddy_translate() {
        let body = "\
float nc = uv_orig.x * 10.0;\n\
float fw = min(length(vec2(ddx(nc), ddy(nc))), 1.0);\n\
vec3 ret = vec3(fw);\n";

        let wrapped = wrap_milk_shader("", body, MilkShaderStage::Comp);
        assert!(
            wrapped.contains("#define ddx(x) dFdx(x)")
                && wrapped.contains("#define ddy(x) dFdy(x)"),
            "the HLSL prelude must define ddx/ddy as dFdx/dFdy, got {wrapped:?}"
        );

        let compiled = translate_milk_shader("", body, MilkShaderStage::Comp);
        assert!(
            compiled.is_ok(),
            "a body using ddx/ddy must translate (real v2 preset pattern), got {compiled:?}"
        );
    }

    /// HLSL's `atan2(y, x)` is GLSL's two-argument `atan(y, x)`. Bundled
    /// presets call it in warp and comp bodies (Hyperspace, Liquid Chrome
    /// Kaleidoscope); naga rejects the HLSL name as an unknown function.
    #[test]
    fn hlsl_atan2_translates_to_two_argument_atan() {
        let body = "\
float a = atan2(uv_orig.y - 0.5, uv_orig.x - 0.5) * 0.1591549 + 0.5;\n\
vec3 ret = vec3(a, uv_orig.x, 0.0);\n";

        let wrapped = wrap_milk_shader("", body, MilkShaderStage::Comp);
        assert!(
            wrapped.contains("#define atan2(y, x) atan(y, x)"),
            "the HLSL prelude must map atan2 to atan, got {wrapped:?}"
        );

        let compiled = translate_milk_shader("", body, MilkShaderStage::Comp);
        assert!(
            compiled.is_ok(),
            "a body calling atan2 must translate (real v2 preset pattern), got {compiled:?}"
        );
    }

    /// HLSL lets a scalar be swizzled: `float r = rand_frame; r.xy` yields
    /// `(r, r)`. GLSL rejects a member lookup on a scalar, so the wrapped
    /// source must expand scalar-uniform swizzles into a constructor. Kali
    /// Nebula Flythrough uses this in its warp shader.
    #[test]
    fn scalar_uniform_swizzles_expand_to_vector_constructors() {
        let body = "\
vec2 jit = tex2D(sampler_noise_lq, uv_orig * texsize.xy / 256.0 + rand_frame.xy).rg;\n\
vec3 ret = vec3(jit, q1.x);\n";

        let wrapped = wrap_milk_shader("", body, MilkShaderStage::Comp);
        assert!(
            wrapped.contains("vec2(rand_frame, rand_frame)"),
            "a `.xy` swizzle on the scalar uniform rand_frame must become \
             vec2(rand_frame, rand_frame), got {wrapped:?}"
        );
        assert!(
            !wrapped.contains("rand_frame.xy"),
            "the scalar swizzle must be gone from the wrapped source, got {wrapped:?}"
        );
        assert!(
            wrapped.contains("texsize.xy"),
            "vector swizzles must be left untouched, got {wrapped:?}"
        );

        let compiled = translate_milk_shader("", body, MilkShaderStage::Comp);
        assert!(
            compiled.is_ok(),
            "scalar swizzles must translate, got {compiled:?}"
        );
    }

    /// HLSL's `tex2Dlod(s, float4(uv, 0, lod))` samples at an explicit LOD.
    /// Hyperspace uses it for its noise octaves; GLSL spells it
    /// `textureLod(s, uv, lod)`.
    #[test]
    fn hlsl_explicit_lod_tex2dlod_translates() {
        let body = "\
float n = tex2Dlod(sampler_noise_hq, vec4(uv_orig.x, uv_orig.y, 0.0, 0.0)).x;\n\
vec3 ret = vec3(n);\n";

        let wrapped = wrap_milk_shader("", body, MilkShaderStage::Warp);
        assert!(
            wrapped.contains("#define tex2Dlod(s, uvl) textureLod(s, (uvl).xy, (uvl).w)"),
            "the HLSL prelude must map tex2Dlod to textureLod, got {wrapped:?}"
        );

        let compiled = translate_milk_shader("", body, MilkShaderStage::Warp);
        assert!(
            compiled.is_ok(),
            "a warp body sampling with tex2Dlod must translate, got {compiled:?}"
        );
    }

    /// HLSL broadcasts a scalar second argument in `pow(v, f)`; GLSL only has
    /// `pow(genType, genType)`. Hyperspace's comp shader calls
    /// `pow(saturate(1.0 - dd/Lu), 2.0)` with a `vec3` base, so the prelude
    /// provides vector overloads that forward to the built-in.
    #[test]
    fn hlsl_pow_with_a_scalar_exponent_translates() {
        let body = "\
vec3 dd = vec3(uv_orig.x, uv_orig.y, 0.0);\n\
vec3 along = pow(saturate(vec3(1.0) - dd), 2.0);\n\
vec3 ret = along;\n";

        let wrapped = wrap_milk_shader("", body, MilkShaderStage::Comp);
        assert!(
            wrapped.contains("vec3 pow(vec3 base, float exponent)"),
            "the HLSL prelude must overload pow with a scalar exponent, got {wrapped:?}"
        );

        let compiled = translate_milk_shader("", body, MilkShaderStage::Comp);
        assert!(
            compiled.is_ok(),
            "pow(vec3, float) must translate, got {compiled:?}"
        );
    }

    /// Guards against double-swizzle breakage: our existing fixtures chain
    /// `.rgb` onto `GetMain`/`GetBlur1`. Swizzling a vec3 with `.rgb` is legal,
    /// so those usages must keep translating once the macros return vec3.
    #[test]
    fn existing_swizzle_usage_still_translates() {
        let body = "float3 ret = GetMain(uv).rgb + GetBlur1(uv).rgb;\n";
        let compiled = translate_milk_shader("", body, MilkShaderStage::Comp)
            .unwrap_or_else(|error| panic!("swizzled Get* usage must still translate: {error}"));
        assert!(
            compiled.wgsl.contains("textureSample"),
            "swizzled Get* macros must become a real textureSample in WGSL, got {:?}",
            compiled.wgsl
        );
    }
}
