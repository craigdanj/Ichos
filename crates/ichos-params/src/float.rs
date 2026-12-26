use crate::{AtomicF32, Param, stable_hash};

/// How a float parameter maps between plain and normalized values.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum FloatRange {
    /// Evenly spaced between `min` and `max`.
    Linear { min: f32, max: f32 },
    /// Skewed so more of the control's travel goes to one end.
    /// `factor < 1.0` gives more resolution near `min` (good for Hz and ms).
    Skewed { min: f32, max: f32, factor: f32 },
}

impl FloatRange {
    /// A skewed range where `center` sits at the middle of the control.
    pub fn skewed_around(min: f32, max: f32, center: f32) -> Self {
        let position = ((center - min) / (max - min)).clamp(1e-6, 1.0 - 1e-6);
        Self::Skewed {
            min,
            max,
            factor: 0.5f32.ln() / position.ln(),
        }
    }

    pub fn min(&self) -> f32 {
        match *self {
            Self::Linear { min, .. } | Self::Skewed { min, .. } => min,
        }
    }

    pub fn max(&self) -> f32 {
        match *self {
            Self::Linear { max, .. } | Self::Skewed { max, .. } => max,
        }
    }

    /// Plain value to `0.0..=1.0`.
    pub fn normalize(&self, plain: f32) -> f32 {
        let (min, max) = (self.min(), self.max());
        let linear = ((plain - min) / (max - min)).clamp(0.0, 1.0);
        match *self {
            Self::Linear { .. } => linear,
            Self::Skewed { factor, .. } => linear.powf(factor),
        }
    }

    /// `0.0..=1.0` to a plain value.
    pub fn unnormalize(&self, normalized: f32) -> f32 {
        let n = normalized.clamp(0.0, 1.0);
        let (min, max) = (self.min(), self.max());
        let linear = match *self {
            Self::Linear { .. } => n,
            Self::Skewed { factor, .. } => n.powf(1.0 / factor),
        };
        min + linear * (max - min)
    }
}

/// A change of units or range since an earlier version.
#[derive(Debug, Clone, Copy)]
struct Rescale {
    /// The first version with the units it has now.
    version: u32,
    range: FloatRange,
    to_new: fn(f32) -> f32,
    to_old: fn(f32) -> f32,
}

/// A continuous parameter such as gain, cutoff or time.
pub struct FloatParam {
    id: &'static str,
    hash: u32,
    name: &'static str,
    unit: &'static str,
    range: FloatRange,
    default: f32,
    decimals: usize,
    modulatable: bool,
    old_ids: &'static [&'static str],
    /// Oldest first.
    rescales: Vec<Rescale>,
    value: AtomicF32,
}

impl std::fmt::Debug for FloatParam {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("FloatParam")
            .field("id", &self.id)
            .field("value", &self.value())
            .finish()
    }
}

impl FloatParam {
    pub fn new(id: &'static str, name: &'static str, default: f32, range: FloatRange) -> Self {
        let default = default.clamp(range.min(), range.max());
        Self {
            id,
            hash: stable_hash(id),
            name,
            unit: "",
            range,
            default,
            decimals: 2,
            modulatable: false,
            old_ids: &[],
            rescales: Vec::new(),
            value: AtomicF32::new(default),
        }
    }

    /// Unit suffix including any leading space, for example `" Hz"`.
    pub fn with_unit(mut self, unit: &'static str) -> Self {
        self.unit = unit;
        self
    }

    /// Lets hosts modulate it per voice (CLAP polyphonic modulation), such
    /// as a filter cutoff each note can move on its own.
    pub fn with_poly_modulation(mut self) -> Self {
        self.modulatable = true;
        self
    }

    /// The IDs it had in earlier versions of the plugin, oldest first. Saved
    /// projects, presets, automation and MIDI links made with them still find
    /// it.
    pub fn renamed_from(mut self, old_ids: &'static [&'static str]) -> Self {
        if let Some(first) = old_ids.first() {
            self.hash = stable_hash(first);
        }
        self.old_ids = old_ids;
        self
    }

    /// Says that up to version `version` of the parameters
    /// ([`Params::version`](crate::Params::version)) it had other units or
    /// another range. `old` is the range it had, `to_new` turns an old plain
    /// value into one in the units it has now, and `to_old` the other way
    /// round.
    ///
    /// Projects and presets from before are converted. Hosts keep the scale
    /// it was first released with, so automation drawn before still does the
    /// same; they show the value in the new units.
    ///
    /// ```
    /// use ichos_params::{FloatParam, FloatRange, Param};
    ///
    /// // Version 1 had 0 to 1; version 2 has percent.
    /// let old = FloatRange::Linear { min: 0.0, max: 1.0 };
    /// let new = FloatRange::Linear { min: 0.0, max: 100.0 };
    /// let mix = FloatParam::new("mix", "Mix", 50.0, new)
    ///     .with_unit(" %")
    ///     .rescaled_in(2, old, |v| v * 100.0, |v| v / 100.0);
    /// assert_eq!(mix.upgrade(1, 0.25), 25.0);
    /// ```
    ///
    /// Say so again for each later change, oldest first, always converting to
    /// and from the units it has now.
    ///
    /// # Panics
    /// If versions aren't in order, or the first `old` range doesn't cover
    /// all of the new one: hosts couldn't reach the rest. Add a new parameter
    /// for that, and leave the old one.
    pub fn rescaled_in(
        mut self,
        version: u32,
        old: FloatRange,
        to_new: fn(f32) -> f32,
        to_old: fn(f32) -> f32,
    ) -> Self {
        let id = self.id;
        match self.rescales.last() {
            Some(last) => assert!(
                version > last.version,
                "FloatParam {id:?}: rescales go oldest first"
            ),
            None => {
                assert!(version > 1, "FloatParam {id:?}: the first version is 1");
                let room = (old.max() - old.min()).abs() * 1e-3;
                let covered = |v: f32| v >= old.min() - room && v <= old.max() + room;
                assert!(
                    covered(to_old(self.range.min())) && covered(to_old(self.range.max())),
                    "FloatParam {id:?}: the new range reaches outside the old one, where \
                     hosts can't follow. Add a new parameter for it instead"
                );
            }
        }
        self.rescales.push(Rescale {
            version,
            range: old,
            to_new,
            to_old,
        });
        self
    }

    /// Number of decimals shown when formatting.
    pub fn with_decimals(mut self, decimals: usize) -> Self {
        self.decimals = decimals;
        self
    }

    /// Current plain value. Cheap and lock-free: call it from the audio thread.
    #[inline]
    pub fn value(&self) -> f32 {
        self.value.load()
    }

    pub fn range(&self) -> FloatRange {
        self.range
    }

    pub fn default_value(&self) -> f32 {
        self.default
    }
}

impl Param for FloatParam {
    fn id(&self) -> &str {
        self.id
    }
    fn is_poly_modulatable(&self) -> bool {
        self.modulatable
    }
    fn hash(&self) -> u32 {
        self.hash
    }
    fn old_ids(&self) -> &[&'static str] {
        self.old_ids
    }
    fn upgrade(&self, version: u32, plain: f32) -> f32 {
        let since = self.rescales.iter().find(|r| version < r.version);
        since.map_or(plain, |r| (r.to_new)(plain))
    }
    fn units_since(&self) -> u32 {
        self.rescales.last().map_or(1, |r| r.version)
    }
    fn host_of(&self, normalized: f32) -> f32 {
        match self.rescales.first() {
            Some(r) => r.range.normalize(self.host_plain_of(normalized)),
            None => normalized,
        }
    }
    fn normalized_of_host(&self, host: f32) -> f32 {
        match self.rescales.first() {
            Some(r) => self.normalized_of_host_plain(r.range.unnormalize(host)),
            None => host,
        }
    }
    fn host_plain_of(&self, normalized: f32) -> f32 {
        let plain = self.range.unnormalize(normalized);
        self.rescales.first().map_or(plain, |r| {
            (r.to_old)(plain).clamp(r.range.min(), r.range.max())
        })
    }
    fn normalized_of_host_plain(&self, plain: f32) -> f32 {
        let now = self.rescales.first().map_or(plain, |r| (r.to_new)(plain));
        self.range.normalize(now)
    }
    fn name(&self) -> &str {
        self.name
    }
    fn unit(&self) -> &str {
        self.unit
    }
    fn normalized(&self) -> f32 {
        self.range.normalize(self.value())
    }
    fn set_normalized(&self, normalized: f32) {
        if normalized.is_finite() {
            self.value.store(self.range.unnormalize(normalized));
        }
    }
    fn default_normalized(&self) -> f32 {
        self.range.normalize(self.default)
    }
    fn step_count(&self) -> Option<u32> {
        None
    }
    fn plain(&self) -> f32 {
        self.value()
    }
    fn set_plain(&self, plain: f32) {
        if plain.is_finite() {
            self.value
                .store(plain.clamp(self.range.min(), self.range.max()));
        }
    }
    fn format_normalized(&self, normalized: f32) -> String {
        format!("{:.*}", self.decimals, self.range.unnormalize(normalized))
    }
    fn parse(&self, text: &str) -> Option<f32> {
        let text = text.trim();
        let text = text.strip_suffix(self.unit.trim()).unwrap_or(text).trim();
        let plain: f32 = text.parse().ok()?;
        plain.is_finite().then(|| self.range.normalize(plain))
    }
    fn plain_of(&self, normalized: f32) -> f32 {
        self.range.unnormalize(normalized)
    }
    fn normalized_of(&self, plain: f32) -> f32 {
        self.range.normalize(plain)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn linear_round_trip() {
        let p = FloatParam::new(
            "g",
            "Gain",
            -6.0,
            FloatRange::Linear {
                min: -60.0,
                max: 12.0,
            },
        );
        assert_eq!(p.value(), -6.0);
        p.set_normalized(0.5);
        assert!((p.value() - -24.0).abs() < 1e-4);
        p.set_normalized(7.0);
        assert_eq!(p.value(), 12.0);
        p.reset();
        assert_eq!(p.value(), -6.0);
    }

    #[test]
    fn a_rescaled_parameter_keeps_its_old_scale_for_hosts() {
        let gain = FloatRange::Linear { min: 0.0, max: 2.0 };
        let percent = FloatRange::Linear {
            min: 0.0,
            max: 200.0,
        };
        let db = FloatRange::Linear {
            min: -60.0,
            max: 6.0,
        };
        // version 1 was a gain, 2 percent, 3 decibels
        let p = FloatParam::new("g", "Gain", 0.0, db)
            .rescaled_in(
                2,
                gain,
                |g| 20.0 * g.max(1e-6).log10(),
                |db| 10f32.powf(db / 20.0),
            )
            .rescaled_in(
                3,
                percent,
                |p| 20.0 * (p / 100.0).max(1e-6).log10(),
                |db| 100.0 * 10f32.powf(db / 20.0),
            );
        assert_eq!(p.units_since(), 3);
        assert!((p.upgrade(1, 0.5) - -6.02).abs() < 0.01);
        assert!((p.upgrade(2, 50.0) - -6.02).abs() < 0.01);
        assert_eq!(p.upgrade(3, -6.0), -6.0);
        // automation at the middle was unity gain, and still is
        assert!(p.plain_of(p.normalized_of_host(0.5)).abs() < 1e-3);
        assert!((p.host_of(p.normalized_of(0.0)) - 0.5).abs() < 1e-4);
        assert!((p.host_plain_of(p.normalized_of(0.0)) - 1.0).abs() < 1e-4);
        for i in 0..=100 {
            let n = i as f32 / 100.0;
            assert!((p.normalized_of_host(p.host_of(n)) - n).abs() < 1e-3, "{n}");
        }
        assert_eq!(p.normalized_of_host(0.0), 0.0);
    }

    #[test]
    #[should_panic(expected = "Add a new parameter")]
    fn a_wider_range_needs_a_new_parameter() {
        let range = |max| FloatRange::Linear { min: 0.0, max };
        let _ = FloatParam::new("t", "Time", 1.0, range(20.0)).rescaled_in(
            2,
            range(10.0),
            |v| v,
            |v| v,
        );
    }

    #[test]
    fn skewed_center_sits_mid_travel() {
        let range = FloatRange::skewed_around(20.0, 20_000.0, 1_000.0);
        assert!((range.normalize(1_000.0) - 0.5).abs() < 1e-4);
        assert!((range.unnormalize(0.5) - 1_000.0).abs() < 0.5);
        assert_eq!(range.unnormalize(0.0), 20.0);
        assert!((range.unnormalize(1.0) - 20_000.0).abs() < 0.01);
    }

    #[test]
    fn parse_accepts_unit_and_rejects_nan() {
        let p = FloatParam::new(
            "f",
            "Freq",
            440.0,
            FloatRange::Linear {
                min: 0.0,
                max: 1000.0,
            },
        )
        .with_unit(" Hz");
        assert_eq!(p.parse("500 Hz"), Some(0.5));
        assert_eq!(p.parse(" 250 "), Some(0.25));
        assert_eq!(p.parse("NaN"), None);
        assert_eq!(p.parse("loud"), None);
        p.set_normalized(f32::NAN);
        assert_eq!(p.value(), 440.0);
    }
}
