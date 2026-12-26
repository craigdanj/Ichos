use crate::{AmpModel, ModelInfo, network::BLOCK};
use ichos_dsp::{RateConverter, db_to_gain};

/// The loudness captures are brought to, in dB: what other players of the
/// format use.
const LOUDNESS_DB: f32 = -18.0;

/// A capture in a plugin: runs it at its own rate whatever the plugin's, and
/// plays all captures about as loud.
///
/// Where the rates differ, converting there and back delays the sound a
/// little: report [`latency`](Self::latency) to the host.
#[derive(Debug, Clone)]
pub struct NeuralAmp {
    model: AmpModel,
    rates: Option<Rates>,
    even: bool,
    gain: f32,
}

#[derive(Debug, Clone)]
struct Rates {
    to_model: RateConverter,
    from_model: RateConverter,
    latency: usize,
    /// Outputs still to be left silent.
    waiting: usize,
    block: Vec<f32>,
}

impl NeuralAmp {
    /// Plays `model` at `sample_rate`. Allocates: make a new one, off the
    /// audio thread, for another capture or rate.
    pub fn new(model: AmpModel, sample_rate: f64) -> Self {
        let own = model.info().sample_rate;
        let rates = ((own - sample_rate).abs() >= 0.5).then(|| {
            let to_model = RateConverter::new(sample_rate, own);
            let from_model = RateConverter::new(own, sample_rate);
            let back = from_model.look_ahead() as f64 * sample_rate / own;
            // and one each for the samples in between
            let between = (sample_rate / own).max(1.0).ceil();
            let latency = to_model.look_ahead() + (back + between).ceil() as usize;
            Rates {
                to_model,
                from_model,
                latency,
                waiting: latency,
                block: Vec::with_capacity((BLOCK as f64 * own / sample_rate) as usize + 2),
            }
        });
        let mut amp = Self {
            model,
            rates,
            even: true,
            gain: 1.0,
        };
        amp.set_even_loudness(true);
        amp
    }

    pub fn info(&self) -> &ModelInfo {
        self.model.info()
    }

    /// Whether a capture that says how loud it is gets turned up or down to
    /// be as loud as others. On to begin with. Off, a quiet amp is quiet.
    pub fn set_even_loudness(&mut self, even: bool) {
        self.even = even;
        self.gain = match self.info().loudness_db {
            Some(db) if even => db_to_gain((LOUDNESS_DB - db).clamp(-60.0, 60.0)),
            _ => 1.0,
        };
    }

    pub fn even_loudness(&self) -> bool {
        self.even
    }

    /// Samples the output is late, 0 at the capture's own rate.
    pub fn latency(&self) -> usize {
        self.rates.as_ref().map_or(0, |r| r.latency)
    }

    /// Forgets the sound so far. Real-time safe.
    pub fn reset(&mut self) {
        self.model.reset();
        if let Some(r) = &mut self.rates {
            r.to_model.reset();
            r.from_model.reset();
            r.waiting = r.latency;
        }
    }

    /// Plays mono `audio` through it, in place. Real-time safe.
    ///
    /// Captures expect a guitar at the level an audio interface gives it, with
    /// peaks around -12 dBFS; how hard the input drives it is its gain knob.
    pub fn process(&mut self, audio: &mut [f32]) {
        let Some(r) = &mut self.rates else {
            self.model.process(audio);
            audio.iter_mut().for_each(|x| *x *= self.gain);
            return;
        };
        for part in audio.chunks_mut(BLOCK) {
            r.block.clear();
            for x in part.iter() {
                r.to_model.push(*x);
                while let Some(y) = r.to_model.pull() {
                    r.block.push(y);
                }
            }
            self.model.process(&mut r.block);
            r.block.iter().for_each(|&y| r.from_model.push(y));
            for x in part {
                *x = if r.waiting > 0 {
                    r.waiting -= 1;
                    0.0
                } else {
                    r.from_model.pull().unwrap_or(0.0) * self.gain
                };
            }
        }
    }
}
