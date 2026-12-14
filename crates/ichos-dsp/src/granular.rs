//! A granular engine: many short, windowed grains read from a source
//! recording, each with its own position, pitch, direction and pan.
//!
//! Grains are scheduled sample-accurately. The level stays steady as density
//! and size change, because the output is scaled by the expected number of
//! overlapping grains. Nothing allocates after [`Granular::new`]:
//! the grain pool and window are fixed, and the source is shared through an
//! `Arc`.
//!
//! ```
//! use ichos_dsp::granular::{GrainSource, Granular};
//! use std::sync::Arc;
//!
//! let tone: Vec<f32> = (0..48_000).map(|i| (i as f32 * 0.05).sin()).collect();
//! let mut grains = Granular::new(64, 48_000.0);
//! grains.set_source(Arc::new(GrainSource::mono(tone, 48_000.0)));
//! grains.settings.density = 40.0;
//! grains.settings.pitch = 7.0; // a fifth up, same speed through the source
//! let (mut left, mut right) = (vec![0.0; 512], vec![0.0; 512]);
//! grains.render(&mut left, &mut right);
//! ```

use std::sync::Arc;

/// The recording grains are read from: one or two channels at its own rate.
#[derive(Debug, Clone)]
pub struct GrainSource {
    channels: Vec<Vec<f32>>,
    sample_rate: f64,
}

impl GrainSource {
    /// `channels` of equal length (the shortest sets the length); one or two
    /// are used, more are ignored.
    pub fn new(mut channels: Vec<Vec<f32>>, sample_rate: f64) -> Self {
        channels.truncate(2);
        let len = channels.iter().map(Vec::len).min().unwrap_or(0);
        channels.iter_mut().for_each(|c| c.truncate(len));
        Self {
            channels,
            sample_rate,
        }
    }

    pub fn mono(samples: Vec<f32>, sample_rate: f64) -> Self {
        Self::new(vec![samples], sample_rate)
    }

    pub fn len(&self) -> usize {
        self.channels.first().map_or(0, Vec::len)
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    pub fn sample_rate(&self) -> f64 {
        self.sample_rate
    }

    /// Cubic (Catmull-Rom) read at a fractional, wrapping position.
    #[inline]
    fn read(&self, channel: usize, pos: f64) -> f32 {
        let data = &self.channels[channel.min(self.channels.len() - 1)];
        let len = data.len() as i64;
        let i = pos.floor() as i64;
        let t = (pos - i as f64) as f32;
        let at = |k: i64| data[(i + k).rem_euclid(len) as usize];
        let (y0, y1, y2, y3) = (at(-1), at(0), at(1), at(2));
        y1 + 0.5
            * t
            * (y2 - y0
                + t * (2.0 * y0 - 5.0 * y1 + 4.0 * y2 - y3 + t * (3.0 * (y1 - y2) + y3 - y0)))
    }
}

/// The envelope each grain is shaped by.
#[derive(Debug, Clone, Copy, PartialEq)]
#[non_exhaustive]
pub enum GrainWindow {
    /// Smooth all the way: the classic cloud.
    Hann,
    /// Flat in the middle with raised-cosine edges, `0..=1` of the grain
    /// spent fading (1 is Hann): grains that keep more of their source.
    Tukey(f32),
    /// Instant start, smooth decay: percussive grains.
    Decay,
}

/// How the engine plays; change any field at any time.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct GrainSettings {
    /// Where grains start in the source, `0..1`, on top of the moving playhead.
    pub position: f32,
    /// Random spread of start positions, in seconds either side.
    pub spray: f32,
    /// How fast the playhead moves through the source: 1 plays it at its
    /// own speed, 0 freezes it, 0.5 stretches it to twice as long, negative
    /// goes backwards. Independent of pitch.
    pub speed: f32,
    /// Grain length in seconds.
    pub size: f32,
    /// Grains started per second.
    pub density: f32,
    /// How irregular the timing is: 0 is a steady pulse, 1 fully random
    /// (Poisson) arrivals.
    pub chaos: f32,
    /// Grain pitch in semitones.
    pub pitch: f32,
    /// Random pitch spread, in semitones either side.
    pub pitch_spread: f32,
    /// How far grains spread across the stereo field, `0..=1`.
    pub pan_spread: f32,
    /// The chance a grain plays backwards, `0..=1`.
    pub reverse: f32,
    pub window: GrainWindow,
    /// Output gain (linear).
    pub gain: f32,
}

impl Default for GrainSettings {
    fn default() -> Self {
        Self {
            position: 0.0,
            spray: 0.02,
            speed: 1.0,
            size: 0.08,
            density: 30.0,
            chaos: 0.3,
            pitch: 0.0,
            pitch_spread: 0.0,
            pan_spread: 0.5,
            reverse: 0.0,
            window: GrainWindow::Hann,
            gain: 1.0,
        }
    }
}

#[derive(Debug, Clone, Copy, Default)]
struct Grain {
    /// Read position in source samples.
    pos: f64,
    /// Source samples per output sample (negative backwards).
    step: f64,
    /// Window position, 0..1, and its increment.
    phase: f32,
    phase_step: f32,
    gains: [f32; 2],
    active: bool,
}

const WINDOW_SIZE: usize = 1024;

/// The granular engine. See the [module docs](self).
#[derive(Debug, Clone)]
pub struct Granular {
    pub settings: GrainSettings,
    source: Option<Arc<GrainSource>>,
    grains: Vec<Grain>,
    window: [f32; WINDOW_SIZE + 1],
    window_shape: Option<GrainWindow>,
    sample_rate: f64,
    /// Playhead in source samples.
    playhead: f64,
    /// Samples until the next grain starts.
    until_next: f64,
    rng: u32,
    dropped: u64,
}

impl Granular {
    /// An engine that plays at most `max_grains` at once (64 is plenty for
    /// dense clouds). Allocates; call off the audio thread.
    pub fn new(max_grains: usize, sample_rate: f64) -> Self {
        Self {
            settings: GrainSettings::default(),
            source: None,
            grains: vec![Grain::default(); max_grains.max(1)],
            window: [0.0; WINDOW_SIZE + 1],
            window_shape: None,
            sample_rate,
            playhead: 0.0,
            until_next: 0.0,
            rng: 0x2545_f491,
            dropped: 0,
        }
    }

    pub fn set_sample_rate(&mut self, sample_rate: f64) {
        self.sample_rate = sample_rate;
    }

    /// Changes the recording. Playing grains stop; the old source is dropped
    /// here, so swap on the audio thread only if something else still holds it.
    pub fn set_source(&mut self, source: Arc<GrainSource>) {
        self.source = Some(source);
        self.reset();
    }

    pub fn source(&self) -> Option<&Arc<GrainSource>> {
        self.source.as_ref()
    }

    /// Picks the random sequence: the same seed and settings give the same output.
    pub fn seed(&mut self, seed: u32) {
        self.rng = seed.max(1);
    }

    /// Stops every grain and returns the playhead to the start.
    pub fn reset(&mut self) {
        self.grains.iter_mut().for_each(|g| g.active = false);
        self.playhead = 0.0;
        self.until_next = 0.0;
    }

    /// Grains sounding now.
    pub fn active_grains(&self) -> usize {
        self.grains.iter().filter(|g| g.active).count()
    }

    /// Grains that couldn't start because every slot was busy, since creation.
    /// Raise `max_grains` if this climbs.
    pub fn dropped_grains(&self) -> u64 {
        self.dropped
    }

    /// The playhead, `0..1` through the source (for a display).
    pub fn playhead(&self) -> f32 {
        self.source
            .as_ref()
            .filter(|s| !s.is_empty())
            .map_or(0.0, |s| (self.playhead / s.len() as f64) as f32)
    }

    /// Adds the grains' output to `left` and `right` (equal lengths), which
    /// lets several engines (one per voice, say) share a buffer.
    pub fn render(&mut self, left: &mut [f32], right: &mut [f32]) {
        let Some(source) = self.source.clone() else {
            return;
        };
        if source.is_empty() || self.sample_rate <= 0.0 {
            return;
        }
        self.update_window();
        let s = self.settings;
        let len = source.len() as f64;
        let rate = source.sample_rate() / self.sample_rate;
        let interval = self.sample_rate / f64::from(s.density.max(0.01));
        // the level of one grain over the expected overlap: steady loudness
        let overlap = (f64::from(s.density) * f64::from(s.size.max(1e-4))).max(1.0);
        let level = s.gain / (overlap as f32).sqrt();
        let stereo = source.channels.len() > 1;
        let advance = f64::from(s.speed) * rate;

        for (l, r) in left.iter_mut().zip(right.iter_mut()) {
            self.until_next -= 1.0;
            while self.until_next <= 0.0 {
                self.spawn(&source, rate);
                let jitter = f64::from(s.chaos.clamp(0.0, 1.0));
                let wait =
                    interval * ((1.0 - jitter) + jitter * -f64::from(self.unit().max(1e-6)).ln());
                self.until_next += wait.max(1.0);
            }
            let (mut out_l, mut out_r) = (0.0f32, 0.0f32);
            for g in self.grains.iter_mut().filter(|g| g.active) {
                let w = {
                    let x = g.phase * WINDOW_SIZE as f32;
                    let i = (x as usize).min(WINDOW_SIZE - 1);
                    self.window[i] + (self.window[i + 1] - self.window[i]) * (x - i as f32)
                };
                let (a, b) = if stereo {
                    (source.read(0, g.pos), source.read(1, g.pos))
                } else {
                    let m = source.read(0, g.pos);
                    (m, m)
                };
                out_l += a * w * g.gains[0];
                out_r += b * w * g.gains[1];
                g.pos += g.step;
                g.phase += g.phase_step;
                if g.phase >= 1.0 {
                    g.active = false;
                }
            }
            *l += out_l * level;
            *r += out_r * level;
            self.playhead = (self.playhead + advance).rem_euclid(len);
        }
    }

    fn spawn(&mut self, source: &GrainSource, rate: f64) {
        let s = self.settings;
        let Some(slot) = self.grains.iter().position(|g| !g.active) else {
            self.dropped += 1;
            return;
        };
        let len = source.len() as f64;
        let size = (f64::from(s.size.max(1e-4)) * self.sample_rate).max(2.0);
        let semis = s.pitch + s.pitch_spread * self.bipolar();
        let step = rate * 2f64.powf(f64::from(semis) / 12.0);
        let spray = f64::from(s.spray) * source.sample_rate() * f64::from(self.bipolar());
        let start = self.playhead + f64::from(s.position.clamp(0.0, 1.0)) * len + spray;
        let backwards = self.unit() < s.reverse;
        // a reversed grain covers the same stretch of source, read from its end
        let (pos, step) = if backwards {
            (start + step * size, -step)
        } else {
            (start, step)
        };
        let pan =
            (s.pan_spread.clamp(0.0, 1.0) * self.bipolar() + 1.0) * std::f32::consts::FRAC_PI_4;
        // equal power, scaled so a centred grain is at unity on both sides
        let gains = [
            pan.cos() * std::f32::consts::SQRT_2,
            pan.sin() * std::f32::consts::SQRT_2,
        ];
        self.grains[slot] = Grain {
            pos: pos.rem_euclid(len),
            step,
            phase: 0.0,
            phase_step: (1.0 / size) as f32,
            gains,
            active: true,
        };
    }

    fn update_window(&mut self) {
        let shape = self.settings.window;
        if self.window_shape == Some(shape) {
            return;
        }
        self.window_shape = Some(shape);
        for (i, w) in self.window.iter_mut().enumerate() {
            let t = i as f32 / WINDOW_SIZE as f32;
            *w = match shape {
                GrainWindow::Hann => hann(t),
                GrainWindow::Tukey(taper) => {
                    let edge = (taper.clamp(0.0, 1.0) * 0.5).max(1e-3);
                    if t < edge {
                        hann(t / edge * 0.5)
                    } else if t > 1.0 - edge {
                        hann(0.5 + (t - (1.0 - edge)) / edge * 0.5)
                    } else {
                        1.0
                    }
                }
                // a short fade in avoids a click; then an exponential-like fall
                GrainWindow::Decay => (t / 0.01).min(1.0) * (1.0 - t).powi(3),
            };
        }
    }

    /// Uniform in 0..1 (xorshift).
    fn unit(&mut self) -> f32 {
        let mut x = self.rng;
        x ^= x << 13;
        x ^= x >> 17;
        x ^= x << 5;
        self.rng = x;
        (x >> 8) as f32 / (1u32 << 24) as f32
    }

    /// Uniform in -1..1.
    fn bipolar(&mut self) -> f32 {
        self.unit() * 2.0 - 1.0
    }
}

fn hann(t: f32) -> f32 {
    0.5 - 0.5 * (t * std::f32::consts::TAU).cos()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sine(hz: f32, seconds: f32) -> Arc<GrainSource> {
        let n = (48_000.0 * seconds) as usize;
        Arc::new(GrainSource::mono(
            (0..n)
                .map(|i| (i as f32 * hz / 48_000.0 * std::f32::consts::TAU).sin())
                .collect(),
            48_000.0,
        ))
    }

    fn render(g: &mut Granular, frames: usize) -> (Vec<f32>, Vec<f32>) {
        let (mut l, mut r) = (vec![0.0; frames], vec![0.0; frames]);
        for (l, r) in l.chunks_mut(256).zip(r.chunks_mut(256)) {
            g.render(l, r);
        }
        (l, r)
    }

    /// Frequency by counting rising zero crossings in the middle of the signal.
    fn frequency(x: &[f32]) -> f32 {
        let crossings = x.windows(2).filter(|w| w[0] <= 0.0 && w[1] > 0.0).count();
        crossings as f32 * 48_000.0 / x.len() as f32
    }

    #[test]
    fn grains_follow_the_density_and_pitch() {
        let mut g = Granular::new(64, 48_000.0);
        g.set_source(sine(200.0, 1.0));
        g.settings = GrainSettings {
            density: 50.0,
            chaos: 0.0,
            size: 0.1,
            spray: 0.0,
            pan_spread: 0.0,
            window: GrainWindow::Tukey(0.2),
            ..GrainSettings::default()
        };
        let (l, r) = render(&mut g, 48_000);
        assert_eq!(l, r, "no pan spread: centred");
        assert!(l.iter().all(|s| s.is_finite() && s.abs() < 4.0));
        // 50 grains a second of 0.1 s: five overlap
        assert_eq!(g.active_grains(), 5);
        assert_eq!(g.dropped_grains(), 0);
        // grains are read in phase with one another here (the playhead moves at
        // speed 1), so the pitch survives
        assert!(
            (frequency(&l[4_800..]) - 200.0).abs() < 4.0,
            "{}",
            frequency(&l[4_800..])
        );

        g.reset();
        g.settings.pitch = 12.0;
        g.settings.density = 10.0;
        g.settings.size = 0.1; // grains one after another
        g.settings.chaos = 0.0;
        let (l, _) = render(&mut g, 48_000);
        assert!(
            (frequency(&l) - 400.0).abs() < 8.0,
            "an octave up: {}",
            frequency(&l)
        );
    }

    #[test]
    fn the_level_holds_as_density_rises() {
        let rms = |density: f32| {
            let mut g = Granular::new(256, 48_000.0);
            g.set_source(sine(150.0, 2.0));
            g.settings = GrainSettings {
                density,
                size: 0.1,
                spray: 0.5,
                pan_spread: 0.0,
                ..GrainSettings::default()
            };
            let (l, _) = render(&mut g, 96_000);
            (l[24_000..].iter().map(|s| s * s).sum::<f32>() / 72_000.0).sqrt()
        };
        let (sparse, dense) = (rms(20.0), rms(200.0));
        // random phases add as power, so the loudness stays within a few dB
        assert!(
            (dense / sparse).log10().abs() * 20.0 < 3.0,
            "{sparse} vs {dense}"
        );
    }

    #[test]
    fn reversed_grains_read_backwards_and_freeze_holds_still() {
        // a rising ramp: forwards grains rise, reversed grains fall
        let ramp: Vec<f32> = (0..48_000).map(|i| i as f32 / 48_000.0).collect();
        let mut g = Granular::new(8, 48_000.0);
        g.set_source(Arc::new(GrainSource::mono(ramp, 48_000.0)));
        g.settings = GrainSettings {
            density: 10.0,
            chaos: 0.0,
            size: 0.05,
            spray: 0.0,
            speed: 0.0,
            position: 0.5,
            pan_spread: 0.0,
            reverse: 1.0,
            window: GrainWindow::Tukey(0.1),
            ..GrainSettings::default()
        };
        let (l, _) = render(&mut g, 2_400);
        // the flat middle of the first grain, divided by the window (1 there)
        assert!(l[600] > l[1_800], "falling: {} then {}", l[600], l[1_800]);
        // frozen: the next grain starts at the same place
        render(&mut g, 4_800 - 2_400); // to the next grain, 0.1 s on
        let (l3, _) = render(&mut g, 2_400);
        assert!(
            (l3[600] - l[600]).abs() < 1e-4,
            "same grain again: {} vs {}",
            l3[600],
            l[600]
        );
        assert_eq!(g.playhead(), 0.0);
    }

    #[test]
    fn stereo_spread_and_full_pools() {
        let mut g = Granular::new(2, 48_000.0);
        g.set_source(sine(300.0, 0.5));
        g.seed(9);
        g.settings = GrainSettings {
            density: 200.0,
            size: 0.2,
            pan_spread: 1.0,
            ..GrainSettings::default()
        };
        let (l, r) = render(&mut g, 24_000);
        assert_ne!(l, r, "spread grains differ between sides");
        assert!(g.dropped_grains() > 0, "40 grains wanted at once, 2 slots");
        assert!(l.iter().chain(&r).all(|s| s.is_finite()));
        // no source: silence, nothing touched
        let mut quiet = Granular::new(4, 48_000.0);
        let (l, _) = render(&mut quiet, 512);
        assert!(l.iter().all(|s| *s == 0.0));
    }
}
