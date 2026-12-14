/// Times in seconds and a sustain level in `0.0..=1.0`.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct AdsrSettings {
    pub attack: f32,
    pub decay: f32,
    pub sustain: f32,
    pub release: f32,
}

impl Default for AdsrSettings {
    fn default() -> Self {
        Self {
            attack: 0.005,
            decay: 0.2,
            sustain: 0.7,
            release: 0.3,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
enum Stage {
    #[default]
    Idle,
    Attack,
    Decay,
    Sustain,
    Release,
}

/// Attack-decay-sustain-release envelope.
///
/// The attack is linear; decay and release are exponential, reaching about
/// -60 dB of their distance in the set time, which sounds natural.
#[derive(Debug, Clone, Default)]
pub struct Adsr {
    settings: AdsrSettings,
    sample_rate: f32,
    stage: Stage,
    level: f32,
    attack_step: f32,
    decay_coef: f32,
    release_coef: f32,
}

/// Below this the release is treated as finished (-80 dB).
const SILENCE: f32 = 1e-4;

impl Adsr {
    pub fn new(sample_rate: f64) -> Self {
        let sample_rate = sample_rate as f32;
        let mut env = Self {
            sample_rate,
            ..Self::default()
        };
        env.set(AdsrSettings::default());
        env
    }

    pub fn set_sample_rate(&mut self, sample_rate: f64) {
        let sample_rate = sample_rate as f32;
        self.sample_rate = sample_rate;
        self.set(self.settings);
    }

    /// Updates times and sustain. Takes effect immediately, mid-note too.
    pub fn set(&mut self, settings: AdsrSettings) {
        self.settings = AdsrSettings {
            sustain: settings.sustain.clamp(0.0, 1.0),
            ..settings
        };
        let samples = |seconds: f32| (seconds.max(0.0) * self.sample_rate).max(1.0);
        self.attack_step = 1.0 / samples(settings.attack);
        self.decay_coef = (0.001f32.ln() / samples(settings.decay)).exp();
        self.release_coef = (0.001f32.ln() / samples(settings.release)).exp();
    }

    /// Starts (or retriggers) the envelope from its current level, so it doesn't click.
    pub fn note_on(&mut self) {
        self.stage = Stage::Attack;
    }

    pub fn note_off(&mut self) {
        if self.stage != Stage::Idle {
            self.stage = Stage::Release;
        }
    }

    /// Jumps to silence immediately.
    pub fn reset(&mut self) {
        self.stage = Stage::Idle;
        self.level = 0.0;
    }

    /// `false` once the release has finished.
    pub fn is_active(&self) -> bool {
        self.stage != Stage::Idle
    }

    /// Advances one sample and returns the level in `0.0..=1.0`.
    #[inline]
    pub fn next_sample(&mut self) -> f32 {
        let sustain = self.settings.sustain;
        match self.stage {
            Stage::Idle => {}
            Stage::Attack => {
                self.level += self.attack_step;
                if self.level >= 1.0 {
                    self.level = 1.0;
                    self.stage = Stage::Decay;
                }
            }
            Stage::Decay => {
                self.level = sustain + (self.level - sustain) * self.decay_coef;
                if (self.level - sustain).abs() < SILENCE {
                    self.level = sustain;
                    self.stage = Stage::Sustain;
                }
            }
            Stage::Sustain => self.level = sustain,
            Stage::Release => {
                self.level *= self.release_coef;
                if self.level < SILENCE {
                    self.reset();
                }
            }
        }
        self.level
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn full_cycle() {
        let sr = 1000.0;
        let mut env = Adsr::new(sr);
        env.set(AdsrSettings {
            attack: 0.01,
            decay: 0.05,
            sustain: 0.5,
            release: 0.1,
        });
        assert_eq!(env.next_sample(), 0.0);
        env.note_on();
        let attack: Vec<f32> = (0..10).map(|_| env.next_sample()).collect();
        assert!((attack[4] - 0.5).abs() < 1e-5);
        assert_eq!(attack[9], 1.0);
        for _ in 0..200 {
            env.next_sample();
        }
        assert_eq!(env.next_sample(), 0.5);
        env.note_off();
        let mut n = 0;
        while env.is_active() {
            env.next_sample();
            n += 1;
            assert!(n < 1000, "release never finished");
        }
        assert!((100..200).contains(&n), "release took {n} samples");
        assert_eq!(env.next_sample(), 0.0);
    }
}
