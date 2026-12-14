/// Host playback state at the start of the current block.
///
/// Fields are `None` when the host (or standalone app) doesn't provide them.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct Transport {
    pub playing: bool,
    pub recording: bool,
    /// Beats per minute.
    pub tempo: Option<f64>,
    /// Numerator and denominator, for example `(3, 4)`.
    pub time_signature: Option<(u16, u16)>,
    /// Song position in samples.
    pub position_samples: Option<i64>,
    /// Song position in quarter notes.
    pub position_beats: Option<f64>,
    /// Where the current bar started, in quarter notes (as
    /// [`position_beats`](Self::position_beats)).
    pub bar_start_beats: Option<f64>,
}

impl Transport {
    /// The transport `frames` samples later: positions moved on at the
    /// tempo. Wrappers use it for each part of a block split at parameter
    /// changes.
    pub fn advanced(&self, frames: usize, sample_rate: f64) -> Self {
        let seconds = frames as f64 / sample_rate.max(1.0);
        let beats = self.tempo.map_or(0.0, |bpm| seconds * bpm / 60.0);
        Self {
            position_samples: self.position_samples.map(|p| p + frames as i64),
            position_beats: self
                .position_beats
                .map(|b| b + if self.playing { beats } else { 0.0 }),
            ..*self
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn advanced_moves_positions_at_the_tempo() {
        let t = Transport {
            playing: true,
            tempo: Some(120.0),
            position_samples: Some(100),
            position_beats: Some(4.0),
            bar_start_beats: Some(4.0),
            ..Transport::default()
        };
        let later = t.advanced(24_000, 48_000.0);
        assert_eq!(later.position_samples, Some(24_100));
        assert_eq!(later.position_beats, Some(5.0));
        assert_eq!(later.bar_start_beats, Some(4.0));
        let stopped = Transport {
            playing: false,
            ..t
        }
        .advanced(24_000, 48_000.0);
        assert_eq!(
            stopped.position_beats,
            Some(4.0),
            "a stopped song stays put"
        );
    }
}
