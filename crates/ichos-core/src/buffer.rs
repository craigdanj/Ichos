//! Planar (one slice per channel) audio buffers.
//!
//! Planar layout matches what CLAP, VST3 and AU hand to a plugin, so wrappers
//! can pass host memory straight through without copying.

/// The most channels a [`Buffer`] built by [`OwnedBuffer`] can have.
pub const MAX_CHANNELS: usize = 64;

/// A borrowed block of audio, one slice per channel, all the same length.
///
/// Processing is in place: for effects the buffer arrives holding the input
/// and you overwrite it with the output.
#[derive(Debug)]
pub struct Buffer<'a, 'b> {
    channels: &'a mut [&'b mut [f32]],
    frames: usize,
}

impl<'a, 'b> Buffer<'a, 'b> {
    /// Wraps per-channel slices.
    ///
    /// # Panics
    /// If the channels have different lengths.
    pub fn new(channels: &'a mut [&'b mut [f32]]) -> Self {
        let frames = channels.first().map_or(0, |c| c.len());
        assert!(
            channels.iter().all(|c| c.len() == frames),
            "all channels in a Buffer must have the same length"
        );
        Self { channels, frames }
    }

    /// Samples per channel.
    #[inline]
    pub fn frames(&self) -> usize {
        self.frames
    }

    #[inline]
    pub fn channel_count(&self) -> usize {
        self.channels.len()
    }

    #[inline]
    pub fn channel(&self, index: usize) -> &[f32] {
        self.channels[index]
    }

    #[inline]
    pub fn channel_mut(&mut self, index: usize) -> &mut [f32] {
        self.channels[index]
    }

    pub fn channels(&self) -> impl Iterator<Item = &[f32]> {
        self.channels.iter().map(|c| &**c)
    }

    pub fn channels_mut(&mut self) -> impl Iterator<Item = &mut [f32]> {
        self.channels.iter_mut().map(|c| &mut **c)
    }

    /// Fills every channel with silence.
    pub fn clear(&mut self) {
        self.channels_mut().for_each(|c| c.fill(0.0));
    }

    /// Multiplies every sample by `gain`.
    pub fn apply_gain(&mut self, gain: f32) {
        for c in self.channels_mut() {
            c.iter_mut().for_each(|s| *s *= gain);
        }
    }

    /// Copies channel `source` into every other channel. Handy for mono synths.
    pub fn copy_to_all(&mut self, source: usize) {
        let (before, rest) = self.channels.split_at_mut(source);
        let (src, after) = rest.split_first_mut().expect("source channel out of range");
        for c in before.iter_mut().chain(after.iter_mut()) {
            c.copy_from_slice(src);
        }
    }

    /// Largest absolute sample value across all channels.
    pub fn peak(&self) -> f32 {
        self.channels()
            .flat_map(|c| c.iter())
            .fold(0.0, |m, s| m.max(s.abs()))
    }
}

/// Owned planar storage that lends out [`Buffer`]s without allocating.
///
/// Wrappers and tests use this; plugins normally never need it.
#[derive(Debug, Clone)]
pub struct OwnedBuffer {
    data: Vec<Vec<f32>>,
}

impl OwnedBuffer {
    /// # Panics
    /// If `channels` exceeds [`MAX_CHANNELS`].
    pub fn new(channels: usize, max_frames: usize) -> Self {
        assert!(channels <= MAX_CHANNELS, "at most {MAX_CHANNELS} channels");
        Self {
            data: vec![vec![0.0; max_frames]; channels],
        }
    }

    pub fn channel_count(&self) -> usize {
        self.data.len()
    }

    pub fn max_frames(&self) -> usize {
        self.data.first().map_or(0, Vec::len)
    }

    pub fn channel(&self, index: usize) -> &[f32] {
        &self.data[index]
    }

    pub fn channel_mut(&mut self, index: usize) -> &mut [f32] {
        &mut self.data[index]
    }

    /// Lends the first `frames` samples of each channel as a [`Buffer`].
    /// Real-time safe: the channel table lives on the stack.
    ///
    /// # Panics
    /// If `frames` exceeds [`OwnedBuffer::max_frames`].
    pub fn with_buffer<R>(&mut self, frames: usize, f: impl FnOnce(&mut Buffer<'_, '_>) -> R) -> R {
        self.with_range(0..frames, f)
    }

    /// Like [`OwnedBuffer::with_buffer`] for samples `range` of each channel.
    ///
    /// # Panics
    /// If the range runs past [`OwnedBuffer::max_frames`].
    pub fn with_range<R>(
        &mut self,
        range: std::ops::Range<usize>,
        f: impl FnOnce(&mut Buffer<'_, '_>) -> R,
    ) -> R {
        assert!(
            range.end <= self.max_frames(),
            "block larger than the buffer"
        );
        let mut table: [&mut [f32]; MAX_CHANNELS] =
            std::array::from_fn(|_| <&mut [f32]>::default());
        let count = self.data.len();
        for (slot, channel) in table.iter_mut().zip(self.data.iter_mut()) {
            *slot = &mut channel[range.clone()];
        }
        f(&mut Buffer::new(&mut table[..count]))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn buffer_basics() {
        let mut owned = OwnedBuffer::new(2, 8);
        owned.with_buffer(4, |b| {
            assert_eq!((b.channel_count(), b.frames()), (2, 4));
            b.channel_mut(0).copy_from_slice(&[0.5, -1.0, 0.25, 0.0]);
            b.copy_to_all(0);
            b.apply_gain(2.0);
            assert_eq!(b.channel(1), &[1.0, -2.0, 0.5, 0.0]);
            assert_eq!(b.peak(), 2.0);
            b.clear();
            assert_eq!(b.peak(), 0.0);
        });
        assert_eq!(owned.channel(0)[4..], [0.0; 4]);
    }

    #[test]
    #[should_panic(expected = "same length")]
    fn mismatched_channels_panic() {
        let (mut a, mut b) = ([0.0f32; 4], [0.0f32; 3]);
        let mut table: [&mut [f32]; 2] = [&mut a, &mut b];
        let _ = Buffer::new(&mut table);
    }
}
