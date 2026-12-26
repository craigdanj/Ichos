use crate::{FilterMode, Noise, NoiseColor, Svf};

/// Most bands.
const MAX_BANDS: usize = 40;
/// Below this, the consonant detector rests.
const QUIET: f32 = 1e-4;

/// Makes one sound speak with another's voice: a synth that talks.
///
/// The voice (the modulator) and the synth (the carrier) are each split into
/// bands, and the voice's level in each sets the synth's. As a hardware
/// vocoder does, and with no latency. Real-time safe after
/// [`new`](Self::new).
///
/// The carrier needs something in every band for the voice to shape: saws,
/// chords and strings work, sines don't. In a plugin, the voice usually comes
/// from the sidechain, or the main input with the synth played by MIDI.
///
/// ```
/// use ichos_dsp::Vocoder;
///
/// let mut vocoder = Vocoder::new(48_000.0, 20);
/// let voice = [0.1f32; 256];
/// let mut synth = [0.2f32; 256]; // comes out speaking
/// vocoder.process_block(&voice, &mut synth);
/// ```
#[derive(Debug, Clone)]
pub struct Vocoder {
    sample_rate: f64,
    bands: Vec<Band>,
    count: usize,
    low: f32,
    high: f32,
    formant: f32,
    attack_ms: f32,
    release_ms: f32,
    attack: f32,
    release: f32,
    hold: bool,
    unvoiced: f32,
    noise: Noise,
    /// Splits the voice into what vowels are made of and what consonants are.
    hiss: Svf,
    hiss_level: f32,
    whole_level: f32,
    /// How much of a consonant it is, `0..=1`.
    consonant: f32,
    carrier_level: f32,
    makeup: f32,
}

#[derive(Debug, Clone)]
struct Band {
    voice: [Svf; 2],
    carrier: [Svf; 2],
    level: f32,
}

impl Vocoder {
    /// With 4 to 40 bands: 8 to 12 sound like a robot of the 70s, 20 to 40 are
    /// easy to understand. Allocates.
    pub fn new(sample_rate: f64, bands: usize) -> Self {
        let band = Band {
            voice: [
                Svf::new(FilterMode::BandPass),
                Svf::new(FilterMode::BandPass),
            ],
            carrier: [
                Svf::new(FilterMode::BandPass),
                Svf::new(FilterMode::BandPass),
            ],
            level: 0.0,
        };
        let mut v = Self {
            sample_rate,
            bands: vec![band; MAX_BANDS],
            count: bands,
            low: 100.0,
            high: 9_000.0,
            formant: 0.0,
            attack_ms: 2.0,
            release_ms: 25.0,
            attack: 0.0,
            release: 0.0,
            hold: false,
            unvoiced: 0.5,
            noise: Noise::new(NoiseColor::White, sample_rate),
            hiss: Svf::new(FilterMode::HighPass),
            hiss_level: 0.0,
            whole_level: 0.0,
            consonant: 0.0,
            carrier_level: 0.0,
            makeup: 1.0,
        };
        v.update();
        v
    }

    /// Changes the number of bands, 4 to 40.
    pub fn set_bands(&mut self, bands: usize) {
        self.count = bands;
        self.update();
    }

    /// The middles of the lowest and highest band, in Hz. 100 to 9000 to begin
    /// with.
    pub fn set_range(&mut self, low_hz: f32, high_hz: f32) {
        (self.low, self.high) = (low_hz, high_hz);
        self.update();
    }

    /// Moves the voice's character up or down, in semitones: down for a giant,
    /// up for a cartoon. The synth's notes stay.
    pub fn set_formant(&mut self, semitones: f32) {
        self.formant = semitones;
        self.update();
    }

    /// How fast bands open and close, in ms. 2 and 25 to begin with; a longer
    /// release blurs words into each other.
    pub fn set_times(&mut self, attack_ms: f32, release_ms: f32) {
        (self.attack_ms, self.release_ms) = (attack_ms, release_ms);
        self.update();
    }

    /// How much noise stands in for the synth in sounds such as "s" and "t",
    /// `0..=1`. Synths have little up there, and words are hard to make out
    /// without them.
    pub fn set_unvoiced(&mut self, amount: f32) {
        self.unvoiced = amount.clamp(0.0, 1.0);
    }

    /// Holds the voice's sound as it is, like a vowel sung forever.
    pub fn set_hold(&mut self, hold: bool) {
        self.hold = hold;
    }

    /// Each band's level, lowest first, for drawing.
    pub fn levels(&self) -> impl Iterator<Item = f32> {
        self.bands[..self.count].iter().map(|b| b.level)
    }

    pub fn reset(&mut self) {
        for b in &mut self.bands {
            b.voice
                .iter_mut()
                .chain(&mut b.carrier)
                .for_each(Svf::reset);
            b.level = 0.0;
        }
        self.hiss.reset();
        (self.hiss_level, self.whole_level) = (0.0, 0.0);
        (self.consonant, self.carrier_level) = (0.0, 0.0);
    }

    fn update(&mut self) {
        self.count = self.count.clamp(4, MAX_BANDS);
        let top = self.sample_rate as f32 * 0.45;
        let low = self.low.clamp(20.0, top / 4.0);
        let high = self.high.clamp(low * 2.0, top);
        let octaves = (high / low).log2() / (self.count - 1) as f32;
        // bands meet at half level, two filters each
        let q = 1.0 / (2f32.powf(octaves / 2.0) - 2f32.powf(-octaves / 2.0));
        let shift = (self.formant.clamp(-24.0, 24.0) / 12.0).exp2();
        for (i, b) in self.bands[..self.count].iter_mut().enumerate() {
            let hz = low * (octaves * i as f32).exp2();
            for f in &mut b.voice {
                f.set(hz, q, self.sample_rate);
            }
            for f in &mut b.carrier {
                f.set((hz * shift).clamp(20.0, top), q, self.sample_rate);
            }
        }
        // each filter peaks at its Q; there are two on the way in and two out
        // The more bands, the less is in each. That leaves it about as loud as
        // the voice with a synth at a usual level.
        self.makeup = 12.0 * (self.count as f32).sqrt() / q.powi(4);
        self.hiss.set(4_000.0, 0.7, self.sample_rate);
        let per_sample =
            |ms: f32| 1.0 - (-1.0 / (ms.max(0.1) * 0.001 * self.sample_rate as f32)).exp();
        self.attack = per_sample(self.attack_ms);
        self.release = per_sample(self.release_ms);
    }

    /// One sample of the voice and the synth; gives the synth speaking.
    #[inline]
    pub fn process(&mut self, voice: f32, carrier: f32) -> f32 {
        // is this an "s"? then most of it is high
        let slow = 0.3 * self.attack;
        let hiss = self.hiss.process(voice).abs();
        self.hiss_level += (hiss - self.hiss_level) * slow;
        self.whole_level += (voice.abs() - self.whole_level) * slow;
        if !self.hold {
            let share = self.hiss_level / (self.whole_level + QUIET);
            let target = ((share - 0.4) * 4.0).clamp(0.0, 1.0);
            self.consonant += (target - self.consonant) * slow;
        }
        self.carrier_level += (carrier.abs() - self.carrier_level) * self.release;
        let noise = self.noise.next_sample() * self.carrier_level * self.consonant * self.unvoiced;
        let carrier = carrier + 3.0 * noise;

        let mut out = 0.0;
        for b in &mut self.bands[..self.count] {
            let [first, second] = &mut b.voice;
            let level = second.process(first.process(voice)).abs();
            if !self.hold {
                let speed = if level > b.level {
                    self.attack
                } else {
                    self.release
                };
                b.level += (level - b.level) * speed;
            }
            let [first, second] = &mut b.carrier;
            out += second.process(first.process(carrier)) * b.level;
        }
        out * self.makeup
    }

    /// A block of the voice and the synth, which comes out speaking.
    pub fn process_block(&mut self, voice: &[f32], carrier: &mut [f32]) {
        for (v, c) in voice.iter().zip(carrier) {
            *c = self.process(*v, *c);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const RATE: f64 = 48_000.0;

    fn saw(n: usize) -> Vec<f32> {
        (0..n)
            .map(|i| ((i as f32 * 110.0 / RATE as f32).fract() * 2.0 - 1.0) * 0.3)
            .collect()
    }

    fn tone(hz: f32, n: usize) -> Vec<f32> {
        (0..n)
            .map(|i| (i as f32 * hz / RATE as f32 * std::f32::consts::TAU).sin() * 0.3)
            .collect()
    }

    /// The level around a frequency.
    fn level(x: &[f32], hz: f32) -> f32 {
        let mut f = [
            Svf::new(FilterMode::BandPass),
            Svf::new(FilterMode::BandPass),
        ];
        f.iter_mut().for_each(|f| f.set(hz, 6.0, RATE));
        let y: Vec<f32> = x
            .iter()
            .map(|x| f.iter_mut().fold(*x, |x, f| f.process(x) / 6.0))
            .collect();
        let y = &y[y.len() / 2..];
        (y.iter().map(|y| y * y).sum::<f32>() / y.len() as f32).sqrt()
    }

    fn speak(v: &mut Vocoder, voice: &[f32]) -> Vec<f32> {
        let mut out = saw(voice.len());
        v.process_block(voice, &mut out);
        assert!(out.iter().all(|x| x.is_finite() && x.abs() < 4.0));
        out
    }

    #[test]
    fn the_synth_takes_the_voices_shape() {
        for bands in [8, 20, 40] {
            let mut v = Vocoder::new(RATE, bands);
            for hz in [300.0, 1200.0, 4000.0] {
                v.reset();
                let out = speak(&mut v, &tone(hz, 12_000));
                let near = level(&out, hz);
                for other in [300.0, 1200.0, 4000.0] {
                    // a saw is louder below: allow for that
                    let expected = near * hz / other;
                    if other != hz {
                        assert!(
                            level(&out, other) < 0.35 * expected,
                            "{bands}: {other} for {hz}"
                        );
                    }
                }
            }
            v.reset();
            let silent = speak(&mut v, &[0.0; 4000]);
            assert!(silent.iter().all(|x| *x == 0.0), "no voice, no sound");
        }
    }

    #[test]
    fn it_is_about_as_loud_as_the_voice() {
        let rms = |x: &[f32]| (x.iter().map(|x| x * x).sum::<f32>() / x.len() as f32).sqrt();
        // something like a vowel: pulses through two resonances
        let mut formants = [
            Svf::new(FilterMode::BandPass),
            Svf::new(FilterMode::BandPass),
        ];
        formants[0].set(500.0, 4.0, RATE);
        formants[1].set(1500.0, 6.0, RATE);
        let pulse = |i: usize| if i % 320 == 0 { 2.0 } else { 0.0 };
        let voice: Vec<f32> = (0..24_000)
            .map(|i| formants.iter_mut().map(|f| f.process(pulse(i))).sum())
            .collect();
        for bands in [8, 20, 40] {
            let out = speak(&mut Vocoder::new(RATE, bands), &voice);
            let ratio = crate::gain_to_db(rms(&out[8000..]) / rms(&voice[8000..]));
            assert!(ratio.abs() < 6.0, "{bands} bands: {ratio} dB");
        }
    }

    #[test]
    fn formants_move_and_hold_keeps_sounding() {
        let mut v = Vocoder::new(RATE, 24);
        v.set_formant(12.0);
        let out = speak(&mut v, &tone(600.0, 12_000));
        assert!(level(&out, 1200.0) > 2.0 * level(&out, 600.0));

        v.set_hold(true);
        let held = speak(&mut v, &vec![0.0; 12_000]);
        assert!((level(&held, 1200.0) / level(&out, 1200.0) - 1.0).abs() < 0.2);
        v.set_hold(false);
        speak(&mut v, &vec![0.0; 12_000]);
        let quiet = speak(&mut v, &vec![0.0; 1000]);
        assert!(level(&quiet, 1200.0) < 1e-4);
    }

    #[test]
    fn consonants_bring_in_noise() {
        // an "s": noise with nothing low in it
        let mut high = Svf::new(FilterMode::HighPass);
        high.set(6_000.0, 0.7, RATE);
        let s: Vec<f32> = super::super::noise(12_000, 3)
            .iter()
            .map(|x| high.process(*x) * 0.2)
            .collect();
        let with = |amount: f32, voice: &[f32]| {
            let mut v = Vocoder::new(RATE, 20);
            v.set_unvoiced(amount);
            level(&speak(&mut v, voice), 8_000.0)
        };
        assert!(with(1.0, &s) > 2.0 * with(0.0, &s));
        // and a vowel doesn't
        let vowel = tone(500.0, 12_000);
        assert!((with(1.0, &vowel) - with(0.0, &vowel)).abs() < 1e-5);
    }
}
