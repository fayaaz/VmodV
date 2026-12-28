//! Ocean2 — cinematic open water with wind-driven rain and crest foam.
//!
//! The dynamic water baseline is the shared MIT WaveSim port of
//! jeantimex/threejs-water and Evan Wallace's WebGL Water. Ocean2 layers
//! directional deep-water swell with domain-warped, multi-octave surface detail.
//! Rain falls through a deterministic fixed-step model, strikes the local
//! surface, and feeds the propagating WaveSim height field; foam follows the
//! surface and collects around breaking crests.
//!
//! The CPU sampler and GPU shader share the swell, field coordinates, and
//! capillary detail. The model is deterministic and unit-testable without a GPU.

#![forbid(unsafe_code)]

use crate::point10::audio_bridge::{AudioBridge, P10Audio};
use crate::point10::shared::random::seeded_rand;
use crate::point10::shared::water_wave::{WAVE_RES, WaveSim, create_wave_texture, wave_sampler};
use crate::point10::{
    FULLSCREEN_TRIANGLE_WGSL, FULLSCREEN_UV_WGSL, Point10Scene, SceneContext, SceneMeta, SceneProp,
    UnitQuad, frame_dt, read_scene_props, scene_props_with_levers,
};
use std::f32::consts::PI;

pub const NAME: &str = "Ocean2";
pub const PARTICLE_COUNT: usize = 1536;
pub const MAX_RIPPLES: usize = 16;
const WAVE_RESOLUTION: u32 = WAVE_RES;
const MAX_IMPACTS_PER_STEP: usize = 12;
const FIXED_STEP: f32 = 1.0 / 60.0;
const MAX_SUBSTEPS: usize = 4;
const RAIN: f32 = 0.0;
const FOAM: f32 = 1.0;
const SPRAY: f32 = 2.0;
const SNOW: f32 = 3.0;
const CAMERA_SPEED: f32 = 8.5;
const SKIP_BASE_RATE: f32 = 0.52;
const SKIP_PHASE_DRIFT_RATE: f32 = 0.16;
const SKIP_SECONDARY_RATE: f32 = 0.27;
const DOMAIN_MIN: [f32; 2] = [-24.0, -52.0];
const DOMAIN_SIZE: [f32; 2] = [48.0, 56.0];

/// Controls shared by the CPU simulation and the GPU water pass.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct OceanSettings {
    pub swell_height: f32,
    pub swell_speed: f32,
    pub choppiness: f32,
    pub ripple_strength: f32,
    pub capillary: f32,
    pub wind: f32,
    pub turbulence: f32,
    pub buoyancy: f32,
    pub drag: f32,
    pub gravity: f32,
    pub spray: f32,
    pub foam: f32,
    pub particle_size: f32,
    pub clarity: f32,
    pub dof: f32,
    pub antialias: f32,
    pub energy: f32,
    pub beat: f32,
}

impl Default for OceanSettings {
    fn default() -> Self {
        Self {
            swell_height: 1.0,
            swell_speed: 1.0,
            choppiness: 0.65,
            ripple_strength: 1.0,
            capillary: 0.35,
            wind: 0.35,
            turbulence: 0.45,
            buoyancy: 24.0,
            drag: 2.4,
            gravity: 9.81,
            spray: 0.7,
            foam: 0.75,
            particle_size: 0.085,
            clarity: 0.8,
            dof: 0.35,
            antialias: 1.0,
            energy: 0.0,
            beat: 0.0,
        }
    }
}

/// Metadata for one recent impact. The propagating state lives in WaveSim.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Ripple {
    pub x: f32,
    pub z: f32,
    pub age: f32,
    pub strength: f32,
}

/// Height, slope, and vertical velocity at a point on the simulated surface.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct WaterSample {
    pub height: f32,
    pub gradient: [f32; 2],
    pub vertical_velocity: f32,
}

/// Persistent state for one droplet or foam fleck.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Particle {
    pub position: [f32; 3],
    pub velocity: [f32; 3],
    pub age: f32,
    pub lifetime: f32,
    pub seed: f32,
    /// 0 = rain, 1 = foam, 2 = breaking-crest spray, 3 = marine snow.
    pub kind: f32,
    pub size: f32,
}

impl Default for Particle {
    fn default() -> Self {
        Self {
            position: [0.0; 3],
            velocity: [0.0; 3],
            age: 0.0,
            lifetime: 1.0,
            seed: 0.0,
            kind: RAIN,
            size: 1.0,
        }
    }
}

#[derive(Clone, Copy)]
struct DirectionalWave {
    direction: [f32; 2],
    wavelength: f32,
    amplitude: f32,
    implicit_crest: bool,
}

// Original deep-water swell layering. Each component uses the deep-water
// dispersion relation omega = sqrt(g * k), with a small second harmonic for
// crest sharpening rather than a repeated noise pattern.
const TROCHOID_INDICES: [usize; 10] = [0, 1, 2, 3, 4, 5, 6, 7, 8, 9];

const SWELL_WAVES: [DirectionalWave; 10] = [
    DirectionalWave {
        direction: [0.2, 1.0],
        wavelength: 32.0,
        amplitude: 0.75,
        implicit_crest: true,
    },
    DirectionalWave {
        direction: [-0.42, 1.0],
        wavelength: 24.0,
        amplitude: 0.32,
        implicit_crest: false,
    },
    DirectionalWave {
        direction: [0.62, 0.78],
        wavelength: 18.0,
        amplitude: 0.16,
        implicit_crest: true,
    },
    DirectionalWave {
        direction: [-0.75, 0.66],
        wavelength: 14.0,
        amplitude: 0.11,
        implicit_crest: false,
    },
    DirectionalWave {
        direction: [0.95, -0.31],
        wavelength: 10.0,
        amplitude: 0.08,
        implicit_crest: true,
    },
    DirectionalWave {
        direction: [-0.25, -0.97],
        wavelength: 7.5,
        amplitude: 0.06,
        implicit_crest: false,
    },
    DirectionalWave {
        direction: [0.36, 0.93],
        wavelength: 5.5,
        amplitude: 0.045,
        implicit_crest: true,
    },
    DirectionalWave {
        direction: [-0.88, 0.47],
        wavelength: 4.2,
        amplitude: 0.035,
        implicit_crest: false,
    },
    DirectionalWave {
        direction: [0.72, -0.69],
        wavelength: 3.2,
        amplitude: 0.025,
        implicit_crest: true,
    },
    DirectionalWave {
        direction: [-0.55, -0.84],
        wavelength: 2.5,
        amplitude: 0.02,
        implicit_crest: false,
    },
];

/// The deterministic, fixed-step ocean particle and impact-field model.
pub struct OceanSimulation {
    particles: Vec<Particle>,
    wave: WaveSim,
    ripples: [Ripple; MAX_RIPPLES],
    ripple_cursor: usize,
    ripple_clock: f32,
    accumulator: f32,
    frame: u32,
    time: f32,
    settings: OceanSettings,
    beat_latched: bool,
}

impl OceanSimulation {
    pub fn new(count: usize) -> Self {
        Self::with_wave_resolution(count, WAVE_RESOLUTION)
    }

    pub fn with_wave_resolution(count: usize, resolution: u32) -> Self {
        let mut simulation = Self {
            particles: vec![Particle::default(); count],
            wave: WaveSim::new(resolution),
            ripples: [Ripple::default(); MAX_RIPPLES],
            ripple_cursor: 0,
            ripple_clock: 0.0,
            accumulator: 0.0,
            frame: 0,
            time: 0.0,
            settings: OceanSettings::default(),
            beat_latched: false,
        };
        for index in 0..count {
            simulation.respawn(index, true);
        }
        simulation
    }

    pub fn particles(&self) -> &[Particle] {
        &self.particles
    }

    pub fn wave(&self) -> &WaveSim {
        &self.wave
    }

    pub fn ripples(&self) -> &[Ripple; MAX_RIPPLES] {
        &self.ripples
    }

    pub fn settings(&self) -> &OceanSettings {
        &self.settings
    }

    pub fn settings_mut(&mut self) -> &mut OceanSettings {
        &mut self.settings
    }

    pub fn time(&self) -> f32 {
        self.time
    }

    pub fn sample(&self, x: f32, z: f32) -> WaterSample {
        let swell = swell_sample(x, z, self.time, &self.settings);
        let ripple_strength = self.settings.ripple_strength;
        let epsilon = 0.05;
        let field_gradient = [
            (self.field_height(x + epsilon, z) - self.field_height(x - epsilon, z))
                / (2.0 * epsilon),
            (self.field_height(x, z + epsilon) - self.field_height(x, z - epsilon))
                / (2.0 * epsilon),
        ];
        let capillary =
            capillary_gradient(x, z, self.time, &self.settings).map(|value| value * 2.2);
        WaterSample {
            height: swell.height
                + self.field_height(x, z) * ripple_strength
                + geometric_detail(x, z, self.time, &self.settings),
            gradient: [
                swell.gradient[0] + field_gradient[0] * ripple_strength + capillary[0],
                swell.gradient[1] + field_gradient[1] * ripple_strength + capillary[1],
            ],
            vertical_velocity: swell.vertical_velocity
                + self.field_velocity(x, z) * ripple_strength,
        }
    }

    fn field_height(&self, x: f32, z: f32) -> f32 {
        self.field_sample(x, z)[0]
    }

    fn field_velocity(&self, x: f32, z: f32) -> f32 {
        self.field_sample(x, z)[1]
    }

    /// Bilinear field sampling matching the GPU's repeat-u/clamp-v sampler.
    /// The patch follows the camera so forward travel never runs off the
    /// simulated water or leaves a clamped edge in front of the lens.
    fn field_sample(&self, x: f32, z: f32) -> [f32; 2] {
        let uv = field_uv(x, z, self.time);
        let resolution = self.wave.res();
        let res_i = resolution as i32;
        let px = uv[0] * resolution as f32 - 0.5;
        let py = uv[1] * resolution as f32 - 0.5;
        let x_floor = px.floor();
        let y_floor = py.floor();
        let tx = px - x_floor;
        let ty = py - y_floor;
        let x0 = x_floor as i32;
        let y0 = y_floor as i32;

        let samples = [
            (
                x0.rem_euclid(res_i) as u32,
                y0.clamp(0, res_i - 1) as u32,
                (1.0 - tx) * (1.0 - ty),
            ),
            (
                (x0 + 1).rem_euclid(res_i) as u32,
                y0.clamp(0, res_i - 1) as u32,
                tx * (1.0 - ty),
            ),
            (
                x0.rem_euclid(res_i) as u32,
                (y0 + 1).clamp(0, res_i - 1) as u32,
                (1.0 - tx) * ty,
            ),
            (
                (x0 + 1).rem_euclid(res_i) as u32,
                (y0 + 1).clamp(0, res_i - 1) as u32,
                tx * ty,
            ),
        ];
        let mut result = [0.0; 2];
        for (sx, sy, weight) in samples {
            result[0] += self.wave.height(sx, sy) * weight;
            result[1] += self.wave.velocity(sx, sy) * weight;
        }
        result
    }

    /// Advance with a bounded fixed-step accumulator.
    pub fn advance(&mut self, dt: f32) {
        let dt = if dt.is_finite() { dt.max(0.0) } else { 0.0 };
        self.accumulator += dt;
        let mut steps = 0;
        while self.accumulator >= FIXED_STEP && steps < MAX_SUBSTEPS {
            self.step(FIXED_STEP);
            self.accumulator -= FIXED_STEP;
            steps += 1;
        }
        if steps == MAX_SUBSTEPS {
            self.accumulator = 0.0;
        }
    }

    /// Advance one physics and wave-propagation step.
    pub fn step(&mut self, dt: f32) {
        let dt = if dt.is_finite() {
            dt.clamp(0.0, FIXED_STEP)
        } else {
            0.0
        };
        if dt <= 0.0 {
            return;
        }

        self.time += dt;
        self.frame = self.frame.wrapping_add(1);
        self.ripple_clock += dt;
        for ripple in &mut self.ripples {
            ripple.age += dt;
            if ripple.age > 3.0 {
                ripple.strength = 0.0;
            }
        }

        self.wave.step();
        let settings = self.settings;
        let current = surface_current(self.time, settings.wind);
        let mut impacts = 0;
        for index in 0..self.particles.len() {
            let mut particle = self.particles[index];
            particle.age += dt;
            if particle.age >= particle.lifetime || outside_domain(&particle.position, self.time) {
                self.respawn(index, false);
                continue;
            }

            let before = self.sample(particle.position[0], particle.position[2]);
            let depth = before.height - particle.position[1];
            let submerged = smoothstep(-0.08, 0.22, depth);
            let air = 1.0 - submerged;
            let seed_phase = particle.seed * PI * 2.0;
            let is_rain = particle.kind == RAIN;
            let turbulence = settings.turbulence
                * if is_rain {
                    0.08 * air
                } else {
                    0.25 + air * 0.75
                };
            let wave_force = if is_rain {
                0.0
            } else {
                settings.buoyancy * 0.035 * submerged
            };

            let wind_accel = if is_rain { 0.12 } else { 0.3 + settings.energy };
            let cross_wind = if is_rain { 0.08 } else { 0.18 };
            let vertical_wave = if is_rain { 0.08 } else { 0.35 };
            let turbulence_scale = if is_rain { 0.08 } else { 1.0 };
            let mut acceleration = [
                settings.wind * wind_accel
                    + before.gradient[0] * wave_force
                    + (particle.position[2] * 1.37 + self.time * 1.1 + seed_phase).sin()
                        * turbulence
                    + (particle.position[2] * 3.1 - self.time * 1.7 + seed_phase).cos()
                        * turbulence
                        * 0.35
                        * turbulence_scale,
                -settings.gravity * air
                    + settings.buoyancy * depth.max(0.0) * submerged
                    + before.vertical_velocity * vertical_wave * submerged
                    + (particle.position[0] * 1.9
                        + particle.position[2] * 1.3
                        + self.time * 1.7
                        + seed_phase)
                        .sin()
                        * turbulence
                        * 0.32
                        * turbulence_scale
                        * air,
                settings.wind * cross_wind
                    + before.gradient[1] * wave_force
                    + (particle.position[0] * 1.21 - self.time * 0.9 + seed_phase * 1.7).cos()
                        * turbulence
                    + (particle.position[0] * 2.7 + self.time * 1.3 + seed_phase).sin()
                        * turbulence
                        * 0.35
                        * turbulence_scale,
            ];

            if particle.kind == SNOW {
                // Marine snow is neutrally buoyant, unlike spray. Keep it
                // suspended at its spawned depth instead of letting the
                // breaker buoyancy vacuum every fleck to the surface.
                acceleration[0] = current[0] * 0.04 + (self.time * 0.37 + seed_phase).sin() * 0.012;
                acceleration[1] = (self.time * 0.23 + seed_phase * 1.7).sin() * 0.018;
                acceleration[2] =
                    current[1] * 0.04 + (self.time * 0.31 + seed_phase * 0.6).cos() * 0.012;
            }

            if particle.kind == FOAM {
                acceleration[1] += (before.height + 0.025 - particle.position[1]) * 18.0;
                acceleration[0] +=
                    before.gradient[0] * 2.0 + before.vertical_velocity * 0.08 + current[0] * 0.85;
                acceleration[2] += before.gradient[1] * 2.0 + current[1] * 0.85;
            }

            for axis in 0..3 {
                particle.velocity[axis] += acceleration[axis] * dt;
                let drag_scale = if is_rain {
                    0.08 + submerged * 0.92
                } else {
                    0.18 + submerged * 0.82
                };
                let damping = (-settings.drag * dt * drag_scale).exp();
                particle.velocity[axis] *= damping;
                particle.position[axis] += particle.velocity[axis] * dt;
            }

            let after = self.sample(particle.position[0], particle.position[2]);
            let after_depth = after.height - particle.position[1];
            if is_rain && depth < 0.0 && after_depth >= 0.0 && particle.velocity[1] < 0.0 {
                let impact = (-particle.velocity[1] * 0.08).clamp(0.025, 0.55);
                if impacts < MAX_IMPACTS_PER_STEP {
                    self.add_ripple(particle.position[0], particle.position[2], impact);
                    impacts += 1;
                }
                self.respawn(index, false);
                continue;
            }

            if particle.kind == FOAM {
                let follow = 1.0 - (-dt * 7.0).exp();
                particle.position[1] += (after.height + 0.025 - particle.position[1]) * follow;
                particle.velocity[1] = particle.velocity[1] * 0.82 + after.vertical_velocity * 0.08;
            }

            self.particles[index] = particle;
        }

        let interval = if settings.energy > 0.55 { 0.16 } else { 0.34 };
        if self.ripple_clock >= interval {
            self.ripple_clock = 0.0;
            let lane = self.frame as i32;
            let camera = camera_position(self.time);
            let x = camera[0] + (seeded_rand(lane, 91) - 0.5) * 44.0;
            let z = camera[2] - 48.0 + seeded_rand(lane, 92) * 54.0;
            let strength = 0.035 + settings.energy * 0.12 + settings.beat * 0.08;
            self.add_ripple(x, z, strength);
        }

        if settings.beat > 0.65 && !self.beat_latched {
            let lane = self.frame as i32;
            let camera = camera_position(self.time);
            self.add_ripple(
                camera[0] + (seeded_rand(lane, 93) - 0.5) * 38.0,
                camera[2] - 44.0 + seeded_rand(lane, 94) * 48.0,
                0.22 + settings.energy * 0.2,
            );
            self.beat_latched = true;
        } else if settings.beat < 0.2 {
            self.beat_latched = false;
        }
    }

    fn add_ripple(&mut self, x: f32, z: f32, strength: f32) {
        let strength = if strength.is_finite() {
            strength.max(0.0)
        } else {
            0.0
        };
        let ripple = &mut self.ripples[self.ripple_cursor];
        *ripple = Ripple {
            x,
            z,
            age: 0.0,
            strength,
        };
        self.ripple_cursor = (self.ripple_cursor + 1) % MAX_RIPPLES;

        let uv = field_uv(x, z, self.time);
        if (0.0..1.0).contains(&uv[0]) && (0.0..1.0).contains(&uv[1]) {
            let radius = 0.025 + strength.clamp(0.0, 1.0) * 0.02;
            self.wave.drop(
                uv[0],
                uv[1],
                strength * 0.12 * self.settings.ripple_strength,
                radius,
            );
        }
    }

    fn respawn(&mut self, index: usize, initial: bool) {
        let frame = self.frame as i32;
        let random = [
            seeded_rand(index as i32, frame.wrapping_mul(31).wrapping_add(1)),
            seeded_rand(index as i32, frame.wrapping_mul(31).wrapping_add(2)),
            seeded_rand(index as i32, frame.wrapping_mul(31).wrapping_add(3)),
            seeded_rand(index as i32, frame.wrapping_mul(31).wrapping_add(4)),
            seeded_rand(index as i32, frame.wrapping_mul(31).wrapping_add(5)),
            seeded_rand(index as i32, frame.wrapping_mul(31).wrapping_add(6)),
            seeded_rand(index as i32, frame.wrapping_mul(31).wrapping_add(7)),
            seeded_rand(index as i32, frame.wrapping_mul(31).wrapping_add(8)),
        ];
        let settings = self.settings;
        let camera = camera_position(self.time);
        let x = camera[0] + (random[0] - 0.5) * 48.0;
        let z = camera[2] - 52.0 + random[1] * 60.0;
        let surface = self.sample(x, z);
        let current = surface_current(self.time, settings.wind);
        let breaking = breaking_face_sample(x, z, self.time, &settings);
        let spray_chance =
            (settings.spray * breaking * (1.8 + settings.beat * 0.45)).clamp(0.0, 0.92);
        // Keep the marine-snow population sparse. Submerged spray remains
        // untouched here because it supplies the underwater bubble trails.
        let kind = if random[2] > 0.88 {
            SNOW
        } else if random[2] < spray_chance {
            SPRAY
        } else if random[2] < spray_chance + settings.foam.clamp(0.0, 1.0) * 0.30 {
            FOAM
        } else {
            RAIN
        };
        if kind == SNOW {
            // A separate, slow population lives below the surface. It is
            // invisible from above and gives long dives depth without
            // turning the water into a screen-space particle overlay.
            let lifetime = 5.0 + random[3] * 7.0;
            self.particles[index] = Particle {
                position: [x, surface.height - 0.35 - random[4] * 5.5, z],
                velocity: [
                    current[0] * 0.18 + (random[6] - 0.5) * 0.08,
                    0.08 + random[5] * 0.16,
                    current[1] * 0.18 + (random[7] - 0.5) * 0.08,
                ],
                age: if initial { random[3] * lifetime } else { 0.0 },
                lifetime,
                seed: random[4],
                kind,
                size: 0.35 + random[5] * 0.65,
            };
        } else if kind == SPRAY {
            // A hard breaker throws a fan, not a vertical column of dots.
            // Prefer nearby breaking crests so the fast skimming camera does
            // not leave every plume behind before it becomes visible.
            let mut plume_x = x;
            let mut plume_z = z;
            let mut plume_surface = surface;
            let mut plume_breaking = breaking;
            for attempt in 0..3 {
                let lane = attempt as f32;
                let candidate_x = camera[0] + (random[0] - 0.5) * 32.0 + lane * 4.0;
                let candidate_z = camera[2] - 8.0 - random[1] * 36.0 - lane * 7.0;
                let candidate_surface = self.sample(candidate_x, candidate_z);
                let candidate_breaking =
                    breaking_face_sample(candidate_x, candidate_z, self.time, &settings);
                if candidate_breaking > 0.12 {
                    plume_x = candidate_x;
                    plume_z = candidate_z;
                    plume_surface = candidate_surface;
                    plume_breaking = candidate_breaking;
                    break;
                }
            }
            let lifetime = 1.35 + random[3] * 2.1;
            let direction = normalized_direction(SWELL_WAVES[0].direction);
            let side = [-direction[1], direction[0]];
            let fan = (random[6] - 0.5) * 2.4;
            let lift = (2.2 + plume_breaking * 8.5) * (0.65 + settings.spray * 0.55)
                + settings.energy * 1.1
                + settings.beat * 1.5;
            self.particles[index] = Particle {
                position: [plume_x, plume_surface.height + 0.06, plume_z],
                velocity: [
                    current[0] * 0.65 + direction[0] * lift * 0.48 + side[0] * fan,
                    lift * (0.85 + random[5] * 0.35),
                    current[1] * 0.65 + direction[1] * lift * 0.48 + side[1] * fan,
                ],
                age: if initial { random[3] * lifetime } else { 0.0 },
                lifetime,
                seed: random[4],
                kind,
                size: 1.0 + random[5] * 1.8,
            };
        } else if kind == FOAM {
            let lifetime = 4.0 + random[3] * 6.0;
            self.particles[index] = Particle {
                position: [x, surface.height + 0.025, z],
                velocity: [
                    (random[6] - 0.5) * 0.35 + current[0] * 0.85,
                    surface.vertical_velocity * 0.08,
                    (random[7] - 0.5) * 0.35 + current[1] * 0.85,
                ],
                age: if initial { random[3] * lifetime } else { 0.0 },
                lifetime,
                seed: random[4],
                kind,
                size: 0.55 + random[5] * 1.1,
            };
        } else {
            let fall_speed = (7.0 + random[5] * 8.0) * (0.65 + settings.spray * 0.35)
                + settings.energy * 3.0
                + settings.beat * 1.5;
            let height = if initial {
                0.8 + random[4] * 13.0
            } else {
                8.0 + random[4] * 7.0
            };
            self.particles[index] = Particle {
                position: [x, surface.height + height, z],
                velocity: [
                    settings.wind * (0.8 + random[6] * 0.8) + (random[6] - 0.5) * 0.25,
                    -fall_speed,
                    settings.wind * 0.25 + (random[7] - 0.5) * 0.25,
                ],
                age: 0.0,
                lifetime: 3.0 + random[3] * 2.0,
                seed: random[4],
                kind,
                size: 0.55 + random[5] * 1.1,
            };
        }
    }
}

/// Vertical offset of a low ballistic skip. The lens spends part of every
/// cycle above the surface and part below it, rather than following the old
/// slow dive envelope.
fn camera_skip_offset(time: f32) -> f32 {
    let t = time.max(0.0);
    let phase = t * SKIP_BASE_RATE + 0.42 * (t * SKIP_PHASE_DRIFT_RATE).sin();
    0.08 + 0.95 * phase.sin() + 0.28 * (t * SKIP_SECONDARY_RATE + 0.4).sin()
}

/// Camera XZ is independent of height so the WaveSim patch can follow the
/// lens without recursively evaluating the surface to find the lens.
fn camera_frame_xz(time: f32) -> [f32; 2] {
    let t = time.max(0.0);
    let direction = normalized_direction([-0.42, -1.0]);
    [
        direction[0] * t * CAMERA_SPEED,
        12.0 + direction[1] * t * CAMERA_SPEED,
    ]
}

/// CPU counterpart of the WGSL camera rig. Z is deliberately monotonic and
/// fast. The CPU follows the full geometric detail; the GPU additionally
/// includes the ripple field through `surface_height`, which is also the
/// surface used by the submersion test.
fn camera_position(time: f32) -> [f32; 3] {
    let t = time.max(0.0);
    let frame = camera_frame_xz(t);
    let settings = OceanSettings::default();
    let surface = swell_sample(frame[0], frame[1], t, &settings).height
        + geometric_detail(frame[0], frame[1], t, &settings);
    [frame[0], surface + camera_skip_offset(t), frame[1]]
}

fn field_uv(x: f32, z: f32, time: f32) -> [f32; 2] {
    let camera = camera_frame_xz(time);
    [
        (x - camera[0] - DOMAIN_MIN[0]) / DOMAIN_SIZE[0],
        (z - camera[1] - DOMAIN_MIN[1]) / DOMAIN_SIZE[1],
    ]
}

fn outside_domain(position: &[f32; 3], time: f32) -> bool {
    if !position.iter().all(|value| value.is_finite()) {
        return true;
    }
    let camera = camera_position(time);
    (position[0] - camera[0]).abs() > 30.0
        || position[2] < camera[2] - 58.0
        || position[2] > camera[2] + 18.0
        || !(-6.0..32.0).contains(&position[1])
}

fn smoothstep(edge0: f32, edge1: f32, value: f32) -> f32 {
    let t = ((value - edge0) / (edge1 - edge0)).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

fn normalized_direction(direction: [f32; 2]) -> [f32; 2] {
    let length = (direction[0] * direction[0] + direction[1] * direction[1]).sqrt();
    [direction[0] / length, direction[1] / length]
}

#[derive(Clone, Copy, Debug, Default)]
struct TrochoidSample {
    water: WaterSample,
    breaking: f32,
}

/// Eulerian sample of a trochoidal sea. Horizontal displacement is inverted
/// with a safeguarded Newton solve, as in WateryJS's MIT open-sea model; the
/// resulting Lagrangian tangents provide both the normal and crest compression.
fn trochoidal_sample(x: f32, z: f32, time: f32, settings: &OceanSettings) -> TrochoidSample {
    let mut label = [x, z];
    for _ in 0..3 {
        let mut dx = 0.0;
        let mut dz = 0.0;
        let mut axx = 1.0;
        let mut azz = 1.0;
        let mut axz = 0.0;
        for (component, index) in TROCHOID_INDICES.iter().enumerate() {
            let wave = SWELL_WAVES[*index];
            let direction = normalized_direction(wave.direction);
            let k = 2.0 * PI / wave.wavelength;
            let omega = (settings.gravity.max(0.0) * k).sqrt() * settings.swell_speed.max(0.0);
            let phase = (direction[0] * label[0] + direction[1] * label[1]) * k - time * omega
                + component as f32 * 2.399963;
            let amplitude = wave.amplitude
                * settings.swell_height
                * (1.0 + settings.energy.clamp(0.0, 1.0) * 0.35);
            let chop = if wave.implicit_crest { 1.0 } else { 0.65 };
            let q = (chop * (0.25 + settings.choppiness.max(0.0))).clamp(0.0, 0.98);
            let sine = phase.sin();
            let cosine = phase.cos();
            dx -= q * amplitude * direction[0] * sine;
            dz -= q * amplitude * direction[1] * sine;
            let f = -q * amplitude * k * cosine;
            axx += f * direction[0] * direction[0];
            azz += f * direction[1] * direction[1];
            axz += f * direction[0] * direction[1];
        }
        let rx = label[0] + dx - x;
        let rz = label[1] + dz - z;
        let determinant = axx * azz - axz * axz;
        if determinant > 1e-5 {
            let step_x = ((azz * rx - axz * rz) / determinant).clamp(-1.5, 1.5);
            let step_z = ((axx * rz - axz * rx) / determinant).clamp(-1.5, 1.5);
            label[0] -= step_x;
            label[1] -= step_z;
        } else {
            label[0] -= rx.clamp(-1.5, 1.5);
            label[1] -= rz.clamp(-1.5, 1.5);
        }
    }

    let mut water = WaterSample::default();
    let mut hx = 0.0;
    let mut hz = 0.0;
    let mut jxx = 0.0;
    let mut jzz = 0.0;
    let mut jxz = 0.0;
    for (component, index) in TROCHOID_INDICES.iter().enumerate() {
        let wave = SWELL_WAVES[*index];
        let direction = normalized_direction(wave.direction);
        let k = 2.0 * PI / wave.wavelength;
        let omega = (settings.gravity.max(0.0) * k).sqrt() * settings.swell_speed.max(0.0);
        let phase = (direction[0] * label[0] + direction[1] * label[1]) * k - time * omega
            + component as f32 * 2.399963;
        let amplitude =
            wave.amplitude * settings.swell_height * (1.0 + settings.energy.clamp(0.0, 1.0) * 0.35);
        let chop = if wave.implicit_crest { 1.0 } else { 0.65 };
        let q = (chop * (0.25 + settings.choppiness.max(0.0))).clamp(0.0, 0.98);
        let sine = phase.sin();
        let cosine = phase.cos();
        water.height += amplitude * cosine;
        water.vertical_velocity += amplitude * omega * sine;
        hx -= amplitude * k * direction[0] * sine;
        hz -= amplitude * k * direction[1] * sine;
        let f = -q * amplitude * k * cosine;
        jxx += f * direction[0] * direction[0];
        jzz += f * direction[1] * direction[1];
        jxz += f * direction[0] * direction[1];
    }
    let ax = 1.0 + jxx;
    let az = 1.0 + jzz;
    let nx = hz * jxz - az * hx;
    let ny = az * ax - jxz * jxz;
    let nz = jxz * hx - hz * ax;
    let length = (nx * nx + ny * ny + nz * nz).sqrt().max(1e-5);
    let normal = [nx / length, ny / length, nz / length];
    if normal[1].abs() > 1e-4 {
        water.gradient = [-normal[0] / normal[1], -normal[2] / normal[1]];
    } else {
        water.gradient = [hx, hz];
    }
    let jacobian = ax * az - jxz * jxz;
    // Whitecaps need a steep crest, not just a fortunate Newton iterate.
    // Combine Lagrangian compression with the actual surface slope so the
    // CPU spray emitter and the GPU foam see the same localized breakers.
    let slope_break = smoothstep(
        0.26,
        0.55,
        (normal[0] * normal[0] + normal[2] * normal[2]).sqrt(),
    );
    let crest_break = smoothstep(0.28, 0.78, water.height / settings.swell_height.max(0.05));
    let compression_break = 1.0 - smoothstep(0.72, 0.96, jacobian);
    let breaking =
        ((slope_break * 0.75 + compression_break * 0.65) * crest_break * 1.5).clamp(0.0, 1.0);
    TrochoidSample { water, breaking }
}

fn swell_sample(x: f32, z: f32, time: f32, settings: &OceanSettings) -> WaterSample {
    trochoidal_sample(x, z, time, settings).water
}

/// CPU version of the leading-face mask, used to emit spray only where a
/// crest is actually steep enough to break.
fn breaking_face_sample(x: f32, z: f32, time: f32, settings: &OceanSettings) -> f32 {
    trochoidal_sample(x, z, time, settings).breaking
}

fn fract(value: f32) -> f32 {
    value - value.floor()
}

fn mix_f32(a: f32, b: f32, t: f32) -> f32 {
    a + (b - a) * t
}

fn hash21(p: [f32; 2]) -> f32 {
    fract((p[0] * 127.1 + p[1] * 311.7).sin() * 43_758.547)
}

fn noise2(p: [f32; 2]) -> f32 {
    let i = [p[0].floor(), p[1].floor()];
    let f = [fract(p[0]), fract(p[1])];
    let s = [
        f[0] * f[0] * (3.0 - 2.0 * f[0]),
        f[1] * f[1] * (3.0 - 2.0 * f[1]),
    ];
    let a = hash21(i);
    let b = hash21([i[0] + 1.0, i[1]]);
    let c = hash21([i[0], i[1] + 1.0]);
    let d = hash21([i[0] + 1.0, i[1] + 1.0]);
    -1.0 + 2.0 * mix_f32(mix_f32(a, b, s[0]), mix_f32(c, d, s[0]), s[1])
}

/// Small-scale height that participates in ray intersections and silhouettes.
/// This is geometry, rather than a normal-map film laid over smooth swell.
fn geometric_detail(x: f32, z: f32, time: f32, settings: &OceanSettings) -> f32 {
    let flow = surface_current(time, settings.wind);
    let axis = normalized_direction([0.20, 1.0]);
    let cross = [-axis[1], axis[0]];
    let px = x + flow[0] * 0.65;
    let pz = z + flow[1] * 0.65;
    let q = [
        (px * axis[0] + pz * axis[1]) * 0.55,
        (px * cross[0] + pz * cross[1]) * 1.8,
    ];
    let warp = noise2([q[0] * 0.31 + time * 0.07, q[1] * 0.31 - time * 0.05]);
    let broad = noise2([
        q[0] * 0.72 + warp * 0.85 + 4.1,
        q[1] * 0.72 - warp * 0.65 - 2.7,
    ]);
    let fine = noise2([
        q[0] * 2.1 - warp * 0.4 + 13.1,
        q[1] * 2.1 + warp * 0.5 - 7.2,
    ]);
    let ridge = 1.0 - fine.abs();
    let amplitude = (0.025 + settings.capillary * 0.22)
        * (0.75 + settings.wind * 0.18)
        * (1.0 + settings.energy.clamp(0.0, 1.0) * 0.20);
    (broad * 0.45 + fine * 0.65 + (ridge - 0.5) * 0.35) * amplitude
}

/// Renewable surface advection shared by texture detail and foam physics.
/// Steady drift prevents a repeating film, while the independent oscillation
/// bands keep the surface changing even when the wind control is zero.
fn surface_current(time: f32, wind: f32) -> [f32; 2] {
    let time = time.max(0.0);
    let wind = wind.max(0.0);
    [
        time * (0.035 + wind * 0.22) + (time * 0.37).sin() * 0.65 + (time * 0.13).sin() * 0.35,
        time * (0.021 + wind * 0.07) + (time * 0.29).sin() * 0.55 + (time * 0.17).sin() * 0.25,
    ]
}

fn capillary_gradient(x: f32, z: f32, time: f32, settings: &OceanSettings) -> [f32; 2] {
    let e = 0.055;
    let raw = [
        (geometric_detail(x + e, z, time, settings) - geometric_detail(x - e, z, time, settings))
            / (2.0 * e),
        (geometric_detail(x, z + e, time, settings) - geometric_detail(x, z - e, time, settings))
            / (2.0 * e),
    ];
    let magnitude = raw[0].hypot(raw[1]);
    let filter = 0.10 / (0.10 + magnitude);
    let camera = camera_frame_xz(time);
    let distance = (x - camera[0]).hypot(z - camera[1]);
    let visibility = 1.0 - smoothstep(18.0, 65.0, distance);
    [raw[0] * filter * visibility, raw[1] * filter * visibility]
}

const OCEAN2_PROPS: &[SceneProp] = &[
    SceneProp::float("swellHeight", "Swell Height", 1.0, 0.0, 3.0, 0.01),
    SceneProp::float("swellSpeed", "Swell Speed", 1.0, 0.0, 2.0, 0.01),
    SceneProp::float("choppiness", "Choppiness", 0.65, 0.0, 2.0, 0.01),
    SceneProp::float("rippleStrength", "Impact Ripples", 1.0, 0.0, 3.0, 0.01),
    SceneProp::float("capillary", "Capillary Detail", 0.35, 0.0, 1.0, 0.01),
    SceneProp::float("wind", "Wind", 0.35, 0.0, 3.0, 0.01),
    SceneProp::float("turbulence", "Turbulence", 0.45, 0.0, 3.0, 0.01),
    SceneProp::float("buoyancy", "Buoyancy", 24.0, 0.0, 60.0, 0.1),
    SceneProp::float("drag", "Drag", 2.4, 0.0, 8.0, 0.05),
    SceneProp::float("gravity", "Gravity", 9.81, 0.0, 20.0, 0.01),
    SceneProp::float("spray", "Spray", 0.7, 0.0, 1.0, 0.01),
    SceneProp::float("foam", "Foam", 0.75, 0.0, 1.0, 0.01),
    SceneProp::float("particleSize", "Particle Size", 0.085, 0.01, 0.3, 0.005),
    SceneProp::float("clarity", "Clarity", 0.8, 0.0, 1.0, 0.01),
    SceneProp::float("dof", "Depth of Field", 0.35, 0.0, 1.0, 0.01),
    SceneProp::float("antialias", "Antialiasing", 1.0, 0.0, 1.0, 0.01),
];

#[repr(C)]
#[derive(Clone, Copy, Debug, bytemuck::Pod, bytemuck::Zeroable)]
struct OceanUniforms {
    // xy = resolution, z = time, w = audio energy.
    frame: [f32; 4],
    // x = height, y = speed, z = choppiness, w = impact ripple strength.
    swell: [f32; 4],
    // x = wind, y = turbulence, z = foam, w = clarity.
    water: [f32; 4],
    // x = beat, y = capillary, z = gravity, w = rain intensity.
    detail: [f32; 4],
    // x = depth of field, y = antialiasing, z = focus distance, w = aperture.
    post: [f32; 4],
}

impl Default for OceanUniforms {
    fn default() -> Self {
        Self {
            frame: [1.0, 1.0, 0.0, 0.0],
            swell: [1.0, 1.0, 0.65, 1.0],
            water: [0.35, 0.45, 0.75, 0.8],
            detail: [0.0, 0.35, 9.81, 0.7],
            post: [0.35, 1.0, 3.0, 0.22],
        }
    }
}

#[repr(C)]
#[derive(Clone, Copy, Debug, bytemuck::Pod, bytemuck::Zeroable)]
struct OceanParticleInstance {
    position_kind: [f32; 4],
    color: [f32; 4],
    params: [f32; 4],
    // xyz = velocity, w = rain streak length.
    velocity_streak: [f32; 4],
}

impl OceanParticleInstance {
    fn layout() -> wgpu::VertexBufferLayout<'static> {
        const STRIDE: u64 = std::mem::size_of::<OceanParticleInstance>() as u64;
        wgpu::VertexBufferLayout {
            array_stride: STRIDE,
            step_mode: wgpu::VertexStepMode::Instance,
            attributes: &[
                wgpu::VertexAttribute {
                    format: wgpu::VertexFormat::Float32x4,
                    offset: 0,
                    shader_location: 0,
                },
                wgpu::VertexAttribute {
                    format: wgpu::VertexFormat::Float32x4,
                    offset: 16,
                    shader_location: 1,
                },
                wgpu::VertexAttribute {
                    format: wgpu::VertexFormat::Float32x4,
                    offset: 32,
                    shader_location: 4,
                },
                wgpu::VertexAttribute {
                    format: wgpu::VertexFormat::Float32x4,
                    offset: 48,
                    shader_location: 5,
                },
            ],
        }
    }
}

const OCEAN_DEPTH_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Rgba16Float;

#[repr(C)]
#[derive(Clone, Copy, Debug, bytemuck::Pod, bytemuck::Zeroable)]
struct PostUniforms {
    frame: [f32; 4],
    post: [f32; 4],
}

struct Ocean2Gpu {
    device: wgpu::Device,
    queue: wgpu::Queue,
    size: (u32, u32),
    water_pipeline: wgpu::RenderPipeline,
    particle_pipeline: wgpu::RenderPipeline,
    post_pipeline: wgpu::RenderPipeline,
    bind_group: wgpu::BindGroup,
    post_bind_group_layout: wgpu::BindGroupLayout,
    post_bind_group: wgpu::BindGroup,
    uniform_buffer: wgpu::Buffer,
    post_uniform_buffer: wgpu::Buffer,
    instance_buffer: wgpu::Buffer,
    wave_texture: wgpu::Texture,
    scene_texture: wgpu::Texture,
    scene_view: wgpu::TextureView,
    depth_texture: wgpu::Texture,
    depth_view: wgpu::TextureView,
    post_sampler: wgpu::Sampler,
    quad: UnitQuad,
    capacity: usize,
}

impl Ocean2Gpu {
    fn new(ctx: &SceneContext, capacity: usize, wave_resolution: u32) -> Self {
        let device = &ctx.device;
        let queue = &ctx.queue;
        let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("ocean2-shader"),
            source: wgpu::ShaderSource::Wgsl(
                format!("{FULLSCREEN_TRIANGLE_WGSL}\n{FULLSCREEN_UV_WGSL}\n{OCEAN2_WGSL}").into(),
            ),
        });
        let layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("ocean2-layout"),
            entries: &[
                wgpu::BindGroupLayoutEntry {
                    binding: 0,
                    visibility: wgpu::ShaderStages::VERTEX_FRAGMENT,
                    ty: wgpu::BindingType::Buffer {
                        ty: wgpu::BufferBindingType::Uniform,
                        has_dynamic_offset: false,
                        min_binding_size: None,
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 1,
                    visibility: wgpu::ShaderStages::VERTEX_FRAGMENT,
                    ty: wgpu::BindingType::Texture {
                        sample_type: wgpu::TextureSampleType::Float { filterable: true },
                        view_dimension: wgpu::TextureViewDimension::D2,
                        multisampled: false,
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 2,
                    visibility: wgpu::ShaderStages::VERTEX_FRAGMENT,
                    ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
                    count: None,
                },
            ],
        });
        let pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("ocean2-pipeline-layout"),
            bind_group_layouts: &[Some(&layout)],
            immediate_size: 0,
        });
        let water_pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("ocean2-water-pipeline"),
            layout: Some(&pipeline_layout),
            vertex: wgpu::VertexState {
                module: &shader,
                entry_point: Some("vs_main"),
                compilation_options: wgpu::PipelineCompilationOptions::default(),
                buffers: &[],
            },
            primitive: wgpu::PrimitiveState::default(),
            depth_stencil: None,
            multisample: wgpu::MultisampleState::default(),
            fragment: Some(wgpu::FragmentState {
                module: &shader,
                entry_point: Some("fs_main"),
                compilation_options: wgpu::PipelineCompilationOptions::default(),
                targets: &[
                    Some(wgpu::ColorTargetState {
                        format: ctx.target_format,
                        blend: None,
                        write_mask: wgpu::ColorWrites::ALL,
                    }),
                    Some(wgpu::ColorTargetState {
                        format: OCEAN_DEPTH_FORMAT,
                        blend: None,
                        write_mask: wgpu::ColorWrites::ALL,
                    }),
                ],
            }),
            multiview_mask: None,
            cache: None,
        });
        let particle_pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("ocean2-particle-pipeline"),
            layout: Some(&pipeline_layout),
            vertex: wgpu::VertexState {
                module: &shader,
                entry_point: Some("particle_vs_main"),
                compilation_options: wgpu::PipelineCompilationOptions::default(),
                buffers: &[
                    Some(UnitQuad::vertex_layout()),
                    Some(OceanParticleInstance::layout()),
                ],
            },
            primitive: wgpu::PrimitiveState {
                topology: wgpu::PrimitiveTopology::TriangleList,
                cull_mode: None,
                ..Default::default()
            },
            depth_stencil: None,
            multisample: wgpu::MultisampleState::default(),
            fragment: Some(wgpu::FragmentState {
                module: &shader,
                entry_point: Some("particle_fs_main"),
                compilation_options: wgpu::PipelineCompilationOptions::default(),
                targets: &[Some(wgpu::ColorTargetState {
                    format: ctx.target_format,
                    blend: Some(wgpu::BlendState::ALPHA_BLENDING),
                    write_mask: wgpu::ColorWrites::ALL,
                })],
            }),
            multiview_mask: None,
            cache: None,
        });
        let uniform_buffer = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("ocean2-uniforms"),
            size: std::mem::size_of::<OceanUniforms>() as u64,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let capacity = capacity.max(1);
        let instance_buffer = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("ocean2-particles"),
            size: (capacity * std::mem::size_of::<OceanParticleInstance>()) as u64,
            usage: wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let wave_texture = create_wave_texture(device, wave_resolution);
        let wave_view = wave_texture.create_view(&wgpu::TextureViewDescriptor::default());
        let sampler = wave_sampler(device);
        let bind_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("ocean2-bind-group"),
            layout: &layout,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: uniform_buffer.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: wgpu::BindingResource::TextureView(&wave_view),
                },
                wgpu::BindGroupEntry {
                    binding: 2,
                    resource: wgpu::BindingResource::Sampler(&sampler),
                },
            ],
        });

        let (scene_texture, scene_view, depth_texture, depth_view) =
            Self::create_targets(device, ctx.target_format, ctx.width, ctx.height);
        let post_shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("ocean2-post-shader"),
            source: wgpu::ShaderSource::Wgsl(
                format!("{FULLSCREEN_TRIANGLE_WGSL}\n{FULLSCREEN_UV_WGSL}\n{OCEAN2_POST_WGSL}")
                    .into(),
            ),
        });
        let post_bind_group_layout =
            device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
                label: Some("ocean2-post-layout"),
                entries: &[
                    wgpu::BindGroupLayoutEntry {
                        binding: 0,
                        visibility: wgpu::ShaderStages::FRAGMENT,
                        ty: wgpu::BindingType::Buffer {
                            ty: wgpu::BufferBindingType::Uniform,
                            has_dynamic_offset: false,
                            min_binding_size: None,
                        },
                        count: None,
                    },
                    wgpu::BindGroupLayoutEntry {
                        binding: 1,
                        visibility: wgpu::ShaderStages::FRAGMENT,
                        ty: wgpu::BindingType::Texture {
                            sample_type: wgpu::TextureSampleType::Float { filterable: true },
                            view_dimension: wgpu::TextureViewDimension::D2,
                            multisampled: false,
                        },
                        count: None,
                    },
                    wgpu::BindGroupLayoutEntry {
                        binding: 2,
                        visibility: wgpu::ShaderStages::FRAGMENT,
                        ty: wgpu::BindingType::Texture {
                            sample_type: wgpu::TextureSampleType::Float { filterable: true },
                            view_dimension: wgpu::TextureViewDimension::D2,
                            multisampled: false,
                        },
                        count: None,
                    },
                    wgpu::BindGroupLayoutEntry {
                        binding: 3,
                        visibility: wgpu::ShaderStages::FRAGMENT,
                        ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
                        count: None,
                    },
                ],
            });
        let post_pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("ocean2-post-pipeline-layout"),
            bind_group_layouts: &[Some(&post_bind_group_layout)],
            immediate_size: 0,
        });
        let post_pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("ocean2-post-pipeline"),
            layout: Some(&post_pipeline_layout),
            vertex: wgpu::VertexState {
                module: &post_shader,
                entry_point: Some("vs_main"),
                compilation_options: wgpu::PipelineCompilationOptions::default(),
                buffers: &[],
            },
            primitive: wgpu::PrimitiveState::default(),
            depth_stencil: None,
            multisample: wgpu::MultisampleState::default(),
            fragment: Some(wgpu::FragmentState {
                module: &post_shader,
                entry_point: Some("post_fs_main"),
                compilation_options: wgpu::PipelineCompilationOptions::default(),
                targets: &[Some(wgpu::ColorTargetState {
                    format: ctx.target_format,
                    blend: None,
                    write_mask: wgpu::ColorWrites::ALL,
                })],
            }),
            multiview_mask: None,
            cache: None,
        });
        let post_uniform_buffer = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("ocean2-post-uniforms"),
            size: std::mem::size_of::<PostUniforms>() as u64,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let post_sampler = device.create_sampler(&wgpu::SamplerDescriptor {
            label: Some("ocean2-post-sampler"),
            address_mode_u: wgpu::AddressMode::ClampToEdge,
            address_mode_v: wgpu::AddressMode::ClampToEdge,
            address_mode_w: wgpu::AddressMode::ClampToEdge,
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            mipmap_filter: wgpu::MipmapFilterMode::Nearest,
            ..Default::default()
        });
        let post_bind_group = Self::make_post_bind_group(
            device,
            &post_bind_group_layout,
            &post_uniform_buffer,
            &scene_view,
            &depth_view,
            &post_sampler,
        );
        Self {
            device: device.clone(),
            queue: queue.clone(),
            size: (ctx.width.max(1), ctx.height.max(1)),
            water_pipeline,
            particle_pipeline,
            post_pipeline,
            bind_group,
            post_bind_group_layout,
            post_bind_group,
            uniform_buffer,
            post_uniform_buffer,
            instance_buffer,
            wave_texture,
            scene_texture,
            scene_view,
            depth_texture,
            depth_view,
            post_sampler,
            quad: UnitQuad::new(device),
            capacity,
        }
    }

    fn create_targets(
        device: &wgpu::Device,
        format: wgpu::TextureFormat,
        width: u32,
        height: u32,
    ) -> (
        wgpu::Texture,
        wgpu::TextureView,
        wgpu::Texture,
        wgpu::TextureView,
    ) {
        let size = wgpu::Extent3d {
            width: width.max(1),
            height: height.max(1),
            depth_or_array_layers: 1,
        };
        let scene_texture = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("ocean2-scene-color"),
            size,
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::TEXTURE_BINDING,
            view_formats: &[],
        });
        let scene_view = scene_texture.create_view(&wgpu::TextureViewDescriptor::default());
        let depth_texture = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("ocean2-ray-depth"),
            size,
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: OCEAN_DEPTH_FORMAT,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::TEXTURE_BINDING,
            view_formats: &[],
        });
        let depth_view = depth_texture.create_view(&wgpu::TextureViewDescriptor::default());
        (scene_texture, scene_view, depth_texture, depth_view)
    }

    fn make_post_bind_group(
        device: &wgpu::Device,
        layout: &wgpu::BindGroupLayout,
        uniforms: &wgpu::Buffer,
        scene_view: &wgpu::TextureView,
        depth_view: &wgpu::TextureView,
        sampler: &wgpu::Sampler,
    ) -> wgpu::BindGroup {
        device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("ocean2-post-bind-group"),
            layout,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: uniforms.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: wgpu::BindingResource::TextureView(scene_view),
                },
                wgpu::BindGroupEntry {
                    binding: 2,
                    resource: wgpu::BindingResource::TextureView(depth_view),
                },
                wgpu::BindGroupEntry {
                    binding: 3,
                    resource: wgpu::BindingResource::Sampler(sampler),
                },
            ],
        })
    }

    fn resize(&mut self, width: u32, height: u32) {
        let size = (width.max(1), height.max(1));
        if self.size == size {
            return;
        }
        let (scene_texture, scene_view, depth_texture, depth_view) =
            Self::create_targets(&self.device, self.scene_texture.format(), size.0, size.1);
        let post_bind_group = Self::make_post_bind_group(
            &self.device,
            &self.post_bind_group_layout,
            &self.post_uniform_buffer,
            &scene_view,
            &depth_view,
            &self.post_sampler,
        );
        self.scene_texture = scene_texture;
        self.scene_view = scene_view;
        self.depth_texture = depth_texture;
        self.depth_view = depth_view;
        self.post_bind_group = post_bind_group;
        self.size = size;
    }

    fn upload(
        &self,
        uniforms: &OceanUniforms,
        instances: &[OceanParticleInstance],
        wave: &WaveSim,
    ) {
        self.queue
            .write_buffer(&self.uniform_buffer, 0, bytemuck::bytes_of(uniforms));
        let post = PostUniforms {
            frame: uniforms.frame,
            post: uniforms.post,
        };
        self.queue
            .write_buffer(&self.post_uniform_buffer, 0, bytemuck::bytes_of(&post));
        let count = instances.len().min(self.capacity);
        if count > 0 {
            self.queue.write_buffer(
                &self.instance_buffer,
                0,
                bytemuck::cast_slice(&instances[..count]),
            );
        }
        wave.upload(&self.queue, &self.wave_texture);
    }

    fn draw_scene<'pass>(&'pass self, pass: &mut wgpu::RenderPass<'pass>) {
        pass.set_pipeline(&self.water_pipeline);
        pass.set_bind_group(0, &self.bind_group, &[]);
        pass.draw(0..3, 0..1);
    }

    fn draw_particles<'pass>(&'pass self, pass: &mut wgpu::RenderPass<'pass>, instances: u32) {
        pass.set_pipeline(&self.particle_pipeline);
        pass.set_bind_group(0, &self.bind_group, &[]);
        pass.set_vertex_buffer(1, self.instance_buffer.slice(..));
        self.quad
            .draw_instanced(pass, instances.min(self.capacity as u32));
    }

    fn draw_post<'pass>(&'pass self, pass: &mut wgpu::RenderPass<'pass>) {
        pass.set_pipeline(&self.post_pipeline);
        pass.set_bind_group(0, &self.post_bind_group, &[]);
        pass.draw(0..3, 0..1);
    }
}

/// WGSL for the layered opaque water and the instanced spray/foam pass.
const OCEAN2_WGSL: &str = r#"
struct OceanUniforms {
  frame: vec4<f32>,
  swell: vec4<f32>,
  water: vec4<f32>,
  detail: vec4<f32>,
  post: vec4<f32>,
};
@group(0) @binding(0) var<uniform> u: OceanUniforms;
@group(0) @binding(1) var wave_field: texture_2d<f32>;
@group(0) @binding(2) var wave_sampler: sampler;

const PI: f32 = 3.14159265359;
const CAMERA_SPEED: f32 = 8.5;
const SKIP_BASE_RATE: f32 = 0.52;
const SKIP_PHASE_DRIFT_RATE: f32 = 0.16;
const SKIP_SECONDARY_RATE: f32 = 0.27;

fn camera_skip_offset(time: f32) -> f32 {
  let t = max(time, 0.0);
  let phase = t * SKIP_BASE_RATE + 0.42 * sin(t * SKIP_PHASE_DRIFT_RATE);
  return 0.08 + 0.95 * sin(phase) + 0.28 * sin(t * SKIP_SECONDARY_RATE + 0.4);
}
fn camera_frame_xz() -> vec2<f32> {
  let t = max(u.frame.z, 0.0);
  let direction = normalize(vec2<f32>(-0.42, -1.0));
  return vec2<f32>(
    direction.x * t * CAMERA_SPEED,
    12.0 + direction.y * t * CAMERA_SPEED
  );
}
fn camera_pos() -> vec3<f32> {
  let t = max(u.frame.z, 0.0);
  let frame = camera_frame_xz();
  // This must be the exact surface used by fs_main's submersion test. Using a
  // simplified height here lets ripple crests trap the lens underwater after
  // the skip offset has already brought it back above the surface.
  let surface = surface_height(frame);
  return vec3<f32>(frame.x, surface + camera_skip_offset(t), frame.y);
}
fn camera_forward() -> vec3<f32> {
  // The orientation is locked to the fixed sun: forward travel and the skip
  // change the camera position, never the sun's place in the frame.
  return sun_direction();
}
fn camera_right() -> vec3<f32> {
  return normalize(cross(camera_forward(), vec3<f32>(0.0, 1.0, 0.0)));
}
fn camera_up() -> vec3<f32> {
  return normalize(cross(camera_right(), camera_forward()));
}
fn sun_direction() -> vec3<f32> {
  return normalize(vec3<f32>(-0.42, 0.12, -1.0));
}

fn hash21(p: vec2<f32>) -> f32 {
  return fract(sin(dot(p, vec2<f32>(127.1, 311.7))) * 43758.547);
}
fn noise2(p: vec2<f32>) -> f32 {
  let i = floor(p);
  let f = fract(p);
  let s = f * f * (vec2<f32>(3.0) - 2.0 * f);
  let a = hash21(i);
  let b = hash21(i + vec2<f32>(1.0, 0.0));
  let c = hash21(i + vec2<f32>(0.0, 1.0));
  let d = hash21(i + vec2<f32>(1.0, 1.0));
  return -1.0 + 2.0 * mix(mix(a, b, s.x), mix(c, d, s.x), s.y);
}
fn fbm(p: vec2<f32>) -> f32 {
  var q = p;
  var amplitude = 1.0;
  var result = 0.0;
  for (var i: i32 = 0; i < 4; i = i + 1) {
    result = result + noise2(q) * amplitude;
    q = q * 2.03 + vec2<f32>(17.1, 9.2);
    amplitude = amplitude * 0.52;
  }
  return result;
}
const TROCHOID_WAVES: array<vec4<f32>, 10> = array<vec4<f32>, 10>(
  vec4<f32>(0.19611614, 0.98058068, 32.000, 0.750),
  vec4<f32>(-0.38723248, 0.92198211, 24.000, 0.320),
  vec4<f32>(0.62224413, 0.78282325, 18.000, 0.160),
  vec4<f32>(-0.75071352, 0.66062789, 14.000, 0.110),
  vec4<f32>(0.95066570, -0.31021723, 10.000, 0.080),
  vec4<f32>(-0.24957608, -0.96835519, 7.500, 0.060),
  vec4<f32>(0.36099410, 0.93256810, 5.500, 0.045),
  vec4<f32>(-0.88207532, 0.47110841, 4.200, 0.035),
  vec4<f32>(0.72198821, -0.69190536, 3.200, 0.025),
  vec4<f32>(-0.54778594, -0.83661853, 2.500, 0.020)
);
const TROCHOID_CHOP: array<f32, 10> = array<f32, 10>(1.0, 0.65, 1.0, 0.65, 1.0, 0.65, 1.0, 0.65, 1.0, 0.65);

struct TrochoidSample {
  height: f32,
  normal: vec3<f32>,
  breaking: f32,
};

fn trochoidal_sample(p: vec2<f32>, iterations: i32) -> TrochoidSample {
  var label = p;
  for (var iteration: i32 = 0; iteration < iterations; iteration = iteration + 1) {
    var dx = 0.0;
    var dz = 0.0;
    var axx = 1.0;
    var azz = 1.0;
    var axz = 0.0;
    for (var i: i32 = 0; i < 10; i = i + 1) {
      let wave = TROCHOID_WAVES[i];
      let direction = wave.xy;
      let k = 2.0 * PI / wave.z;
      let omega = sqrt(max(u.detail.z, 0.0) * k) * u.swell.y;
      let phase = dot(direction, label) * k - u.frame.z * omega + f32(i) * 2.399963;
      let amplitude = wave.w * u.swell.x * (1.0 + u.frame.w * 0.35);
      let q = clamp(TROCHOID_CHOP[i] * (0.25 + u.swell.z), 0.0, 0.98);
      let sine = sin(phase);
      let cosine = cos(phase);
      dx -= q * amplitude * direction.x * sine;
      dz -= q * amplitude * direction.y * sine;
      let f = -q * amplitude * k * cosine;
      axx += f * direction.x * direction.x;
      azz += f * direction.y * direction.y;
      axz += f * direction.x * direction.y;
    }
    let rx = label.x + dx - p.x;
    let rz = label.y + dz - p.y;
    let determinant = axx * azz - axz * axz;
    if (determinant > 1e-5) {
      let step_x = clamp((azz * rx - axz * rz) / determinant, -1.5, 1.5);
      let step_z = clamp((axx * rz - axz * rx) / determinant, -1.5, 1.5);
      label -= vec2<f32>(step_x, step_z);
    } else {
      label -= clamp(vec2<f32>(rx, rz), vec2<f32>(-1.5), vec2<f32>(1.5));
    }
  }

  var height = 0.0;
  var hx = 0.0;
  var hz = 0.0;
  var jxx = 0.0;
  var jzz = 0.0;
  var jxz = 0.0;
  for (var i: i32 = 0; i < 10; i = i + 1) {
    let wave = TROCHOID_WAVES[i];
    let direction = wave.xy;
    let k = 2.0 * PI / wave.z;
    let omega = sqrt(max(u.detail.z, 0.0) * k) * u.swell.y;
    let phase = dot(direction, label) * k - u.frame.z * omega + f32(i) * 2.399963;
    let amplitude = wave.w * u.swell.x * (1.0 + u.frame.w * 0.35);
    let q = clamp(TROCHOID_CHOP[i] * (0.25 + u.swell.z), 0.0, 0.98);
    let sine = sin(phase);
    let cosine = cos(phase);
    height += amplitude * cosine;
    hx -= amplitude * k * direction.x * sine;
    hz -= amplitude * k * direction.y * sine;
    let f = -q * amplitude * k * cosine;
    jxx += f * direction.x * direction.x;
    jzz += f * direction.y * direction.y;
    jxz += f * direction.x * direction.y;
  }
  let ax = 1.0 + jxx;
  let az = 1.0 + jzz;
  let tx = vec3<f32>(ax, hx, jxz);
  let tz = vec3<f32>(jxz, hz, az);
  let normal = normalize(cross(tz, tx));
  let jacobian = ax * az - jxz * jxz;
  let slope_break = smoothstep(0.26, 0.55, length(normal.xz));
  let crest_break = smoothstep(0.28, 0.78, height / max(u.swell.x, 0.05));
  let compression_break = 1.0 - smoothstep(0.72, 0.96, jacobian);
  let breaking = clamp((slope_break * 0.75 + compression_break * 0.65)
    * crest_break * 1.5, 0.0, 1.0);
  return TrochoidSample(height, normal, breaking);
}

fn swell_height(p: vec2<f32>) -> f32 {
  return trochoidal_sample(p, 3).height;
}

fn breaking_face(p: vec2<f32>) -> f32 {
  return trochoidal_sample(p, 3).breaking;
}

fn surface_current(time: f32, wind: f32) -> vec2<f32> {
  let t = max(time, 0.0);
  let w = max(wind, 0.0);
  return vec2<f32>(
    t * (0.035 + w * 0.22) + sin(t * 0.37) * 0.65 + sin(t * 0.13) * 0.35,
    t * (0.021 + w * 0.07) + sin(t * 0.29) * 0.55 + sin(t * 0.17) * 0.25
  );
}
fn geometric_detail(p: vec2<f32>) -> f32 {
  let t = u.frame.z;
  let flow = surface_current(t, u.water.x);
  let axis = normalize(vec2<f32>(0.20, 1.0));
  let cross = vec2<f32>(-axis.y, axis.x);
  let q0 = p + flow * 0.65;
  let q = vec2<f32>(dot(q0, axis) * 0.55, dot(q0, cross) * 1.8);
  let warp = noise2(q * 0.31 + vec2<f32>(t * 0.07, -t * 0.05));
  let broad = noise2(q * 0.72 + vec2<f32>(warp * 0.85 + 4.1, -warp * 0.65 - 2.7));
  let fine = noise2(q * 2.1 + vec2<f32>(-warp * 0.4 + 13.1, warp * 0.5 - 7.2));
  let ridge = 1.0 - abs(fine);
  let amplitude = (0.025 + u.detail.y * 0.22)
    * (0.75 + u.water.x * 0.18) * (1.0 + clamp(u.frame.w, 0.0, 1.0) * 0.20);
  return (broad * 0.45 + fine * 0.65 + (ridge - 0.5) * 0.35) * amplitude;
}
fn capillary_gradient(p: vec2<f32>) -> vec2<f32> {
  let e = 0.055;
  let raw = vec2<f32>(
    (geometric_detail(p + vec2<f32>(e, 0.0)) - geometric_detail(p - vec2<f32>(e, 0.0))) / (2.0 * e),
    (geometric_detail(p + vec2<f32>(0.0, e)) - geometric_detail(p - vec2<f32>(0.0, e))) / (2.0 * e)
  );
  let magnitude = length(raw);
  let distance = length(p - camera_frame_xz());
  let visibility = 1.0 - smoothstep(18.0, 65.0, distance);
  return raw * (0.10 / (0.10 + magnitude)) * visibility;
}

fn field_uv(p: vec2<f32>) -> vec2<f32> {
  let frame = camera_frame_xz();
  return (p - frame - vec2<f32>(-24.0, -52.0)) / vec2<f32>(48.0, 56.0);
}
fn field_sample(p: vec2<f32>) -> vec2<f32> {
  return textureSampleLevel(wave_field, wave_sampler, field_uv(p), 0.0).rg;
}
fn base_surface_height(p: vec2<f32>) -> f32 {
  return swell_height(p) + field_sample(p).x * u.swell.w;
}
fn surface_height(p: vec2<f32>) -> f32 {
  return base_surface_height(p) + geometric_detail(p);
}
fn water_normal(p: vec2<f32>) -> vec3<f32> {
  let sea = trochoidal_sample(p, 3);
  let e = 0.055;
  let field_dx = (field_sample(p + vec2<f32>(e, 0.0)).x
    - field_sample(p - vec2<f32>(e, 0.0)).x) * u.swell.w / (2.0 * e);
  let field_dz = (field_sample(p + vec2<f32>(0.0, e)).x
    - field_sample(p - vec2<f32>(0.0, e)).x) * u.swell.w / (2.0 * e);
  let capillary = capillary_gradient(p) * 2.2;
  return normalize(sea.normal + vec3<f32>(
    -field_dx - capillary.x,
    0.0,
    -field_dz - capillary.y
  ));
}

fn trace_surface(ori: vec3<f32>, dir: vec3<f32>) -> vec4<f32> {
  var previous = 0.0;
  var t = 0.0;
  var hit = false;
  for (var i: u32 = 0u; i < 96u; i = i + 1u) {
    previous = t;
    t = t + 0.22 + t * 0.022;
    let p = ori + dir * t;
    if (p.y - surface_height(p.xz) < 0.0) {
      hit = true;
      break;
    }
  }
  if (!hit) {
    return vec4<f32>(ori + dir * t, -1.0);
  }
  var lo = previous;
  var hi = t;
  for (var i: u32 = 0u; i < 8u; i = i + 1u) {
    let mid = (lo + hi) * 0.5;
    let p = ori + dir * mid;
    if (p.y - surface_height(p.xz) < 0.0) {
      hi = mid;
    } else {
      lo = mid;
    }
  }
  let hit_t = (lo + hi) * 0.5;
  return vec4<f32>(ori + dir * hit_t, hit_t);
}

// From below, a hit is a crossing from negative to positive signed height.
// Downward rays simply exhaust the march and remain in the water volume.
fn trace_surface_below(ori: vec3<f32>, dir: vec3<f32>) -> vec4<f32> {
  var previous = 0.0;
  var t = 0.0;
  var hit = false;
  for (var i: u32 = 0u; i < 72u; i = i + 1u) {
    previous = t;
    t = t + 0.20 + t * 0.030;
    let p = ori + dir * t;
    if (p.y - surface_height(p.xz) >= 0.0) {
      hit = true;
      break;
    }
  }
  if (!hit) {
    return vec4<f32>(ori + dir * t, -1.0);
  }
  var lo = previous;
  var hi = t;
  for (var i: u32 = 0u; i < 8u; i = i + 1u) {
    let mid = (lo + hi) * 0.5;
    let p = ori + dir * mid;
    if (p.y - surface_height(p.xz) >= 0.0) {
      hi = mid;
    } else {
      lo = mid;
    }
  }
  let hit_t = (lo + hi) * 0.5;
  return vec4<f32>(ori + dir * hit_t, hit_t);
}

fn sky_color(rd: vec3<f32>) -> vec3<f32> {
  let y = clamp(rd.y, -1.0, 1.0);
  let up = max(y, 0.0);
  let horizon = vec3<f32>(0.72, 0.30, 0.16);
  let zenith = vec3<f32>(0.12, 0.14, 0.24);
  let haze = exp(-up * 3.6);
  var color = mix(zenith, horizon, haze);
  color = mix(color, horizon * 0.48, 1.0 - smoothstep(-0.25, 0.0, y));
  color = color + vec3<f32>(0.42, 0.16, 0.08) * exp(-abs(y) * 18.0) * 0.45;
  if (rd.y > 0.0) {
    let t = u.frame.z;
    let cloud_base = vec2<f32>(
      rd.x / max(rd.y + 0.20, 0.20) * 1.25,
      rd.z / max(rd.y + 0.20, 0.20) * 2.40
    );
    // Drift moves the weather slowly; the domain warp changes its shape.
    // Each octave also advects independently so the clouds do not read as a
    // single static texture sliding across the sky.
    let drift = vec2<f32>(t * 0.010, t * 0.0035);
    let morph = vec2<f32>(
      noise2(cloud_base * 0.72 + vec2<f32>(t * 0.035, -t * 0.022)),
      noise2(cloud_base * 0.72 + vec2<f32>(5.2 - t * 0.028, 1.7 + t * 0.019))
    ) * 0.22;
    let cloud_p = cloud_base + drift + morph;
    let broad = fbm(cloud_p * vec2<f32>(0.85, 2.40)
      + vec2<f32>(t * 0.004, -t * 0.003));
    let detail = fbm(cloud_p * vec2<f32>(2.6, 4.8)
      + vec2<f32>(4.0 + t * 0.009, 7.0 - t * 0.006) + morph * 0.65);
    let wisp = fbm(cloud_p * vec2<f32>(6.5, 10.0)
      + vec2<f32>(1.0 - t * 0.012, 3.0 + t * 0.008));
    let body = broad + 0.45 * detail + 0.15 * wisp;
    let clouds = smoothstep(-0.32, 0.32, body);
    let billow = smoothstep(-0.38, 0.38, broad + 0.55 * detail + 0.10 * wisp);
    let vertical_light = smoothstep(0.05, 0.55, rd.y);
    let light_mix = clamp(billow * 0.75 + vertical_light * 0.45, 0.0, 1.0);
    let cloud_light = mix(
      vec3<f32>(0.12, 0.10, 0.18),
      vec3<f32>(1.0, 0.58, 0.32),
      light_mix
    );
    let horizon_fade = smoothstep(0.0, 0.08, rd.y);
    color = mix(color, cloud_light, clouds * 0.90 * horizon_fade);
    let shade = smoothstep(0.05, 0.80, -broad + 0.25 * detail + 0.10 * wisp);
    color = mix(color, vec3<f32>(0.20, 0.13, 0.22),
      shade * (0.20 + 0.30 * (1.0 - vertical_light)) * clouds * horizon_fade);
    color = mix(color, vec3<f32>(0.07, 0.06, 0.12),
      clouds * (1.0 - vertical_light) * 0.85 * horizon_fade);
  }
  let sun = max(dot(rd, sun_direction()), 0.0);
  color = color + vec3<f32>(1.0, 0.30, 0.08) * pow(sun, 8.0) * 0.22;
  color = color + vec3<f32>(1.0, 0.55, 0.22) * pow(sun, 32.0) * 0.20;
  color = color + vec3<f32>(1.0, 0.78, 0.42) * pow(sun, 220.0) * 1.15;
  return color * 1.20;
}

// Refracted-light web adapted from the MIT-licensed Caustic Observatory
// (mrdoob's Codevember experiment; see THIRD_PARTY_NOTICES.md). Three warped
// sheets make broad folds and fine crossing filaments. Ocean2 adds its own
// renewable advection and depth/audio weighting; this is not a tiled texture.
fn caustic_light(p: vec2<f32>, time: f32) -> f32 {
  let flow = surface_current(time, u.water.x);
  let q = p * 2.35 + flow * 0.12;
  // Crossing warped wavefronts make isolated focused patches. Keeping the
  // product (rather than adding independent bright lines) avoids a neon web.
  let w1 = sin(q.x * 1.7 + sin(q.y * 1.1 + time * 0.31) * 1.4 + time * 0.37);
  let w2 = sin(q.y * 1.5 + sin(q.x * 0.9 - time * 0.27) * 1.5 - time * 0.33);
  let w3 = sin((q.x + q.y) * 1.1 + sin((q.x - q.y) * 1.3 + time * 0.19) * 1.2);
  let focus = pow(max(0.0, 1.0 - abs(w1 * w2)), 10.0);
  let crossing = pow(max(0.0, 1.0 - abs(w3)), 14.0);
  let broad = 0.5 + 0.5 * sin(q.x * 0.7 - q.y * 0.5 + time * 0.22);
  // A second, advected octave supplies the fine focusing filaments that a
  // single low-frequency wavefront product cannot resolve. Its patch mask
  // keeps the detail local instead of turning the whole volume into a web.
  let fine_q = q * 2.35 + vec2<f32>(
    sin(q.y * 0.8 + time * 0.23) * 0.55 + flow.x * 0.07,
    cos(q.x * 0.7 - time * 0.19) * 0.55 - flow.y * 0.05
  );
  let f1 = sin(fine_q.x * 2.1 + sin(fine_q.y * 1.7 - time * 0.41) * 1.1 + time * 0.29);
  let f2 = sin(fine_q.y * 1.9 + sin(fine_q.x * 1.3 + time * 0.37) * 1.2 - time * 0.31);
  let fine_focus = pow(max(0.0, 1.0 - abs(f1 * f2)), 18.0);
  let filament = pow(max(0.0, 1.0 - abs(sin(
    (fine_q.x - fine_q.y) * 1.4 + sin(fine_q.x * 0.9 + time * 0.17)
  ))), 22.0);
  let patch_mask = smoothstep(-0.25, 0.55, noise2(q * 0.55 + vec2<f32>(time * 0.06, -time * 0.04)));
  return (focus * 0.38 + crossing * 0.08 + broad * 0.05
    + (fine_focus * 0.65 + filament * 0.25) * patch_mask)
    * (0.72 + 0.28 * noise2(q * 1.7 + vec2<f32>(time * 0.08, -time * 0.06)));
}

// The underside sees a diffuse sunset through several metres of water, so its
// caustics should be broad, soft pools rather than a neon filament web. The
// wavefronts are contrast-inverted: illuminated pools sit between soft dark
// troughs, rather than bright zero-contour threads. The small noise term only
// breaks up pool edges; there is no fine wavefront octave.
fn surface_caustic(p: vec2<f32>, time: f32) -> f32 {
  let flow = surface_current(time, u.water.x);
  let q = p * 2.80 + flow * 0.10;
  let warp = vec2<f32>(
    noise2(q * 0.38 + vec2<f32>(time * 0.035, -time * 0.026)),
    noise2(q * 0.38 + vec2<f32>(4.7 - time * 0.030, 2.1 + time * 0.022))
  ) * 0.95;
  let w1 = sin(q.x * 1.35 + sin(q.y * 0.95 + time * 0.23 + warp.x) * 1.15 + time * 0.27);
  let w2 = sin(q.y * 1.20 + sin(q.x * 0.80 - time * 0.19 + warp.y) * 1.25 - time * 0.24);
  let w3 = sin((q.x + q.y) * 0.85 + sin((q.x - q.y) * 0.75 + time * 0.15) * 0.90);
  let detail = noise2(q * 1.90 + warp * 0.60 + vec2<f32>(-time * 0.025, time * 0.018));
  let pools = smoothstep(0.08, 0.82, abs(w1 * w2) + detail * 0.18);
  let crossing = smoothstep(0.18, 0.92, abs(w3));
  let diffuse = 0.5 + 0.5 * noise2(q * 0.48 + vec2<f32>(time * 0.035, -time * 0.028));
  let patch_mask = 0.85 + 0.15 * noise2(q * 0.75 + vec2<f32>(time * 0.04, -time * 0.03));
  return (pools * 0.72 + crossing * 0.08 + diffuse * 0.06) * patch_mask * 1.25;
}

fn shade_water(p: vec3<f32>, n: vec3<f32>, eye: vec3<f32>, dist: f32) -> vec3<f32> {
  let light = sun_direction();
  let audio_energy = clamp(u.frame.w, 0.0, 1.0);
  let audio_beat = clamp(u.detail.x, 0.0, 1.0);
  let V = normalize(-eye);
  let nv = max(dot(n, V), 0.001);
  let fresnel = 0.02 + 0.98 * pow(clamp(1.0 - nv, 0.0, 1.0), 5.0);
  let F = clamp(0.035 + fresnel * 0.75, 0.0, 1.0);
  var R = reflect(-V, n);
  if (R.y < 0.0) {
    R = normalize(vec3<f32>(R.x, 0.002, R.z));
  }
  let rough = 0.020 + 0.05 * length(n.xz);
  R = normalize(R + vec3<f32>(
    noise2(p.xz * 3.7 + vec2<f32>(u.frame.z * 0.13, 0.0)) * rough,
    rough * 0.25,
    noise2(p.xz * 4.1 - vec2<f32>(u.frame.z * 0.11, 0.0)) * rough
  ));
  let reflection_sky = sky_color(R);
  let reflection_base = mix(
    vec3<f32>(0.16, 0.14, 0.24),
    vec3<f32>(0.85, 0.38, 0.18),
    exp(-max(R.y, 0.0) * 4.7)
  );
  let reflected = mix(reflection_base, reflection_sky, 0.14) * 1.05;
  let absorb = vec3<f32>(0.202, 0.116, 0.096);
  let bb = vec3<f32>(0.0071, 0.0085, 0.0095);
  let ratio = bb / (absorb + bb);
  let sky_amb = vec3<f32>(0.16, 0.14, 0.24) * 0.62
    + vec3<f32>(0.85, 0.38, 0.18) * 0.38;
  let sun_rad = vec3<f32>(1.0, 0.52, 0.24) * 0.85;
  let Ed = sky_amb + sun_rad * max(light.y, 0.0) * 0.55;
  let crest_l = smoothstep(0.05, 1.1, p.y);
  let pinch = smoothstep(0.18, 0.65, length(n.xz));
  var up = ratio * Ed * (1.80 + 1.50 * crest_l);
  let Lh = normalize(light.xz + vec2<f32>(0.00001, 0.0));
  let Vh = normalize(-V.xz + vec2<f32>(0.00001, 0.0));
  let back = pow(max(dot(Vh, Lh), 0.0), 2.0);
  let path = mix(4.5, 0.9, crest_l);
  let trans = exp(-absorb * path);
  up = up + sun_rad * trans * (bb * 7.0 + vec3<f32>(0.01, 0.014, 0.014))
    * (crest_l * back * 0.9 + 0.08 * crest_l);
  up = up + vec3<f32>(0.020, 0.125, 0.170) * crest_l * (0.19 + 0.81 * pinch);
  up = up + vec3<f32>(0.012, 0.045, 0.060) * (1.0 - 0.45 * crest_l);
  up = up * vec3<f32>(1.05, 1.10, 1.05);
  var color = reflected * F + up * (1.0 - F);

  let H = normalize(light + V);
  let nh = max(dot(n, H), 0.0);
  let glint_noise = noise2(p.xz * 7.0 + surface_current(u.frame.z, u.water.x) * 1.5)
    + 0.50 * noise2(p.xz * 23.0 - surface_current(u.frame.z, u.water.x) * 2.1);
  let glint = smoothstep(-0.35, 0.55, glint_noise);
  let spec = (pow(nh, 28.0) * 0.012 + pow(nh, 1000.0) * (0.25 + 2.0 * glint))
    * (1.0 + audio_energy * 0.35 + audio_beat * 0.45);
  color = color + sun_rad * spec;

  let field = field_sample(p.xz);
  let flow = surface_current(u.frame.z, u.water.x);
  let t = u.frame.z;
  // WateryJS offshore foam is a moving film, not a fixed texture. Advect
  // several noise scales through an evolving domain warp; the anisotropic
  // coordinates follow the wind while the warp tears and reforms the edges.
  let foam_wind = normalize(vec2<f32>(0.20, 1.0));
  let foam_side = vec2<f32>(-foam_wind.y, foam_wind.x);
  let foam_warp = vec2<f32>(
    noise2(p.xz * 0.38 + flow * 0.42 + vec2<f32>(t * 0.11, -t * 0.07)),
    noise2(p.xz * 0.38 + flow * 0.31 + vec2<f32>(7.3 - t * 0.09, 2.1 + t * 0.08))
  ) * 0.85;
  let foam_q = p.xz + flow * 1.15 + foam_warp;
  let along = dot(foam_q, foam_wind);
  let across = dot(foam_q, foam_side);
  let band = vec2<f32>(along * 0.72, across * 1.85);
  let foam_noise = fbm(band * 1.35 + foam_warp * 0.42 + vec2<f32>(t * 0.10, -t * 0.06));
  let foam_fine = noise2(foam_q * 22.0 + foam_warp * 1.30 - flow * 2.2
    + vec2<f32>(t * 0.19, -t * 0.13));
  let foam_micro = noise2(foam_q * 58.0 - flow * 3.4 + vec2<f32>(-t * 0.23, t * 0.17));
  let breakup = smoothstep(-0.42, 0.58, foam_noise + 0.30 * foam_fine + 0.12 * foam_micro);
  let lace = smoothstep(-0.30, 0.60,
    foam_fine + 0.38 * foam_noise + 0.24 * foam_micro + 0.18 * foam_warp.x);
  let shred = smoothstep(0.18, 0.78,
    foam_noise * 0.72 + foam_fine * 0.28 + 0.16 * sin(t * 0.70 + along * 0.40));
  let leading_face = breaking_face(p.xz);
  let wake_phase = dot(foam_wind, p.xz) * (2.0 * PI / 26.0)
    + t * sqrt(max(u.detail.z, 0.0) * (2.0 * PI / 26.0)) * u.swell.y;
  let since = fract(-wake_phase / (2.0 * PI));
  // Fresh foam is torn and bright; older foam spreads into a thinner residue.
  // The wrap ramp avoids a hard reset when the breaker phase repeats.
  let age = since * 5.5;
  let fresh = mix(exp(-age * 1.35), 1.0, smoothstep(0.82, 1.0, since));
  let residual = (1.0 - exp(-age * 0.85)) * exp(-age * 0.32)
    * (1.0 - smoothstep(0.88, 1.0, since));
  let wake = leading_face * (fresh * 0.78 + residual * 0.42) * breakup;
  let crest_mask = smoothstep(0.48, 0.94, p.y + 0.10 * foam_noise);
  let slope_mask = smoothstep(0.14, 0.40, length(n.xz));
  let impact_foam = smoothstep(0.10, 0.55, abs(field.y))
    * smoothstep(-0.2, 0.6, foam_fine) * 0.10;
  let foam_fade = 1.0 - smoothstep(32.0, 85.0, dist);
  // Keep the aerated breaker localized while its residue lingers and morphs.
  let dense_breakup = smoothstep(0.20, 0.78, breakup + shred * 0.18);
  let residual_cover = residual * smoothstep(0.18, 0.72, leading_face + crest_mask * 0.28)
    * dense_breakup;
  let foam = clamp((wake * (0.50 + 0.50 * lace) + residual_cover * 0.28
    + crest_mask * slope_mask * dense_breakup * 0.045 + impact_foam * 0.45)
    * u.water.z * (1.0 + audio_energy * 0.20 + audio_beat * 0.25) * foam_fade, 0.0, 1.0);
  let foam_color = mix(vec3<f32>(0.32, 0.46, 0.50), vec3<f32>(0.96, 1.0, 1.0),
    clamp(breakup * 0.55 + lace * 0.30 + shred * 0.15, 0.0, 1.0));
  color = mix(color, foam_color, foam * 0.88);

  let fog = 1.0 - exp(-dist * 0.010);
  let haze = sky_color(normalize(vec3<f32>(eye.x, 0.035, eye.z))) * 0.60;
  color = mix(color, haze, fog * 0.40);
  return color;
}

fn underwater_medium_from(origin: vec3<f32>, rd: vec3<f32>, dist: f32) -> vec3<f32> {
  let t = u.frame.z;
  // Long submerged sections need a finite visibility horizon. Without this
  // cap, near-horizontal sunset rays exhaust at 42 m and flatten to one teal
  // colour before the caustics or shafts can read.
  let visibility_distance = min(dist, 26.0);
  let q = origin.xz + rd.xz * visibility_distance;
  // Red disappears first, then green; the remaining blue-green is the water
  // volume, not a skybox tinted after the fact. Keep the unlit body fairly
  // dark so the focused light has somewhere to shine.
  let absorption = exp(-visibility_distance * vec3<f32>(0.42, 0.16, 0.11));
  let deep = vec3<f32>(0.006, 0.032, 0.058);
  let body = 0.65 + 0.35 * noise2(q * 0.11 + vec2<f32>(t * 0.010, -t * 0.013));
  let scatter = vec3<f32>(0.012, 0.105, 0.145) * (vec3<f32>(1.0) - absorption) * 0.55 * body;
  let upward = clamp(rd.y * 0.5 + 0.5, 0.0, 1.0);
  let ambient = vec3<f32>(0.035, 0.130, 0.180) * (0.18 + 0.82 * upward * upward);

  // God rays are columns in world space, not a screen-space overlay. Project
  // two points on the view ray onto the plane perpendicular to the fixed sun;
  // the resulting coordinates stay attached to the water as the camera races
  // forward. Two scales make broad shafts with softer, broken edges.
  let sun = sun_direction();
  let side = normalize(cross(sun, vec3<f32>(0.0, 1.0, 0.0)));
  let near_distance = min(dist, 8.0);
  let far_distance = min(dist, 19.0);
  let near_point = origin + rd * near_distance;
  let far_point = origin + rd * far_distance;
  let near_perp = near_point - sun * dot(near_point, sun);
  let far_perp = far_point - sun * dot(far_point, sun);
  let near_coord = vec2<f32>(dot(near_perp, side) * 0.42,
    near_perp.y * 0.24 + dot(near_perp, sun) * 0.08 + t * 0.025);
  let far_coord = vec2<f32>(dot(far_perp, side) * 0.42,
    far_perp.y * 0.24 + dot(far_perp, sun) * 0.08 + t * 0.025);
  let near_beam = noise2(near_coord) + 0.32 * noise2(near_coord * 2.4 + vec2<f32>(3.1, t * 0.035));
  let far_beam = noise2(far_coord) + 0.32 * noise2(far_coord * 2.4 + vec2<f32>(3.1, t * 0.035));
  let near_shaft = pow(max(0.0, near_beam * 0.5 + 0.5), 3.2);
  let far_shaft = pow(max(0.0, far_beam * 0.5 + 0.5), 3.2);
  let shaft_fade = exp(-visibility_distance * 0.035);
  let shafts = (near_shaft * 0.72 + far_shaft * 0.28)
    * (0.65 + 0.35 * smoothstep(-0.30, 0.55, rd.y)) * shaft_fade;
  let caustic = caustic_light(q * 0.62, t)
    * exp(-visibility_distance * 0.10) * smoothstep(-0.25, 0.45, rd.y);
  let suspended = 0.65 * noise2(q * 2.2 + vec2<f32>(rd.y * 3.0 + t * 0.10, -t * 0.07))
    + 0.35 * noise2(q * 5.3 + vec2<f32>(-t * 0.08, rd.y * 4.0 + t * 0.05));
  let motes = smoothstep(0.42, 0.88, suspended) * 0.10 * exp(-visibility_distance * 0.025);
  let light = ambient + vec3<f32>(0.080, 0.240, 0.280) * caustic;
  // A little warm light survives near the surface; the cyan component carries
  // the same shafts into the deeper, red-absorbing part of the volume.
  let local_light = mix(vec3<f32>(0.080, 0.300, 0.340),
    vec3<f32>(0.620, 0.360, 0.160), exp(-max(near_point.y, 0.0) * 0.22)) * shafts * 2.0
    + vec3<f32>(0.080, 0.300, 0.320) * caustic;
  // Shaft and caustic scattering happens along the ray, so it needs its own
  // shorter fade rather than the background's long-path colour absorption.
  // Marine snow is local for the same reason.
  return deep + scatter + light * absorption
    + local_light * exp(-visibility_distance * 0.045)
    + vec3<f32>(0.080, 0.160, 0.170) * motes;
}

fn underwater_medium(rd: vec3<f32>, dist: f32) -> vec3<f32> {
  return underwater_medium_from(camera_pos(), rd, dist);
}

fn shade_underwater(ori: vec3<f32>, rd: vec3<f32>) -> vec3<f32> {
  let incident = normalize(rd);
  let hit = trace_surface_below(ori, incident);
  let volume = underwater_medium(incident, select(42.0, hit.w, hit.w > 0.0));
  if (hit.w <= 0.0) {
    return volume;
  }

  let p = hit.xyz;
  let raw_normal = water_normal(p.xz);
  let n = normalize(mix(vec3<f32>(0.0, 1.0, 0.0), raw_normal, 0.65));
  let cos_i = clamp(abs(dot(incident, n)), 0.0, 1.0);
  let eta = 1.333;
  let sin2 = (1.0 - cos_i * cos_i) * eta * eta;
  let transmitted = refract(incident, -n, eta);
  let has_transmitted = sin2 < 1.0 && length(transmitted) > 0.001;
  let reflected = reflect(incident, -n);
  var sky_dir = reflected;
  if (has_transmitted) {
    sky_dir = normalize(transmitted);
  }

  let caustic = surface_caustic(p.xz, u.frame.z);
  let flow = surface_current(u.frame.z, u.water.x);
  let ripple_broad = 0.5 + 0.5 * noise2(p.xz * 1.35 + flow * 0.42
    + vec2<f32>(u.frame.z * 0.10, -u.frame.z * 0.07));
  let ripple_fine = 0.5 + 0.5 * noise2(p.xz * 4.8 - flow * 0.70
    + vec2<f32>(-u.frame.z * 0.16, u.frame.z * 0.11));
  let reflected_volume = underwater_medium_from(p, reflected, min(hit.w + 8.0, 42.0));
  let slope_light = clamp(0.65 + raw_normal.x * 1.4 + raw_normal.z * 0.9, 0.25, 1.25);
  // Total internal reflection must not collapse into a smooth dark island.
  // A second advected caustic scale and the fine surface slope keep the
  // reflected underside alive even where the primary focusing web is dark.
  let reflected_caustic = surface_caustic(
    p.xz * 1.35 + flow * 0.24,
    u.frame.z * 1.03 + 4.0
  );
  let reflected_color = reflected_volume * 0.65
    + vec3<f32>(0.024, 0.085, 0.085) * caustic * exp(-hit.w * 0.16)
    + vec3<f32>(0.010, 0.032, 0.036) * reflected_caustic
      * (0.35 + 0.65 * ripple_fine) * exp(-hit.w * 0.10)
    + vec3<f32>(0.005, 0.030, 0.040)
      * (0.25 + 0.35 * ripple_broad + 0.40 * ripple_fine) * slope_light;

  // Smooth the physical critical angle rather than letting hard TIR islands
  // pop between frames. Outside the window the surface keeps its own rippling
  // caustic/ambient light instead of showing an unsteady skybox.
  let sky = sky_color(normalize(sky_dir));
  let sky_base = mix(
    vec3<f32>(0.16, 0.12, 0.20),
    vec3<f32>(0.95, 0.46, 0.20),
    exp(-max(sky_dir.y, 0.0) * 4.7)
  );
  // The transmitted part of the underside carries the sunset through Snell's
  // window. It is a soft, rippling light source, not a second skybox.
  let soft_sky = mix(sky_base, sky, 0.45);
  let path = exp(-hit.w * vec3<f32>(0.10, 0.045, 0.035));
  let ripple_shade = (0.45 + 0.25 * ripple_broad + 0.15 * ripple_fine) * slope_light;
  let window = soft_sky * vec3<f32>(0.70, 0.62, 0.52) * path * ripple_shade
    + vec3<f32>(0.003, 0.020, 0.028)
    + vec3<f32>(0.065, 0.190, 0.180) * caustic * (0.35 + 0.65 * ripple_fine);
  let critical_cos = sqrt(max(0.0, 1.0 - 1.0 / (eta * eta)));
  let snell = smoothstep(critical_cos - 0.10, critical_cos + 0.08, cos_i)
    * select(0.0, 1.0, has_transmitted);
  let fresnel = clamp(0.03 + 0.97 * pow(1.0 - cos_i, 3.0), 0.0, 1.0);
  let window_mix = snell * (1.0 - fresnel * 0.70);
  var surface_color = mix(reflected_color, window, window_mix);
  surface_color = surface_color
    + vec3<f32>(0.040, 0.150, 0.150) * caustic * (0.25 + 0.75 * ripple_fine)
    * exp(-hit.w * 0.045);

  let interface_fade = (1.0 - smoothstep(45.0, 120.0, hit.w))
    * smoothstep(-0.14, 0.34, incident.y);
  var color = mix(volume, surface_color, interface_fade);
  // Looking into the fixed sunset leaves a broad, warm scattered glow even
  // when the exact refracted ray is totally internally reflected. Modulate it
  // by the surface ripples so it reads as light in water, not a pasted sun.
  let sun_scatter = pow(max(dot(incident, sun_direction()), 0.0), 10.0)
    * smoothstep(-0.20, 0.42, incident.y)
    * (0.55 + 0.45 * ripple_broad);
  color = color + vec3<f32>(0.180, 0.080, 0.030) * sun_scatter * exp(-hit.w * 0.025);
  return color;
}

struct SceneFragment {
  @location(0) color: vec4<f32>,
  @location(1) depth: vec4<f32>,
};

@fragment
fn fs_main(@builtin(position) position: vec4<f32>) -> SceneFragment {
  let uv = fullscreen_uv(position.xy, u.frame.xy);
  let ndc = vec2<f32>(uv.x * 2.0 - 1.0, 1.0 - uv.y * 2.0);
  let tan_fov = 0.577350269;
  let aspect = u.frame.x / max(u.frame.y, 1.0);
  let rd = normalize(
    camera_forward()
      + camera_right() * ndc.x * aspect * tan_fov
      + camera_up() * ndc.y * tan_fov
  );
  let eye = camera_pos();
  var color = vec3<f32>(0.0);
  var depth = 160.0;
  var submerged = 0.0;
  if (eye.y < surface_height(eye.xz)) {
    submerged = 1.0;
    color = shade_underwater(eye, rd);
    depth = 42.0;
    let hit = trace_surface_below(eye, rd);
    if (hit.w > 0.0) {
      depth = hit.w;
    }
  } else {
    color = sky_color(rd);
    let hit = trace_surface(eye, rd);
    if (hit.w > 0.0) {
      let p = hit.xyz;
      let normal = water_normal(p.xz);
      color = shade_water(p, normal, rd, hit.w);
      depth = hit.w;
    }
  }
  color = max(color, vec3<f32>(0.0)) * 1.28;
  color = (color * (2.51 * color + 0.03)) / (color * (2.43 * color + 0.59) + 0.14);
  color = pow(clamp(color, vec3<f32>(0.0), vec3<f32>(1.0)), vec3<f32>(0.96));
  return SceneFragment(vec4<f32>(color, 1.0), vec4<f32>(depth / 160.0, submerged, 0.0, 1.0));
}

struct ParticleOut {
  @builtin(position) position: vec4<f32>,
  @location(0) color: vec4<f32>,
  @location(1) uv: vec2<f32>,
  @location(2) kind: f32,
  @location(3) seed: f32,
  @location(4) life: f32,
  @location(5) world: vec3<f32>,
  @location(6) @interpolate(flat) eye_underwater: f32,
};

@vertex
fn particle_vs_main(
  @location(0) instance_position: vec4<f32>,
  @location(1) instance_color: vec4<f32>,
  @location(4) instance_params: vec4<f32>,
  @location(5) instance_velocity: vec4<f32>,
  @location(2) corner: vec2<f32>,
  @location(3) uv: vec2<f32>,
) -> ParticleOut {
  let world = instance_position.xyz;
  let kind = instance_position.w;
  let size = instance_params.x;
  let eye = camera_pos();
  let eye_underwater = eye.y < surface_height(eye.xz);
  var billboard = world + camera_right() * corner.x * size + camera_up() * corner.y * size;
  if (kind < 0.5) {
    let view = normalize(world - camera_pos() + vec3<f32>(0.0, 0.0001, 0.0));
    let speed = length(instance_velocity.xyz);
    var axis = vec3<f32>(0.0, -1.0, 0.0);
    if (speed > 0.001) {
      let fall = instance_velocity.xyz / speed;
      let projected = fall - view * dot(fall, view);
      if (length(projected) > 0.001) {
        axis = normalize(projected);
      }
    }
    var side = cross(view, axis);
    if (length(side) < 0.001) {
      side = camera_right();
    } else {
      side = normalize(side);
    }
    let streak = max(instance_velocity.w, 0.02) * mix(0.75, 1.2, u.detail.w);
    let center = world - axis * (streak * 0.5);
    billboard = center + side * corner.x * size + axis * corner.y * streak;
  }
  // Offshore spray uses camera-facing, velocity-stretched sheets. The shear
  // and length vary per droplet so a slam becomes a fan of torn plumes.
  if (kind > 1.5 && kind < 2.5) {
    let view = normalize(world - camera_pos() + vec3<f32>(0.0, 0.0001, 0.0));
    let speed = length(instance_velocity.xyz);
    var axis = vec3<f32>(0.0, 1.0, 0.0);
    if (speed > 0.001) {
      let fall = instance_velocity.xyz / speed;
      let projected = fall - view * dot(fall, view);
      if (length(projected) > 0.001) {
        axis = normalize(projected);
      }
    }
    var side = cross(view, axis);
    if (length(side) < 0.001) {
      side = camera_right();
    } else {
      side = normalize(side);
    }
    let stretch = 1.0 + min(speed * 0.14, 2.4) * (0.55 + instance_params.y * 0.75);
    let shear = (instance_params.y - 0.5) * 0.35;
    // Only the above-water sheets are reduced. Submerged spray keeps its
    // full size because those particles read as the underwater bubbles.
    let sheet_size = size * select(0.86, 1.0, eye_underwater);
    let center = world - axis * (sheet_size * stretch * 0.25);
    billboard = center + side * (corner.x + corner.y * shear) * sheet_size * 1.05
      + axis * corner.y * sheet_size * stretch * 0.72;
  }
  let relative = billboard - camera_pos();
  let depth = max(dot(relative, camera_forward()), 0.05);
  let tan_fov = 0.577350269;
  let aspect = u.frame.x / max(u.frame.y, 1.0);
  let ndc = vec2<f32>(
    dot(relative, camera_right()) / (depth * tan_fov * aspect),
    dot(relative, camera_up()) / (depth * tan_fov)
  );
  var out: ParticleOut;
  out.position = vec4<f32>(ndc, 0.0, 1.0);
  out.color = instance_color;
  out.uv = uv;
  out.kind = kind;
  out.seed = instance_params.y;
  out.life = instance_params.z;
  out.world = world;
  out.eye_underwater = select(0.0, 1.0, eye_underwater);
  let center_depth = dot(world - camera_pos(), camera_forward());
  let surface = surface_height(world.xz);
  if (center_depth <= 0.0 || (kind < 0.5 && world.y < surface - 0.12)
    || (kind > 1.5 && kind < 2.5 && !eye_underwater && world.y < surface - 0.12)
    || (kind > 2.5 && !eye_underwater && world.y < surface - 0.12)
    || (eye_underwater && world.y > surface + 0.12)) {
    out.position = vec4<f32>(2.0, 2.0, 2.0, 1.0);
  }
  return out;
}

@fragment
fn particle_fs_main(in: ParticleOut) -> @location(0) vec4<f32> {
  let centered = in.uv * 2.0 - vec2<f32>(1.0);
  if (in.kind < 0.5) {
    let across = abs(centered.x);
    let along = clamp(in.uv.y, 0.0, 1.0);
    if (across > 1.0) {
      discard;
    }
    let core = 1.0 - smoothstep(0.05, 0.9, across);
    let tail = 1.0 - smoothstep(0.15, 1.0, along);
    let head = 1.0 - smoothstep(0.0, 0.16, along);
    let alpha = (0.25 + 0.75 * core) * tail * (0.42 + 0.58 * head) * in.color.a;
    let rgb = mix(in.color.rgb, vec3<f32>(0.86, 0.93, 1.0), head * 0.72);
    return vec4<f32>(rgb, alpha);
  }

  if (in.kind > 1.5 && in.kind < 2.5) {
    // Noise-eroded sheet core from WateryJS's offshore spray. The seed and
    // remaining life move the pores as the plume stretches and disperses.
    let p = centered;
    let age = 1.0 - in.life;
    let cloud_uv = p * vec2<f32>(1.0, 0.48) + in.seed * vec2<f32>(7.23, 2.77)
      + vec2<f32>(age * 1.7, -age * 1.3);
    let cloud = noise2(cloud_uv * 2.8) + 0.45 * noise2(cloud_uv * 6.4);
    let r = length(p * vec2<f32>(1.12 - 0.30 * p.y, 1.0)
      + vec2<f32>(cloud * 0.28, cloud * 0.16));
    let core = (1.0 - smoothstep(0.0, 0.94, r))
      * (1.0 - smoothstep(0.80, 1.0, length(p)));
    let grain = 0.25 + 1.05 * smoothstep(-0.35, 0.75, cloud) + 0.18 * in.life;
    // Fade only the sheets seen from above; the underwater bubbles retain
    // their original opacity.
    let visibility = select(0.62, 1.0, in.eye_underwater > 0.5);
    let alpha = clamp(in.color.a * core * grain * 0.90 * visibility, 0.0, 1.0);
    if (alpha < 0.01) {
      discard;
    }
    let V = normalize(camera_pos() - in.world + vec3<f32>(0.0, 0.0001, 0.0));
    let forward = pow(max(dot(-V, sun_direction()), 0.0), 4.0);
    var rgb = in.color.rgb * (0.78 + 0.38 * forward);
    rgb = mix(rgb, vec3<f32>(1.0, 0.93, 0.82), 0.18 + 0.22 * forward);
    let dist = length(in.world - camera_pos());
    let fog = 1.0 - exp(-dist * 0.008);
    rgb = mix(rgb, sky_color(normalize(vec3<f32>(-V.x, 0.035, -V.z))) * 0.60, fog * 0.25);
    return vec4<f32>(rgb, alpha);
  }

  let radius = length(centered);
  if (radius > 1.0) {
    discard;
  }
  var alpha = (1.0 - smoothstep(0.15, 1.0, radius)) * in.color.a;
  var rgb = in.color.rgb;
  let grain = noise2(in.uv * 8.0 + in.color.rg * 3.0);
  alpha = alpha * (0.65 + 0.35 * grain);
  rgb = mix(rgb, vec3<f32>(0.8, 0.95, 1.0), 0.25);
  if (in.kind > 2.5) {
    alpha = alpha * 0.60;
    rgb = mix(rgb, vec3<f32>(0.60, 0.86, 0.88), 0.35);
  } else if (in.kind > 1.5) {
    alpha = alpha * 0.82;
    rgb = mix(rgb, vec3<f32>(0.72, 0.92, 1.0), 0.45);
  }
  return vec4<f32>(rgb, alpha);
}
"#;

/// Offscreen finish: edge-aware antialiasing followed by a small, depth-aware
/// circle-of-confusion gather. Kept separate from OCEAN2_WGSL so the water
/// bind group and its hot raymarch path remain unchanged.
const OCEAN2_POST_WGSL: &str = r#"
struct PostUniforms {
  frame: vec4<f32>,
  post: vec4<f32>,
};
@group(0) @binding(0) var<uniform> post_u: PostUniforms;
@group(0) @binding(1) var scene_color: texture_2d<f32>;
@group(0) @binding(2) var scene_depth: texture_2d<f32>;
@group(0) @binding(3) var post_sampler: sampler;

fn post_luma(color: vec3<f32>) -> f32 {
  return dot(color, vec3<f32>(0.299, 0.587, 0.114));
}

fn post_sample(uv: vec2<f32>) -> vec3<f32> {
  return textureSampleLevel(scene_color, post_sampler, clamp(uv, vec2<f32>(0.0), vec2<f32>(1.0)), 0.0).rgb;
}

fn post_depth(uv: vec2<f32>) -> f32 {
  return textureSampleLevel(scene_depth, post_sampler, clamp(uv, vec2<f32>(0.0), vec2<f32>(1.0)), 0.0).r * 160.0;
}

fn post_submerged(uv: vec2<f32>) -> f32 {
  return textureSampleLevel(scene_depth, post_sampler, clamp(uv, vec2<f32>(0.0), vec2<f32>(1.0)), 0.0).g;
}

// Console-style FXAA edge directional blend. It smooths raster and raymarch
// edges without applying a uniform blur to the whole image.
fn fxaa_color(uv: vec2<f32>, texel: vec2<f32>, submerged: f32) -> vec3<f32> {
  let rgb_nw = post_sample(uv + vec2<f32>(-texel.x, -texel.y));
  let rgb_ne = post_sample(uv + vec2<f32>(texel.x, -texel.y));
  let rgb_sw = post_sample(uv + vec2<f32>(-texel.x, texel.y));
  let rgb_se = post_sample(uv + vec2<f32>(texel.x, texel.y));
  let rgb_m = post_sample(uv);
  let luma_nw = post_luma(rgb_nw);
  let luma_ne = post_luma(rgb_ne);
  let luma_sw = post_luma(rgb_sw);
  let luma_se = post_luma(rgb_se);
  let luma_m = post_luma(rgb_m);
  let luma_min = min(luma_m, min(min(luma_nw, luma_ne), min(luma_sw, luma_se)));
  let luma_max = max(luma_m, max(max(luma_nw, luma_ne), max(luma_sw, luma_se)));
  let contrast = luma_max - luma_min;
  // FXAA's relative/absolute threshold is essential on low-contrast water:
  // without it the directional taps blur every gentle caustic gradient.
  // Below the surface, only strong edges (spray and the waterline) are
  // smoothed; the fine refracted light must remain crisp.
  let threshold = mix(
    max(0.0312, luma_max * 0.125),
    max(0.080, luma_max * 0.250),
    clamp(submerged, 0.0, 1.0)
  );
  if (contrast < threshold) {
    return rgb_m;
  }
  var direction = vec2<f32>(
    -((luma_nw + luma_ne) - (luma_sw + luma_se)),
    (luma_nw + luma_sw) - (luma_ne + luma_se)
  );
  let reduce = max((luma_nw + luma_ne + luma_sw + luma_se) * 0.03125, 0.0078125);
  let inverse = 1.0 / (min(abs(direction.x), abs(direction.y)) + reduce);
  direction = clamp(direction * inverse, vec2<f32>(-8.0), vec2<f32>(8.0)) * texel;
  let rgb_a = 0.5 * (
    post_sample(uv + direction * (1.0 / 3.0 - 0.5))
    + post_sample(uv + direction * (2.0 / 3.0 - 0.5))
  );
  let rgb_b = rgb_a * 0.5 + 0.25 * (
    post_sample(uv + direction * -0.5)
    + post_sample(uv + direction * 0.5)
  );
  let luma_b = post_luma(rgb_b);
  let selected = select(rgb_a, rgb_b, luma_b >= luma_min && luma_b <= luma_max);
  let edge = smoothstep(threshold, threshold * 3.0, contrast);
  return mix(rgb_m, selected, edge * clamp(post_u.post.y, 0.0, 1.0));
}

@fragment
fn post_fs_main(@builtin(position) position: vec4<f32>) -> @location(0) vec4<f32> {
  let uv = fullscreen_uv(position.xy, post_u.frame.xy);
  let texel = 1.0 / max(post_u.frame.xy, vec2<f32>(1.0));
  let submerged = post_submerged(uv);
  let center = fxaa_color(uv, texel, submerged);
  let depth = post_depth(uv);
  let focus = max(post_u.post.z, 0.5);
  let aperture = max(post_u.post.w, 0.0);
  let amount = clamp(post_u.post.x, 0.0, 1.0) * (1.0 - submerged);
  let coc = clamp(abs(depth - focus) / max(depth, 1.0) * aperture * 2.0, 0.0, 2.5) * amount;
  if (coc < 0.08) {
    return vec4<f32>(center, 1.0);
  }
  let radius = coc * texel;
  var sum = center * 2.0;
  var weight = 2.0;
  // Eight compact Poisson-ish taps. Depth weights preserve the waterline,
  // foam lips and spray instead of bleeding them across different surfaces.
  let taps = array<vec2<f32>, 8>(
    vec2<f32>(0.0, 1.0), vec2<f32>(0.707, 0.707),
    vec2<f32>(1.0, 0.0), vec2<f32>(0.707, -0.707),
    vec2<f32>(0.0, -1.0), vec2<f32>(-0.707, -0.707),
    vec2<f32>(-1.0, 0.0), vec2<f32>(-0.707, 0.707)
  );
  for (var i: i32 = 0; i < 8; i = i + 1) {
    let sample_uv = uv + taps[i] * radius;
    let sample_depth = post_depth(sample_uv);
    let depth_weight = 1.0 - smoothstep(0.5, 3.0, abs(sample_depth - depth));
    let tap_weight = depth_weight * (1.0 - 0.35 * f32(i) / 8.0);
    sum += post_sample(sample_uv) * tap_weight;
    weight += tap_weight;
  }
  return vec4<f32>(sum / max(weight, 0.0001), 1.0);
}
"#;

/// The registered Ocean2 scene.
pub struct Ocean2 {
    sim: OceanSimulation,
    audio: P10Audio,
    size: (u32, u32),
    gpu: Option<Ocean2Gpu>,
}

impl Default for Ocean2 {
    fn default() -> Self {
        Self::new()
    }
}

impl Ocean2 {
    pub fn new() -> Self {
        Self::with_particle_count(PARTICLE_COUNT)
    }

    pub fn with_particle_count(count: usize) -> Self {
        Self {
            sim: OceanSimulation::new(count),
            audio: P10Audio::new(),
            size: (1, 1),
            gpu: None,
        }
    }

    pub fn simulation(&self) -> &OceanSimulation {
        &self.sim
    }

    pub fn particles(&self) -> &[Particle] {
        self.sim.particles()
    }

    pub fn clear_alpha(&self) -> f64 {
        1.0
    }

    fn uniforms(&self) -> OceanUniforms {
        let settings = self.sim.settings();
        OceanUniforms {
            frame: [
                self.size.0.max(1) as f32,
                self.size.1.max(1) as f32,
                self.sim.time(),
                settings.energy,
            ],
            swell: [
                settings.swell_height,
                settings.swell_speed,
                settings.choppiness,
                settings.ripple_strength,
            ],
            water: [
                settings.wind,
                settings.turbulence,
                settings.foam,
                settings.clarity,
            ],
            detail: [
                settings.beat,
                settings.capillary,
                settings.gravity,
                settings.spray,
            ],
            post: [settings.dof, settings.antialias, 3.0, 0.22],
        }
    }

    fn instances(&self) -> Vec<OceanParticleInstance> {
        let settings = self.sim.settings();
        self.sim
            .particles()
            .iter()
            .map(|particle| {
                let life = if particle.lifetime > 0.0 {
                    (1.0 - particle.age / particle.lifetime).clamp(0.0, 1.0)
                } else {
                    0.0
                };
                let is_rain = particle.kind == RAIN;
                let (color, strength) = if particle.kind == FOAM {
                    ([0.85, 0.93, 0.95], settings.foam * 0.60)
                } else if particle.kind == SPRAY {
                    ([0.72, 0.90, 0.98], settings.spray * 1.05)
                } else if particle.kind == SNOW {
                    ([0.72, 0.92, 0.96], 1.0)
                } else {
                    ([0.68, 0.82, 1.0], settings.spray * 0.10)
                };
                let speed = particle
                    .velocity
                    .iter()
                    .map(|value| value * value)
                    .sum::<f32>()
                    .sqrt();
                let streak = if is_rain {
                    (speed * 0.055).clamp(0.16, 0.9) * (0.75 + particle.size * 0.25)
                } else {
                    0.0
                };
                let width = if is_rain {
                    settings.particle_size * 0.16 * particle.size
                } else {
                    settings.particle_size
                        * particle.size
                        * if particle.kind == SPRAY { 3.8 } else { 1.2 }
                };
                OceanParticleInstance {
                    position_kind: [
                        particle.position[0],
                        particle.position[1],
                        particle.position[2],
                        particle.kind,
                    ],
                    color: [color[0], color[1], color[2], strength * life],
                    params: [width, particle.seed, life, speed],
                    velocity_streak: [
                        particle.velocity[0],
                        particle.velocity[1],
                        particle.velocity[2],
                        streak,
                    ],
                }
            })
            .collect()
    }

    fn upload(&self) {
        if let Some(gpu) = self.gpu.as_ref() {
            let instances = self.instances();
            gpu.upload(&self.uniforms(), &instances, self.sim.wave());
        }
    }

    pub fn apply_props(&mut self, props: impl FnMut(&str) -> Option<f32>) {
        for (key, value) in read_scene_props(OCEAN2_PROPS, props) {
            let settings = &mut self.sim.settings;
            match key {
                "swellHeight" => settings.swell_height = value,
                "swellSpeed" => settings.swell_speed = value,
                "choppiness" => settings.choppiness = value,
                "rippleStrength" => settings.ripple_strength = value,
                "capillary" => settings.capillary = value,
                "wind" => settings.wind = value,
                "turbulence" => settings.turbulence = value,
                "buoyancy" => settings.buoyancy = value,
                "drag" => settings.drag = value,
                "gravity" => settings.gravity = value,
                "spray" => settings.spray = value,
                "foam" => settings.foam = value,
                "particleSize" => settings.particle_size = value,
                "clarity" => settings.clarity = value,
                "dof" => settings.dof = value,
                "antialias" => settings.antialias = value,
                _ => {}
            }
        }
        self.upload();
    }
}

impl Point10Scene for Ocean2 {
    fn name(&self) -> &'static str {
        NAME
    }

    fn init(&mut self, ctx: &mut SceneContext) {
        self.size = (ctx.width, ctx.height);
        self.gpu = Some(Ocean2Gpu::new(
            ctx,
            self.sim.particles().len(),
            self.sim.wave().res(),
        ));
        self.upload();
    }

    fn resize(&mut self, width: u32, height: u32) {
        self.size = (width.max(1), height.max(1));
        if let Some(gpu) = self.gpu.as_mut() {
            gpu.resize(width, height);
        }
        self.upload();
    }

    fn update(&mut self, dt: f32, audio: &AudioBridge) {
        let dt = frame_dt(dt);
        self.audio.update(dt, audio);
        let bands = self.audio.bands();
        let energy = if self.audio.has_audio() {
            (bands[0] * 0.55 + bands[1] * 0.30 + bands[2] * 0.15).clamp(0.0, 1.0)
        } else {
            0.0
        };
        self.sim.settings.energy = energy;
        self.sim.settings.beat = if self.audio.has_audio() {
            self.audio.beat(0.0)
        } else {
            0.0
        };
        self.sim.advance(dt);
        self.upload();
    }

    fn render(&mut self, encoder: &mut wgpu::CommandEncoder, target: &wgpu::TextureView) {
        let Some(gpu) = self.gpu.as_ref() else {
            return;
        };
        {
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("ocean2-scene-pass"),
                color_attachments: &[
                    Some(wgpu::RenderPassColorAttachment {
                        view: &gpu.scene_view,
                        depth_slice: None,
                        resolve_target: None,
                        ops: wgpu::Operations {
                            load: wgpu::LoadOp::Clear(wgpu::Color {
                                r: 0.002,
                                g: 0.008,
                                b: 0.02,
                                a: 1.0,
                            }),
                            store: wgpu::StoreOp::Store,
                        },
                    }),
                    Some(wgpu::RenderPassColorAttachment {
                        view: &gpu.depth_view,
                        depth_slice: None,
                        resolve_target: None,
                        ops: wgpu::Operations {
                            load: wgpu::LoadOp::Clear(wgpu::Color {
                                r: 1.0,
                                g: 0.0,
                                b: 0.0,
                                a: 1.0,
                            }),
                            store: wgpu::StoreOp::Store,
                        },
                    }),
                ],
                depth_stencil_attachment: None,
                timestamp_writes: None,
                occlusion_query_set: None,
                multiview_mask: None,
            });
            gpu.draw_scene(&mut pass);
        }
        {
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("ocean2-particle-pass"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: &gpu.scene_view,
                    depth_slice: None,
                    resolve_target: None,
                    ops: wgpu::Operations {
                        load: wgpu::LoadOp::Load,
                        store: wgpu::StoreOp::Store,
                    },
                })],
                depth_stencil_attachment: None,
                timestamp_writes: None,
                occlusion_query_set: None,
                multiview_mask: None,
            });
            gpu.draw_particles(&mut pass, self.sim.particles().len() as u32);
        }
        {
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("ocean2-post-pass"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: target,
                    depth_slice: None,
                    resolve_target: None,
                    ops: wgpu::Operations {
                        load: wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT),
                        store: wgpu::StoreOp::Store,
                    },
                })],
                depth_stencil_attachment: None,
                timestamp_writes: None,
                occlusion_query_set: None,
                multiview_mask: None,
            });
            gpu.draw_post(&mut pass);
        }
    }

    fn dispose(&mut self) {
        self.gpu = None;
    }

    fn props(&self) -> Vec<SceneProp> {
        scene_props_with_levers(OCEAN2_PROPS)
    }

    fn meta(&self) -> SceneMeta {
        SceneMeta::for_scene_with_author(NAME, "modV", "3d-scenes")
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use std::path::PathBuf;

    fn marker(parts: &[&str]) -> String {
        parts.concat()
    }

    fn implementation_source() -> &'static str {
        include_str!("ocean2.rs")
            .split("#[cfg(test)]")
            .next()
            .expect("implementation before tests")
    }

    #[test]
    fn ocean2_wgsl_parses_and_validates() {
        let program = format!("{FULLSCREEN_TRIANGLE_WGSL}\n{FULLSCREEN_UV_WGSL}\n{OCEAN2_WGSL}");
        let module = naga::front::wgsl::parse_str(&program)
            .unwrap_or_else(|error| panic!("Ocean2 WGSL failed to parse: {error}"));
        naga::valid::Validator::new(
            naga::valid::ValidationFlags::all(),
            naga::valid::Capabilities::all(),
        )
        .validate(&module)
        .expect("Ocean2 WGSL validates");
    }

    #[test]
    fn ocean2_post_wgsl_parses_and_validates() {
        let program =
            format!("{FULLSCREEN_TRIANGLE_WGSL}\n{FULLSCREEN_UV_WGSL}\n{OCEAN2_POST_WGSL}");
        let module = naga::front::wgsl::parse_str(&program)
            .unwrap_or_else(|error| panic!("Ocean2 post WGSL failed to parse: {error}"));
        naga::valid::Validator::new(
            naga::valid::ValidationFlags::all(),
            naga::valid::Capabilities::all(),
        )
        .validate(&module)
        .expect("Ocean2 post WGSL validates");
    }

    #[test]
    fn gpu_layouts_match_the_shader_contract() {
        assert_eq!(std::mem::size_of::<OceanUniforms>(), 80);
        assert_eq!(std::mem::size_of::<OceanParticleInstance>(), 64);
        assert_eq!(std::mem::size_of::<PostUniforms>(), 32);
        assert_eq!(
            Ocean2::with_particle_count(0).uniforms().post,
            [0.35, 1.0, 3.0, 0.22],
            "the low skip camera needs a close focus and restrained aperture"
        );
    }

    #[test]
    fn renders_two_frames_non_black() {
        use crate::point10::test_support::{TestTarget, gpu};

        let Some((device, queue)) = gpu() else {
            return;
        };
        let mut scene = Ocean2::with_particle_count(32);
        scene.apply_props(|key| (key == "particleSize").then_some(0.3));
        let mut ctx = SceneContext::new(&device, &queue, wgpu::TextureFormat::Rgba8Unorm);
        ctx.resize(64, 64);
        scene.init(&mut ctx);
        let target = TestTarget::new(&device, 64, 64);
        let bridge = AudioBridge::new();
        let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
            label: Some("ocean2-smoke"),
        });
        for _ in 0..2 {
            scene.update(1.0 / 60.0, &bridge);
            scene.render(&mut encoder, &target.view);
        }
        queue.submit(Some(encoder.finish()));
        let pixels = target.read(&device, &queue);
        assert!(
            pixels
                .as_chunks::<4>()
                .0
                .iter()
                .any(|pixel| pixel[..3].iter().any(|channel| *channel > 8)),
            "Ocean2 produced an empty frame"
        );
    }

    #[test]
    fn depth_of_field_is_disabled_only_while_submerged() {
        use crate::point10::test_support::{TestTarget, gpu};

        fn capture(
            scene: &mut Ocean2,
            device: &wgpu::Device,
            queue: &wgpu::Queue,
            target: &TestTarget,
            dof: f32,
            antialias: f32,
        ) -> Vec<u8> {
            scene.apply_props(|key| match key {
                "dof" => Some(dof),
                "antialias" => Some(antialias),
                _ => None,
            });
            let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
                label: Some("ocean2-post-depth-test"),
            });
            scene.render(&mut encoder, &target.view);
            queue.submit(Some(encoder.finish()));
            target.read(device, queue)
        }

        let Some((device, queue)) = gpu() else {
            return;
        };
        let (width, height) = (96, 54);
        let mut scene = Ocean2::with_particle_count(0);
        let mut ctx = SceneContext::new(&device, &queue, wgpu::TextureFormat::Rgba8Unorm);
        ctx.resize(width, height);
        scene.init(&mut ctx);
        let target = TestTarget::new(&device, width, height);

        let above_off = capture(&mut scene, &device, &queue, &target, 0.0, 0.0);
        let above_dof = capture(&mut scene, &device, &queue, &target, 0.35, 0.0);
        assert_ne!(
            above_off, above_dof,
            "the above-water control must exercise DOF"
        );

        // Find a genuinely submerged point in the skip cycle, then render the
        // identical simulation state with and without DOF. The submerged flag
        // in the depth target must make the two outputs exactly equal.
        scene.sim.time = (0..1000)
            .map(|step| step as f32 * 0.01)
            .find(|time| camera_skip_offset(*time) < -0.55)
            .expect("a submerged skip sample");
        scene.upload();
        let below_off = capture(&mut scene, &device, &queue, &target, 0.0, 0.0);
        let below_dof = capture(&mut scene, &device, &queue, &target, 0.35, 0.0);
        assert_eq!(
            below_off, below_dof,
            "underwater DOF must be bypassed while antialiasing remains independent"
        );
        let below_aa = capture(&mut scene, &device, &queue, &target, 0.0, 1.0);
        let below_both = capture(&mut scene, &device, &queue, &target, 0.35, 1.0);
        assert_eq!(
            below_aa, below_both,
            "enabling DOF must not change an antialiased underwater frame"
        );
    }

    #[test]
    fn cinematic_frame_matches_the_sunset_ocean_composition() {
        use crate::point10::test_support::{TestTarget, gpu};

        let Some((device, queue)) = gpu() else {
            return;
        };
        let (width, height) = (96, 54);
        let mut scene = Ocean2::with_particle_count(32);
        let mut ctx = SceneContext::new(&device, &queue, wgpu::TextureFormat::Rgba8Unorm);
        ctx.resize(width, height);
        scene.init(&mut ctx);
        let target = TestTarget::new(&device, width, height);
        let bridge = AudioBridge::new();
        let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
            label: Some("ocean2-cinematic-contrast"),
        });
        for _ in 0..30 {
            scene.update(1.0 / 60.0, &bridge);
            scene.render(&mut encoder, &target.view);
        }
        queue.submit(Some(encoder.finish()));
        let pixels = target.read(&device, &queue);
        let luma = |pixel: &[u8]| {
            (0.2126 * pixel[0] as f32 + 0.7152 * pixel[1] as f32 + 0.0722 * pixel[2] as f32) / 255.0
        };
        let row_means = (0..height)
            .map(|y| {
                let mut sum = 0.0;
                for x in 0..width {
                    let index = ((y * width + x) * 4) as usize;
                    sum += luma(&pixels[index..index + 4]);
                }
                sum / width as f32
            })
            .collect::<Vec<_>>();
        let region_mean = |first_row: u32, end_row: u32| {
            row_means[first_row as usize..end_row as usize]
                .iter()
                .sum::<f32>()
                / (end_row - first_row) as f32
        };
        let sky_mean = region_mean(0, height * 3 / 5);
        let foreground_mean = region_mean(height * 3 / 5, height);
        let mut water_rgb = [0.0; 3];
        let mut water_count = 0;
        for y in height * 3 / 5..height {
            for x in 0..width {
                let index = ((y * width + x) * 4) as usize;
                for channel in 0..3 {
                    water_rgb[channel] += pixels[index + channel] as f32;
                }
                water_count += 1;
            }
        }
        for channel in &mut water_rgb {
            *channel /= water_count as f32;
        }
        let mut sky_rgb = [0.0; 3];
        let mut sky_count = 0;
        for y in 0..height * 3 / 5 {
            for x in 0..width {
                let index = ((y * width + x) * 4) as usize;
                for channel in 0..3 {
                    sky_rgb[channel] += pixels[index + channel] as f32;
                }
                sky_count += 1;
            }
        }
        for channel in &mut sky_rgb {
            *channel /= sky_count as f32;
        }
        let midframe_mean = region_mean(height * 2 / 5, height * 3 / 5);
        let values = pixels
            .as_chunks::<4>()
            .0
            .iter()
            .map(|pixel| luma(pixel))
            .collect::<Vec<_>>();
        let bright_fraction =
            values.iter().filter(|value| **value > 0.78).count() as f32 / values.len() as f32;
        let max_luma = values.iter().copied().fold(0.0_f32, f32::max);
        let mut foreground_values = Vec::new();
        for y in height * 3 / 5..height {
            for x in 0..width {
                let index = ((y * width + x) * 4) as usize;
                foreground_values.push(luma(&pixels[index..index + 4]));
            }
        }
        foreground_values.sort_by(|a, b| a.total_cmp(b));
        let foreground_p90 = foreground_values[foreground_values.len() * 9 / 10];
        let foreground_max = foreground_values.iter().copied().fold(0.0_f32, f32::max);
        let water_highlight_fraction = foreground_values
            .iter()
            .filter(|value| **value > 0.78)
            .count() as f32
            / foreground_values.len() as f32;
        eprintln!(
            "Ocean2 cinematic stats: sky={sky_mean:.3} midframe={midframe_mean:.3} foreground={foreground_mean:.3} p90={foreground_p90:.3} foreground_max={foreground_max:.3} water_highlights={water_highlight_fraction:.3} sky_rgb={sky_rgb:?} water_rgb={water_rgb:?} bright={bright_fraction:.3} max={max_luma:.3}"
        );
        assert!(
            sky_mean > 0.55 && sky_mean < 0.92,
            "the sunset sky should be luminous but not clipped: {sky_mean:.3}"
        );
        assert!(
            midframe_mean > 0.55,
            "the low skimming camera should retain a bright horizon: {midframe_mean:.3}"
        );
        assert!(
            foreground_mean > 0.20 && foreground_mean < 0.50,
            "foreground water lost its dark contrast: {foreground_mean:.3}"
        );
        assert!(
            sky_rgb[0] > sky_rgb[2] * 1.10 && sky_rgb[0] > sky_rgb[1] * 1.03,
            "the sky should have a warm sunset cast: {sky_rgb:?}"
        );
        assert!(
            water_rgb[2] > water_rgb[0] && water_rgb[2] > water_rgb[1] * 1.02,
            "water shadows should stay cool against the sunset: {water_rgb:?}"
        );
        assert!(
            bright_fraction < 0.45,
            "highlights cover too much of the frame: {bright_fraction:.3}"
        );
        assert!(
            foreground_p90 > 0.30 && foreground_p90 < 0.75,
            "backlit crests need natural localized detail: p90={foreground_p90:.3}"
        );
        assert!(
            max_luma > 0.85,
            "the fixed sun should be a bright highlight"
        );
        assert!(
            foreground_max < 0.95,
            "natural water should not clip into a mercury-like highlight: {foreground_max:.3}"
        );
        assert!(
            water_highlight_fraction < 0.03,
            "the surface should not be covered by a bright film: {water_highlight_fraction:.3}"
        );
    }

    #[test]
    fn camera_skips_are_long_varied_and_sun_locked() {
        let start = camera_frame_xz(0.0);
        let after_ten_seconds = camera_frame_xz(10.0);
        let dx = start[0] - after_ten_seconds[0];
        let dz = start[1] - after_ten_seconds[1];
        assert!(dx.hypot(dz) >= 80.0);

        let direction = normalized_direction([-0.42, -1.0]);
        let next = camera_frame_xz(1.0);
        let velocity = [next[0] - start[0], next[1] - start[1]];
        let speed = velocity[0].hypot(velocity[1]);
        assert!((velocity[0] / speed - direction[0]).abs() < 1e-5);
        assert!((velocity[1] / speed - direction[1]).abs() < 1e-5);

        let mut previous_z = start[1];
        for step in 1..2400 {
            let time = step as f32 * 0.05;
            let frame = camera_frame_xz(time);
            assert!(frame[1] < previous_z, "camera Z reversed at t={time}");
            previous_z = frame[1];
        }

        let mut above = camera_skip_offset(0.0) > 0.0;
        let mut run_start = 0.0;
        let mut durations = Vec::new();
        for step in 1..=2400 {
            let time = step as f32 * 0.05;
            let next_above = camera_skip_offset(time) > 0.0;
            if next_above != above {
                durations.push(time - run_start);
                run_start = time;
                above = next_above;
            }
        }
        assert!(durations.len() >= 12, "not enough complete skip cycles");
        let minimum = durations.iter().copied().fold(f32::INFINITY, f32::min);
        let maximum = durations.iter().copied().fold(f32::NEG_INFINITY, f32::max);
        assert!(
            minimum >= 4.0,
            "the camera flips states too quickly: {minimum}s"
        );
        assert!(
            maximum <= 9.0,
            "the camera can remain in one state too long: {maximum}s"
        );
        assert!(
            maximum - minimum > 1.5,
            "skip durations must vary instead of metronoming: {minimum}s..{maximum}s"
        );
        assert!(camera_skip_offset(0.0) > 0.0);

        let forward_start = OCEAN2_WGSL
            .find("fn camera_forward()")
            .expect("camera forward");
        let forward_end = OCEAN2_WGSL.find("fn camera_right()").expect("camera right");
        let forward = &OCEAN2_WGSL[forward_start..forward_end];
        assert!(forward.contains("return sun_direction();"));
        assert!(!forward.contains("vertical_velocity"));
    }

    #[test]
    fn clouds_drift_and_morph_while_the_sun_stays_fixed() {
        let sky_start = OCEAN2_WGSL.find("fn sky_color").expect("sky shader");
        let sky_end = OCEAN2_WGSL
            .find("// Refracted-light web")
            .expect("caustics");
        let sky = &OCEAN2_WGSL[sky_start..sky_end];
        for needle in [
            "let drift = vec2<f32>(t * 0.010, t * 0.0035)",
            "let morph = vec2<f32>(",
            "noise2(cloud_base * 0.72",
            "let cloud_p = cloud_base + drift + morph;",
            "4.0 + t * 0.009",
            "1.0 - t * 0.012",
        ] {
            assert!(sky.contains(needle), "missing cloud motion term {needle}");
        }
        let sun_start = sky.find("let sun =").expect("sun lighting");
        let sun = &sky[sun_start..];
        assert!(sun.contains("dot(rd, sun_direction())"));
        assert!(
            !sun.contains("cloud_p") && !sun.contains("morph"),
            "cloud advection must not move the sun"
        );
    }

    #[test]
    fn surface_texture_uses_the_renewing_current_in_cpu_and_gpu() {
        assert!(
            implementation_source().contains("fn surface_current"),
            "the CPU surface and foam physics need a shared renewable current"
        );
        assert!(
            OCEAN2_WGSL.contains("fn surface_current")
                && OCEAN2_WGSL.contains("surface_current(u.frame.z, u.water.x)"),
            "the WGSL texture and foam must use the same renewable current"
        );
    }

    #[test]
    fn audio_beat_is_wired_into_the_water_shader() {
        assert!(
            OCEAN2_WGSL.contains("u.detail.x"),
            "the audio beat must modulate the water lighting or foam"
        );
        assert!(
            OCEAN2_WGSL.contains("u.frame.w"),
            "audio energy must remain wired into the water shader"
        );
    }

    #[test]
    fn breaking_foam_is_driven_by_the_leading_face() {
        for needle in [
            "slope_break",
            "compression_break",
            "crest_break",
            "dense_breakup",
            "breaking_face(p.xz)",
        ] {
            assert!(
                OCEAN2_WGSL.contains(needle),
                "missing breaker term {needle}"
            );
        }

        let settings = OceanSettings::default();
        let mut active = 0;
        let mut total = 0;
        let mut maximum: f32 = 0.0;
        for xi in -4..=4 {
            for zi in -10..=2 {
                let x = xi as f32 * 4.0;
                let z = zi as f32 * 4.0;
                let breaking = breaking_face_sample(x, z, 7.25, &settings);
                assert!(breaking.is_finite() && (0.0..=1.0).contains(&breaking));
                assert_eq!(breaking, breaking_face_sample(x, z, 7.25, &settings));
                active += usize::from(breaking > 0.01);
                total += 1;
                maximum = maximum.max(breaking);
            }
        }
        assert!(maximum > 0.01, "the spectrum produced no breaking crests");
        assert!(
            active > 0 && active < total,
            "breakers must be localized, got {active}/{total} active samples"
        );
    }

    #[test]
    fn offshore_foam_and_spray_use_morphing_films_and_plumes() {
        for needle in [
            "let foam_warp",
            "let fresh =",
            "let residual =",
            "let shred =",
            "let stretch =",
            "let cloud_uv",
            "let forward =",
        ] {
            assert!(
                OCEAN2_WGSL.contains(needle),
                "missing offshore foam/spray term {needle}"
            );
        }
        let vertex_start = OCEAN2_WGSL
            .find("fn particle_vs_main")
            .expect("particle vertex");
        let fragment_start = OCEAN2_WGSL
            .find("fn particle_fs_main")
            .expect("particle fragment");
        let vertex = &OCEAN2_WGSL[vertex_start..fragment_start];
        assert!(vertex.contains("kind > 1.5 && kind < 2.5"));
        assert!(vertex.contains("corner.y * shear"));
    }

    #[test]
    fn particle_balance_tames_above_water_spray_without_dimming_bubbles() {
        let mut scene = Ocean2::with_particle_count(2);
        scene.sim.particles = vec![
            Particle {
                kind: SPRAY,
                ..Particle::default()
            },
            Particle {
                kind: SNOW,
                ..Particle::default()
            },
        ];
        let instances = scene.instances();
        let settings = scene.sim.settings();
        // The shared instance data keeps the original spray strength and
        // width. Only the above-water shader path attenuates it, so submerged
        // spray continues to render as the established underwater bubbles.
        assert!((instances[0].color[3] - settings.spray * 1.05).abs() < 1e-6);
        assert!((instances[0].params[0] - settings.particle_size * 3.8).abs() < 1e-6);
        assert!((instances[1].color[3] - 1.0).abs() < 1e-6);
        assert!((instances[1].params[0] - settings.particle_size * 1.2).abs() < 1e-6);

        assert!(OCEAN2_WGSL.contains("@location(6) @interpolate(flat) eye_underwater: f32"));
        let vertex_start = OCEAN2_WGSL
            .find("fn particle_vs_main")
            .expect("particle vertex");
        let fragment_start = OCEAN2_WGSL
            .find("fn particle_fs_main")
            .expect("particle fragment");
        let vertex = &OCEAN2_WGSL[vertex_start..fragment_start];
        assert!(vertex.contains("let sheet_size = size * select(0.86, 1.0, eye_underwater);"));

        let fragment = &OCEAN2_WGSL[fragment_start..];
        let spray_start = fragment
            .find("if (in.kind > 1.5 && in.kind < 2.5)")
            .expect("spray fragment");
        let spray_end = fragment
            .find("let radius = length(centered);")
            .expect("round particle fragment");
        let spray = &fragment[spray_start..spray_end];
        assert!(
            spray.contains("let visibility = select(0.62, 1.0, in.eye_underwater > 0.5);"),
            "underwater spray must keep its original opacity"
        );
        assert!(spray.contains("* 0.90 * visibility"));
        assert!(fragment.contains("alpha = alpha * 0.60;"));
    }

    #[test]
    fn loud_and_quiet_audio_payloads_drive_the_simulation() {
        use crate::point10::audio_bridge::BandPayload;

        let mut payload = BandPayload::silent(44_100.0);
        payload.lanes = [
            0.85, 0.65, 0.45, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0,
        ];
        payload.cells = [0.5; 16];
        payload.beat = 1.0;
        let mut bridge = AudioBridge::new();
        let mut scene = Ocean2::with_particle_count(4);
        bridge.update(1.0 / 60.0, Some(&payload), &Default::default());
        scene.update(1.0 / 60.0, &bridge);
        assert!(scene.sim.settings().energy > 0.70);
        assert!(scene.sim.settings().beat > 0.90);

        payload.lanes = [
            0.10, 0.10, 0.10, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0,
        ];
        payload.beat = 0.0;
        bridge.update(1.0 / 60.0, Some(&payload), &Default::default());
        scene.update(1.0 / 60.0, &bridge);
        assert!(scene.sim.settings().energy < 0.20);
        assert!(scene.sim.settings().beat < 0.01);
    }

    #[test]
    fn ocean2_has_a_persistent_particle_and_water_simulation_contract() {
        let source = implementation_source();
        for parts in [
            &["pub ", "struct ", "Ocean2"][..],
            &["pub ", "struct ", "OceanSimulation"][..],
            &["fn ", "step"][..],
            &["buoyancy"][..],
            &["drag"][..],
            &["turbulence"][..],
            &["Wave", "Sim"][..],
            &["wave.", "step"][..],
            &["wave.", "drop"][..],
            &["swell_", "height"][..],
            &["capillary_", "gradient"][..],
            &["create_wave_", "texture"][..],
            &["scene_props_with_", "levers"][..],
        ] {
            let needle = marker(parts);
            assert!(
                source
                    .to_ascii_lowercase()
                    .contains(&needle.to_ascii_lowercase()),
                "Ocean2 is missing simulation contract marker {needle:?}"
            );
        }

        let registry_path = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("src/point10/mod.rs");
        let registry = fs::read_to_string(registry_path).expect("point10 registry");
        let registration = marker(&["scenes::", "ocean2::", "Ocean2::", "new()"]);
        assert!(
            registry.contains(&registration),
            "Ocean2 must be appended to all_scenes()"
        );
    }

    #[test]
    fn mit_wave_sim_is_the_water_baseline() {
        let source = implementation_source();
        for parts in [
            &["Wave", "Sim"][..],
            &["wave.", "step"][..],
            &["wave.", "drop"][..],
            &["create_wave_", "texture"][..],
            &["wave_", "sampler"][..],
            &["textureSample", "Level"][..],
            &["M", "IT"][..],
        ] {
            let needle = marker(parts);
            assert!(
                source.contains(&needle),
                "Ocean2 is missing MIT water baseline marker {needle:?}"
            );
        }
        for parts in [
            &["Sea", "scape"][..],
            &["sea_", "octave"][..],
            &["sea_", "freq"][..],
            &["sea_", "height"][..],
            &["sea_", "speed"][..],
            &["CC BY-NC", "-SA"][..],
        ] {
            let needle = marker(parts);
            assert!(
                !source.contains(&needle),
                "Ocean2 retains a prohibited reference marker {needle:?}"
            );
        }
    }

    #[test]
    fn wave_sampling_is_deterministic_and_audio_changes_the_surface() {
        let mut simulation = OceanSimulation::with_wave_resolution(4, 16);
        let origin = simulation.sample(0.0, 0.0);
        assert_eq!(origin, simulation.sample(0.0, 0.0));
        assert!(origin.height.is_finite());
        assert!(origin.gradient.iter().all(|value| value.is_finite()));

        let quiet = simulation.sample(1.25, -3.5);
        let quiet_again = simulation.sample(1.25, -3.5);
        assert_eq!(quiet, quiet_again);
        assert!(quiet.height.is_finite());
        assert!(quiet.gradient.iter().all(|value| value.is_finite()));

        simulation.settings_mut().energy = 1.0;
        let loud = simulation.sample(1.25, -3.5);
        assert!((loud.height - quiet.height).abs() > 0.001);
        assert!(loud.gradient.iter().all(|value| value.is_finite()));
    }

    #[test]
    fn capillary_normals_stay_bounded() {
        let settings = OceanSettings {
            capillary: 1.0,
            wind: 3.0,
            choppiness: 2.0,
            ..OceanSettings::default()
        };
        for x in [-8.0, -3.0, 0.0, 4.0, 9.0] {
            for z in [-12.0, -4.0, 3.0, 10.0] {
                let gradient = capillary_gradient(x, z, 7.25, &settings);
                let magnitude = gradient[0].hypot(gradient[1]);
                assert!(
                    magnitude < 0.10,
                    "capillary normal spike at ({x}, {z}): {magnitude}"
                );
            }
        }
    }

    #[test]
    fn long_swell_dominates_short_chop() {
        assert_eq!(TROCHOID_INDICES, [0, 1, 2, 3, 4, 5, 6, 7, 8, 9]);
        let primary = SWELL_WAVES[TROCHOID_INDICES[0]];
        let short = SWELL_WAVES[*TROCHOID_INDICES.last().unwrap()];
        assert!(
            primary.wavelength / short.wavelength >= 12.0,
            "the primary swell should be much longer than the shortest chop: {}",
            primary.wavelength / short.wavelength
        );
        assert!(
            primary.amplitude / short.amplitude >= 30.0,
            "the primary swell should dominate the shortest chop: {}",
            primary.amplitude / short.amplitude
        );
    }

    #[test]
    fn trochoid_crests_stay_bounded_at_extreme_settings() {
        let extreme = OceanSettings {
            choppiness: 2.0,
            swell_height: 3.0,
            energy: 1.0,
            ..OceanSettings::default()
        };
        let amplitude_bound: f32 = SWELL_WAVES
            .iter()
            .map(|wave| wave.amplitude * extreme.swell_height * (1.0 + extreme.energy * 0.35))
            .sum();
        for xi in -4..=4 {
            for zi in -6..=2 {
                let sample = trochoidal_sample(xi as f32 * 3.0, zi as f32 * 4.0, 7.25, &extreme);
                assert!(sample.water.height.is_finite());
                assert!(sample.water.gradient.iter().all(|value| value.is_finite()));
                assert!(sample.water.vertical_velocity.is_finite());
                assert!(sample.breaking.is_finite() && (0.0..=1.0).contains(&sample.breaking));
                assert!(
                    sample.water.height.abs() <= amplitude_bound + 1e-4,
                    "trochoid crest escaped its spectral amplitude bound: {}",
                    sample.water.height
                );
            }
        }
    }

    #[test]
    fn trochoid_gradient_matches_finite_differences() {
        let settings = OceanSettings::default();
        let epsilon = 0.01;
        for (x, z) in [(-3.0, 2.0), (4.0, -8.0), (0.5, -15.0)] {
            let center = trochoidal_sample(x, z, 7.25, &settings).water;
            let dx = (swell_sample(x + epsilon, z, 7.25, &settings).height
                - swell_sample(x - epsilon, z, 7.25, &settings).height)
                / (2.0 * epsilon);
            let dz = (swell_sample(x, z + epsilon, 7.25, &settings).height
                - swell_sample(x, z - epsilon, 7.25, &settings).height)
                / (2.0 * epsilon);
            assert!(
                (center.gradient[0] - dx).abs() < 0.08,
                "X gradient diverged at ({x}, {z}): analytic={} finite={dx}",
                center.gradient[0]
            );
            assert!(
                (center.gradient[1] - dz).abs() < 0.08,
                "Z gradient diverged at ({x}, {z}): analytic={} finite={dz}",
                center.gradient[1]
            );
        }
    }

    #[test]
    fn camera_height_and_submersion_use_the_identical_surface() {
        let camera_start = OCEAN2_WGSL
            .find("fn camera_pos()")
            .expect("camera position");
        let camera_end = OCEAN2_WGSL
            .find("fn camera_forward()")
            .expect("camera forward");
        let camera = &OCEAN2_WGSL[camera_start..camera_end];
        assert!(
            camera.contains("let surface = surface_height(frame);"),
            "the skip height must use the full ripple surface"
        );
        assert!(!camera.contains("geometric_detail(frame) * 0.35"));

        let fragment_start = OCEAN2_WGSL.find("fn fs_main").expect("fragment main");
        assert!(
            OCEAN2_WGSL[fragment_start..].contains("eye.y < surface_height(eye.xz)"),
            "the submersion test must use that same full surface"
        );
    }

    #[test]
    fn capillary_detail_is_irregular_and_distance_filtered() {
        let source = implementation_source();
        assert!(!source.contains("DETAIL_WAVES"));
        assert!(!OCEAN2_WGSL.contains("detail_gradient"));
        assert!(OCEAN2_WGSL.contains("smoothstep(18.0, 65.0, distance)"));

        let settings = OceanSettings::default();
        let time = 7.25;
        let camera = camera_frame_xz(time);
        let near = capillary_gradient(camera[0], camera[1] - 2.0, time, &settings);
        let far = capillary_gradient(camera[0], camera[1] - 70.0, time, &settings);
        assert_eq!(
            near,
            capillary_gradient(camera[0], camera[1] - 2.0, time, &settings)
        );
        assert!(near.iter().all(|value| value.is_finite()));
        assert!(near[0].hypot(near[1]) > 0.0001);
        assert!(near[0].hypot(near[1]) <= 0.10);
        assert_eq!(far, [0.0, 0.0], "distant capillary slopes must fade out");
    }

    #[test]
    fn underwater_surface_uses_snell_window_and_local_reflected_volume() {
        for needle in [
            "let critical_cos",
            "select(0.0, 1.0, has_transmitted)",
            "underwater_medium_from(p, reflected",
            "let reflected_caustic",
            "vec4<f32>(depth / 160.0, submerged, 0.0, 1.0)",
        ] {
            assert!(
                OCEAN2_WGSL.contains(needle),
                "missing underwater term {needle}"
            );
        }
        let eta = 1.333_f32;
        let critical_cos = (1.0 - 1.0 / (eta * eta)).sqrt();
        assert!((critical_cos - 0.662).abs() < 0.001);
    }

    #[test]
    fn underwater_surface_caustics_are_soft_pools_not_filaments() {
        let field_start = OCEAN2_WGSL
            .find("fn surface_caustic")
            .expect("surface caustics");
        let field_end = OCEAN2_WGSL
            .find("fn shade_water")
            .expect("above-water shading");
        let field = &OCEAN2_WGSL[field_start..field_end];
        assert!(field.contains("smoothstep(0.08, 0.82, abs(w1 * w2) + detail * 0.18)"));
        assert!(!field.contains("fine_focus"));
        assert!(!field.contains("filament"));

        let shade_start = OCEAN2_WGSL
            .find("fn shade_underwater")
            .expect("underwater shading");
        let shade_end = OCEAN2_WGSL
            .find("struct SceneFragment")
            .expect("fragment output");
        let shade = &OCEAN2_WGSL[shade_start..shade_end];
        assert!(shade.contains("let caustic = surface_caustic(p.xz, u.frame.z);"));
        assert!(shade.contains("let reflected_caustic = surface_caustic("));
    }

    #[test]
    fn fixed_step_simulation_is_repeatable_and_particles_stay_finite() {
        let mut first = OceanSimulation::with_wave_resolution(32, 16);
        let mut second = OceanSimulation::with_wave_resolution(32, 16);
        let initial = first.particles()[0].position;
        for _ in 0..90 {
            first.step(FIXED_STEP);
            second.step(FIXED_STEP);
        }
        assert_ne!(first.particles()[0].position, initial);
        for (a, b) in first.particles().iter().zip(second.particles()) {
            assert_eq!(a, b);
            assert!(a.position.iter().all(|value| value.is_finite()));
            assert!(a.velocity.iter().all(|value| value.is_finite()));
            assert!(a.age >= 0.0 && a.lifetime > 0.0);
        }
    }

    #[test]
    fn marine_snow_stays_suspended_below_the_surface() {
        let mut simulation = OceanSimulation::with_wave_resolution(256, 16);
        for _ in 0..120 {
            simulation.step(FIXED_STEP);
        }
        let snow: Vec<Particle> = simulation
            .particles()
            .iter()
            .copied()
            .filter(|particle| particle.kind == SNOW)
            .collect();
        println!("marine snow: {} particles", snow.len());
        assert!(
            (24..=52).contains(&snow.len()),
            "the dive needs a reduced but present marine-snow population, got {}",
            snow.len()
        );
        assert!(snow.iter().any(|particle| {
            let surface = simulation
                .sample(particle.position[0], particle.position[2])
                .height;
            particle.position[1] < surface - 0.20
        }));
        assert!(snow.iter().all(|particle| {
            particle.position.iter().all(|value| value.is_finite())
                && particle.velocity.iter().all(|value| value.is_finite())
        }));
    }

    #[test]
    fn spray_has_gravity_in_air_and_buoyancy_below_the_surface() {
        let mut simulation = OceanSimulation::with_wave_resolution(1, 16);
        simulation.settings_mut().turbulence = 0.0;
        simulation.settings_mut().wind = 0.0;
        simulation.settings_mut().drag = 0.0;
        let surface = simulation.sample(0.0, 0.0).height;
        simulation.particles[0] = Particle {
            position: [0.0, surface + 2.0, 0.0],
            velocity: [0.0; 3],
            age: 0.0,
            lifetime: 100.0,
            kind: RAIN,
            ..Particle::default()
        };
        simulation.step(FIXED_STEP);
        assert!(simulation.particles[0].velocity[1] < 0.0);

        let surface = simulation.sample(0.0, 0.0).height;
        simulation.particles[0].position[1] = surface - 0.5;
        simulation.particles[0].velocity = [0.0; 3];
        simulation.step(FIXED_STEP);
        assert!(simulation.particles[0].velocity[1] > 0.0);
    }

    #[test]
    fn spray_emission_forms_localized_fanned_plumes() {
        let mut simulation = OceanSimulation::with_wave_resolution(512, 16);
        let spray: Vec<Particle> = simulation
            .particles()
            .iter()
            .copied()
            .filter(|particle| particle.kind == SPRAY)
            .collect();
        assert!(spray.len() >= 4, "breaking crests should emit spray");
        assert!(spray.iter().any(|particle| particle.velocity[1] > 2.0));
        assert!(spray.iter().any(|particle| {
            particle.velocity[0].abs() > 0.5 || particle.velocity[2].abs() > 0.5
        }));
        assert!(
            spray
                .iter()
                .all(|particle| { particle.lifetime >= 1.35 && particle.lifetime <= 3.46 })
        );
        let camera = camera_position(simulation.time());
        assert!(spray.iter().any(|particle| {
            let ahead = camera[2] - particle.position[2];
            ahead > 0.0 && ahead < 50.0
        }));
        for _ in 0..30 {
            simulation.step(FIXED_STEP);
        }
        assert!(simulation.particles().iter().all(|particle| {
            particle.position.iter().all(|value| value.is_finite())
                && particle.velocity.iter().all(|value| value.is_finite())
        }));
    }

    #[test]
    fn foam_is_attracted_to_the_surface() {
        let mut simulation = OceanSimulation::with_wave_resolution(1, 16);
        simulation.settings_mut().turbulence = 0.0;
        simulation.settings_mut().wind = 0.0;
        let surface = simulation.sample(0.0, 0.0).height;
        simulation.particles[0] = Particle {
            position: [0.0, surface + 1.0, 0.0],
            velocity: [0.0; 3],
            age: 0.0,
            lifetime: 100.0,
            kind: FOAM,
            ..Particle::default()
        };
        let before = (simulation.particles[0].position[1] - surface).abs();
        simulation.step(FIXED_STEP);
        let surface = simulation.sample(0.0, 0.0).height;
        let after = (simulation.particles[0].position[1] - surface).abs();
        assert!(after < before);
    }

    #[test]
    fn foam_follows_renewing_current_when_wind_is_zero() {
        let mut simulation = OceanSimulation::with_wave_resolution(1, 16);
        {
            let settings = simulation.settings_mut();
            settings.swell_height = 0.0;
            settings.ripple_strength = 0.0;
            settings.capillary = 0.0;
            settings.wind = 0.0;
            settings.turbulence = 0.0;
            settings.buoyancy = 0.0;
            settings.gravity = 0.0;
            settings.drag = 0.0;
        }
        let surface = simulation.sample(0.0, 0.0).height;
        simulation.particles[0] = Particle {
            position: [0.0, surface + 0.025, 0.0],
            velocity: [0.0; 3],
            age: 0.0,
            lifetime: 100.0,
            kind: FOAM,
            ..Particle::default()
        };
        simulation.step(FIXED_STEP);
        let particle = simulation.particles[0];
        let current_speed = particle.velocity[0].hypot(particle.velocity[2]);
        assert!(
            current_speed > 0.00001,
            "foam should advect with the renewable surface current even in calm wind: {current_speed}"
        );
        assert!(particle.position.iter().all(|value| value.is_finite()));
    }

    #[test]
    fn ripple_ring_is_bounded_and_feeds_the_wave_field() {
        let mut simulation = OceanSimulation::with_wave_resolution(0, 16);
        assert!(simulation.wave().data().iter().all(|value| *value == 0.0));
        for index in 0..(MAX_RIPPLES + 3) {
            simulation.add_ripple(index as f32, 0.0, 0.5);
        }
        assert!(simulation.wave().data().iter().any(|value| *value != 0.0));
        let before = simulation.wave().data().to_vec();
        simulation.step(FIXED_STEP);
        assert_ne!(simulation.wave().data(), before);
        assert_eq!(simulation.ripples().len(), MAX_RIPPLES);
        assert_eq!(simulation.ripple_cursor, 3);
        assert!(simulation.ripples().iter().any(|ripple| ripple.x == 10.0));

        let source = implementation_source();
        assert!(source.contains("self.wave.drop("));
        assert!(source.contains("self.wave.step()"));
        assert!(source.contains("MAX_IMPACTS_PER_STEP"));
    }

    #[test]
    fn props_are_clamped_and_include_the_standard_levers() {
        let mut scene = Ocean2::with_particle_count(2);
        scene.apply_props(|key| match key {
            "swellHeight" => Some(99.0),
            "turbulence" => Some(-4.0),
            "particleSize" => Some(f32::NAN),
            "dof" => Some(99.0),
            "antialias" => Some(-3.0),
            _ => None,
        });
        assert_eq!(scene.sim.settings().swell_height, 3.0);
        assert_eq!(scene.sim.settings().turbulence, 0.0);
        assert_eq!(scene.sim.settings().particle_size, 0.085);
        assert_eq!(scene.sim.settings().dof, 1.0);
        assert_eq!(scene.sim.settings().antialias, 0.0);

        let props = scene.props();
        assert_eq!(props.len(), OCEAN2_PROPS.len() + 6);
        assert_eq!(props[0].name, "gain");
        for name in [
            "swellHeight",
            "rippleStrength",
            "capillary",
            "dof",
            "antialias",
        ] {
            assert!(props.iter().any(|prop| prop.name == name), "missing {name}");
        }
        for (name, default) in [("particleSize", 0.085), ("dof", 0.35), ("antialias", 1.0)] {
            let prop = props.iter().find(|prop| prop.name == name).unwrap();
            assert_eq!(prop.default, default, "wrong default for {name}");
        }
        let legacy = marker(&["sea", "Height"]);
        assert!(!props.iter().any(|prop| prop.name == legacy));
        assert_eq!(scene.name(), "Ocean2");
        assert_eq!(scene.meta().category, "3d-scenes");
    }
}
