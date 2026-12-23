use super::ImpulseError;
use crate::Convolver;
use std::f32::consts::PI;

/// Samples convolved at a time (the size of the scratch buffers).
const CHUNK: usize = 256;
/// Where an IR is cut short, it fades out over this long.
const CUT_FADE_S: f64 = 0.01;

/// How loud a [`CabinetIr`] plays.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub enum IrLevel {
    /// Unity gain at this many Hz: pick the middle of the instrument's range
    /// (about 400 for a bass, 800 for a guitar) and changing cabinets
    /// changes the colour, not the level.
    UnityAt(f32),
    /// Unit energy: noise comes out as loud as it goes in. Safe for any IR,
    /// though a dark cabinet passes its few frequencies louder.
    #[default]
    UnitEnergy,
    /// As recorded.
    AsIs,
}

/// How to prepare an impulse response as a [`CabinetIr`].
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct IrOptions {
    pub level: IrLevel,
    /// Cut longer IRs to this, with a short fade. A speaker rings for a few
    /// tens of ms; the rest is the room, and costs CPU. `None` keeps it all.
    pub max_seconds: Option<f32>,
}

impl Default for IrOptions {
    /// Unit energy, and no longer than half a second.
    fn default() -> Self {
        Self {
            level: IrLevel::default(),
            max_seconds: Some(0.5),
        }
    }
}

/// A speaker cabinet's impulse response, ready for a [`CabinetStage`]:
/// mixed to mono, trimmed, levelled and transformed.
#[derive(Debug)]
pub struct CabinetIr {
    convolver: Convolver,
}

impl CabinetIr {
    /// Prepares `ir`, planar at the sample rate it will run at. Several
    /// channels (two microphones, say) are averaged. Allocates and runs
    /// FFTs: call it off the audio thread, on a `Loader`'s for a file.
    ///
    /// `ichos::io::read_impulse_response` reads and resamples a file.
    pub fn new<C: AsRef<[f32]>>(
        ir: &[C],
        sample_rate: f64,
        options: &IrOptions,
    ) -> Result<Self, ImpulseError> {
        let first = ir.first().ok_or(ImpulseError::Empty)?.as_ref();
        if ir.iter().any(|c| c.as_ref().len() != first.len()) {
            return Err(ImpulseError::UnevenChannels);
        }
        if first.is_empty() {
            return Err(ImpulseError::Empty);
        }
        let max = options
            .max_seconds
            .map_or(usize::MAX, |s| (f64::from(s) * sample_rate) as usize)
            .max(1);
        let len = first.len().min(max);
        let share = 1.0 / ir.len() as f32;
        let mut mono: Vec<f32> = (0..len)
            .map(|i| ir.iter().map(|c| c.as_ref()[i]).sum::<f32>() * share)
            .collect();
        if len < first.len() {
            let fade = ((CUT_FADE_S * sample_rate) as usize).min(len / 2);
            for (i, x) in mono[len - fade..].iter_mut().enumerate() {
                *x *= 0.5 * (1.0 + (PI * (i + 1) as f32 / fade as f32).cos());
            }
        }
        let level = match options.level {
            IrLevel::UnityAt(hz) => ir_response(&mono, hz, sample_rate),
            IrLevel::UnitEnergy => mono
                .iter()
                .map(|&x| f64::from(x) * f64::from(x))
                .sum::<f64>()
                .sqrt() as f32,
            IrLevel::AsIs => 1.0,
        };
        if level > 1e-9 && level != 1.0 {
            mono.iter_mut().for_each(|x| *x /= level);
        }
        Ok(Self {
            convolver: Convolver::new(&[mono])?,
        })
    }

    /// Length in samples.
    pub fn len(&self) -> usize {
        self.convolver.len()
    }

    pub fn is_empty(&self) -> bool {
        self.convolver.is_empty()
    }

    fn render(&mut self, input: &[f32], out: &mut [f32]) {
        self.convolver.process(input, &mut [out]);
    }
}

/// The gain of an impulse response at `hz`: 1 passes it unchanged. For
/// checking or drawing a cabinet's frequency response.
pub fn ir_response(ir: &[f32], hz: f32, sample_rate: f64) -> f32 {
    let step = std::f64::consts::TAU * f64::from(hz) / sample_rate;
    let (re, im) = ir
        .iter()
        .enumerate()
        .fold((0.0f64, 0.0f64), |(re, im), (n, &h)| {
            let (sin, cos) = (step * n as f64).sin_cos();
            (re + f64::from(h) * cos, im - f64::from(h) * sin)
        });
    re.hypot(im) as f32
}

#[derive(Debug, Default)]
struct Slot {
    ir: Option<CabinetIr>,
    /// A newer one, waiting to take its place.
    next: Option<CabinetIr>,
}

/// What a crossfade is leaving.
#[derive(Debug)]
enum Leaving {
    /// The signal without a cabinet.
    Dry,
    Slot(usize),
    /// An IR that was replaced while it played.
    Replaced(CabinetIr),
}

/// The speaker cabinet of a guitar or bass amp: a set of impulse responses,
/// one playing at a time, crossfading whenever that changes.
///
/// Slots are numbered from 0. Fill some with built-in cabinets and leave one
/// empty for the user's own file. It's mono, as the signal from an amp is;
/// for two cabinets blended together, run two stages.
///
/// ```
/// use ichos_dsp::fx::{CabinetIr, CabinetStage, IrOptions};
///
/// // stand-ins for two cabinets; the third slot is for the user's file
/// let ir = |decay: f32| -> Vec<f32> { (0..960).map(|i| (-(i as f32) / decay).exp()).collect() };
/// let prepare = |ir: Vec<f32>| CabinetIr::new(&[ir], 48_000.0, &IrOptions::default()).unwrap();
/// let slots = vec![Some(prepare(ir(20.0))), Some(prepare(ir(60.0))), None];
/// let mut cabinet = CabinetStage::new(slots, 48_000.0);
///
/// let mut block = [0.1f32; 512];
/// cabinet.select(1);
/// cabinet.process(&mut block); // fades from the first to the second
/// ```
///
/// To change an IR while it plays, prepare the new one on another thread and
/// bring it over with a [`Loader`](https://docs.rs/ichos). What it replaces
/// goes back the same way, so the audio thread never frees memory:
///
/// ```ignore
/// if let Some(ir) = receiver.try_recv() {
///     if let Some(unused) = cabinet.load(USER, ir) {
///         receiver.retire(unused);
///     }
/// }
/// cabinet.process(block);
/// if let Some(old) = cabinet.take_retired() {
///     receiver.retire(old);
/// }
/// ```
#[derive(Debug)]
pub struct CabinetStage {
    sample_rate: f64,
    slots: Vec<Slot>,
    /// The slot asked for, and the one playing (`None`: no cabinet yet).
    wanted: usize,
    playing: Option<usize>,
    leaving: Option<Leaving>,
    retired: Option<CabinetIr>,
    fade_pos: usize,
    fade_len: usize,
    wet: [f32; CHUNK],
    old: [f32; CHUNK],
}

impl CabinetStage {
    /// A stage with these slots, playing the first. Changes fade over 40 ms.
    /// Allocates: call off the audio thread.
    pub fn new(slots: Vec<Option<CabinetIr>>, sample_rate: f64) -> Self {
        let mut stage = Self {
            sample_rate,
            slots: slots
                .into_iter()
                .map(|ir| Slot { ir, next: None })
                .collect(),
            wanted: 0,
            playing: None,
            leaving: None,
            retired: None,
            fade_pos: 0,
            fade_len: 1,
            wet: [0.0; CHUNK],
            old: [0.0; CHUNK],
        };
        stage.set_fade_ms(40.0);
        stage.reset();
        stage
    }

    /// How long a change of cabinet takes.
    pub fn set_fade_ms(&mut self, ms: f32) {
        self.fade_len =
            ((f64::from(ms.max(0.0)) * 0.001 * self.sample_rate).round() as usize).max(1);
    }

    /// Asks for the cabinet in `slot`. It fades in once any change under way
    /// is finished. If the slot is empty, the current one plays on until an
    /// IR is [loaded](Self::load) there. Fine to call every block.
    pub fn select(&mut self, slot: usize) {
        if slot < self.slots.len() {
            self.wanted = slot;
        }
    }

    /// Whether there's an IR in `slot`, or one about to be.
    pub fn is_loaded(&self, slot: usize) -> bool {
        self.slots
            .get(slot)
            .is_some_and(|s| s.ir.is_some() || s.next.is_some())
    }

    /// Puts `ir` in `slot`, fading to it if that slot is playing. Real-time
    /// safe. Returns an IR to drop off the audio thread, if there is one: an
    /// earlier one that was still waiting for its turn, or `ir` itself if
    /// there's no such slot.
    #[must_use = "drop it off the audio thread"]
    pub fn load(&mut self, slot: usize, ir: CabinetIr) -> Option<CabinetIr> {
        match self.slots.get_mut(slot) {
            Some(s) => s.next.replace(ir),
            None => Some(ir),
        }
    }

    /// An IR that's been replaced, to drop off the audio thread. The next
    /// replacement waits until this one has been taken, so call it every
    /// block if you use [`load`](Self::load).
    pub fn take_retired(&mut self) -> Option<CabinetIr> {
        self.retired.take()
    }

    /// Always 0.
    pub fn latency(&self) -> usize {
        0
    }

    /// Clears the sound still ringing and jumps to the cabinet asked for.
    pub fn reset(&mut self) {
        self.finish_fade();
        while self.next_change() {
            self.finish_fade();
        }
        if let Some(ir) = self.playing.and_then(|i| self.slots[i].ir.as_mut()) {
            ir.convolver.reset();
        }
    }

    /// Starts the next change, if there is one and nothing holds it up.
    fn next_change(&mut self) -> bool {
        if self.leaving.is_some() {
            return false;
        }
        for (i, slot) in self.slots.iter_mut().enumerate() {
            // what it replaces needs somewhere to go
            if slot.ir.is_some() && self.retired.is_some() {
                continue;
            }
            let Some(next) = slot.next.take() else {
                continue;
            };
            let old = slot.ir.replace(next);
            if self.playing == Some(i)
                && let Some(old) = old
            {
                self.leaving = Some(Leaving::Replaced(old));
                self.fade_pos = 0;
                return true;
            }
            if old.is_some() {
                self.retired = old;
            }
        }
        let ready = match self.slots.get_mut(self.wanted) {
            Some(slot) if self.playing != Some(self.wanted) => slot.ir.as_mut(),
            _ => None,
        };
        let Some(ir) = ready else { return false };
        ir.convolver.reset(); // it may still hold what it last played
        self.leaving = Some(self.playing.map_or(Leaving::Dry, Leaving::Slot));
        self.playing = Some(self.wanted);
        self.fade_pos = 0;
        true
    }

    fn finish_fade(&mut self) {
        if let Some(Leaving::Replaced(old)) = self.leaving.take() {
            self.retired = Some(old);
        }
    }

    /// Plays `samples` through the cabinet, in place. With every slot empty
    /// they pass through unchanged.
    pub fn process(&mut self, samples: &mut [f32]) {
        for block in samples.chunks_mut(CHUNK) {
            self.next_change();
            let n = block.len();
            let Some(playing) = self.playing else { return };
            let (wet, old) = (&mut self.wet[..n], &mut self.old[..n]);
            if let Some(ir) = &mut self.slots[playing].ir {
                ir.render(block, wet);
            }
            match &mut self.leaving {
                None => {
                    block.copy_from_slice(wet);
                    continue;
                }
                Some(Leaving::Dry) => old.copy_from_slice(block),
                Some(Leaving::Replaced(ir)) => ir.render(block, old),
                Some(Leaving::Slot(i)) => {
                    if let Some(ir) = &mut self.slots[*i].ir {
                        ir.render(block, old);
                    }
                }
            }
            // a straight crossfade: both carry the same signal, so equal
            // power would bulge in the middle
            for ((x, wet), old) in block.iter_mut().zip(wet).zip(old) {
                self.fade_pos += 1;
                let t = (self.fade_pos as f32 / self.fade_len as f32).min(1.0);
                *x = *old + (*wet - *old) * t;
            }
            if self.fade_pos >= self.fade_len {
                self.finish_fade();
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SR: f64 = 48_000.0;

    /// A one-sample IR: a cabinet that only changes the level.
    fn gain(g: f32) -> CabinetIr {
        let as_is = IrOptions {
            level: IrLevel::AsIs,
            max_seconds: None,
        };
        CabinetIr::new(&[[g]], SR, &as_is).unwrap()
    }

    /// The output for a steady 1.0, one value per 64-sample block.
    fn run(stage: &mut CabinetStage, blocks: usize) -> Vec<f32> {
        (0..blocks)
            .map(|_| {
                let mut b = [1.0; 64];
                stage.process(&mut b);
                b[63]
            })
            .collect()
    }

    /// Fades over 640 samples: ten blocks.
    fn stage(slots: Vec<Option<CabinetIr>>) -> CabinetStage {
        let mut s = CabinetStage::new(slots, SR);
        s.set_fade_ms(640.0 / 48.0);
        s
    }

    fn assert_ramp(values: &[f32], from: f32, to: f32) {
        for (i, v) in values.iter().enumerate() {
            let want = from + (to - from) * (i + 1) as f32 / values.len() as f32;
            assert!((v - want).abs() < 1e-3, "{values:?}");
        }
    }

    #[test]
    fn choosing_a_cabinet_crossfades() {
        let mut s = stage(vec![Some(gain(1.0)), Some(gain(3.0))]);
        assert_eq!(run(&mut s, 2), [1.0, 1.0]);
        s.select(1);
        assert_ramp(&run(&mut s, 10), 1.0, 3.0);
        assert_eq!(run(&mut s, 2), [3.0, 3.0]);
        s.select(9); // no such slot
        assert_eq!(run(&mut s, 2), [3.0, 3.0]);
        assert!(s.take_retired().is_none());
    }

    #[test]
    fn a_change_of_mind_waits_for_the_fade() {
        let mut s = stage(vec![Some(gain(1.0)), Some(gain(2.0)), Some(gain(3.0))]);
        s.select(1);
        run(&mut s, 5);
        s.select(2);
        run(&mut s, 5);
        assert_ramp(&run(&mut s, 10), 2.0, 3.0);
    }

    #[test]
    fn an_empty_slot_plays_once_something_is_loaded() {
        let mut s = stage(vec![Some(gain(1.0)), None]);
        s.select(1);
        assert!(!s.is_loaded(1));
        assert_eq!(run(&mut s, 3), [1.0; 3]);
        assert!(s.load(1, gain(2.0)).is_none());
        assert!(s.is_loaded(1));
        assert_ramp(&run(&mut s, 10), 1.0, 2.0);
    }

    #[test]
    fn replacing_what_plays_fades_and_hands_back_the_old_one() {
        let mut s = stage(vec![Some(gain(1.0))]);
        run(&mut s, 1);
        assert!(s.load(0, gain(2.0)).is_none());
        assert_ramp(&run(&mut s, 5), 1.0, 1.5);
        assert!(s.take_retired().is_none(), "still fading");
        // two more arrive: the first never gets to play
        assert!(s.load(0, gain(7.0)).is_none());
        assert!(s.load(0, gain(3.0)).is_some());
        run(&mut s, 5);
        // the next waits until the last is taken away
        assert_eq!(run(&mut s, 2), [2.0, 2.0]);
        assert!(s.take_retired().is_some());
        assert_ramp(&run(&mut s, 10), 2.0, 3.0);
        assert!(s.take_retired().is_some());
        assert!(s.load(5, gain(1.0)).is_some(), "no such slot");
    }

    #[test]
    fn replacing_a_slot_thats_not_playing_is_silent() {
        let mut s = stage(vec![Some(gain(1.0)), Some(gain(2.0))]);
        assert!(s.load(1, gain(5.0)).is_none());
        assert_eq!(run(&mut s, 2), [1.0, 1.0]);
        assert!(s.take_retired().is_some());
        s.select(1);
        run(&mut s, 10);
        assert_eq!(run(&mut s, 1), [5.0]);
    }

    #[test]
    fn with_no_cabinet_the_signal_passes_then_fades_in() {
        let mut s = stage(vec![None]);
        assert_eq!(run(&mut s, 2), [1.0, 1.0]);
        assert!(s.load(0, gain(3.0)).is_none());
        assert_ramp(&run(&mut s, 10), 1.0, 3.0);
        assert_eq!(run(&mut stage(vec![]), 1), [1.0]);
    }

    #[test]
    fn reset_jumps_to_the_choice() {
        let mut s = stage(vec![Some(gain(1.0)), Some(gain(3.0))]);
        s.select(1);
        run(&mut s, 3);
        s.select(0);
        assert!(s.load(0, gain(4.0)).is_none());
        s.reset();
        assert_eq!(run(&mut s, 1), [4.0]);
    }

    #[test]
    fn a_cabinet_played_again_starts_clean() {
        let ir: Vec<f32> = (0..4_800).map(|i| (-(i as f32) / 900.0).exp()).collect();
        let long = CabinetIr::new(&[ir], SR, &IrOptions::default()).unwrap();
        let mut s = stage(vec![Some(long), Some(gain(1.0))]);
        run(&mut s, 50);
        s.select(1);
        run(&mut s, 10);
        s.select(0);
        let mut silence = [0.0f32; 4_800];
        s.process(&mut silence);
        assert!(
            silence.iter().all(|x| x.abs() < 1e-6),
            "an old note rang on"
        );
    }

    #[test]
    fn levels_are_as_asked() {
        let ir: Vec<f32> = (0..960)
            .map(|i| (-(i as f32) / 100.0).exp() * (i as f32 * 0.05).cos())
            .collect();
        let at = |level, hz: f32| {
            let mut ir = CabinetIr::new(
                &[&ir],
                SR,
                &IrOptions {
                    level,
                    max_seconds: None,
                },
            )
            .unwrap();
            let mut click = vec![0.0; 960];
            click[0] = 1.0;
            let mut out = vec![0.0; 960];
            ir.render(&click, &mut out);
            let energy: f32 = out.iter().map(|x| x * x).sum();
            (ir_response(&out, hz, SR), energy)
        };
        assert!((at(IrLevel::UnityAt(400.0), 400.0).0 - 1.0).abs() < 1e-3);
        assert!((at(IrLevel::UnitEnergy, 400.0).1 - 1.0).abs() < 1e-3);
        let as_is = at(IrLevel::AsIs, 400.0).0;
        assert!((as_is - ir_response(&ir, 400.0, SR)).abs() < 1e-3 * as_is);
    }

    #[test]
    fn files_are_mixed_trimmed_and_checked() {
        let options = IrOptions {
            level: IrLevel::AsIs,
            max_seconds: Some(0.05),
        };
        let (l, r) = (vec![1.0f32; 9_600], vec![0.0f32; 9_600]);
        let mut ir = CabinetIr::new(&[&l, &r], SR, &options).unwrap();
        assert_eq!(ir.len(), 2_400);
        let mut click = vec![0.0; 2_400];
        click[0] = 1.0;
        let mut out = vec![0.0; 2_400];
        ir.render(&click, &mut out);
        assert!((out[0] - 0.5).abs() < 1e-5, "the channels are averaged");
        assert!((out[1_900] - 0.5).abs() < 1e-5);
        assert!(out[2_399].abs() < 1e-5, "the cut fades out");

        let none: [&[f32]; 0] = [];
        assert!(CabinetIr::new(&none, SR, &options).is_err());
        assert!(CabinetIr::new(&[&l[..0]], SR, &options).is_err());
        assert!(CabinetIr::new(&[&l[..], &r[..9]], SR, &options).is_err());
        // silence stays silence instead of dividing by nothing
        let mut quiet = CabinetIr::new(&[&r], SR, &IrOptions::default()).unwrap();
        quiet.render(&click, &mut out);
        assert!(out.iter().all(|x| *x == 0.0));
    }
}
