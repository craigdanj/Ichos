/// A circular delay line with fractional reads (cubic Hermite interpolation).
///
/// The buffer is a power of two long, so wrapping is a mask.
///
/// For a delay time in note lengths, synced to the host's tempo, use
/// `ichos::tempo::NoteValue` (in `ichos::prelude`): it covers dotted and
/// triplet feels, and `EnumParam<NoteValue>` is a ready-made sync parameter.
///
/// ```ignore
/// let tempo = context.transport.tempo.unwrap_or(120.0);
/// let samples = params.sync.value().seconds(tempo) * sample_rate; // 1/8. at 120 BPM: 0.375 s
/// line.read(samples as f32)
/// ```
#[derive(Debug, Clone, Default)]
pub struct DelayLine {
    data: Vec<f32>,
    mask: usize,
    write: usize,
}

impl DelayLine {
    /// Room for at least `max_delay` samples of delay. Allocates.
    pub fn new(max_delay: usize) -> Self {
        let len = (max_delay + 4).next_power_of_two();
        Self {
            data: vec![0.0; len],
            mask: len - 1,
            write: 0,
        }
    }

    /// The longest delay [`DelayLine::read`] supports.
    pub fn max_delay(&self) -> usize {
        self.data.len().saturating_sub(4)
    }

    pub fn clear(&mut self) {
        self.data.fill(0.0);
        self.write = 0;
    }

    /// Writes the next sample.
    #[inline]
    pub fn push(&mut self, x: f32) {
        if self.data.is_empty() {
            return;
        }
        self.write = (self.write + 1) & self.mask;
        self.data[self.write] = x;
    }

    /// The sample written `delay` samples ago (`0` is the newest), with
    /// cubic interpolation between samples. Clamped to `1..=max_delay`.
    #[inline]
    pub fn read(&self, delay: f32) -> f32 {
        if self.data.is_empty() {
            return 0.0;
        }
        let delay = delay.clamp(1.0, self.max_delay() as f32);
        let whole = delay as usize;
        let t = delay - whole as f32;
        let at = |k: usize| self.data[self.write.wrapping_sub(k) & self.mask];
        // samples at delays whole-1, whole, whole+1, whole+2
        let (y0, y1, y2, y3) = (at(whole - 1), at(whole), at(whole + 1), at(whole + 2));
        let c1 = 0.5 * (y2 - y0);
        let c2 = y0 - 2.5 * y1 + 2.0 * y2 - 0.5 * y3;
        let c3 = 0.5 * (y3 - y0) + 1.5 * (y1 - y2);
        ((c3 * t + c2) * t + c1) * t + y1
    }

    /// The sample written exactly `delay` samples ago, without interpolation.
    #[inline]
    pub fn tap(&self, delay: usize) -> f32 {
        if self.data.is_empty() {
            return 0.0;
        }
        self.data[self.write.wrapping_sub(delay.min(self.mask)) & self.mask]
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn integer_and_fractional_reads() {
        let mut d = DelayLine::new(16);
        for i in 0..20 {
            d.push(i as f32);
        }
        assert_eq!(d.read(1.0), 18.0);
        assert_eq!(d.tap(0), 19.0);
        assert_eq!(d.read(5.0), 14.0);
        // a ramp is reproduced exactly by cubic interpolation
        assert!((d.read(3.25) - 15.75).abs() < 1e-5);
    }
}
