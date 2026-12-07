use crate::AudioData;
use ichos_core::Buffer;
use std::sync::Arc;

/// Plays a loaded file on the audio thread. Real-time safe: the audio is
/// shared and never copied or reallocated while playing.
///
/// Load and resample off the audio thread first:
/// `FilePlayer::new(Arc::new(read_file(path)?.resampled(engine_rate)))`.
#[derive(Debug, Clone)]
pub struct FilePlayer {
    audio: Arc<AudioData>,
    position: usize,
    playing: bool,
    pub looping: bool,
    pub gain: f32,
}

impl FilePlayer {
    pub fn new(audio: Arc<AudioData>) -> Self {
        Self {
            audio,
            position: 0,
            playing: false,
            looping: false,
            gain: 1.0,
        }
    }

    pub fn play(&mut self) {
        self.playing = true;
    }

    pub fn stop(&mut self) {
        self.playing = false;
    }

    pub fn is_playing(&self) -> bool {
        self.playing
    }

    /// Jumps to `frame` (clamped to the end).
    pub fn seek(&mut self, frame: usize) {
        self.position = frame.min(self.audio.frames());
    }

    pub fn position(&self) -> usize {
        self.position
    }

    /// Mixes (adds) the next block into `buffer`. A mono file plays on every
    /// channel; otherwise channel *n* of the file goes to channel *n*.
    pub fn render(&mut self, buffer: &mut Buffer<'_, '_>) {
        let len = self.audio.frames();
        if !self.playing || len == 0 {
            return;
        }
        let file_channels = self.audio.channels.len();
        let mut written = 0;
        while written < buffer.frames() && self.playing {
            let n = (buffer.frames() - written).min(len - self.position);
            for c in 0..buffer.channel_count() {
                let source = if file_channels == 1 { 0 } else { c };
                let Some(src) = self.audio.channels.get(source) else {
                    continue;
                };
                let dst = &mut buffer.channel_mut(c)[written..written + n];
                for (d, s) in dst.iter_mut().zip(&src[self.position..self.position + n]) {
                    *d += s * self.gain;
                }
            }
            written += n;
            self.position += n;
            if self.position >= len {
                if self.looping {
                    self.position = 0;
                } else {
                    self.playing = false;
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ichos_core::OwnedBuffer;

    #[test]
    fn plays_loops_and_stops() {
        let audio = Arc::new(AudioData {
            sample_rate: 48_000,
            channels: vec![vec![1.0, 2.0, 3.0]],
        });
        let mut player = FilePlayer::new(audio);
        let mut out = OwnedBuffer::new(2, 8);
        player.play();
        player.looping = true;
        out.with_buffer(8, |b| player.render(b));
        assert_eq!(out.channel(1), &[1.0, 2.0, 3.0, 1.0, 2.0, 3.0, 1.0, 2.0]);

        player.looping = false;
        out.with_buffer(4, |b| {
            b.clear();
            player.render(b);
        });
        assert_eq!(&out.channel(0)[..4], &[3.0, 0.0, 0.0, 0.0]);
        assert!(!player.is_playing());
    }
}
