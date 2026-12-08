//! CPU-side life, parameter and camera logic for Spore.
//!
//! This is a direct translation of the non-GPU half of
//! `codevember-2026/16/main.js` (MIT, Jaume Sanchez): the panel defaults, the
//! Wildness presets, the fixed-step clocks, pulses, sporulation and budding
//! events, colony centres, spring-eased parameters and the initial/idle
//! camera. The GPU simulation consumes the [`SimControls`] produced here.

use super::data::Mulberry32;

/// Fixed simulation step (`STEP = 1 / 60`).
pub const STEP: f32 = 1.0 / 60.0;

/// Music response gains: the kick envelope is sharper than the bass swell.
const AUDIO_KICK_GAIN: f32 = 0.6;
const AUDIO_BASS_GAIN: f32 = 0.35;

/// The eight upstream palettes, as sRGB hex triples: light crust, deep crust,
/// dark core. `linear_palette` converts them the way three.js `Color` does.
pub const PALETTES: [(&str, [u32; 3]); 8] = [
    ("pollen", [0xffc414, 0xee8204, 0x0c0b0a]),
    ("saffron", [0xffcf3a, 0xf08a12, 0x1a1410]),
    ("rust", [0xe0601f, 0xa3300f, 0x120e0d]),
    ("lichen", [0xc9dc4c, 0x6f8f18, 0x0d100c]),
    ("coral", [0xff8a72, 0xe04062, 0x140d0f]),
    ("frost", [0xeef1f3, 0x9fb2c2, 0x0b0c0f]),
    ("ultraviolet", [0xb896ff, 0x5e36d0, 0x0c0a10]),
    ("verdigris", [0x62d3b4, 0x1d8a7c, 0x0b0f0f]),
];

/// `new Color(hex)`: three.js converts the authored sRGB value into linear.
pub fn linear_palette(name: &str) -> [[f32; 3]; 3] {
    let (_, hexes) = PALETTES
        .iter()
        .find(|(palette, _)| *palette == name)
        .unwrap_or(&PALETTES[0]);
    hexes.map(|hex| {
        let channel = |shift: u32| {
            let s = ((hex >> shift) & 0xff) as f32 / 255.0;
            if s <= 0.04045 {
                s / 12.92
            } else {
                ((s + 0.055) / 1.055).powf(2.4)
            }
        };
        [channel(16), channel(8), channel(0)]
    })
}

/// Upstream panel defaults (`defaults` in `main.js`).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct SporeParams {
    pub spores: f32,
    pub size: f32,
    pub crust: f32,
    pub flow: f32,
    pub turbulence: f32,
    pub scale: f32,
    pub cohesion: f32,
    pub bonds: f32,
    pub pressure: f32,
    pub drag: f32,
    pub tear: f32,
    pub breathe: f32,
    pub collisions: f32,
    pub sporulation: f32,
    pub budding: f32,
    pub halo: f32,
    pub translucency: f32,
    pub detail: f32,
    pub beam: f32,
    pub haze: f32,
    pub dust: f32,
    pub blur: f32,
    pub focus_blur: f32,
    pub focus: f32,
    pub camera_speed: f32,
    pub spin: f32,
    pub speed: f32,
    pub pace: f32,
    pub colonies: f32,
    pub wildness: f32,
    pub sorting: f32,
}

impl Default for SporeParams {
    fn default() -> Self {
        // High-quality desktop count; the scene prop overrides it.
        Self {
            spores: 160_000.0,
            size: 1.0,
            crust: 0.45,
            flow: 0.7,
            turbulence: 1.0,
            scale: 1.0,
            cohesion: 1.0,
            bonds: 1.0,
            pressure: 1.0,
            drag: 1.0,
            tear: 0.5,
            breathe: 0.5,
            collisions: 1.0,
            sporulation: 1.0,
            budding: 1.0,
            halo: 0.3,
            translucency: 0.5,
            detail: 0.6,
            beam: 1.0,
            haze: 0.5,
            dust: 1.0,
            blur: 0.0,
            focus_blur: 0.5,
            focus: -0.35,
            camera_speed: 1.0,
            spin: 0.12,
            speed: 1.0,
            pace: 0.5,
            colonies: 1.0,
            wildness: 0.5,
            sorting: 0.6,
        }
    }
}

/// `WILD` presets, in the upstream key order.
#[derive(Clone, Copy)]
struct Wild {
    turbulence: f32,
    scale: f32,
    cohesion: f32,
    pressure: f32,
    bonds: f32,
    tear: f32,
    flow: f32,
    breathe: f32,
    sporulation: f32,
    budding: f32,
}

const WILD_CALM: Wild = Wild {
    turbulence: 0.6,
    scale: 1.3,
    cohesion: 1.4,
    pressure: 1.2,
    bonds: 1.0,
    tear: 0.6,
    flow: 0.45,
    breathe: 0.2,
    sporulation: 0.4,
    budding: 0.4,
};
const WILD_USUAL: Wild = Wild {
    turbulence: 1.3,
    scale: 0.95,
    cohesion: 0.9,
    pressure: 0.9,
    bonds: 1.2,
    tear: 0.4,
    flow: 0.75,
    breathe: 0.45,
    sporulation: 1.0,
    budding: 1.0,
};
const WILD_WILD: Wild = Wild {
    turbulence: 2.05,
    scale: 0.76,
    cohesion: 0.6,
    pressure: 0.68,
    bonds: 1.55,
    tear: 0.25,
    flow: 1.0,
    breathe: 0.56,
    sporulation: 1.45,
    budding: 1.4,
};

impl SporeParams {
    /// `applyWildness(w, false)`.
    pub fn apply_wildness(&mut self, w: f32) {
        let (a, b, t) = if w < 0.5 {
            (WILD_CALM, WILD_USUAL, w * 2.0)
        } else {
            (WILD_USUAL, WILD_WILD, w * 2.0 - 1.0)
        };
        let mix = |x: f32, y: f32| round(x + (y - x) * t);
        self.turbulence = mix(a.turbulence, b.turbulence);
        self.scale = mix(a.scale, b.scale);
        self.cohesion = mix(a.cohesion, b.cohesion);
        self.pressure = mix(a.pressure, b.pressure);
        self.bonds = mix(a.bonds, b.bonds);
        self.tear = mix(a.tear, b.tear);
        self.flow = mix(a.flow, b.flow);
        self.breathe = mix(a.breathe, b.breathe);
        self.sporulation = mix(a.sporulation, b.sporulation);
        self.budding = mix(a.budding, b.budding);
    }
}

fn round(v: f32) -> f32 {
    (v * 100.0).round() / 100.0
}

/// Every value the simulation shader reads for one fixed step.
#[derive(Clone, Copy, Debug)]
pub struct SimControls {
    pub turbulence: f32,
    pub scale: f32,
    pub pressure: f32,
    pub cohesion: f32,
    pub bond: f32,
    pub drag: f32,
    pub tear: f32,
    pub spore_size: f32,
    pub crust: f32,
    pub fine_pressure: f32,
    pub sorting: f32,
    pub offset: [f32; 3],
    pub colonies: f32,
    pub centres: [[f32; 3]; 3],
    pub pulse_amp: f32,
    pub pulse_dir: [f32; 3],
    pub pulse_focus: f32,
    pub pulse_rate: f32,
    pub bud_dir: [f32; 3],
    pub bud_centre: [f32; 3],
    pub bud_neck: f32,
    pub bud_grow: f32,
    pub bud_pinch: f32,
    pub bud_pull: f32,
    pub bud_mark: f32,
    pub bud_clear: f32,
    pub spore_dir: [f32; 3],
    pub spore_cone: f32,
    pub spore_chance: f32,
    pub step_id: f32,
}

impl Default for SimControls {
    fn default() -> Self {
        Self {
            turbulence: 1.4 * 0.5_f32.sqrt(),
            scale: 1.0,
            pressure: 8.0,
            cohesion: 5.0,
            bond: 60.0,
            drag: 1.5,
            tear: 0.05,
            spore_size: 0.011,
            crust: 0.45,
            fine_pressure: 1.5,
            sorting: 0.6,
            offset: [0.0; 3],
            colonies: 1.0,
            centres: [[0.0; 3]; 3],
            pulse_amp: 0.0,
            pulse_dir: [0.0, 1.0, 0.0],
            pulse_focus: 0.0,
            pulse_rate: 0.0,
            bud_dir: [1.0, 0.0, 0.0],
            bud_centre: [0.0; 3],
            bud_neck: 0.6,
            bud_grow: 0.0,
            bud_pinch: 0.0,
            bud_pull: 3.0,
            bud_mark: 0.0,
            bud_clear: 0.0,
            spore_dir: [0.0, 1.0, 0.0],
            spore_cone: 0.98,
            spore_chance: 0.0,
            step_id: 0.0,
        }
    }
}

/// One fixed step handed to the GPU.
#[derive(Clone, Copy, Debug)]
pub struct SimStep {
    pub dt: f32,
    pub sim_time: f32,
    pub flow_time: f32,
    pub controls: SimControls,
}

/// The result of advancing a frame: how many fixed steps to run and the
/// interpolation fraction for the drawn positions.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Advance {
    pub steps: u32,
    pub alpha: f32,
}

#[derive(Clone, Copy)]
struct Pulse {
    t: f32,
    amp: f32,
    rise: f32,
    fall: f32,
    dir: [f32; 3],
    focus: f32,
}

#[derive(Clone, Copy)]
struct Bud {
    t: f32,
    wait: f32,
    dir: [f32; 3],
}

struct ColonyMix {
    shown: f32,
    spread: f32,
    velocity: f32,
}

/// Springs and eased values (`eased` + `easedVelocity` in `main.js`).
#[derive(Clone, Copy)]
struct Eased {
    wildness: f32,
    size: f32,
    crust: f32,
    turbulence: f32,
    scale: f32,
    cohesion: f32,
    bonds: f32,
    pressure: f32,
    drag: f32,
    blur: f32,
    tear: f32,
    breathe: f32,
    collisions: f32,
    halo: f32,
    beam: f32,
    haze: f32,
    dust: f32,
}

impl Eased {
    fn from_params(p: &SporeParams) -> Self {
        Self {
            wildness: p.wildness,
            size: p.size,
            crust: p.crust,
            turbulence: p.turbulence,
            scale: p.scale,
            cohesion: p.cohesion,
            bonds: p.bonds,
            pressure: p.pressure,
            drag: p.drag,
            blur: p.blur,
            tear: p.tear,
            breathe: p.breathe,
            collisions: p.collisions,
            halo: p.halo,
            beam: p.beam,
            haze: p.haze,
            dust: p.dust,
        }
    }
}

/// The life state: clocks, events, colonies, springs, spin and camera.
pub struct Life {
    pub params: SporeParams,
    eased: Eased,
    eased_velocity: [f32; 17],
    spring_slow: f32,
    offset: [f32; 3],
    offset_target: [f32; 3],
    offset_velocity: [f32; 3],
    pulses: Vec<Pulse>,
    pulse_wait: f32,
    spore_wait: f32,
    bud: Bud,
    colony: ColonyMix,
    centres: [[f32; 3]; 3],
    pub sim_time: f32,
    pub pace_time: f32,
    pub flow_time: f32,
    sim_acc: f32,
    pub spin_angle: f32,
    idle_time: f32,
    camera_distance: f32,
    random: Mulberry32,
    step_id: f32,
    frame_index: u64,
    pulse_amp: f32,
    pulse_rate: f32,
    pulse_focus: f32,
    pulse_dir: [f32; 3],
    last_pulse_amp: f32,
    audio_bass: f32,
    audio_beat: f32,
    spore_dir: [f32; 3],
    spore_cone: f32,
    spore_chance: f32,
    bud_centre: [f32; 3],
    bud_grow: f32,
    bud_pinch: f32,
    bud_mark: f32,
    bud_clear: f32,
}

impl Life {
    pub fn new(seed: u32) -> Self {
        let params = SporeParams::default();
        let mut life = Self {
            params,
            eased: Eased::from_params(&params),
            eased_velocity: [0.0; 17],
            spring_slow: 1.0,
            offset: [0.0; 3],
            offset_target: [0.31, 0.17, -0.29],
            offset_velocity: [0.0; 3],
            pulses: Vec::new(),
            pulse_wait: 2.0,
            spore_wait: 3.0,
            bud: Bud {
                t: -1.0,
                wait: 6.0,
                dir: [1.0, 0.0, 0.0],
            },
            colony: ColonyMix {
                shown: params.colonies,
                spread: 0.0,
                velocity: 0.0,
            },
            centres: [[0.0; 3]; 3],
            sim_time: 0.0,
            pace_time: 0.0,
            flow_time: 0.0,
            sim_acc: 0.0,
            spin_angle: 0.0,
            idle_time: 0.0,
            camera_distance: 5.6,
            random: Mulberry32::new(seed),
            step_id: 0.0,
            frame_index: 0,
            pulse_amp: 0.0,
            pulse_rate: 0.0,
            pulse_focus: 0.0,
            pulse_dir: [0.0, 1.0, 0.0],
            last_pulse_amp: 0.0,
            audio_bass: 0.0,
            audio_beat: 0.0,
            spore_dir: [0.0, 1.0, 0.0],
            spore_cone: 0.98,
            spore_chance: 0.0,
            bud_centre: [0.0; 3],
            bud_grow: 0.0,
            bud_pinch: 0.0,
            bud_mark: 0.0,
            bud_clear: 0.0,
        };
        life.set_wildness(params.wildness);
        life
    }

    fn random(&mut self) -> f32 {
        self.random.next() as f32
    }

    /// Feed the music response: the lever-adjusted bass band and kick
    /// envelope (`AudioBridge::bands[0]` and `beat_env`).
    ///
    /// Both ride the same swell as the breath pulses, so a kick pushes the
    /// colony outward from its centre of mass and a bass note holds it open.
    pub fn set_audio(&mut self, bass: f32, beat: f32) {
        self.audio_bass = if bass.is_finite() {
            bass.clamp(0.0, 1.0)
        } else {
            0.0
        };
        self.audio_beat = if beat.is_finite() {
            beat.clamp(0.0, 1.0)
        } else {
            0.0
        };
    }

    /// `applyWildness(w, false)` plus the look reset.
    pub fn set_wildness(&mut self, w: f32) {
        let delta = (w - self.eased.wildness).abs();
        self.spring_slow = 1.0 + 4.0 * (delta - 0.25).max(0.0);
        self.params.wildness = w;
        self.params.apply_wildness(w);
    }

    /// `fitView`: the camera pulls back on square/portrait screens.
    pub fn fit_view(&mut self, aspect: f32) {
        let fov = 35.0_f32.to_radians();
        let half = fov.min(2.0 * ((fov * 0.5).tan() * aspect).atan()) * 0.5;
        let distance = 5.6_f32.max(if self.params.colonies > 1.0 { 2.4 } else { 1.5 } / half.sin());
        self.camera_distance = self.camera_distance.max(distance);
    }

    /// Advance one rendered frame. Runs at most four fixed steps, as upstream.
    pub fn advance(&mut self, dt: f32) -> Advance {
        let dt = dt.clamp(0.0, 0.1);
        self.sim_acc += dt * self.params.speed;
        self.idle_time = if dt > 0.0 {
            self.idle_time + dt
        } else {
            self.idle_time
        };
        self.frame_index += 1;
        let mut steps = 0;
        while self.sim_acc >= STEP && steps < 4 {
            self.sim_acc -= STEP;
            steps += 1;
            self.run_step();
        }
        if steps == 4 {
            self.sim_acc = 0.0;
        }
        self.spin_angle += dt * self.params.spin * 0.5;
        Advance {
            steps,
            alpha: (self.sim_acc / STEP).clamp(0.0, 1.0),
        }
    }

    /// One `simStep()`. Call this `Advance::steps` times per frame.
    pub fn run_step(&mut self) -> SimStep {
        self.ease(STEP / 1.0);
        self.ease_offset(STEP / 1.0);
        self.sim_time += STEP;
        let pace = self.params.pace;
        self.pace_time += STEP * pace;
        self.update_sporulation(STEP * pace);
        self.update_pulses(STEP, pace);
        self.update_colonies(self.pace_time);
        if self.colony.shown == 1.0 && self.params.colonies == 1.0 {
            self.update_bud(STEP * pace, pace);
        } else {
            self.end_bud();
        }
        self.flow_time += STEP * pace * self.params.flow * 0.25;
        self.step_id = (self.step_id + 1.0) % 4096.0;
        SimStep {
            dt: STEP,
            sim_time: self.sim_time,
            flow_time: self.flow_time,
            controls: self.controls(),
        }
    }

    /// The current shader controls, after the life events.
    pub fn controls(&self) -> SimControls {
        SimControls {
            turbulence: 1.4 * self.eased.turbulence * self.params.pace.sqrt(),
            scale: self.eased.scale,
            cohesion: 5.0 * self.eased.cohesion,
            bond: 60.0 * self.eased.bonds,
            pressure: 8.0 * self.eased.pressure,
            drag: 1.5 * self.eased.drag,
            tear: 0.1 * (1.0 - 0.85 * self.eased.tear),
            spore_size: 0.011 * self.eased.size,
            crust: self.eased.crust,
            fine_pressure: 1.5 * self.eased.collisions,
            sorting: self.params.sorting,
            offset: self.offset,
            colonies: self.colony.shown,
            centres: self.centres,
            step_id: self.step_id,
            pulse_amp: self.pulse_amp,
            pulse_dir: self.pulse_dir,
            pulse_focus: self.pulse_focus,
            pulse_rate: self.pulse_rate,
            bud_dir: self.bud.dir,
            bud_centre: self.bud_centre,
            bud_grow: self.bud_grow,
            bud_pinch: self.bud_pinch,
            bud_mark: self.bud_mark,
            bud_clear: self.bud_clear,
            spore_dir: self.spore_dir,
            spore_cone: self.spore_cone,
            spore_chance: self.spore_chance,
            bud_neck: 0.6,
            bud_pull: 3.0,
        }
    }

    fn update_pulses(&mut self, dt: f32, pace: f32) {
        let amount = self.eased.breathe;
        self.pulse_wait -= dt * pace * (0.4 + amount);
        if self.pulse_wait <= 0.0 && amount > 0.0 {
            self.pulse_wait = if self.random() < 0.25 {
                0.35 + 0.3 * self.random()
            } else {
                1.0 + 4.0 * self.random().powf(1.5)
            };
            let dir = normalize([
                self.random() - 0.5,
                self.random() - 0.5,
                self.random() - 0.5,
            ]);
            let pulse = Pulse {
                t: 0.0,
                amp: 0.25 + 0.5 * self.random(),
                rise: 0.08 + 0.12 * self.random(),
                fall: 0.8 + 1.4 * self.random(),
                dir,
                focus: self.random() * 0.85,
            };
            self.pulses.push(pulse);
        }
        let mut amp = 0.0;
        let mut focus = 0.0;
        let mut dir = [0.0; 3];
        let mut i = self.pulses.len();
        while i > 0 {
            i -= 1;
            let p = &mut self.pulses[i];
            p.t += dt * pace;
            let env = (1.0 - (-p.t / p.rise).exp()) * (-p.t / p.fall).exp();
            if p.t > p.fall * 6.0 {
                self.pulses.remove(i);
                continue;
            }
            let a = p.amp * env;
            amp += a;
            focus += p.focus * a;
            dir = add(dir, scale(p.dir, a));
        }
        let total =
            amount * amp + AUDIO_BASS_GAIN * self.audio_bass + AUDIO_KICK_GAIN * self.audio_beat;
        self.pulse_amp = total;
        self.pulse_rate = if dt > 0.0 {
            (total - self.last_pulse_amp) / dt
        } else {
            0.0
        };
        self.last_pulse_amp = total;
        self.pulse_focus = if amp > 1e-4 { focus / amp } else { 0.0 };
        if dot(dir, dir) > 1e-8 {
            self.pulse_dir = normalize(dir);
        }
    }

    fn update_sporulation(&mut self, dt: f32) {
        let rate = self.params.sporulation;
        if rate <= 0.0 || dt <= 0.0 {
            return;
        }
        self.spore_wait -= dt * rate;
        if self.spore_wait > 0.0 {
            return;
        }
        self.spore_wait = 3.0 + 4.0 * self.random();
        self.spore_dir = normalize([
            self.random() - 0.5,
            self.random() - 0.5,
            self.random() - 0.5,
        ]);
        self.spore_cone = (0.09 + 0.05 * self.random()).cos();
        self.spore_chance = 0.5;
    }

    fn update_bud(&mut self, dt: f32, pace: f32) {
        let rate = self.params.budding;
        self.bud_grow = 0.0;
        self.bud_pinch = 0.0;
        if self.bud.t < 0.0 {
            self.bud.wait -= dt * rate;
            if self.bud.wait <= 0.0 && rate > 0.0 {
                self.bud.t = 0.0;
                self.bud.dir = normalize([
                    self.random() - 0.5,
                    self.random() - 0.5,
                    self.random() - 0.5,
                ]);
            }
            return;
        }
        self.bud.t += dt;
        let t = self.bud.t;
        let t1 = 2.5;
        let t2 = t1 + 2.0;
        let t3 = t2 + 2.0;
        let t4 = t3 + 5.0;
        let t5 = t4 + 3.5;
        let smooth = |x: f32| x * x * (3.0 - 2.0 * x);
        if t < t1 {
            self.bud_grow = 6.0 * pace * (std::f32::consts::PI * t / t1).sin();
        } else if t < t2 {
            if t - dt < t1 {
                self.bud_mark = 1.0;
                self.bud_centre = scale(self.bud.dir, 1.0);
            }
            self.bud_pinch = 14.0 * pace * (std::f32::consts::PI * (t - t1) / 2.0).sin();
            self.bud_centre = scale(self.bud.dir, 1.0 + 0.25 * smooth((t - t1) / 2.0));
        } else if t < t3 {
            self.bud_centre = scale(self.bud.dir, 1.25 + 0.35 * smooth((t - t2) / 2.0));
        } else if t < t4 {
            let a = 0.35 * (t - t3) / 5.0;
            self.bud_centre = scale(rotate_y(self.bud.dir, a), 1.6);
        } else if t < t5 {
            let a = 0.35;
            self.bud_centre = scale(
                rotate_y(self.bud.dir, a),
                1.6 * (1.0 - smooth((t - t4) / 3.5)),
            );
        } else {
            self.bud_clear = 1.0;
            self.bud.t = -1.0;
            self.bud.wait = 8.0 + 8.0 * self.random();
        }
    }

    fn end_bud(&mut self) {
        self.bud_grow = 0.0;
        self.bud_pinch = 0.0;
        if self.bud.t < 0.0 {
            return;
        }
        self.bud_clear = 1.0;
        self.bud.t = -1.0;
        self.bud.wait = 8.0 + 8.0 * self.random();
    }

    fn update_colonies(&mut self, sim_time: f32) {
        let want = self.params.colonies;
        if self.colony.shown == 1.0 {
            self.colony.spread = 0.0;
            self.colony.velocity = 0.0;
        }
        let goal = if want == self.colony.shown { 1.0 } else { 0.0 };
        let rate = 0.8;
        self.colony.velocity +=
            ((goal - self.colony.spread) * rate * rate - 2.0 * rate * self.colony.velocity) * STEP;
        self.colony.spread = (self.colony.spread + self.colony.velocity * STEP).max(0.0);
        if want != self.colony.shown && self.colony.spread < 0.03 {
            self.colony.shown = want;
            self.colony.spread = 0.0;
            self.colony.velocity = 0.0;
        }
        let k = self.colony.shown;
        if k == 1.0 {
            self.centres[0] = [0.0; 3];
            return;
        }
        let u = 0.5
            + 0.5 * (sim_time * std::f32::consts::TAU / 26.0 - std::f32::consts::FRAC_PI_2).sin();
        let near = if k == 2.0 { 0.5 } else { 0.55 };
        let far = if k == 2.0 { 1.2 } else { 1.15 };
        let spread = (far + (near - far) * smoothstep01((u - 0.15) / 0.45)) * self.colony.spread;
        let turn = sim_time * 0.12;
        // Camera-facing ring: the view is the camera's forward direction.
        let view = normalize(self.camera_offset());
        let mut ring_x = cross([0.0, 1.0, 0.0], view);
        if dot(ring_x, ring_x) < 1e-4 {
            ring_x = [1.0, 0.0, 0.0];
        }
        ring_x = normalize(ring_x);
        let ring_y = cross(view, ring_x);
        for (i, centre) in self.centres.iter_mut().enumerate() {
            let a = turn + i as f32 * std::f32::consts::TAU / k;
            *centre = add(
                add(
                    scale(ring_x, a.cos() * spread),
                    scale(ring_y, a.sin() * spread * 0.75),
                ),
                scale(view, (a * 0.7 + i as f32).sin() * 0.15 * spread),
            );
        }
    }

    /// `ease(dt)`: exponential for looks, critically damped springs for physics.
    fn ease(&mut self, dt: f32) {
        let target = [
            self.params.wildness,
            self.params.size,
            self.params.crust,
            self.params.turbulence,
            self.params.scale,
            self.params.cohesion,
            self.params.bonds,
            self.params.pressure,
            self.params.drag,
            self.params.blur,
            self.params.tear,
            self.params.breathe,
            self.params.collisions,
            self.params.halo,
            self.params.beam,
            self.params.haze,
            self.params.dust,
        ];
        let current = [
            self.eased.wildness,
            self.eased.size,
            self.eased.crust,
            self.eased.turbulence,
            self.eased.scale,
            self.eased.cohesion,
            self.eased.bonds,
            self.eased.pressure,
            self.eased.drag,
            self.eased.blur,
            self.eased.tear,
            self.eased.breathe,
            self.eased.collisions,
            self.eased.halo,
            self.eased.beam,
            self.eased.haze,
            self.eased.dust,
        ];
        let spring_keys = [
            true, false, false, true, true, true, true, true, true, false, true, true, true, false,
            false, false, false,
        ];
        let k = 1.0 - (-dt * 2.5).exp();
        let mut next = current;
        for i in 0..17 {
            if spring_keys[i] {
                let v = self.eased_velocity[i]
                    + ((target[i] - current[i]) * (1.1 / self.spring_slow).powi(2)
                        - (2.0 * 1.1 / self.spring_slow) * self.eased_velocity[i])
                        * dt;
                self.eased_velocity[i] = v;
                next[i] = current[i] + v * dt;
            } else {
                next[i] = current[i] + (target[i] - current[i]) * k;
            }
        }
        self.eased = Eased {
            wildness: next[0],
            size: next[1],
            crust: next[2],
            turbulence: next[3],
            scale: next[4],
            cohesion: next[5],
            bonds: next[6],
            pressure: next[7],
            drag: next[8],
            blur: next[9],
            tear: next[10],
            breathe: next[11],
            collisions: next[12],
            halo: next[13],
            beam: next[14],
            haze: next[15],
            dust: next[16],
        };
    }

    fn ease_offset(&mut self, dt: f32) {
        let rate = 0.9 / self.spring_slow;
        let pull = [
            (self.offset_target[0] - self.offset[0]) * rate * rate
                - 2.0 * rate * self.offset_velocity[0],
            (self.offset_target[1] - self.offset[1]) * rate * rate
                - 2.0 * rate * self.offset_velocity[1],
            (self.offset_target[2] - self.offset[2]) * rate * rate
                - 2.0 * rate * self.offset_velocity[2],
        ];
        for i in 0..3 {
            self.offset_velocity[i] += pull[i] * dt;
            self.offset[i] += self.offset_velocity[i] * dt;
        }
    }

    /// The camera's offset from the target. The default view is
    /// `(0, 0.2, 5.6)` looking at the origin; after five idle seconds it eases
    /// into the upstream orbit around the key-light axis.
    pub fn camera_offset(&self) -> [f32; 3] {
        let base = [0.0, 0.2, self.camera_distance];
        if self.idle_time < 5.0 {
            return base;
        }
        let t = (self.idle_time - 5.0) * self.params.camera_speed;
        let amount = (t / 3.0).min(1.0);
        // The key-light axis is the studio key direction.
        let axis = normalize([-0.68, 0.7, 0.1]);
        let angle = 67.5_f32.to_radians()
            + 32.5_f32.to_radians() * (std::f32::consts::TAU * t / 40.0).sin();
        let azimuth = 0.13 * t;
        let start = normalize(base);
        // Build an orthonormal frame around the axis.
        let mut e1 = cross(axis, start);
        if dot(e1, e1) < 1e-4 {
            e1 = cross(axis, [1.0, 0.0, 0.0]);
        }
        e1 = normalize(e1);
        let e2 = cross(axis, e1);
        let radial = add(scale(e1, azimuth.cos()), scale(e2, azimuth.sin()));
        let dir = add(scale(axis, angle.cos()), scale(radial, angle.sin()));
        // Framing fill, then back to the default distance.
        let fill = 1.45 + 0.2 * (t * 0.11 + 0.8).sin() + 0.05 * (t * 0.37).sin();
        let distance = self.camera_distance * fill / 1.45;
        let mut offset = scale(dir, distance);
        // Ease in over three seconds, then follow.
        let eased = [
            base[0] + (offset[0] - base[0]) * amount,
            base[1] + (offset[1] - base[1]) * amount,
            base[2] + (offset[2] - base[2]) * amount,
        ];
        offset = eased;
        offset
    }

    /// Distance of the camera to the bulk centre, used for focus.
    pub fn focus_distance(&self) -> f32 {
        let offset = self.camera_offset();
        length(offset) + self.params.focus * 1.2
    }

    /// The camera eye and target for a viewport.
    pub fn camera(&self, _aspect: f32) -> ([f32; 3], [f32; 3]) {
        (self.camera_offset(), [0.0, 0.0, 0.0])
    }

    /// Colony model rotation (degrees become the object's spin).
    pub fn colony_matrix(&self) -> [[f32; 4]; 4] {
        let c = self.spin_angle.cos();
        let s = self.spin_angle.sin();
        [
            [c, 0.0, -s, 0.0],
            [0.0, 1.0, 0.0, 0.0],
            [s, 0.0, c, 0.0],
            [0.0, 0.0, 0.0, 1.0],
        ]
    }
}

// Small vector helpers kept local so the port has no math dependency.
fn add(a: [f32; 3], b: [f32; 3]) -> [f32; 3] {
    [a[0] + b[0], a[1] + b[1], a[2] + b[2]]
}
fn scale(a: [f32; 3], s: f32) -> [f32; 3] {
    [a[0] * s, a[1] * s, a[2] * s]
}
fn dot(a: [f32; 3], b: [f32; 3]) -> f32 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}
fn cross(a: [f32; 3], b: [f32; 3]) -> [f32; 3] {
    [
        a[1] * b[2] - a[2] * b[1],
        a[2] * b[0] - a[0] * b[2],
        a[0] * b[1] - a[1] * b[0],
    ]
}
fn length(a: [f32; 3]) -> f32 {
    dot(a, a).sqrt()
}
fn normalize(a: [f32; 3]) -> [f32; 3] {
    let l = length(a).max(1e-6);
    scale(a, 1.0 / l)
}
fn rotate_y(v: [f32; 3], a: f32) -> [f32; 3] {
    let (s, c) = a.sin_cos();
    [v[0] * c + v[2] * s, v[1], -v[0] * s + v[2] * c]
}
fn smoothstep01(x: f32) -> f32 {
    if x <= 0.0 {
        0.0
    } else if x >= 1.0 {
        1.0
    } else {
        x * x * (3.0 - 2.0 * x)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn defaults_match_the_upstream_panel() {
        let p = SporeParams::default();
        assert_eq!(p.crust, 0.45);
        assert_eq!(p.flow, 0.7);
        assert_eq!(p.tear, 0.5);
        assert_eq!(p.pace, 0.5);
        assert_eq!(p.colonies, 1.0);
        assert_eq!(p.wildness, 0.5);
        assert_eq!(p.spores, 160_000.0);
    }

    #[test]
    fn wildness_interpolates_between_the_three_presets() {
        let mut p = SporeParams::default();
        p.apply_wildness(0.0);
        assert_eq!(p.turbulence, WILD_CALM.turbulence);
        p.apply_wildness(0.5);
        assert_eq!(p.turbulence, WILD_USUAL.turbulence);
        p.apply_wildness(1.0);
        assert_eq!(p.turbulence, WILD_WILD.turbulence);
        p.apply_wildness(0.75);
        // The slider rounds every mixed value to hundredths, as upstream.
        let expected =
            (((WILD_USUAL.turbulence + WILD_WILD.turbulence) * 0.5) * 100.0).round() / 100.0;
        assert!((p.turbulence - expected).abs() < 1e-5);
    }

    #[test]
    fn fixed_steps_are_capped_at_four_and_alpha_interpolates() {
        let mut life = Life::new(7);
        let a = life.advance(1.0 / 60.0);
        assert_eq!(a.steps, 1);
        assert!(a.alpha.abs() < 1e-5);
        let b = life.advance(0.5);
        assert_eq!(b.steps, 4);
        assert_eq!(b.alpha, 0.0);
    }

    #[test]
    fn camera_starts_at_the_upstream_reset_view() {
        let life = Life::new(1);
        let (eye, target) = life.camera(16.0 / 9.0);
        assert_eq!(target, [0.0, 0.0, 0.0]);
        assert_eq!(eye, [0.0, 0.2, 5.6]);
    }

    #[test]
    fn palettes_convert_srgb_to_linear() {
        let pollen = linear_palette("pollen");
        assert!((pollen[0][0] - 1.0).abs() < 1e-6);
        assert!(pollen[2][0] < 0.01);
        let missing = linear_palette("not-a-palette");
        assert_eq!(missing, linear_palette("pollen"));
    }

    #[test]
    fn pulses_raise_and_sag_the_swell() {
        let mut life = Life::new(3);
        life.pulse_wait = 0.0;
        life.eased.breathe = 1.0;
        life.update_pulses(STEP, 1.0);
        assert!(!life.pulses.is_empty());
        let peak = (0..40)
            .map(|_| {
                life.update_pulses(STEP, 1.0);
                life.pulse_amp
            })
            .fold(0.0_f32, f32::max);
        assert!(peak > 0.0);
        for _ in 0..1000 {
            life.update_pulses(STEP, 1.0);
        }
        assert!(life.pulse_amp < peak);
    }

    #[test]
    fn bud_walks_through_its_phases() {
        let mut life = Life::new(4);
        life.bud = Bud {
            t: 0.0,
            wait: 0.0,
            dir: [1.0, 0.0, 0.0],
        };
        life.update_bud(STEP, 1.0);
        assert!(life.bud_grow > 0.0);
        life.bud.t = 2.6;
        life.update_bud(0.1, 1.0);
        assert!(life.bud_pinch > 0.0);
        life.bud.t = 2.5 + 2.0 + 2.0 + 5.0 + 3.5 + 0.1;
        life.update_bud(STEP, 1.0);
        assert!(life.bud_clear > 0.0);
        assert_eq!(life.bud.t, -1.0);
    }

    #[test]
    fn springs_converge_to_the_target() {
        let mut life = Life::new(5);
        life.params.pressure = 1.7;
        for _ in 0..600 {
            life.ease(STEP);
        }
        assert!((life.eased.pressure - 1.7).abs() < 1e-3);
    }

    #[test]
    fn music_drives_the_swell_independently_of_breathing() {
        let mut life = Life::new(11);
        life.eased.breathe = 0.0; // no breath pulses: the swell is the music alone
        life.update_pulses(STEP, 1.0);
        assert_eq!(life.pulse_amp, 0.0);

        life.set_audio(0.0, 1.0);
        life.update_pulses(STEP, 1.0);
        assert!(life.pulse_amp > 0.0);
        assert!(life.pulse_rate > 0.0, "a kick attack pushes outward");

        life.set_audio(0.0, 0.0);
        life.update_pulses(STEP, 1.0);
        assert!(life.pulse_rate < 0.0, "the release pulls inward");

        life.set_audio(1.0, 0.0);
        life.update_pulses(STEP, 1.0);
        assert!(life.pulse_amp > 0.0);
        assert!(life.pulse_rate > 0.0, "a bass attack pushes outward");

        // Out-of-range and non-finite input cannot poison the controls.
        life.set_audio(f32::NAN, 5.0);
        life.update_pulses(STEP, 1.0);
        assert!(life.pulse_amp.is_finite());
        assert!(life.pulse_amp >= 0.0);
    }
}
