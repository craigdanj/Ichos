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
}
