//! Render-loop pacing for the VmodV shell.
//!
//! The Electron worker renders at `store.state.fps.fps` (60 by default) and
//! advances per-frame work — tween frames, audio smoothing, canvas feedback —
//! once per paced frame. The VmodV winit loop used to redraw as fast as the
//! event loop allowed (~140 fps on a fast GPU), so those systems ran 2-4x
//! faster and visuals changed speed with the host frame rate. This pacer gives
//! the VmodV loop the same fixed cadence, independent of GPU speed.

use std::time::{Duration, Instant};

/// The default target when the store has no usable FPS value.
pub const DEFAULT_FPS: f64 = 60.0;

/// The lowest target the pacer accepts (one frame per second).
pub const MIN_FPS: f64 = 1.0;
/// The highest target the pacer accepts (1000 fps).
pub const MAX_FPS: f64 = 1000.0;

/// Convert a target frame rate into a frame interval.
///
/// Non-finite and non-positive values fall back to [`DEFAULT_FPS`]; the result
/// is clamped to [`MIN_FPS`]..=[`MAX_FPS`] so a corrupt store value cannot make
/// the loop spin or stall.
pub fn frame_interval(fps: f64) -> Duration {
    let fps = if fps.is_finite() && fps > 0.0 {
        fps.clamp(MIN_FPS, MAX_FPS)
    } else {
        DEFAULT_FPS
    };
    Duration::from_secs_f64(1.0 / fps)
}

/// A deadline-based frame clock.
///
/// `due` is true once the deadline has passed; `advance` schedules the next
/// frame from `now`, so a slow frame does not trigger a catch-up burst.
#[derive(Clone, Debug)]
pub struct FramePacer {
    interval: Duration,
    next: Instant,
}

impl FramePacer {
    /// A pacer that is due immediately at `now`.
    pub fn new(now: Instant, fps: f64) -> Self {
        Self {
            interval: frame_interval(fps),
            next: now,
        }
    }

    /// Change the target rate, keeping the current deadline.
    pub fn set_fps(&mut self, fps: f64) {
        self.interval = frame_interval(fps);
    }

    /// The current frame interval.
    pub fn interval(&self) -> Duration {
        self.interval
    }

    /// The next deadline.
    pub fn deadline(&self) -> Instant {
        self.next
    }

    /// Whether a frame is due at `now`.
    pub fn due(&self, now: Instant) -> bool {
        now >= self.next
    }

    /// Schedule the next frame after a frame rendered at `now`.
    ///
    /// The deadline advances from the previous one rather than from `now`, so
    /// ordinary frame-time jitter does not slowly stretch the cadence. If the
    /// next deadline is already in the past (a long stall), it jumps forward
    /// from `now` instead of firing a catch-up burst.
    pub fn advance(&mut self, now: Instant) {
        self.next += self.interval;
        if self.next <= now {
            self.next = now + self.interval;
        }
    }
}

/// Tempo used when the store has no usable BPM (`beats.bpm || 120`).
pub const FALLBACK_BPM: f64 = 120.0;

/// Musical beat phase, accumulated frame by frame from the live tempo.
///
/// Every module that syncs to the beat needs a phase that keeps running when
/// the tempo estimate changes: deriving it as `time * bpm / 60` would make the
/// phase jump every time the detector refines its BPM (a 1 BPM change after a
/// minute is already half a beat). Integrating `dt * bpm / 60` instead keeps
/// the phase continuous, so a checkbox can switch an orbit onto the beat grid
/// without the visual snapping.
#[derive(Clone, Copy, Debug, Default)]
pub struct BeatPhase {
    beats: f64,
}

impl BeatPhase {
    /// Advance the phase by `seconds` at `bpm`.
    ///
    /// Non-finite or non-positive time steps are ignored; an unusable tempo
    /// falls back to [`FALLBACK_BPM`] so the phase keeps moving before the
    /// detector reports.
    pub fn advance(&mut self, seconds: f64, bpm: f64) {
        if !seconds.is_finite() || seconds <= 0.0 {
            return;
        }
        let bpm = if bpm.is_finite() && bpm > 0.0 {
            bpm
        } else {
            FALLBACK_BPM
        };
        self.beats += seconds * bpm / 60.0;
    }

    /// Accumulated beats since the app started.
    pub fn beats(&self) -> f64 {
        self.beats
    }
}

/// Default virtual shader clock rate (frames per second).
pub const DEFAULT_SHADER_FPS: f64 = 60.0;

fn normalise_shader_fps(fps: f64) -> f64 {
    if fps.is_finite() && fps > 0.0 {
        fps.clamp(MIN_FPS, MAX_FPS)
    } else {
        DEFAULT_SHADER_FPS
    }
}

/// A virtual shader clock that advances at a fixed `shader_fps` rate while the
/// real render loop runs at any cadence.
///
/// This decouples shader animation time from the actual render/present FPS:
/// - `render_fps` (the [`FramePacer`]) controls how often a frame is rendered.
/// - `shader_fps` (this clock) controls how often shader time/frame advances.
///
/// At 144 rendered fps with 60 shader fps the clock ticks 60 times per second
/// (some renders see no tick, so shaders keep the same time/frame). At 12
/// rendered fps with 60 shader fps the clock advances 5 virtual ticks per
/// render so animation speed stays correct.
#[derive(Clone, Debug)]
pub struct ShaderClock {
    shader_fps: f64,
    interval: f64,
    accumulator: f64,
    frame_index: u64,
    time_seconds: f64,
    delta_seconds: f32,
}

impl ShaderClock {
    /// A clock at `shader_fps`, starting at time 0 / frame 0.
    pub fn new(shader_fps: f64) -> Self {
        let shader_fps = normalise_shader_fps(shader_fps);
        Self {
            shader_fps,
            interval: 1.0 / shader_fps,
            accumulator: 0.0,
            frame_index: 0,
            time_seconds: 0.0,
            delta_seconds: 0.0,
        }
    }

    /// Change the virtual shader rate. Takes effect on the next advance.
    pub fn set_fps(&mut self, shader_fps: f64) {
        let shader_fps = normalise_shader_fps(shader_fps);
        self.shader_fps = shader_fps;
        self.interval = 1.0 / shader_fps;
    }

    pub fn fps(&self) -> f64 {
        self.shader_fps
    }

    /// Virtual frame index (increments by 1 per virtual tick).
    pub fn frame_index(&self) -> u64 {
        self.frame_index
    }

    /// Virtual shader time in seconds.
    pub fn time_seconds(&self) -> f32 {
        self.time_seconds as f32
    }

    /// Delta for the most recent [`Self::advance`] in seconds.
    ///
    /// This is the total virtual time advanced during that render (0.0 when the
    /// clock did not tick, or a multiple of the virtual interval when a slow
    /// render catches up multiple ticks).
    pub fn delta_seconds(&self) -> f32 {
        self.delta_seconds
    }

    /// Advance the clock by real elapsed time `dt_seconds`.
    ///
    /// Returns the number of virtual ticks that occurred.
    pub fn advance(&mut self, dt_seconds: f64) -> u32 {
        let dt = if dt_seconds.is_finite() && dt_seconds > 0.0 {
            dt_seconds
        } else {
            0.0
        };
        self.accumulator += dt;
        let mut ticks: u32 = 0;
        // Cap catch-up to avoid spiralling after long stalls (e.g. window drag).
        // 4 seconds worth of virtual ticks is plenty; beyond that we resync.
        let max_ticks = ((self.shader_fps * 4.0).ceil() as u32).max(1);
        while self.accumulator + 1e-9 >= self.interval && ticks < max_ticks {
            self.accumulator -= self.interval;
            self.frame_index += 1;
            ticks += 1;
        }
        if ticks >= max_ticks && self.accumulator >= self.interval {
            // Long stall: resync to avoid burst.
            self.accumulator = 0.0;
        }
        let advanced = f64::from(ticks) * self.interval;
        self.time_seconds = self.frame_index as f64 * self.interval;
        self.delta_seconds = advanced as f32;
        ticks
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn interval_defaults_and_clamps() {
        assert_eq!(frame_interval(60.0), Duration::from_secs_f64(1.0 / 60.0));
        assert_eq!(frame_interval(0.0), frame_interval(DEFAULT_FPS));
        assert_eq!(frame_interval(f64::NAN), frame_interval(DEFAULT_FPS));
        assert_eq!(frame_interval(-5.0), frame_interval(DEFAULT_FPS));
        assert_eq!(frame_interval(10_000.0), frame_interval(MAX_FPS));
        assert_eq!(frame_interval(0.1), frame_interval(MIN_FPS));
    }

    #[test]
    fn pacer_is_due_immediately_then_waits_one_interval() {
        let start = Instant::now();
        let mut pacer = FramePacer::new(start, 60.0);
        assert!(pacer.due(start));

        pacer.advance(start);
        assert!(!pacer.due(start + Duration::from_millis(16)));
        assert!(pacer.due(start + Duration::from_millis(17)));
    }

    #[test]
    fn sixty_hertz_pacing_renders_sixty_frames_per_second() {
        let start = Instant::now();
        let mut pacer = FramePacer::new(start, 60.0);
        let mut rendered = 0;
        // Tick the clock at 1 ms, as the winit loop's wait deadline does.
        for millis in 0..=2_000 {
            let now = start + Duration::from_millis(millis);
            if pacer.due(now) {
                rendered += 1;
                pacer.advance(now);
            }
        }
        // 2 s at 60 fps is 121 frames from t=0 (0, 16.7, …, 2000).
        assert!(
            (119..=121).contains(&rendered),
            "expected ~120 frames in 2 s, got {rendered}"
        );
    }

    #[test]
    fn a_slow_frame_does_not_burst_catch_up() {
        let start = Instant::now();
        let mut pacer = FramePacer::new(start, 60.0);
        pacer.advance(start);
        let late = start + Duration::from_millis(500);
        assert!(pacer.due(late));
        pacer.advance(late);
        assert!(!pacer.due(late + Duration::from_millis(1)));
        assert!(pacer.due(late + Duration::from_millis(17)));
    }

    #[test]
    fn changing_the_target_rate_takes_effect_after_the_current_deadline() {
        let start = Instant::now();
        let mut pacer = FramePacer::new(start, 60.0);
        pacer.advance(start);

        // The already-scheduled 60 Hz deadline still fires.
        pacer.set_fps(30.0);
        assert!(pacer.due(start + Duration::from_millis(17)));

        // The following frame uses the new 30 Hz interval.
        pacer.advance(start + Duration::from_millis(17));
        assert!(!pacer.due(start + Duration::from_millis(34)));
        assert!(pacer.due(start + Duration::from_millis(50)));
    }

    #[test]
    fn shader_clock_defaults_and_clamps() {
        let clock = ShaderClock::new(60.0);
        assert_eq!(clock.fps(), 60.0);
        assert_eq!(clock.frame_index(), 0);
        assert_eq!(clock.time_seconds(), 0.0);

        assert_eq!(ShaderClock::new(0.0).fps(), DEFAULT_SHADER_FPS);
        assert_eq!(ShaderClock::new(f64::NAN).fps(), DEFAULT_SHADER_FPS);
        assert_eq!(ShaderClock::new(-1.0).fps(), DEFAULT_SHADER_FPS);
        assert_eq!(ShaderClock::new(10_000.0).fps(), MAX_FPS);
        assert_eq!(ShaderClock::new(0.1).fps(), MIN_FPS);
    }

    #[test]
    fn shader_clock_virtualizes_60fps_on_144hz_render() {
        // Render at 144fps, virtual shader at 60fps: ~60 shader ticks per second.
        let mut clock = ShaderClock::new(60.0);
        let dt = 1.0 / 144.0;
        let mut ticks = 0u32;
        for _ in 0..144 {
            ticks += clock.advance(dt);
        }
        assert!(
            (59..=61).contains(&ticks),
            "expected ~60 virtual ticks over 1s of 144fps renders, got {ticks}"
        );
        assert!(
            (59..=61).contains(&(clock.frame_index() as u32)),
            "frame index should track virtual ticks"
        );
        let t = clock.time_seconds();
        assert!(
            (t - 1.0).abs() < 0.03,
            "virtual time should be ~1s, got {t}"
        );
    }

    #[test]
    fn shader_clock_preserves_speed_when_render_is_slower_than_shader() {
        // Render at 12fps, virtual shader at 60fps: 5 virtual ticks per render,
        // 60 per second, so animation speed is preserved.
        let mut clock = ShaderClock::new(60.0);
        let dt = 1.0 / 12.0;
        let ticks = clock.advance(dt);
        assert_eq!(
            ticks, 5,
            "one 12fps frame should advance 5 virtual 60fps ticks"
        );
        assert_eq!(clock.frame_index(), 5);
        assert!((clock.delta_seconds() - (5.0 / 60.0)).abs() < 0.0001);
        assert!((clock.time_seconds() - (5.0 / 60.0)).abs() < 0.0001);
    }

    #[test]
    fn shader_clock_no_tick_when_dt_is_too_small() {
        let mut clock = ShaderClock::new(60.0);
        let ticks = clock.advance(0.001);
        assert_eq!(ticks, 0);
        assert_eq!(clock.frame_index(), 0);
        assert_eq!(clock.delta_seconds(), 0.0);
        // But accumulated time should carry over.
        let ticks = clock.advance(0.016);
        assert_eq!(ticks, 1);
        assert_eq!(clock.frame_index(), 1);
    }

    #[test]
    fn beat_phase_accumulates_from_the_tempo() {
        let mut phase = BeatPhase::default();
        assert_eq!(phase.beats(), 0.0);
        // One second at 120 BPM is two beats.
        phase.advance(1.0, 120.0);
        assert!((phase.beats() - 2.0).abs() < 1e-9, "{}", phase.beats());
        // Half a second at 60 BPM is half a beat.
        phase.advance(0.5, 60.0);
        assert!((phase.beats() - 2.5).abs() < 1e-9, "{}", phase.beats());
    }

    #[test]
    fn beat_phase_is_continuous_across_tempo_changes() {
        // The detector refining 120 -> 121 BPM must not re-scale the elapsed
        // beats; only the next interval uses the new tempo.
        let mut phase = BeatPhase::default();
        phase.advance(60.0, 120.0);
        let before = phase.beats();
        phase.advance(0.5, 121.0);
        assert!(
            (phase.beats() - (before + 0.5 * 121.0 / 60.0)).abs() < 1e-9,
            "tempo change rewound the phase: {} -> {}",
            before,
            phase.beats()
        );
    }

    #[test]
    fn beat_phase_falls_back_and_ignores_bad_steps() {
        let mut phase = BeatPhase::default();
        // No tempo yet: the fallback keeps the beat moving.
        phase.advance(1.0, 0.0);
        assert!((phase.beats() - 2.0).abs() < 1e-9);
        phase.advance(1.0, f64::NAN);
        assert!((phase.beats() - 4.0).abs() < 1e-9);
        // Bad time steps are ignored.
        phase.advance(f64::NAN, 120.0);
        phase.advance(-1.0, 120.0);
        phase.advance(0.0, 120.0);
        assert!((phase.beats() - 4.0).abs() < 1e-9);
    }

    #[test]
    fn shader_clock_change_rate() {
        let mut clock = ShaderClock::new(60.0);
        clock.advance(1.0 / 60.0);
        assert_eq!(clock.frame_index(), 1);
        clock.set_fps(30.0);
        assert_eq!(clock.fps(), 30.0);
        // Next tick at 30fps needs ~33ms.
        let ticks = clock.advance(1.0 / 60.0);
        assert_eq!(ticks, 0);
        let ticks = clock.advance(1.0 / 60.0);
        assert_eq!(ticks, 1);
        assert_eq!(clock.frame_index(), 2);
    }
}
