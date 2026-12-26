//! New sounds from the ones there are: randomising parameters, and blending
//! two sets of them.

use crate::{BYPASS_ID, GuiHost};
use ichos_params::{Param, ParamHash, Params};
use std::collections::BTreeSet;

/// How [`randomize`] changes a sound.
#[derive(Debug, Clone)]
pub struct Randomize {
    /// How far from where they are parameters may go: 0 changes nothing, 1
    /// lets them land anywhere in their range.
    pub amount: f32,
    /// Parameters to leave alone.
    pub locked: BTreeSet<ParamHash>,
}

impl Default for Randomize {
    fn default() -> Self {
        Self {
            amount: 0.3,
            locked: BTreeSet::new(),
        }
    }
}

impl Randomize {
    /// Locks what sets how loud the plugin plays, going by its name or ID
    /// ("output", "volume" or "master"): a random sound shouldn't be a
    /// painfully loud one.
    pub fn lock_loudness(&mut self, params: &dyn Params) {
        let loud = |text: &str| {
            let text = text.to_lowercase();
            ["output", "volume", "master"]
                .iter()
                .any(|w| text.contains(w))
        };
        let list = params.list();
        let loud = list.iter().filter(|p| loud(p.id()) || loud(p.name()));
        self.locked.extend(loud.map(|p| p.hash()));
    }
}

/// Moves every parameter that isn't locked by a random amount, as one undoable
/// step. Knobs move part of the way to a random place; switches and choices
/// change only now and then when the amount is small. Bypass is left alone.
/// The same `seed` makes the same changes. Main thread.
pub fn randomize(params: &dyn Params, host: &dyn GuiHost, how: &Randomize, seed: u64) {
    let mut random = Random(seed);
    let amount = how.amount.clamp(0.0, 1.0);
    let vary = |p: &&dyn Param| {
        // drawn for locked ones too, so a lock doesn't change the others
        let (chance, place) = (random.next(), random.next());
        let now = p.normalized();
        if how.locked.contains(&p.hash()) {
            return now;
        }
        match p.step_count() {
            Some(steps) if chance < amount => {
                let step = (place * (steps + 1) as f32).floor().min(steps as f32);
                step / steps.max(1) as f32
            }
            Some(_) => now,
            None => now + amount * (place - now),
        }
    };
    let values: Vec<f32> = params.list().iter().map(vary).collect();
    crate::preset::apply_values("Randomise", &values, params, host);
}

/// SplitMix64: small, and good enough to turn knobs with.
struct Random(u64);

impl Random {
    /// The next number in `0.0..1.0`.
    fn next(&mut self) -> f32 {
        self.0 = self.0.wrapping_add(0x9e37_79b9_7f4a_7c15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
        z ^= z >> 31;
        (z >> 40) as f32 / (1u64 << 24) as f32
    }
}

/// Two sounds, as normalized values in `params.list()` order, and everything
/// between them.
#[derive(Debug, Clone, PartialEq)]
pub struct Morph {
    pub from: Vec<f32>,
    pub to: Vec<f32>,
}

impl Morph {
    /// The values `position` of the way across: knobs glide, switches and
    /// choices change over halfway.
    pub fn at(&self, position: f32, params: &dyn Params) -> Vec<f32> {
        let t = position.clamp(0.0, 1.0);
        let ends = self.from.iter().zip(&self.to);
        let blend = |(p, (&from, &to)): (&&dyn Param, (&f32, &f32))| match p.step_count() {
            Some(_) if t < 0.5 => from,
            Some(_) => to,
            // exact at both ends
            None => from * (1.0 - t) + to * t,
        };
        params.list().iter().zip(ends).map(blend).collect()
    }
}

/// A morph while its slider is held: one edit per parameter that differs, all
/// one undoable step.
#[derive(Debug, Clone)]
pub(crate) struct Morphing {
    pub morph: Morph,
    pub position: f32,
    pub held: bool,
}

impl Morphing {
    fn moving<'a>(&self, params: &'a dyn Params) -> Vec<(usize, &'a dyn Param)> {
        let differs = |i: usize| {
            let (from, to) = (self.morph.from.get(i), self.morph.to.get(i));
            from.zip(to).is_some_and(|(a, b)| (a - b).abs() > 1e-6)
        };
        let list = params.list().into_iter().enumerate();
        list.filter(|(i, p)| differs(*i) && p.id() != BYPASS_ID)
            .collect()
    }

    pub fn begin(&mut self, params: &dyn Params, host: &dyn GuiHost) {
        self.held = true;
        host.begin_group("Morph");
        for (_, p) in self.moving(params) {
            host.begin_edit(p);
        }
    }

    pub fn set(&mut self, position: f32, params: &dyn Params, host: &dyn GuiHost) {
        self.position = position.clamp(0.0, 1.0);
        let values = self.morph.at(self.position, params);
        for (i, p) in self.moving(params) {
            host.set_param(p, values[i]);
        }
    }

    pub fn end(&mut self, params: &dyn Params, host: &dyn GuiHost) {
        self.held = false;
        for (_, p) in self.moving(params) {
            host.end_edit(p);
        }
        host.end_group();
    }

    /// Whether the parameters are still where this left them.
    pub fn is_current(&self, params: &dyn Params) -> bool {
        let values = self.morph.at(self.position, params);
        let same = |(p, v): (&&dyn Param, f32)| {
            // what a step or a rounded value makes of it
            p.id() == BYPASS_ID || (p.normalized() - v).abs() < 1e-3
        };
        params.list().iter().zip(values).all(same)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{DirectHost, UndoHistory, UndoHost};
    use ichos_params::{BoolParam, FloatParam, FloatRange, IntParam};
    use std::sync::Arc;

    struct P(Vec<FloatParam>, IntParam, BoolParam, FloatParam);
    impl Params for P {
        fn list(&self) -> Vec<&dyn Param> {
            let mut list: Vec<&dyn Param> = self.0.iter().map(|p| p as &dyn Param).collect();
            list.extend([&self.1 as &dyn Param, &self.2, &self.3]);
            list
        }
    }

    fn params() -> P {
        let range = FloatRange::Linear { min: 0.0, max: 1.0 };
        let knob = |i| {
            FloatParam::new(
                Box::leak(format!("k{i}").into_boxed_str()),
                "Knob",
                0.5,
                range,
            )
        };
        P(
            (0..40).map(knob).collect(),
            IntParam::new("voices", "Voices", 4, 1..=8),
            BoolParam::new(BYPASS_ID, "Bypass", false),
            FloatParam::new("out", "Output Level", 0.25, range),
        )
    }

    #[test]
    fn random_sounds_stay_near_or_go_anywhere() {
        let p = params();
        let mut how = Randomize::default();
        how.lock_loudness(&p);
        how.locked.insert(p.0[3].hash());
        let host = UndoHost::new(Arc::new(DirectHost), Arc::new(UndoHistory::new()));
        for (amount, reach) in [(0.0, 0.0), (0.2, 0.1), (1.0, 0.5)] {
            how.amount = amount;
            randomize(&p, &host, &how, 7);
            let far = |k: &FloatParam| (k.value() - 0.5).abs();
            let furthest = p.0.iter().map(far).fold(0.0, f32::max);
            assert!(furthest <= reach + 1e-6, "{amount}: {furthest}");
            assert!(furthest >= reach * 0.8, "{amount}: {furthest}");
            assert_eq!(p.0[3].value(), 0.5, "locked");
            assert_eq!(p.3.value(), 0.25, "the output level locks itself");
            assert!(!p.2.value(), "bypass isn't part of the sound");
            // one step to undo
            assert_eq!(host.undo(&p).is_some(), amount > 0.0);
            assert_eq!(p.0[0].value(), 0.5);
        }
    }

    #[test]
    fn choices_reach_every_value_and_a_seed_repeats() {
        let p = params();
        let how = Randomize {
            amount: 1.0,
            ..Randomize::default()
        };
        let mut seen = BTreeSet::new();
        for seed in 0..200 {
            randomize(&p, &DirectHost, &how, seed);
            seen.insert(p.1.value());
        }
        assert_eq!(seen.len(), 8, "{seen:?}");
        let sound = |p: &P| -> Vec<f32> { p.list().iter().map(|p| p.normalized()).collect() };
        let last = sound(&p);
        let again = params();
        randomize(&again, &DirectHost, &how, 199);
        assert_eq!(sound(&again), last);
    }

    #[test]
    fn a_morph_is_exact_at_its_ends_and_glides_between() {
        let p = params();
        let values = |v: f32, step: f32| {
            let mut all = vec![v; 40];
            all.extend([step, 0.0, v]);
            all
        };
        let morph = Morph {
            from: values(0.1, 0.0),
            to: values(0.7, 1.0),
        };
        assert_eq!(morph.at(0.0, &p), morph.from);
        assert_eq!(morph.at(1.0, &p), morph.to);
        let third = morph.at(1.0 / 3.0, &p);
        assert!((third[0] - 0.3).abs() < 1e-6 && third[40] == 0.0);
        assert_eq!(morph.at(0.6, &p)[40], 1.0);
    }
}
