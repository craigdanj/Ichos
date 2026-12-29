use super::{LoopLoss, LoopTap, Ringing, SHORTEST, contact_samples, within};
use crate::{DcBlocker, DelayLine, fx::flush};
use std::f64::consts::{PI, TAU};

/// All-pass filters that make the string stiff.
const STAGES: usize = 8;
/// The overtone whose pitch the stiffness is matched at.
const MATCHED: u32 = 12;

/// What a [`ModelString`] is made of and where it's played.
///
/// Give it other values for other strings:
///
/// | | `decay` | `high_decay` | `stiffness` |
/// |---|---|---|---|
/// | steel guitar (the default) | 6 | 0.6 | 0.0001 |
/// | nylon guitar | 3 | 0.15 | 0.00005 |
/// | bass guitar | 10 | 0.3 | 0.0003 |
/// | harp | 5 | 0.4 | 0 |
/// | clanging wire | 8 | 1.5 | 0.005 |
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct StringSettings {
    /// Seconds for the note itself to fade by 60 dB, `0.01..=100`.
    pub decay: f32,
    /// Seconds for its highs, at 5 kHz, to fade by 60 dB. Shorter is duller;
    /// longer than `decay` counts as the same.
    pub high_decay: f32,
    /// How much thickness pulls the overtones sharp, `0..=0.02` (physicists
    /// call it the inharmonicity coefficient). 0 is a perfectly thin string,
    /// 0.0001 a guitar's, 0.001 a piano's in the middle, and more turns into
    /// clang. The first dozen overtones land within 5 cents of
    /// where they belong for a guitar, and 10 for a piano.
    pub stiffness: f32,
    /// Where it's plucked or struck, as a part of its length: `0.02..=0.5`,
    /// from right by the bridge (thin and bright) to the middle (hollow).
    /// Overtones that stand still there stay silent.
    pub position: f32,
    /// Where a magnetic pickup sits, as a part of its length from the bridge,
    /// for an electric guitar. `None` listens at the bridge, as the body of an
    /// acoustic one does.
    pub pickup: Option<f32>,
}

impl Default for StringSettings {
    fn default() -> Self {
        Self {
            decay: 6.0,
            high_decay: 0.6,
            stiffness: 0.0001,
            position: 0.18,
            pickup: None,
        }
    }
}

/// The movement a pluck or a strike starts, spread over the first round trip.
#[derive(Debug, Clone, Copy)]
struct Touch {
    plucked: bool,
    height: f64,
    /// How long the finger or hammer takes to let go, in samples.
    contact: f64,
    /// One round trip, in samples.
    period: f64,
    position: f64,
    /// Samples since it began.
    age: f64,
}

/// Goes smoothly from 0 to 1 while `t` goes from 0 to 1.
#[inline]
fn rise(t: f64) -> f64 {
    0.5 - 0.5 * (PI * t.clamp(0.0, 1.0)).cos()
}

/// A smooth bump, 0 at both ends and 1 in the middle.
#[inline]
fn bump(t: f64) -> f64 {
    0.5 - 0.5 * (TAU * t.clamp(0.0, 1.0)).cos()
}

impl Touch {
    /// The next sample of it, or `None` when it's over.
    #[inline]
    fn next_sample(&mut self) -> Option<f32> {
        let t = self.age;
        // the wave that set off the other way comes back this much later,
        // turned over by the end it bounced off
        let returns = self.position * self.period;
        let end = if self.plucked { self.period } else { returns } + self.contact;
        if t >= end {
            return None;
        }
        self.age += 1.0;
        let since = |start: f64| (t - start) / self.contact;
        let x = if self.plucked {
            // Letting go of a bent string sends a step each way, and the string
            // moves at a steady speed between the two: a rectangle, whose
            // overtones fall off gently as a plucked string's do. The second
            // half takes its average away, so nothing is left leaning.
            rise(since(0.0))
                - rise(since(returns))
                - self.position * (rise(since(0.0)) - rise(since(self.period)))
        } else {
            // a hammer gives a short push instead, which is brighter
            bump(since(0.0)) - bump(since(returns))
        };
        Some((self.height * x) as f32)
    }
}

/// A string to pluck, strike or feed with any sound.
///
/// It runs until it has rung out: make one for each voice, tune it with
/// [`set`](Self::set), then [`pluck`](Self::pluck) or [`strike`](Self::strike)
/// it and call [`process`](Self::process) every sample. When the key comes up,
/// [`damp`](Self::damp) it.
///
/// ```
/// use ichos_dsp::physical::{ModelString, StringSettings};
///
/// let mut string = ModelString::new(48_000.0, 40.0); // notes down to 40 Hz
/// string.set(110.0, StringSettings::default());
/// string.pluck(0.8, 0.6); // fairly loud, with a pick
/// let mut out = [0.0f32; 512];
/// for x in &mut out {
///     *x = string.process(0.0);
/// }
/// assert!(string.is_active());
/// string.damp(0.1); // the finger stops it
/// ```
///
/// The input of `process` goes in at the bridge. A little of another string's
/// sound makes this one hum along, and a burst of noise gives the rougher
/// attack of the classic Karplus-Strong pluck.
///
/// For bends and vibrato, call [`set_frequency`](Self::set_frequency) as
/// often as you like, every sample if need be.
#[derive(Debug, Clone)]
pub struct ModelString {
    sample_rate: f64,
    lowest_hz: f64,
    hz: f64,
    settings: StringSettings,
    /// Seconds given to `damp`, until the next `set`.
    damped: Option<f32>,
    /// One round trip of the wave, less what the filters take.
    line: DelayLine,
    tap: LoopTap,
    loss: LoopLoss,
    /// The all-pass filters' shared setting, 0 or below, and their memories.
    stretch: f32,
    stages: [f32; STAGES],
    input: DcBlocker,
    touch: Option<Touch>,
    ringing: Ringing,
}

/// How long an all-pass filter set to `c` holds up a wave of `w` radians per
/// sample. Below 0 it holds up lows for longer than highs.
fn stage_delay(c: f64, w: f64) -> f64 {
    1.0 - 2.0 * (c * w.sin()).atan2(1.0 + c * w.cos()) / w
}

impl ModelString {
    /// A silent string which can be tuned down to `lowest_hz` (10 or more).
    /// Allocates; call off the audio thread.
    pub fn new(sample_rate: f64, lowest_hz: f32) -> Self {
        let sample_rate = sample_rate.max(1_000.0);
        let lowest_hz = f64::from(lowest_hz.max(10.0));
        let mut string = Self {
            sample_rate,
            lowest_hz,
            hz: 0.0,
            settings: StringSettings::default(),
            damped: None,
            line: DelayLine::new((sample_rate / lowest_hz) as usize + super::TAPS),
            tap: LoopTap::default(),
            loss: LoopLoss::default(),
            stretch: 0.0,
            stages: [0.0; STAGES],
            input: DcBlocker::new(sample_rate),
            touch: None,
            ringing: Ringing::new(sample_rate, lowest_hz),
        };
        string.set(220.0, StringSettings::default());
        string
    }

    /// Tunes the string to `hz` and gives it its material, lifting any
    /// [`damp`](Self::damp)ing. Call it when a note starts: it keeps ringing if
    /// it was. Values outside their range are brought into it.
    pub fn set(&mut self, hz: f32, settings: StringSettings) {
        self.settings = StringSettings {
            decay: within(settings.decay, 0.01, 100.0),
            high_decay: within(settings.high_decay, 0.001, 100.0),
            stiffness: within(settings.stiffness, 0.0, 0.02),
            position: within(settings.position, 0.02, 0.5),
            pickup: settings.pickup.map(|p| within(p, 0.01, 0.5)),
        };
        self.damped = None;
        self.hz = self.playable(hz);
        self.set_loss();
        self.set_stretch();
        self.tune();
    }

    /// Moves the pitch, for bends, slides and vibrato. Cheap enough for every
    /// sample.
    pub fn set_frequency(&mut self, hz: f32) {
        let hz = self.playable(hz);
        if hz != self.hz {
            self.hz = hz;
            self.tune();
        }
    }

    /// The pitch in Hz.
    pub fn frequency(&self) -> f32 {
        self.hz as f32
    }

    fn playable(&self, hz: f32) -> f64 {
        // an eighth of the sample rate leaves the loop room for its filters
        let highest = 0.125 * self.sample_rate;
        f64::from(within(hz, self.lowest_hz as f32, highest as f32))
    }

    fn set_loss(&mut self) {
        let most = self.damped.unwrap_or(f32::INFINITY);
        self.loss.set_fade(
            self.hz,
            f64::from(self.settings.decay.min(most)),
            f64::from(self.settings.high_decay.min(most)),
            self.sample_rate,
        );
    }

    /// Finds the all-pass setting that puts the [`MATCHED`]th overtone where a
    /// string this stiff has it.
    ///
    /// An overtone runs faster along a stiff string the shorter its waves are.
    /// The all-pass filters do the same: they change no levels, but let highs
    /// through sooner than lows, and the more so the further below 0 they're
    /// set. Halving the range forty times pins the setting down.
    fn set_stretch(&mut self) {
        self.stretch = 0.0;
        let b = f64::from(self.settings.stiffness);
        // overtone k is at k·f·√(1 + Bk²), and we tune the first to f
        let overtone = |k: f64| k * self.hz * ((1.0 + b * k * k) / (1.0 + b)).sqrt();
        // on high notes, the highest one below a quarter of the sample rate
        let top = 0.25 * self.sample_rate;
        let k = (2..=MATCHED).rev().find(|&k| overtone(f64::from(k)) < top);
        let (Some(k), true) = (k, b > 0.0) else {
            return;
        };
        let k = f64::from(k);
        let angle = |hz: f64| TAU * hz / self.sample_rate;
        let (first, matched) = (angle(self.hz), angle(overtone(k)));
        let trip = self.sample_rate / self.hz;
        // how much sooner than the first the matched overtone must be back,
        // beyond what the loss filter already does
        let sooner = trip
            - k * self.sample_rate / overtone(k)
            - (self.loss.delay(first) - self.loss.delay(matched));
        let room = trip - self.loss.delay(first) - SHORTEST;
        let stages = STAGES as f64;
        let (mut enough, mut too_much) = (0.0, 0.999);
        for _ in 0..40 {
            let c = 0.5 * (enough + too_much);
            let slow = stages * stage_delay(-c, first);
            let fast = stages * stage_delay(-c, matched);
            if slow - fast < sooner && slow < room {
                enough = c;
            } else {
                too_much = c;
            }
        }
        self.stretch = -enough as f32;
    }

    /// Whether the all-pass filters are in the loop.
    fn is_stiff(&self) -> bool {
        self.stretch < 0.0
    }

    /// Sets the delay line to what's left of the round trip after the filters.
    fn tune(&mut self) {
        let w = TAU * self.hz / self.sample_rate;
        let mut filters = self.loss.delay(w);
        if self.is_stiff() {
            filters += STAGES as f64 * stage_delay(f64::from(self.stretch), w);
        }
        self.tap.set_delay(self.sample_rate / self.hz - filters);
    }

    /// Plucks it: `velocity` is the peak it starts with (0 to 1), and
    /// `hardness` goes from the flesh of a thumb (0) to a hard pick (1). A
    /// string that is still ringing keeps ringing underneath.
    pub fn pluck(&mut self, velocity: f32, hardness: f32) {
        self.touch(true, velocity, hardness);
    }

    /// Strikes it with a hammer, from soft felt (0) to metal (1). That's
    /// brighter and thinner than a pluck.
    pub fn strike(&mut self, velocity: f32, hardness: f32) {
        self.touch(false, velocity, hardness);
    }

    fn touch(&mut self, plucked: bool, velocity: f32, hardness: f32) {
        let period = self.sample_rate / self.hz;
        self.touch = Some(Touch {
            plucked,
            height: f64::from(within(velocity, 0.0, 1.0)),
            // on high notes the string throws the hammer off within half a wave
            contact: contact_samples(hardness, self.sample_rate).min(0.5 * period),
            period,
            position: f64::from(self.settings.position),
            age: 0.0,
        });
    }

    /// Stops it as a finger or a damper does: from here it fades by 60 dB in
    /// `seconds`, or faster where it did already. [`set`](Self::set) lifts it.
    pub fn damp(&mut self, seconds: f32) {
        self.damped = Some(seconds.max(0.001));
        self.set_loss();
        // the loss filter now holds the wave up differently
        self.tune();
    }

    /// Whether it still sounds (above -100 dBFS): when it doesn't, the voice is
    /// free.
    pub fn is_active(&self) -> bool {
        self.touch.is_some() || self.ringing.is_active()
    }

    /// Silences it at once.
    pub fn reset(&mut self) {
        self.line.clear();
        self.loss.last = 0.0;
        self.stages = [0.0; STAGES];
        self.input.reset();
        self.touch = None;
        self.ringing.reset();
    }

    /// The next sample. `x` is pushed into the string at the bridge: 0 for
    /// none.
    #[inline]
    pub fn process(&mut self, x: f32) -> f32 {
        // the wave that set off one round trip ago...
        let mut wave = self.tap.read(&self.line);
        // ...its highs hurrying ahead if the string is stiff...
        if self.is_stiff() {
            for memory in &mut self.stages {
                let out = self.stretch * wave + *memory;
                *memory = flush(wave - self.stretch * out);
                wave = out;
            }
        }
        // ...and a little weaker for the trip
        wave = self.loss.process(wave);
        if let Some(touch) = &mut self.touch {
            match touch.next_sample() {
                Some(push) => wave += push,
                None => self.touch = None,
            }
        }
        // a steady push would pile up in the loop, so only what moves goes in
        wave = flush(wave + self.input.process(flush(x)));
        self.line.push(wave);
        self.ringing.follow(wave);
        match self.settings.pickup {
            None => wave,
            // the pickup hears the wave pass, and once more on its way back
            Some(place) => {
                let later = f64::from(place) * self.sample_rate / self.hz;
                wave - self.line.read(later as f32)
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SR: f64 = 48_000.0;

    /// A string that loses next to nothing, to measure where it rings.
    fn endless(stiffness: f32) -> StringSettings {
        StringSettings {
            decay: 60.0,
            high_decay: 20.0,
            stiffness,
            ..Default::default()
        }
    }

    fn play(string: &mut ModelString, n: usize) -> Vec<f32> {
        (0..n).map(|_| string.process(0.0)).collect()
    }

    /// How loud `x` is at `hz`, through a smooth window.
    fn loudness_at(x: &[f32], hz: f64) -> f64 {
        let (mut re, mut im) = (0.0, 0.0);
        for (i, &v) in x.iter().enumerate() {
            let window = bump(i as f64 / x.len() as f64);
            let (s, c) = (TAU * hz / SR * i as f64).sin_cos();
            re += f64::from(v) * window * c;
            im += f64::from(v) * window * s;
        }
        4.0 * re.hypot(im) / x.len() as f64
    }

    /// The loudest frequency within `cents` of `hz`.
    fn peak_near(x: &[f32], hz: f64, cents: f64) -> f64 {
        let at = |c: f64| hz * 2f64.powf(c / 1200.0);
        let (mut lo, mut hi) = (-cents, cents);
        for _ in 0..40 {
            let (a, b) = (lo + (hi - lo) / 3.0, hi - (hi - lo) / 3.0);
            if loudness_at(x, at(a)) < loudness_at(x, at(b)) {
                lo = a;
            } else {
                hi = b;
            }
        }
        at(0.5 * (lo + hi))
    }

    fn cents(a: f64, b: f64) -> f64 {
        1200.0 * (a / b).log2()
    }

    #[test]
    fn it_is_in_tune_across_the_keyboard() {
        for hz in [41.2f32, 110.0, 261.63, 880.0, 2_093.0, 4_186.0] {
            for settings in [StringSettings::default(), endless(0.0), endless(0.001)] {
                let mut s = ModelString::new(SR, 40.0);
                s.set(hz, settings);
                s.pluck(1.0, 0.9);
                play(&mut s, 2_400);
                let x = play(&mut s, 12_000);
                let off = cents(peak_near(&x, f64::from(hz), 25.0), f64::from(hz));
                assert!(off.abs() < 1.0, "{hz} Hz, {settings:?}: {off:.2} cents");
            }
        }
    }

    #[test]
    fn stiffness_stretches_the_overtones() {
        for (hz, b, near) in [
            (82.4f64, 0.0001, 5.0),
            (110.0, 0.0005, 5.0),
            (220.0, 0.001, 10.0),
        ] {
            let mut s = ModelString::new(SR, 40.0);
            s.set(hz as f32, endless(b));
            s.pluck(1.0, 1.0);
            let x = play(&mut s, 24_000);
            let b = f64::from(b);
            for k in [2.0f64, 4.0, 7.0, 9.0, 12.0] {
                let want = k * hz * ((1.0 + b * k * k) / (1.0 + b)).sqrt();
                let off = cents(peak_near(&x, want, 20.0), want);
                assert!(off.abs() < near, "overtone {k} of {hz} Hz: {off:.2} cents");
            }
        }
    }

    #[test]
    fn it_fades_in_the_time_asked() {
        // seconds for 60 dB, from how much half a second takes off
        let fade = |hz: f32, at: f64, decay: f32, high_decay: f32| {
            let mut s = ModelString::new(SR, 40.0);
            s.set(
                hz,
                StringSettings {
                    decay,
                    high_decay,
                    stiffness: 0.0,
                    ..Default::default()
                },
            );
            s.pluck(1.0, 1.0);
            play(&mut s, 1_200);
            let before = loudness_at(&play(&mut s, 4_800), at);
            play(&mut s, 7_200);
            let after = loudness_at(&play(&mut s, 4_800), at);
            0.25 * 60.0 / (20.0 * (before / after).log10())
        };
        for hz in [82.4, 250.0, 1_000.0] {
            let low = fade(hz, f64::from(hz), 3.0, 0.4);
            assert!((low / 3.0 - 1.0).abs() < 0.05, "{hz} Hz: {low}");
        }
        for hz in [100.0, 250.0, 1_000.0] {
            let high = fade(hz, 5_000.0, 3.0, 0.4);
            assert!((high / 0.4 - 1.0).abs() < 0.1, "highs of {hz} Hz: {high}");
        }
    }

    #[test]
    fn where_it_is_plucked_silences_overtones() {
        let mut s = ModelString::new(SR, 40.0);
        let settings = StringSettings {
            position: 0.25,
            ..endless(0.0)
        };
        s.set(200.0, settings);
        s.pluck(1.0, 1.0);
        let x = play(&mut s, 9_600);
        // a plucked string's overtone n is as loud as sin(n·π·position) / n
        for n in 1..=8 {
            let n = f64::from(n);
            let want = 2.0 / (PI * n) * (PI * n * 0.25).sin().abs();
            let got = loudness_at(&x, 200.0 * n);
            assert!((got - want).abs() < 0.015, "overtone {n}: {got} not {want}");
        }
        // a pickup at a third of the length misses every third
        s.reset();
        s.set(
            200.0,
            StringSettings {
                pickup: Some(1.0 / 3.0),
                ..settings
            },
        );
        s.pluck(1.0, 1.0);
        let x = play(&mut s, 9_600);
        assert!(loudness_at(&x, 600.0) < 0.005);
        assert!(loudness_at(&x, 400.0) > 0.2);
    }

    #[test]
    fn harder_is_brighter_and_a_hammer_brighter_still() {
        let highs = |play_it: &dyn Fn(&mut ModelString)| {
            let mut s = ModelString::new(SR, 40.0);
            s.set(110.0, StringSettings::default());
            play_it(&mut s);
            let x = play(&mut s, 9_600);
            loudness_at(&x, 110.0 * 19.0) / loudness_at(&x, 110.0)
        };
        let thumb = highs(&|s| s.pluck(1.0, 0.2));
        let pick = highs(&|s| s.pluck(1.0, 0.9));
        let hammer = highs(&|s| s.strike(1.0, 0.9));
        assert!(pick > 5.0 * thumb, "{pick} {thumb}");
        assert!(hammer > 5.0 * pick, "{hammer} {pick}");
    }

    #[test]
    fn it_starts_softly_and_leaves_no_offset() {
        let mut s = ModelString::new(SR, 40.0);
        s.set(110.0, endless(0.0));
        s.pluck(1.0, 0.0);
        let x = play(&mut s, 48_000);
        let jump = x
            .windows(2)
            .map(|w| (w[1] - w[0]).abs())
            .fold(x[0].abs(), f32::max);
        assert!(jump < 0.03, "{jump}");
        assert!(x.iter().all(|v| v.abs() <= 1.0));
        // over whole waves, near the end
        let mean = x[48_000 - 4_800..].iter().sum::<f32>() / 4_800.0;
        assert!(mean.abs() < 1e-3, "{mean}");
        // nor does a steady push pile up in the loop
        s.reset();
        let most = (0..96_000)
            .map(|_| s.process(0.1).abs())
            .fold(0.0, f32::max);
        assert!(most < 1.0, "{most}");
    }

    #[test]
    fn a_finger_stops_it_and_the_voice_ends() {
        let mut s = ModelString::new(SR, 40.0);
        assert!(!s.is_active());
        s.set(110.0, StringSettings::default());
        s.pluck(0.8, 0.5);
        assert!(s.is_active());
        play(&mut s, 24_000);
        assert!(s.is_active());
        s.damp(0.1);
        play(&mut s, 12_000);
        assert!(!s.is_active());
        // the next note rings freely again
        s.set(110.0, StringSettings::default());
        s.pluck(0.8, 0.5);
        play(&mut s, 24_000);
        assert!(s.is_active());
    }

    #[test]
    fn bends_glide() {
        let mut s = ModelString::new(SR, 40.0);
        s.set(220.0, StringSettings::default());
        s.pluck(1.0, 0.3);
        let still = play(&mut s, 24_000);
        s.reset();
        s.pluck(1.0, 0.3);
        // a whole tone up and back, four times a second
        let bent: Vec<f32> = (0..24_000)
            .map(|i| {
                let turn = (TAU * 4.0 * f64::from(i) / SR).sin() / 6.0;
                s.set_frequency((220.0 * 2f64.powf(turn)) as f32);
                s.process(0.0)
            })
            .collect();
        let steepest = |x: &[f32]| {
            x[1_000..]
                .windows(2)
                .map(|w| (w[1] - w[0]).abs())
                .fold(0.0f32, f32::max)
        };
        assert!(steepest(&bent) < 1.3 * steepest(&still));
    }

    #[test]
    fn it_survives_anything() {
        for sr in [8_000.0, 44_100.0, 192_000.0] {
            let mut s = ModelString::new(sr, 20.0);
            for hz in [0.0, 20.0, 1_000.0, f32::INFINITY, f32::NAN] {
                for v in [0.0, 1.0, 1e9, f32::NAN] {
                    s.set(
                        hz,
                        StringSettings {
                            decay: v,
                            high_decay: v,
                            stiffness: v,
                            position: v,
                            pickup: Some(v),
                        },
                    );
                    s.pluck(1.0, v);
                    for x in [f32::NAN, f32::INFINITY, 1.0] {
                        s.process(x);
                    }
                    s.strike(1.0, v);
                    for _ in 0..3_000 {
                        assert!(s.process(0.0).abs() < 100.0);
                    }
                }
            }
        }
    }
}
