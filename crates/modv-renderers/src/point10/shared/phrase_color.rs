//! Phrase colour logic — port of
//! `src/renderer/src/application/point10/shared/phraseColor.js`.
//!
//! Three pieces, all CPU-side (the scenes write the results into uniforms):
//!
//! * [`hue_rotate`] — the CPU twin of TSL's `hue()`: a Rodrigues rotation of
//!   the RGB vector about the white axis.
//! * [`equalized_hue`] — `hueRotate` plus the luminance equalisation that makes
//!   every ROYGBIV state read as bright as the green one.
//! * [`drop_color_pulse`] — the drop detector that flips the hue on musical
//!   phrase boundaries (`DropColorState` replaces the JS `{ hue, t, low,
//!   phraseMax, prev, peakRise }` object).
//!
//! Used by WaterRipple (equalised palette), Mycelium (hue rotation of its four
//! base colours + fog), AroundPlus (equalised ring colour), AttractorParticles
//! (the two ramps and three lava-ball hues) and the three fire scenes.
//!
//! # Randomness
//!
//! `pickRoygbivHue` calls `Math.random()` in the JS. Renders must be
//! reproducible (golden frames, and a scene has no ambient RNG), so
//! [`pick_roygbiv_hue`] takes the `[0,1)` sample as an argument and the scenes
//! feed it [`crate::point10::shared::random::seeded_rand`] with a frame
//! counter. The distribution is the JS one; a given run is deterministic.
//!
//! The one deliberate departure from the JS is at construction: the JS sets
//! `this._phrase = { hue: 0, t: 0 }`, so every load starts on the same colour
//! (blue for Water Ripple). [`StartHueRng`] draws a starting ROYGBIV hue from a
//! counter instead, so each fresh scene instance begins on a different colour.
//! The counter starts from a per-process time seed so a restart does not
//! repeat the same palette; within a process a given construction order
//! reproduces, and [`StartHueRng::seeded`] pins a hue for tests.
//!
//! # Colour space
//!
//! `THREE.ColorManagement` is enabled in the worker, so `new THREE.Color(hex)`
//! converts sRGB → linear-sRGB before the value reaches a shader, while
//! `new THREE.Color(r, g, b)` with numbers is already in the working (linear)
//! space. [`srgb_hex_to_linear`] is that conversion for the hex-based scenes
//! (WaterRipple, AroundPlus); the JSON read in the JS sources is in the
//! numbers-are-linear form already (Mycelium).

#![forbid(unsafe_code)]

/// The ROYGBIV hue rotations (`phraseColor.js: ROYGBIV_HUES`), radians.
pub const ROYGBIV_HUES: [f32; 7] = [
    0.0,
    -std::f32::consts::PI / 12.0,
    -std::f32::consts::PI / 4.0,
    -(2.0 * std::f32::consts::PI) / 3.0,
    (2.0 * std::f32::consts::PI) / 3.0,
    (3.0 * std::f32::consts::PI) / 4.0,
    (7.0 * std::f32::consts::PI) / 12.0,
];

/// The white rotation axis (`_hueAxis = new THREE.Vector3(0.57735, …)`).
pub const HUE_AXIS: [f32; 3] = [0.577_35, 0.577_35, 0.577_35];

/// Drop-detector thresholds (`phraseColor.js: DROP`, plus the adaptive ceiling).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct DropOptions {
    /// Minimum climb as a fraction of the current level.
    pub rise_frac: f32,
    /// How close to the phrase ceiling the crest must be.
    pub peak_frac: f32,
    /// Absolute climb floor (the plane9 AGC normalises the session to ~1).
    pub floor: f32,
    /// Rest-level release time constant, seconds.
    pub release_sec: f32,
    /// Minimum spacing between hue flips, seconds.
    pub rearm_sec: f32,
    /// How quickly the phrase ceiling leaks towards the current bass, seconds.
    ///
    /// Documented deviation from `phraseColor.js`: the JS keeps a session-wide
    /// `phraseMax` that never resets. With real (AGC-normalised) audio an early
    /// loud build can set a ceiling that later, quieter drops never reach, so
    /// the hue freezes on one colour forever. The ceiling here still tracks
    /// upward peaks instantly, but decays towards the current level over this
    /// window, keeping the "near the track's own crest" gate adaptive.
    pub ceiling_release_sec: f32,
}

/// `DROP` as the JS declares it, plus the adaptive ceiling release.
pub const DROP: DropOptions = DropOptions {
    rise_frac: 0.4,
    peak_frac: 0.75,
    floor: 0.05,
    release_sec: 2.0,
    rearm_sec: 10.0,
    ceiling_release_sec: 20.0,
};

/// `hueRotate(color, angle)` — Rodrigues rotation about [`HUE_AXIS`].
///
/// Each component is clamped at 0 like `target.setRGB(Math.max(0, x), …)`
/// (three clamps a negative channel when the rotated vector leaves the RGB
/// cube). Returns linear working-space RGB.
pub fn hue_rotate(color: [f32; 3], angle: f32) -> [f32; 3] {
    let cos = angle.cos();
    let sin = angle.sin();
    let dot = HUE_AXIS[0] * color[0] + HUE_AXIS[1] * color[1] + HUE_AXIS[2] * color[2];

    let x = color[0] * cos
        + (HUE_AXIS[1] * color[2] - HUE_AXIS[2] * color[1]) * sin
        + HUE_AXIS[0] * dot * (1.0 - cos);
    let y = color[1] * cos
        + (HUE_AXIS[2] * color[0] - HUE_AXIS[0] * color[2]) * sin
        + HUE_AXIS[1] * dot * (1.0 - cos);
    let z = color[2] * cos
        + (HUE_AXIS[0] * color[1] - HUE_AXIS[1] * color[0]) * sin
        + HUE_AXIS[2] * dot * (1.0 - cos);

    // `Math.max(0, …)` — `f32::max` would swallow a NaN the way JS does not,
    // but a NaN channel can only come from a NaN input, which callers never
    // pass (the palette is static).
    [x.max(0.0), y.max(0.0), z.max(0.0)]
}

/// `equalizedHue(base, angle)` — `hueRotate` scaled so its Rec. 709 luminance
/// matches the green ROYGBIV state's.
pub fn equalized_hue(base: [f32; 3], angle: f32) -> [f32; 3] {
    let target = hue_rotate(base, angle);
    let green = hue_rotate(base, ROYGBIV_HUES[4]);

    let luma = |c: [f32; 3]| 0.2126 * c[0] + 0.7152 * c[1] + 0.0722 * c[2];
    let lr = luma(target);
    let lg = luma(green);
    // `const k = lg / Math.max(1e-4, lr);`
    let k = lg / lr.max(1e-4);

    [
        (target[0] * k).max(0.0),
        (target[1] * k).max(0.0),
        (target[2] * k).max(0.0),
    ]
}

/// `pickRoygbivHue(avoid, rand)` — a ROYGBIV rotation at least 0.2 rad away
/// from `avoid`, so every flip is visible.
///
/// `rand` is the `[0,1)` sample the JS takes from `Math.random`; values
/// outside `[0,1)` (including NaN) read as 0, and a sample of exactly 1.0
/// selects the last choice instead of `undefined`.
pub fn pick_roygbiv_hue(avoid: f32, rand: f32) -> f32 {
    let mut pool: Vec<f32> = ROYGBIV_HUES
        .iter()
        .copied()
        .filter(|hue| (hue - avoid).abs() > 0.2)
        .collect();
    if pool.is_empty() {
        pool.extend_from_slice(&ROYGBIV_HUES);
    }

    let sample = if rand.is_finite() {
        rand.clamp(0.0, 0.999_999_94)
    } else {
        0.0
    };
    let index = (sample * pool.len() as f32).floor() as usize;
    pool[index.min(pool.len() - 1)]
}

/// Picker for a freshly created scene's starting hue.
///
/// `phraseColor.js` hardcodes the initial `hue: 0`, which made every load start
/// on the same colour. This picker draws from the same ROYGBIV pool via
/// [`pick_roygbiv_hue`]; successive draws avoid hues already picked by this
/// instance, so a scene with several colour channels (AttractorParticles)
/// starts on distinct ones.
///
/// Each picker seeds from a process-wide counter (initialised from the current
/// time), like [`crate::two_d::modules::SimpleRng`] but with a fresh seed per
/// process: two instances do not look identical, and a restart does not repeat
/// the same palette. Use [`Self::seeded`] to pin the draw in a test or a
/// golden-frame fixture.
#[derive(Clone, Debug)]
pub struct StartHueRng {
    state: u64,
    used: Vec<f32>,
}

impl Default for StartHueRng {
    fn default() -> Self {
        Self::new()
    }
}

impl StartHueRng {
    /// Seed from the process-wide instance counter. The counter's starting
    /// value comes from the clock once per process, so two launches of the app
    /// do not hand the first scene the same colour.
    pub fn new() -> Self {
        use std::sync::OnceLock;
        use std::sync::atomic::{AtomicU64, Ordering};
        #[cfg(not(target_arch = "wasm32"))]
        use std::time::{SystemTime, UNIX_EPOCH};
        #[cfg(target_arch = "wasm32")]
        use web_time::{SystemTime, UNIX_EPOCH};
        const GOLDEN: u64 = 0x9E37_79B9_7F4A_7C15;
        static COUNTER: OnceLock<AtomicU64> = OnceLock::new();
        let counter = COUNTER.get_or_init(|| {
            let seed = SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .map(|elapsed| elapsed.as_nanos() as u64)
                .unwrap_or(GOLDEN);
            AtomicU64::new(seed ^ GOLDEN)
        });
        let seed = counter.fetch_add(GOLDEN, Ordering::Relaxed);
        Self::seeded(seed)
    }

    /// Seed explicitly (tests / reproducible fixtures).
    pub fn seeded(seed: u64) -> Self {
        Self {
            state: if seed == 0 { GOLDEN_FALLBACK } else { seed },
            used: Vec::new(),
        }
    }

    /// Draw the next legal ROYGBIV starting hue, distinct from this instance's
    /// earlier draws (so multi-channel scenes start on different colours).
    pub fn next_hue(&mut self) -> f32 {
        for _ in 0..ROYGBIV_HUES.len() {
            // xorshift64*, the same generator as `SimpleRng` and MilkDrop's rand.
            self.state ^= self.state << 13;
            self.state ^= self.state >> 7;
            self.state ^= self.state << 17;
            let sample = (self.state >> 11) as f64 / (1u64 << 53) as f64;
            let hue =
                pick_roygbiv_hue(self.used.last().copied().unwrap_or(f32::NAN), sample as f32);
            if self.used.iter().all(|used| (hue - *used).abs() > 0.2) {
                self.used.push(hue);
                return hue;
            }
        }
        // The random retries failed (they can keep landing on an already-used
        // hue). Pick a free pool entry deterministically instead of returning
        // the last hue, which duplicated a lava-ball colour. No scene asks for
        // more than five hues, so a free entry exists in practice.
        let hue = ROYGBIV_HUES
            .iter()
            .copied()
            .find(|hue| self.used.iter().all(|used| (hue - used).abs() > 0.2))
            .unwrap_or_else(|| *self.used.last().unwrap_or(&ROYGBIV_HUES[0]));
        self.used.push(hue);
        hue
    }
}

const GOLDEN_FALLBACK: u64 = 0x2545_F491_4F6C_DD1D;

/// The phrase state `dropColorPulse` threads through frames.
///
/// `low`, `phrase_max`, `prev` and `peak_rise` are `None` on the first call,
/// matching the JS' `state.x === undefined` / `??` checks.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct DropColorState {
    /// The displayed (target) hue rotation, radians.
    pub hue: f32,
    /// Seconds since the last flip.
    pub t: f32,
    /// The released rest level of the bass band.
    pub low: Option<f32>,
    /// The session's peak bass, leaking towards the current level.
    pub phrase_max: Option<f32>,
    /// The previous frame's bass.
    pub prev: Option<f32>,
    /// The strongest single-frame climb of the current ascent.
    pub peak_rise: Option<f32>,
}

impl Default for DropColorState {
    fn default() -> Self {
        Self::new()
    }
}

impl DropColorState {
    /// `this._phrase = { hue: 0, t: 0 }` (WaterRipple/Mycelium/AroundPlus).
    ///
    /// Kept at hue 0 for the drop-detector fixtures; scenes override it with
    /// [`Self::with_hue`] so they start on a random colour.
    pub fn new() -> Self {
        Self {
            hue: 0.0,
            t: 0.0,
            low: None,
            phrase_max: None,
            prev: None,
            peak_rise: None,
        }
    }

    /// A fresh phrase state whose detected hue starts at `hue`.
    pub fn with_hue(hue: f32) -> Self {
        Self { hue, ..Self::new() }
    }
}

/// Advance the drop detector one frame and return whether the hue flipped.
///
/// Literal port of `phraseColor.js: dropColorPulse`:
///
/// * `rise` is measured against the *previous* rest level, so the release term
///   cannot eat the climb on the same step;
/// * `peak_rise` resets to 0 once the bass sinks (`rise <= 0`) so an earlier
///   climb cannot leak into a later re-charge;
/// * the phrase ceiling tracks the session maximum instantly but leaks down
///   towards the current bass over [`DropOptions::ceiling_release_sec`], so a
///   loud early build cannot gate out every later, quieter phrase (deviation
///   from the JS' never-reset `phraseMax`);
/// * a flip needs `bass < prev` (the crest rolled over), a strong climb, a
///   near-ceiling level and the rearm floor.
///
/// `rand` is the `[0,1)` sample used only when a flip fires
/// ([`pick_roygbiv_hue`]).
pub fn drop_color_pulse(state: &mut DropColorState, bass: f32, dt: f32, rand: f32) -> bool {
    let bass = if bass.is_finite() { bass } else { 0.0 };
    let dt = if dt.is_finite() { dt.max(0.0) } else { 0.0 };
    let opts = DROP;

    let prev = state.prev.unwrap_or(bass);
    let prev_low = state.low.unwrap_or(bass);
    let rise = bass - prev_low;
    let peak_rise = if rise <= 0.0 {
        0.0
    } else {
        state.peak_rise.unwrap_or(0.0).max(rise)
    };
    let low = bass.min(prev_low + (bass - prev_low) * (dt / opts.release_sec).min(1.0));
    // The ceiling rises with a new peak immediately, but leaks towards the
    // current level so the near-crest gate stays meaningful when the track
    // settles into a quieter section.
    let previous_max = state.phrase_max.unwrap_or(bass);
    let ceiling_k = (dt / opts.ceiling_release_sec).min(1.0);
    let phrase_max = bass.max(previous_max + (bass - previous_max) * ceiling_k);
    let t = state.t + dt;

    let flip = bass < prev
        && peak_rise >= (opts.rise_frac * bass.max(prev_low)).max(opts.floor)
        && bass >= opts.peak_frac * phrase_max
        && t >= opts.rearm_sec;

    if flip {
        state.hue = pick_roygbiv_hue(state.hue, rand);
        state.t = 0.0;
        state.low = Some(bass);
        state.phrase_max = Some(phrase_max);
        state.prev = Some(bass);
        state.peak_rise = Some(rise);
        return true;
    }

    state.t = t;
    state.low = Some(low);
    state.phrase_max = Some(phrase_max);
    state.prev = Some(bass);
    state.peak_rise = Some(peak_rise);
    false
}

/// The eased displayed hue the scenes chase after a flip.
///
/// Common to every phrase-colour scene:
/// `delta = atan2(sin(target - displayed), cos(target - displayed)); displayed
/// += delta * min(1, dt * rate)` — the shortest arc around the hue circle.
pub fn ease_phrase_hue(displayed: f32, target: f32, dt: f32, rate: f32) -> f32 {
    let dt = if dt.is_finite() { dt.max(0.0) } else { 0.0 };
    let mut delta = target - displayed;
    delta = delta.sin().atan2(delta.cos());
    displayed + delta * (dt * rate).min(1.0)
}

/// three's `SRGBToLinear` transfer (`ColorManagement.js`).
pub fn srgb_to_linear(value: f32) -> f32 {
    if value < 0.04045 {
        value * 0.077_399_38
    } else {
        (value * 0.947_867_3 + 0.052_132_7).powf(2.4)
    }
}

/// `new THREE.Color(0xRRGGBB)` → linear-sRGB working space.
pub fn srgb_hex_to_linear(hex: u32) -> [f32; 3] {
    let channel = |shift: u32| srgb_to_linear(((hex >> shift) & 0xff) as f32 / 255.0);
    [channel(16), channel(8), channel(0)]
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Reference values from a Node 24 run of `shared/phraseColor.js`
    /// (`hueRotate`/`equalizedHue` transcribed 1:1, see the batch-3 notes).
    const WATER_BASE_HEX: [u32; 3] = [0x28_7c_ff, 0x55_d7_ff, 0x8c_62_ff];

    fn close(actual: [f32; 3], expected: [f32; 3], tolerance: f32) {
        for channel in 0..3 {
            assert!(
                (actual[channel] - expected[channel]).abs() < tolerance,
                "channel {channel}: {:?} != {expected:?}",
                actual
            );
        }
    }

    #[test]
    fn srgb_hex_converts_like_three_color_management() {
        let base = WATER_BASE_HEX.map(srgb_hex_to_linear);
        close(base[0], [0.021_219_01, 0.201_556_25, 1.0], 1e-6);
        close(base[1], [0.090_841_71, 0.679_542_5, 1.0], 1e-6);
        close(base[2], [0.262_250_66, 0.122_138_77, 1.0], 1e-6);
    }

    #[test]
    fn hue_rotate_matches_the_js_reference() {
        let base = [
            [0.231, 0.51, 0.965],
            [0.659, 0.333, 0.969],
            [0.133, 0.827, 0.933],
            [0.957, 0.247, 0.369],
        ];

        // angle 0 is the identity
        close(hue_rotate(base[0], 0.0), base[0], 1e-6);

        close(
            hue_rotate(base[0], 0.5),
            [0.398_278_55, 0.314_013_24, 0.993_708],
            1e-5,
        );
        close(
            hue_rotate(base[3], 0.5),
            [0.937_803_15, 0.443_706_62, 0.191_490_05],
            1e-5,
        );
        close(
            hue_rotate(base[1], -1.2),
            [0.313_359_14, 0.704_285_2, 0.943_354_5],
            1e-5,
        );
        close(
            hue_rotate(base[2], 2.5),
            [1.066_594_4, 0.197_552_48, 0.628_849_9],
            1e-5,
        );
    }

    #[test]
    fn hue_rotate_clamps_negative_channels_at_zero() {
        // A rotation that drives red negative clamps it; the JS `Math.max(0,
        // x)` does the same for the blue base at -1.2 rad.
        let base = srgb_hex_to_linear(0x28_7c_ff);
        let rotated = equalized_hue(base, -1.2);
        assert_eq!(rotated[0], 0.0);
        assert!(rotated[2] > 0.0);
    }

    #[test]
    fn equalized_hue_matches_the_js_reference() {
        let base = WATER_BASE_HEX.map(srgb_hex_to_linear);

        let zero = equalized_hue(base[0], 0.0);
        close(zero, [0.023_281_07, 0.221_143_46, 1.097_179_9], 1e-5);

        let half = equalized_hue(base[1], 0.5);
        close(half, [0.182_935_96, 0.316_931_72, 0.845_851_9], 1e-5);

        let deep = equalized_hue(base[2], -1.2);
        close(deep, [0.0, 0.519_631_55, 0.517_161_25], 1e-5);
    }

    #[test]
    fn equalized_hue_keeps_the_green_state_luminance() {
        let base = srgb_hex_to_linear(0xff_e6_8c);
        let luma = |c: [f32; 3]| 0.2126 * c[0] + 0.7152 * c[1] + 0.0722 * c[2];
        let green = luma(hue_rotate(base, ROYGBIV_HUES[4]));

        for angle in ROYGBIV_HUES {
            let color = equalized_hue(base, angle);
            // A rotated colour whose luminance was clamped to zero cannot be
            // rescaled; the reference is dark in that case.
            if luma(hue_rotate(base, angle)) > 1e-4 {
                assert!(
                    (luma(color) - green).abs() < 1e-4,
                    "angle {angle}: {:?}",
                    luma(color)
                );
            }
        }
    }

    #[test]
    fn pick_roygbiv_avoids_the_current_hue() {
        for avoid in ROYGBIV_HUES {
            for sample in [0.0, 0.25, 0.5, 0.75, 0.999] {
                let hue = pick_roygbiv_hue(avoid, sample);
                assert!(
                    (hue - avoid).abs() > 0.2,
                    "picked {hue} too close to {avoid}"
                );
                assert!(ROYGBIV_HUES.contains(&hue));
            }
        }
    }

    #[test]
    fn start_hue_rng_is_reproducible_for_a_given_seed() {
        let mut first = StartHueRng::seeded(42);
        let mut second = StartHueRng::seeded(42);
        for _ in 0..16 {
            assert_eq!(first.next_hue(), second.next_hue());
        }
    }

    #[cfg(target_arch = "wasm32")]
    #[wasm_bindgen_test::wasm_bindgen_test]
    fn point10_scene_startup_constructs_on_wasm() {
        // Registry construction instantiates every scene for its metadata. The
        // browser used to abort here because the starting-hue seed called the
        // native-only SystemTime clock, leaving the boot overlay stuck forever.
        let scenes = crate::point10::all_scenes();
        assert!(
            scenes
                .iter()
                .any(|scene| scene.name() == "Point10 Water Ripple"),
            "the startup registry must include the phrase-colour scene"
        );
    }

    #[test]
    fn start_hue_rng_picks_varied_legal_roygbiv_hues() {
        let mut rng = StartHueRng::seeded(7);
        // A scene asks for at most five (AttractorParticles' two ramps + three
        // lava balls), which must all differ.
        let hues: Vec<f32> = (0..5).map(|_| rng.next_hue()).collect();
        assert!(
            hues.iter().all(|hue| ROYGBIV_HUES.contains(hue)),
            "picked a hue outside the ROYGBIV pool: {hues:?}"
        );
        let mut distinct = hues.clone();
        distinct.sort_by(f32::total_cmp);
        distinct.dedup_by(|a, b| (*a - *b).abs() < 1e-6);
        assert!(distinct.len() > 1, "every draw was the same hue: {hues:?}");
        assert!(
            hues.iter().enumerate().all(|(index, hue)| hues[..index]
                .iter()
                .all(|earlier| (hue - earlier).abs() > 0.2)),
            "draws must differ visibly from every earlier one: {hues:?}"
        );
    }

    #[test]
    fn every_seed_picks_five_visibly_distinct_start_hues() {
        // The random draw may land on a hue this instance already used; the
        // retry loop must keep looking until it finds a free one instead of
        // falling back to the last used hue (which made AttractorParticles
        // flake when two lava balls got the same colour).
        for seed in 0..10_000 {
            let mut rng = StartHueRng::seeded(seed);
            let hues: Vec<f32> = (0..5).map(|_| rng.next_hue()).collect();
            for (index, hue) in hues.iter().enumerate() {
                assert!(
                    ROYGBIV_HUES.contains(hue),
                    "seed {seed} picked a hue outside the ROYGBIV pool: {hues:?}"
                );
                assert!(
                    hues[..index]
                        .iter()
                        .all(|earlier| (hue - earlier).abs() > 0.2),
                    "seed {seed} repeated a start hue: {hues:?}"
                );
            }
        }
    }

    #[test]
    fn drop_state_can_start_on_an_arbitrary_hue() {
        let state = DropColorState::with_hue(ROYGBIV_HUES[4]);
        assert_eq!(state.hue, ROYGBIV_HUES[4]);
        assert_eq!(state.t, 0.0);
        assert_eq!(state.low, None);
        assert_eq!(DropColorState::new().hue, 0.0);
    }

    #[test]
    fn pick_roygbiv_is_deterministic_and_total() {
        assert_eq!(pick_roygbiv_hue(0.0, 0.5), pick_roygbiv_hue(0.0, 0.5));
        // A sample of exactly 1.0 must not index past the pool.
        assert!(ROYGBIV_HUES.contains(&pick_roygbiv_hue(0.0, 1.0)));
        assert!(ROYGBIV_HUES.contains(&pick_roygbiv_hue(0.0, f32::NAN)));
        // Even when every hue is "too close" the fallback pool is used.
        assert!(ROYGBIV_HUES.contains(&pick_roygbiv_hue(f32::NAN, 0.0)));
    }

    /// The draw "crest" fixture: 10.33 s at 0.3, a sharp attack to 0.9, a
    /// shallow rollover to 0.87 (drop #1), 10 s at 0.2, a second attack and a
    /// second rollover (drop #2). Node 24 reference: flips at steps 621 and
    /// 1223, hues `-PI/12` and `2*PI/3`.
    #[test]
    fn drop_color_pulse_matches_the_js_crest_fixture() {
        let mut state = DropColorState::new();
        let mut flips: Vec<(usize, f32)> = Vec::new();
        let mut step = 0_usize;

        fn push(
            state: &mut DropColorState,
            step: &mut usize,
            flips: &mut Vec<(usize, f32)>,
            bass: f32,
        ) {
            let index = *step;
            let samples = [0.0_f32, 0.5, 0.25, 0.75];
            let fired = drop_color_pulse(
                state,
                bass,
                1.0 / 60.0,
                samples[flips.len() % samples.len()],
            );
            if fired {
                flips.push((index, state.hue));
            }
            *step += 1;
        }

        for _ in 0..620 {
            push(&mut state, &mut step, &mut flips, 0.3);
        }
        // After the rest phase the detector is armed (`t >= 10`) but the climb
        // state is still idle.
        assert!((state.t - 10.333_333).abs() < 1e-4);
        assert_eq!(state.peak_rise, Some(0.0));
        assert!(flips.is_empty());

        push(&mut state, &mut step, &mut flips, 0.9);
        // The attack records the climb but cannot flip (bass > prev).
        assert!((state.peak_rise.unwrap() - 0.6).abs() < 1e-5);
        assert!(flips.is_empty());

        push(&mut state, &mut step, &mut flips, 0.87);
        assert_eq!(flips.len(), 1, "the shallow crest must flip the hue");
        assert_eq!(flips[0].0, 621);
        assert!((flips[0].1 + std::f32::consts::PI / 12.0).abs() < 1e-6);
        // The flip resets the rearm clock and the rest level.
        assert_eq!(state.t, 0.0);
        assert_eq!(state.low, Some(0.87));
        assert!((state.peak_rise.unwrap() - 0.565).abs() < 1e-5);

        for _ in 0..600 {
            push(&mut state, &mut step, &mut flips, 0.2);
        }
        push(&mut state, &mut step, &mut flips, 0.9);
        push(&mut state, &mut step, &mut flips, 0.88);

        assert_eq!(flips.len(), 2, "the second crest must flip after the rearm");
        assert_eq!(flips[1].0, 1223);
        assert!((flips[1].1 - 2.0 * std::f32::consts::PI / 3.0).abs() < 1e-6);
        assert_eq!(state.t, 0.0);
    }

    /// Regression: a loud opening build must not pin the phrase ceiling for the
    /// whole session. When later drops are quieter than that early peak the
    /// `bass >= peak_frac * phrase_max` gate can never pass again, so the hue
    /// freezes on whichever ROYGBIV state it last reached (reported as the DVD
    /// Room's smoke getting stuck green).
    #[test]
    fn later_crests_flip_after_an_early_loud_phrase() {
        fn feed(state: &mut DropColorState, hues: &mut Vec<f32>, bass: f32) {
            if drop_color_pulse(state, bass, 1.0 / 60.0, 0.5) {
                hues.push(state.hue);
            }
        }

        let mut state = DropColorState::new();
        let mut hues = Vec::new();

        // Four loud phrase crests set a session ceiling of 0.95.
        for peak in [0.5, 0.65, 0.80, 0.95] {
            for _ in 0..660 {
                feed(&mut state, &mut hues, 0.15);
            }
            for _ in 0..8 {
                feed(&mut state, &mut hues, peak);
            }
            for _ in 0..2 {
                feed(&mut state, &mut hues, peak - 0.02);
            }
        }
        assert_eq!(hues.len(), 4, "the loud crests should flip four times");

        // The track settles into a quieter groove: these drops are still
        // strong relative to their rest level, but below the old ceiling.
        for _ in 0..3 {
            for _ in 0..660 {
                feed(&mut state, &mut hues, 0.15);
            }
            for _ in 0..8 {
                feed(&mut state, &mut hues, 0.60);
            }
            for _ in 0..2 {
                feed(&mut state, &mut hues, 0.58);
            }
        }

        assert!(
            hues.len() > 4,
            "a valid later drop must flip the hue; it froze at {:?}",
            state.hue
        );
    }

    #[test]
    fn plain_climb_never_flips() {
        // Only rising bass: no crest, so the detector must never flip even
        // after the rearm floor and a ceiling-reaching level.
        let mut state = DropColorState::new();
        for _ in 0..2000 {
            assert!(!drop_color_pulse(&mut state, 0.4, 1.0 / 60.0, 0.5));
        }
        for step in 0..600 {
            let bass = 0.4 + step as f32 * 0.001;
            assert!(!drop_color_pulse(&mut state, bass, 1.0 / 60.0, 0.5));
        }
    }

    #[test]
    fn non_finite_inputs_do_not_poison_the_state() {
        let mut state = DropColorState::new();
        drop_color_pulse(&mut state, f32::NAN, f32::NAN, 0.0);
        assert_eq!(state.t, 0.0);
        assert_eq!(state.prev, Some(0.0));
        assert_eq!(state.peak_rise, Some(0.0));
    }

    #[test]
    fn ease_phrase_hue_takes_the_short_arc() {
        let two_pi = 2.0 * std::f32::consts::PI;
        // WaterRipple.js:317-319. From +0.1 rad to (2π - 0.1): the raw delta
        // is 6.083 rad, and `atan2(sin, cos)` folds it to the -0.2 rad short
        // arc (through 0, not around the wrap). The first step therefore
        // moves *down* by 0.2 * min(1, 0.5 * 0.55).
        let next = ease_phrase_hue(0.1, two_pi - 0.1, 0.5, 0.55);
        let expected = 0.1 - 0.2 * 0.275;
        assert!(
            (next - expected).abs() < 1e-5,
            "expected the short arc {expected}, got {next}"
        );
        assert!(next < 0.1, "the short arc from 0.1 goes down, got {next}");

        // A full step converges.
        assert!((ease_phrase_hue(0.0, 1.0, 10.0, 0.55) - 1.0).abs() < 1e-6);
        // dt 0 leaves the hue alone.
        assert_eq!(ease_phrase_hue(0.0, 1.0, 0.0, 0.55), 0.0);
    }

    #[test]
    fn drop_options_match_the_js_except_the_adaptive_ceiling() {
        assert_eq!(DROP.rise_frac, 0.4);
        assert_eq!(DROP.peak_frac, 0.75);
        assert_eq!(DROP.floor, 0.05);
        assert_eq!(DROP.release_sec, 2.0);
        assert_eq!(DROP.rearm_sec, 10.0);
        // Two rearm windows: a quieter section is recognised after the same
        // sort of interval the detector requires between flips.
        assert_eq!(DROP.ceiling_release_sec, 2.0 * DROP.rearm_sec);
        assert_eq!(ROYGBIV_HUES.len(), 7);
    }
}
