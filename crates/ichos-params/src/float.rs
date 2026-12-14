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
