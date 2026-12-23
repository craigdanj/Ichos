use super::{DelayLine, OutOfRange, flush, for_each_frame, in_ranges};
use crate::Smoother;
use std::f32::consts::TAU;

/// The settings of a [`StereoDelay`].
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct DelaySettings {
    /// Time between repeats, over 0. Times longer than the delay was
    /// prepared for play at the longest it has.
    ///
    /// For a time in note lengths, synced to the host's tempo, use
    /// `ichos::tempo::NoteValue::seconds`.
    pub time_ms: f32,
    /// How loud each repeat is compared to the last, `0..=0.99`.
    pub feedback: f32,
    /// Cutoff of the low-pass each repeat goes through on its way round, so
    /// echoes darken as they fade, `20..=20_000` Hz.
    pub tone_hz: f32,
    /// How much each repeat swaps sides, `0..=1`.
    pub cross: f32,
    /// How much of the input starts on the left, as mono, instead of on its
    /// own side, `0..=1`.
    pub spread: f32,
    /// Level of the echoes, added to the dry signal, `0..=1`.
    pub level: f32,
}

impl Default for DelaySettings {
    /// 350 ms, a few darkening repeats, each side its own.
    fn default() -> Self {
        Self {
            time_ms: 350.0,
            feedback: 0.35,
            tone_hz: 5_000.0,
            cross: 0.0,
            spread: 0.0,
            level: 0.3,
        }
    }
}

impl DelaySettings {
    /// Echoes that bounce between the sides, starting on the left
    /// ([`cross`](Self::cross) and [`spread`](Self::spread) both 1), or with
    /// each side repeating on its own.
    #[must_use]
    pub fn with_ping_pong(mut self, on: bool) -> Self {
        self.cross = if on { 1.0 } else { 0.0 };
        self.spread = self.cross;
        self
    }
}

/// A stereo echo: repeats that darken as they fade, stay on their side or
/// bounce between the two (ping-pong), and slide in pitch like tape when the
/// time changes, instead of clicking.
///
/// ```
/// use ichos_dsp::fx::{DelaySettings, StereoDelay};
///
/// let mut echo = StereoDelay::default();
/// echo.prepare(48_000.0, 2.0); // up to 2 seconds
/// let settings = DelaySettings { time_ms: 10.0, level: 1.0, ..Default::default() };
/// echo.set(&settings.with_ping_pong(true)).unwrap();
/// echo.reset();
/// let (mut left, mut right) = (vec![0.0f32; 1_024], vec![0.0f32; 1_024]);
/// left[0] = 1.0;
/// echo.process(&mut [&mut left[..], &mut right[..]]);
/// assert_eq!(left[480], 0.5); // the first echo, 10 ms later: half, as mono
/// assert!(right[960] > 0.0); // the next is on the other side
/// ```
#[derive(Debug, Clone)]
pub struct StereoDelay {
    sample_rate: f32,
    lines: [DelayLine; 2],
    settings: DelaySettings,
    longest: f32,
    /// The time now and where it's going, in samples. In `f32` the last
    /// steps of a glide would round to nothing and stop it short.
    time: f64,
    time_target: f64,
    glide_ms: f32,
    glide: f64,
    /// The low-pass in the feedback path.
    low: [f32; 2],
    low_step: f32,
    feedback: Smoother,
    cross: Smoother,
    spread: Smoother,
    level: Smoother,
}

impl Default for StereoDelay {
    fn default() -> Self {
        Self {
            sample_rate: 48_000.0,
            lines: Default::default(),
            settings: DelaySettings::default(),
            longest: 2.0,
            time: 2.0,
            time_target: 2.0,
            glide_ms: 80.0,
            glide: 1.0,
            low: [0.0; 2],
            low_step: 1.0,
            feedback: Smoother::new(20.0),
            cross: Smoother::new(20.0),
            spread: Smoother::new(20.0),
            level: Smoother::new(20.0),
        }
    }
}

impl StereoDelay {
    /// Makes room for echoes up to `max_seconds` apart. Call off the audio
    /// thread: it allocates.
    pub fn prepare(&mut self, sample_rate: f64, max_seconds: f32) {
        self.sample_rate = sample_rate as f32;
        self.longest = (max_seconds * self.sample_rate).max(2.0);
        let samples = self.longest.ceil() as usize + 1;
        self.lines = [DelayLine::new(samples), DelayLine::new(samples)];
        for s in [
            &mut self.feedback,
            &mut self.cross,
            &mut self.spread,
            &mut self.level,
        ] {
            s.set_sample_rate(sample_rate);
        }
        self.set_glide_ms(self.glide_ms);
        self.apply();
        self.reset();
    }

    /// Changes the settings, smoothly. Fine to call every block.
    pub fn set(&mut self, settings: &DelaySettings) -> Result<(), OutOfRange> {
        let s = settings;
        in_ranges(
            &[s.time_ms, s.feedback, s.tone_hz, s.cross, s.spread, s.level],
            &[
                (f32::MIN_POSITIVE, f32::MAX),
                (0.0, 0.99),
                (20.0, 20_000.0),
                (0.0, 1.0),
                (0.0, 1.0),
                (0.0, 1.0),
            ],
        )?;
        if self.settings != *s {
            self.settings = *s;
            self.apply();
        }
        Ok(())
    }

    /// How long a change of time takes to get 63% of the way (80 ms at
    /// first). The repeats slide in pitch meanwhile.
    pub fn set_glide_ms(&mut self, ms: f32) {
        self.glide_ms = ms.max(0.0);
        let samples = f64::from(self.glide_ms) * 0.001 * f64::from(self.sample_rate);
        self.glide = if samples > 0.0 {
            1.0 - (-1.0 / samples).exp()
        } else {
            1.0
        };
    }

    fn apply(&mut self) {
        let s = self.settings;
        // the line is read before it's written, so two samples is the least
        let samples = f64::from(s.time_ms) * 0.001 * f64::from(self.sample_rate);
        self.time_target = samples.clamp(2.0, f64::from(self.longest));
        self.low_step = 1.0 - (-TAU * s.tone_hz / self.sample_rate).exp();
        self.feedback.set_target(s.feedback);
        self.cross.set_target(s.cross);
        self.spread.set_target(s.spread);
        self.level.set_target(s.level);
    }

    /// Clears the echoes and jumps to the current settings.
    pub fn reset(&mut self) {
        self.lines.iter_mut().for_each(DelayLine::clear);
        self.low = [0.0; 2];
        self.time = self.time_target;
        self.feedback.reset(self.settings.feedback);
        self.cross.reset(self.settings.cross);
        self.spread.reset(self.settings.spread);
        self.level.reset(self.settings.level);
    }

    /// Takes one frame in and returns the echoes alone, at full level, to
    /// process or mix yourself (on a send, say).
    #[inline]
    pub fn echoes(&mut self, left: f32, right: f32) -> [f32; 2] {
        let gap = self.time_target - self.time;
        // arrive, or the time would creep up on whole samples for ever
        self.time = if gap.abs() < 1e-3 {
            self.time_target
        } else {
            self.time + gap * self.glide
        };
        let feedback = self.feedback.next_sample();
        let cross = self.cross.next_sample();
        let spread = self.spread.next_sample();

        let at = (self.time - 1.0) as f32;
        let wet = [self.lines[0].read(at), self.lines[1].read(at)];
        for (low, wet) in self.low.iter_mut().zip(wet) {
            *low = flush(*low + (wet - *low) * self.low_step);
        }
        let [l, r] = self.low;
        let back = [l + (r - l) * cross, r + (l - r) * cross];
        let mono = 0.5 * (left + right);
        let input = [left + (mono - left) * spread, right * (1.0 - spread)];
        for i in 0..2 {
            self.lines[i].push(flush(input[i] + back[i] * feedback));
        }
        wet
    }

    /// Adds the echoes to one frame in place. A mono frame gets both sides,
    /// averaged; channels past the second pass through.
    #[inline]
    pub fn process_frame(&mut self, frame: &mut [f32]) {
        match frame {
            [] => {}
            [x] => {
                let [l, r] = self.echoes(*x, *x);
                *x += 0.5 * (l + r) * self.level.next_sample();
            }
            [left, right, ..] => {
                let [l, r] = self.echoes(*left, *right);
                let level = self.level.next_sample();
                *left += l * level;
                *right += r * level;
            }
        }
    }

    /// Adds the echoes to planar channel slices in place.
    pub fn process<C: AsMut<[f32]>>(&mut self, channels: &mut [C]) {
        for_each_frame(channels, |frame| self.process_frame(frame));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SR: f64 = 48_000.0;

    fn echo(settings: DelaySettings) -> StereoDelay {
        let mut d = StereoDelay::default();
        d.prepare(SR, 1.0);
        d.set(&settings).unwrap();
        d.reset();
        d
    }

    /// 10 ms apart, with nothing taken off the top.
    fn ten_ms() -> DelaySettings {
        DelaySettings {
            time_ms: 10.0,
            feedback: 0.5,
            tone_hz: 20_000.0,
            level: 1.0,
            ..Default::default()
        }
    }

    /// The echoes of a click on the left, as each side's sum around each
    /// repeat (the low-pass spreads a repeat over a few samples).
    fn repeats(settings: DelaySettings, count: usize) -> Vec<[f32; 2]> {
        let mut d = echo(settings);
        let out: Vec<[f32; 2]> = (0..480 * (count + 1))
            .map(|i| d.echoes(if i == 0 { 1.0 } else { 0.0 }, 0.0))
            .collect();
        (1..=count)
            .map(|n| {
                let at = &out[480 * n - 5..480 * n + 200];
                [0, 1].map(|c| at.iter().map(|f| f[c]).sum())
            })
            .collect()
    }

    fn close(a: &[[f32; 2]], b: &[[f32; 2]]) {
        let far = a
            .iter()
            .flatten()
            .zip(b.iter().flatten())
            .any(|(a, b)| (a - b).abs() > 1e-3);
        assert!(!far, "{a:?} isn't {b:?}");
    }

    #[test]
    fn repeats_stay_on_their_side_and_fade() {
        close(
            &repeats(ten_ms(), 3),
            &[[1.0, 0.0], [0.5, 0.0], [0.25, 0.0]],
        );
    }

    #[test]
    fn ping_pong_starts_left_as_mono_and_alternates() {
        close(
            &repeats(ten_ms().with_ping_pong(true), 4),
            &[[0.5, 0.0], [0.0, 0.25], [0.125, 0.0], [0.0, 0.0625]],
        );
    }

    #[test]
    fn the_time_is_exact() {
        for sr in [44_100.0, 48_000.0, 96_000.0] {
            let mut d = StereoDelay::default();
            d.prepare(sr, 1.0);
            d.set(&DelaySettings {
                time_ms: 100.0,
                ..ten_ms()
            })
            .unwrap();
            d.reset();
            let first = (0..sr as usize)
                .find(|&i| d.echoes(if i == 0 { 1.0 } else { 0.0 }, 0.0)[0].abs() > 0.5);
            assert_eq!(first, Some((sr * 0.1).round() as usize));
        }
    }

    #[test]
    fn each_repeat_is_darker() {
        let brightness = |hz: f32, repeat: usize| {
            let mut d = echo(DelaySettings {
                time_ms: 50.0,
                tone_hz: 2_000.0,
                ..ten_ms()
            });
            let (from, to) = (2_400 * repeat, 2_400 * (repeat + 1));
            (0..to)
                .map(|i| {
                    let burst = i < 2_400;
                    let x = (TAU * hz * i as f32 / 48_000.0).sin();
                    let [l, _] = d.echoes(if burst { x } else { 0.0 }, 0.0);
                    if i > from + 480 { l.abs() } else { 0.0 }
                })
                .fold(0.0, f32::max)
        };
        assert!(brightness(8_100.0, 1) > 0.95, "the first is as it went in");
        let low = brightness(100.0, 2) / brightness(100.0, 1);
        let high = brightness(8_100.0, 2) / brightness(8_100.0, 1);
        assert!((low - 0.5).abs() < 0.02, "{low}");
        assert!(high < 0.15, "{high}");
    }

    #[test]
    fn changing_the_time_glides_without_a_click() {
        let mut d = echo(DelaySettings {
            time_ms: 200.0,
            feedback: 0.0,
            ..ten_ms()
        });
        let mut last = 0.0f32;
        let mut jump = 0.0f32;
        for i in 0..120_000 {
            if i == 48_000 {
                d.set(&DelaySettings {
                    time_ms: 300.0,
                    feedback: 0.0,
                    ..ten_ms()
                })
                .unwrap();
            }
            let [x, _] = d.echoes((TAU * 200.0 * i as f32 / 48_000.0).sin(), 0.0);
            if i > 20_000 {
                jump = jump.max((x - last).abs());
            }
            last = x;
        }
        // the sine's own steepest step is 0.026, and more while it slides
        assert!(jump < 0.06, "jumped by {jump}");
        assert_eq!(d.time, 14_400.0, "and gets there");
    }

    #[test]
    fn full_feedback_stays_finite_and_bad_input_dies_out() {
        let mut d = echo(DelaySettings {
            feedback: 0.99,
            cross: 0.5,
            ..ten_ms()
        });
        d.echoes(f32::NAN, f32::INFINITY);
        let peak = (0..480_000)
            .flat_map(|i| d.echoes(if i % 97 < 48 { 1.0 } else { -1.0 }, 1.0))
            .fold(0.0f32, |m, x| m.max(x.abs()));
        assert!(peak.is_finite() && peak < 110.0, "{peak}");
    }

    #[test]
    fn settings_out_of_range_are_refused_and_long_times_capped() {
        let mut d = echo(ten_ms());
        for bad in [
            DelaySettings {
                feedback: 1.2,
                ..ten_ms()
            },
            DelaySettings {
                time_ms: 0.0,
                ..ten_ms()
            },
            DelaySettings {
                tone_hz: f32::NAN,
                ..ten_ms()
            },
        ] {
            assert_eq!(d.set(&bad), Err(OutOfRange));
        }
        assert_eq!(d.settings, ten_ms());
        d.set(&DelaySettings {
            time_ms: 5_000.0,
            ..ten_ms()
        })
        .unwrap();
        d.reset();
        assert_eq!(d.time, 48_000.0);
    }

    #[test]
    fn frames_and_blocks_agree_and_mono_works() {
        let settings = ten_ms().with_ping_pong(true);
        let (mut a, mut b) = (echo(settings), echo(settings));
        let input = |i: usize| (i as f32 * 0.07).sin();
        let mut left: Vec<f32> = (0..2_000).map(input).collect();
        let mut right = left.clone();
        a.process(&mut [&mut left[..], &mut right[..]]);
        for i in 0..2_000 {
            let mut f = [input(i), input(i)];
            b.process_frame(&mut f);
            assert_eq!(f, [left[i], right[i]]);
        }
        let mut mono = [vec![0.0f32; 1_000]];
        mono[0][0] = 1.0;
        echo(ten_ms()).process(&mut mono);
        assert_eq!(mono[0][480], 1.0);
        // unprepared, it only passes sound through
        let mut f = [0.5, 0.5];
        StereoDelay::default().process_frame(&mut f);
        assert_eq!(f, [0.5, 0.5]);
    }
}
