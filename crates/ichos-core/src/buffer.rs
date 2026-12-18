//! Planar (one slice per channel) audio buffers, in single (`f32`, the
//! default) or double (`f64`) precision.
//!
//! Planar layout matches what CLAP, VST3 and AU hand to a plugin, so wrappers
//! can pass host memory straight through without copying.

use std::ops::{Add, AddAssign, Mul, MulAssign, Neg, Sub};

/// The most channels a [`Buffer`] built by [`OwnedBuffer`] can have.
pub const MAX_CHANNELS: usize = 64;

mod sealed {
    pub trait Sealed {}
    impl Sealed for f32 {}
    impl Sealed for f64 {}
}

/// An audio sample type: `f32` or `f64`. Sealed: only these two implement it.
pub trait Sample:
    sealed::Sealed
    + Copy
    + Default
    + PartialEq
    + PartialOrd
    + Send
    + Sync
    + std::fmt::Debug
    + Add<Output = Self>
    + Sub<Output = Self>
    + Mul<Output = Self>
    + Neg<Output = Self>
    + AddAssign
    + MulAssign
    + 'static
{
    const ZERO: Self;
    fn from_f32(v: f32) -> Self;
    fn from_f64(v: f64) -> Self;
    fn to_f32(self) -> f32;
    fn to_f64(self) -> f64;
    fn is_finite(self) -> bool;
    fn abs(self) -> Self;
}

macro_rules! sample {
    ($t:ty) => {
        impl Sample for $t {
            const ZERO: Self = 0.0;
            #[inline]
            fn from_f32(v: f32) -> Self {
                v as $t
            }
            #[inline]
            fn from_f64(v: f64) -> Self {
                v as $t
            }
            #[inline]
            fn to_f32(self) -> f32 {
                self as f32
            }
            #[inline]
            fn to_f64(self) -> f64 {
                self as f64
            }
            #[inline]
            fn is_finite(self) -> bool {
                <$t>::is_finite(self)
            }
            #[inline]
            fn abs(self) -> Self {
                <$t>::abs(self)
            }
        }
    };
}
sample!(f32);
sample!(f64);

/// Copies `src` into `dst` (the same length), converting the sample type.
#[inline]
pub fn convert<A: Sample, B: Sample>(src: &[A], dst: &mut [B]) {
    // exact for f32 → f32 and f64 → f64, which the compiler turns into a copy
    for (d, s) in dst.iter_mut().zip(src) {
        *d = B::from_f64(s.to_f64());
    }
}

/// A borrowed block of audio, one slice per channel, all the same length.
/// `T` is the sample type: `f32` unless the plugin processes in double
/// precision ([`Plugin::process_f64`](crate::Plugin::process_f64)).
///
/// Processing is in place: for effects the buffer arrives holding the input
/// and you overwrite it with the output.
#[derive(Debug)]
pub struct Buffer<'a, 'b, T: Sample = f32> {
    channels: &'a mut [&'b mut [T]],
    frames: usize,
}

impl<'a, 'b, T: Sample> Buffer<'a, 'b, T> {
    /// Wraps per-channel slices.
    ///
    /// # Panics
    /// If the channels have different lengths.
    pub fn new(channels: &'a mut [&'b mut [T]]) -> Self {
        let frames = channels.first().map_or(0, |c| c.len());
        assert!(
            channels.iter().all(|c| c.len() == frames),
            "all channels in a Buffer must have the same length"
        );
        Self { channels, frames }
    }

    /// Wraps per-channel slices of `frames` samples each. Unlike
    /// [`Buffer::new`], works with no channels: a MIDI effect's buffer has
    /// none, but its blocks still have a length.
    ///
    /// # Panics
    /// If a channel isn't `frames` long.
    pub fn with_frames(channels: &'a mut [&'b mut [T]], frames: usize) -> Self {
        assert!(
            channels.iter().all(|c| c.len() == frames),
            "all channels in a Buffer must have the same length"
        );
        Self { channels, frames }
    }

    /// Samples per channel: the block's length.
    #[inline]
    pub fn frames(&self) -> usize {
        self.frames
    }

    #[inline]
    pub fn channel_count(&self) -> usize {
        self.channels.len()
    }

    #[inline]
    pub fn channel(&self, index: usize) -> &[T] {
        self.channels[index]
    }

    #[inline]
    pub fn channel_mut(&mut self, index: usize) -> &mut [T] {
        self.channels[index]
    }

    pub fn channels(&self) -> impl Iterator<Item = &[T]> {
        self.channels.iter().map(|c| &**c)
    }

    pub fn channels_mut(&mut self) -> impl Iterator<Item = &mut [T]> {
        self.channels.iter_mut().map(|c| &mut **c)
    }

    /// Fills every channel with silence.
    pub fn clear(&mut self) {
        self.channels_mut().for_each(|c| c.fill(T::ZERO));
    }

    /// Multiplies every sample by `gain`.
    pub fn apply_gain(&mut self, gain: T) {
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
    pub fn peak(&self) -> T {
        self.channels()
            .flat_map(|c| c.iter())
            .fold(T::ZERO, |m, &s| if s.abs() > m { s.abs() } else { m })
    }
}

/// Owned planar storage that lends out [`Buffer`]s without allocating.
///
/// Wrappers and tests use this; plugins normally never need it.
#[derive(Debug, Clone)]
pub struct OwnedBuffer<T: Sample = f32> {
    data: Vec<Vec<T>>,
    max_frames: usize,
}

impl OwnedBuffer<f32> {
    /// Single-precision storage ([`OwnedBuffer::zeroed`] for `f64`).
    ///
    /// # Panics
    /// If `channels` exceeds [`MAX_CHANNELS`].
    pub fn new(channels: usize, max_frames: usize) -> Self {
        Self::zeroed(channels, max_frames)
    }
}

impl<T: Sample> OwnedBuffer<T> {
    /// Silent storage of any sample type.
    ///
    /// # Panics
    /// If `channels` exceeds [`MAX_CHANNELS`].
    pub fn zeroed(channels: usize, max_frames: usize) -> Self {
        assert!(channels <= MAX_CHANNELS, "at most {MAX_CHANNELS} channels");
        Self {
            data: vec![vec![T::ZERO; max_frames]; channels],
            max_frames,
        }
    }

    pub fn channel_count(&self) -> usize {
        self.data.len()
    }

    pub fn max_frames(&self) -> usize {
        self.max_frames
    }

    pub fn channel(&self, index: usize) -> &[T] {
        &self.data[index]
    }

    pub fn channel_mut(&mut self, index: usize) -> &mut [T] {
        &mut self.data[index]
    }

    /// Lends the first `frames` samples of each channel as a [`Buffer`].
    /// Real-time safe: the channel table lives on the stack.
    ///
    /// # Panics
    /// If `frames` exceeds [`OwnedBuffer::max_frames`].
    pub fn with_buffer<R>(
        &mut self,
        frames: usize,
        f: impl FnOnce(&mut Buffer<'_, '_, T>) -> R,
    ) -> R {
        self.with_range(0..frames, f)
    }

    /// Like [`OwnedBuffer::with_buffer`] for samples `range` of each channel.
    ///
    /// # Panics
    /// If the range runs past [`OwnedBuffer::max_frames`].
    pub fn with_range<R>(
        &mut self,
        range: std::ops::Range<usize>,
        f: impl FnOnce(&mut Buffer<'_, '_, T>) -> R,
    ) -> R {
        assert!(
            range.end <= self.max_frames(),
            "block larger than the buffer"
        );
        let mut table: [&mut [T]; MAX_CHANNELS] = std::array::from_fn(|_| <&mut [T]>::default());
        let count = self.data.len();
        for (slot, channel) in table.iter_mut().zip(self.data.iter_mut()) {
            *slot = &mut channel[range.clone()];
        }
        f(&mut Buffer::with_frames(&mut table[..count], range.len()))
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
    fn double_precision_buffers() {
        let mut owned = OwnedBuffer::<f64>::zeroed(1, 4);
        owned.with_buffer(3, |b| {
            b.channel_mut(0).copy_from_slice(&[0.1, -0.3, 0.2]);
            b.apply_gain(10.0);
            assert!((b.peak() - 3.0).abs() < 1e-12);
        });
        let mut single = [0.0f32; 3];
        convert(&owned.channel(0)[..3], &mut single);
        assert_eq!(single, [1.0, -3.0, 2.0]);
    }

    #[test]
    #[should_panic(expected = "same length")]
    fn mismatched_channels_panic() {
        let (mut a, mut b) = ([0.0f32; 4], [0.0f32; 3]);
        let mut table: [&mut [f32]; 2] = [&mut a, &mut b];
        let _ = Buffer::new(&mut table);
    }
}
