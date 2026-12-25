//! Standard MIDI Files (`.mid`): reading and writing formats 0 and 1.
//!
//! A [`MidiFile`] holds its tracks as lists of [`TrackEvent`]s at absolute
//! tick positions, so events can be added, moved and sorted freely;
//! [`MidiFile::to_bytes`] works out the delta times when it writes.
//!
//! ```
//! use ichos_io::midi_file::{MidiFile, Track, TrackEvent};
//!
//! let mut track = Track::default();
//! track.push(TrackEvent::tempo(0, 120.0));
//! track.push(TrackEvent::note_on(0, 9, 36, 100));
//! track.push(TrackEvent::note_off(240, 9, 36));
//! let file = MidiFile::new(480, vec![track]);
//!
//! let bytes = file.to_bytes().unwrap();
//! let back = MidiFile::parse(&bytes).unwrap();
//! assert_eq!(back.tracks[0].notes().count(), 1);
//! ```

/// What can go wrong reading or writing a MIDI file.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub enum MidiFileError {
    /// The data isn't a Standard MIDI File, or it's cut short or broken.
    Malformed(&'static str),
    /// A valid file this module doesn't handle (SMPTE timing, format 2).
    Unsupported(&'static str),
    /// An event's position can't be written: a delta over the format's
    /// limit, or a track longer than 4 GiB.
    TooLong,
}

impl std::fmt::Display for MidiFileError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Malformed(m) => write!(f, "malformed MIDI file: {m}"),
            Self::Unsupported(m) => write!(f, "unsupported MIDI file: {m}"),
            Self::TooLong => write!(f, "MIDI file event or track too long to write"),
        }
    }
}

impl std::error::Error for MidiFileError {}

/// The largest delta time a file can hold: four bytes of seven bits.
pub const MAX_DELTA: u64 = 0x0FFF_FFFF;

/// Meta-event types this module names.
pub mod meta {
    pub const TRACK_NAME: u8 = 0x03;
    pub const END_OF_TRACK: u8 = 0x2F;
    pub const TEMPO: u8 = 0x51;
    pub const TIME_SIGNATURE: u8 = 0x58;
}

/// One event in a track.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum EventKind {
    /// A channel message: status byte and its one or two data bytes
    /// (note on and off, controllers, program changes, pitch bend...).
    Midi { status: u8, data: [u8; 2] },
    /// A meta event (tempo, time signature, names...). End of track is
    /// written automatically and dropped when reading.
    Meta { kind: u8, data: Vec<u8> },
    /// System exclusive data, without its leading `0xF0` or `0xF7`.
    SysEx(Vec<u8>),
}

/// An event at an absolute position, in ticks from the start of the track.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TrackEvent {
    pub tick: u64,
    pub kind: EventKind,
}

impl TrackEvent {
    pub fn midi(tick: u64, status: u8, data1: u8, data2: u8) -> Self {
        Self {
            tick,
            kind: EventKind::Midi {
                status,
                data: [data1 & 0x7F, data2 & 0x7F],
            },
        }
    }

    /// A note on, `channel` 0–15.
    pub fn note_on(tick: u64, channel: u8, key: u8, velocity: u8) -> Self {
        Self::midi(tick, 0x90 | (channel & 15), key, velocity)
    }

    /// A note off (status `0x8n`, release velocity 0).
    pub fn note_off(tick: u64, channel: u8, key: u8) -> Self {
        Self::midi(tick, 0x80 | (channel & 15), key, 0)
    }

    pub fn meta(tick: u64, kind: u8, data: impl Into<Vec<u8>>) -> Self {
        Self {
            tick,
            kind: EventKind::Meta {
                kind,
                data: data.into(),
            },
        }
    }

    /// A tempo change, in beats per minute.
    pub fn tempo(tick: u64, bpm: f64) -> Self {
        let us = (60_000_000.0 / bpm.max(1e-3))
            .round()
            .clamp(1.0, 16_777_215.0) as u32;
        Self::meta(tick, meta::TEMPO, &us.to_be_bytes()[1..])
    }

    /// A time signature such as 7/8. `denominator` is rounded down to a
    /// power of two.
    pub fn time_signature(tick: u64, numerator: u8, denominator: u8) -> Self {
        let power = denominator.max(1).ilog2() as u8;
        Self::meta(tick, meta::TIME_SIGNATURE, [numerator, power, 24, 8])
    }

    /// The tempo in beats per minute, for a tempo meta event.
    pub fn as_tempo(&self) -> Option<f64> {
        match &self.kind {
            EventKind::Meta { kind, data } if *kind == meta::TEMPO && data.len() == 3 => {
                let us = u32::from_be_bytes([0, data[0], data[1], data[2]]);
                (us > 0).then_some(60_000_000.0 / us as f64)
            }
            _ => None,
        }
    }

    /// `(numerator, denominator)` for a time signature meta event.
    pub fn as_time_signature(&self) -> Option<(u8, u16)> {
        match &self.kind {
            EventKind::Meta { kind, data }
                if *kind == meta::TIME_SIGNATURE && data.len() >= 2 && data[1] < 16 =>
            {
                Some((data[0], 1u16 << data[1]))
            }
            _ => None,
        }
    }

    /// `(channel, key, velocity)` for a note on with a velocity above 0.
    pub fn as_note_on(&self) -> Option<(u8, u8, u8)> {
        match self.kind {
            EventKind::Midi { status, data } if status & 0xF0 == 0x90 && data[1] > 0 => {
                Some((status & 15, data[0], data[1]))
            }
            _ => None,
        }
    }

    /// `(channel, key)` for a note off, or a note on at velocity 0.
    pub fn as_note_off(&self) -> Option<(u8, u8)> {
        match self.kind {
            EventKind::Midi { status, data }
                if status & 0xF0 == 0x80 || (status & 0xF0 == 0x90 && data[1] == 0) =>
            {
                Some((status & 15, data[0]))
            }
            _ => None,
        }
    }

    /// Order within one tick when writing: note offs before everything
    /// else, so a note ending where the next begins doesn't cut it off;
    /// then meta events, so tempo and meter apply to notes on the same tick.
    fn rank(&self) -> u8 {
        match &self.kind {
            _ if self.as_note_off().is_some() => 0,
            EventKind::Meta { .. } => 1,
            _ => 2,
        }
    }
}

/// A track's events.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Track {
    pub events: Vec<TrackEvent>,
    /// Where the track ends, if later than its last event (a pattern's
    /// length, say). Reading sets it to the end-of-track position.
    pub end: u64,
}

impl Track {
    pub fn push(&mut self, event: TrackEvent) {
        self.events.push(event);
    }

    /// The track's notes: `(start tick, length in ticks, channel, key,
    /// velocity)`, in start order. A note still held at the end of the
    /// track lasts until it.
    pub fn notes(&self) -> impl Iterator<Item = (u64, u64, u8, u8, u8)> + '_ {
        let mut open: Vec<(u64, u8, u8, u8)> = Vec::new();
        let mut out = Vec::new();
        let end = self.end.max(self.events.last().map_or(0, |e| e.tick));
        for e in &self.events {
            if let Some((ch, key)) = e.as_note_off() {
                if let Some(i) = open.iter().position(|o| o.1 == ch && o.2 == key) {
                    let (start, ch, key, vel) = open.remove(i);
                    out.push((start, e.tick - start, ch, key, vel));
                }
            } else if let Some((ch, key, vel)) = e.as_note_on() {
                open.push((e.tick, ch, key, vel));
            }
        }
        out.extend(open.into_iter().map(|(s, c, k, v)| (s, end - s, c, k, v)));
        out.sort_by_key(|n| n.0);
        out.into_iter()
    }
}

/// A Standard MIDI File.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MidiFile {
    /// 0: one track; 1: tracks played together.
    pub format: u16,
    /// Ticks per quarter note (PPQ).
    pub ticks_per_quarter: u16,
    pub tracks: Vec<Track>,
}

impl MidiFile {
    /// Format 0 for a single track, otherwise format 1.
    pub fn new(ticks_per_quarter: u16, tracks: Vec<Track>) -> Self {
        Self {
            format: if tracks.len() == 1 { 0 } else { 1 },
            ticks_per_quarter: ticks_per_quarter.clamp(1, 0x7FFF),
            tracks,
        }
    }

    /// Reads a file's bytes.
    pub fn parse(bytes: &[u8]) -> Result<Self, MidiFileError> {
        let mut r = Reader { bytes, at: 0 };
        if r.take(4)? != b"MThd" {
            return Err(MidiFileError::Malformed("no MThd header"));
        }
        let header_len = r.u32()? as usize;
        if header_len < 6 {
            return Err(MidiFileError::Malformed("short header"));
        }
        let format = r.u16()?;
        let count = r.u16()?;
        let division = r.u16()?;
        r.take(header_len - 6)?;
        if format > 1 {
            return Err(MidiFileError::Unsupported("format 2"));
        }
        if division & 0x8000 != 0 {
            return Err(MidiFileError::Unsupported("SMPTE timing"));
        }
        if division == 0 {
            return Err(MidiFileError::Malformed("zero ticks per quarter note"));
        }
        let mut tracks = Vec::with_capacity(count.into());
        while tracks.len() < count as usize {
            let id = r.take(4)?;
            let len = r.u32()? as usize;
            let body = r.take(len)?;
            if id == b"MTrk" {
                tracks.push(parse_track(body)?);
            } // other chunk types are skipped, as the standard asks
        }
        Ok(Self {
            format,
            ticks_per_quarter: division,
            tracks,
        })
    }

    /// Reads a file from disk.
    pub fn read(path: impl AsRef<std::path::Path>) -> std::io::Result<Self> {
        let bytes = std::fs::read(path)?;
        Self::parse(&bytes).map_err(|e| std::io::Error::new(std::io::ErrorKind::InvalidData, e))
    }

    /// The file's bytes. Each track's events are written in tick order
    /// (note offs first within a tick), with running status off so every
    /// reader accepts it, and an end-of-track at [`Track::end`] or its
    /// last event.
    pub fn to_bytes(&self) -> Result<Vec<u8>, MidiFileError> {
        let mut out = b"MThd".to_vec();
        out.extend(6u32.to_be_bytes());
        out.extend(self.format.to_be_bytes());
        out.extend((self.tracks.len() as u16).to_be_bytes());
        out.extend(self.ticks_per_quarter.to_be_bytes());
        for track in &self.tracks {
            let mut events: Vec<&TrackEvent> = track
                .events
                .iter()
                .filter(|e| !matches!(&e.kind, EventKind::Meta { kind, .. } if *kind == meta::END_OF_TRACK))
                .collect();
            events.sort_by_key(|e| (e.tick, e.rank()));
            let mut body = Vec::new();
            let mut previous = 0;
            for e in events {
                vlq(e.tick - previous, &mut body)?;
                previous = e.tick;
                match &e.kind {
                    EventKind::Midi { status, data } => {
                        body.push(*status);
                        body.extend_from_slice(&data[..data_len(*status)]);
                    }
                    EventKind::Meta { kind, data } => {
                        body.extend([0xFF, *kind]);
                        vlq(data.len() as u64, &mut body)?;
                        body.extend(data);
                    }
                    EventKind::SysEx(data) => {
                        body.push(0xF0);
                        vlq(data.len() as u64, &mut body)?;
                        body.extend(data);
                    }
                }
            }
            vlq(track.end.saturating_sub(previous), &mut body)?;
            body.extend([0xFF, meta::END_OF_TRACK, 0]);
            let len = u32::try_from(body.len()).map_err(|_| MidiFileError::TooLong)?;
            out.extend(b"MTrk");
            out.extend(len.to_be_bytes());
            out.extend(body);
        }
        Ok(out)
    }

    /// Writes the file to disk.
    pub fn write(&self, path: impl AsRef<std::path::Path>) -> std::io::Result<()> {
        let bytes = self
            .to_bytes()
            .map_err(|e| std::io::Error::new(std::io::ErrorKind::InvalidInput, e))?;
        std::fs::write(path, bytes)
    }
}

/// Data bytes after a channel status byte.
fn data_len(status: u8) -> usize {
    match status & 0xF0 {
        0xC0 | 0xD0 => 1,
        _ => 2,
    }
}

fn vlq(n: u64, out: &mut Vec<u8>) -> Result<(), MidiFileError> {
    if n > MAX_DELTA {
        return Err(MidiFileError::TooLong);
    }
    let mut bytes = [0u8; 4];
    let mut i = 3;
    let mut n = n;
    bytes[i] = (n & 0x7F) as u8;
    n >>= 7;
    while n > 0 {
        i -= 1;
        bytes[i] = (n & 0x7F) as u8 | 0x80;
        n >>= 7;
    }
    out.extend_from_slice(&bytes[i..]);
    Ok(())
}

struct Reader<'a> {
    bytes: &'a [u8],
    at: usize,
}

impl<'a> Reader<'a> {
    fn take(&mut self, n: usize) -> Result<&'a [u8], MidiFileError> {
        let end = self
            .at
            .checked_add(n)
            .filter(|end| *end <= self.bytes.len())
            .ok_or(MidiFileError::Malformed("data ends early"))?;
        let s = &self.bytes[self.at..end];
        self.at = end;
        Ok(s)
    }

    fn byte(&mut self) -> Result<u8, MidiFileError> {
        Ok(self.take(1)?[0])
    }

    fn peek(&self) -> Option<u8> {
        self.bytes.get(self.at).copied()
    }

    fn u16(&mut self) -> Result<u16, MidiFileError> {
        let b = self.take(2)?;
        Ok(u16::from_be_bytes([b[0], b[1]]))
    }

    fn u32(&mut self) -> Result<u32, MidiFileError> {
        let b = self.take(4)?;
        Ok(u32::from_be_bytes([b[0], b[1], b[2], b[3]]))
    }

    fn vlq(&mut self) -> Result<u64, MidiFileError> {
        let mut n = 0u64;
        for _ in 0..4 {
            let b = self.byte()?;
            n = (n << 7) | u64::from(b & 0x7F);
            if b & 0x80 == 0 {
                return Ok(n);
            }
        }
        Err(MidiFileError::Malformed("number longer than four bytes"))
    }

    fn done(&self) -> bool {
        self.at >= self.bytes.len()
    }
}

fn parse_track(body: &[u8]) -> Result<Track, MidiFileError> {
    let mut r = Reader { bytes: body, at: 0 };
    let mut track = Track::default();
    let mut tick = 0u64;
    let mut running: Option<u8> = None;
    while !r.done() {
        tick += r.vlq()?;
        let first = r
            .peek()
            .ok_or(MidiFileError::Malformed("data ends early"))?;
        match first {
            0xFF => {
                r.byte()?;
                let kind = r.byte()?;
                let len = r.vlq()? as usize;
                let data = r.take(len)?.to_vec();
                if kind == meta::END_OF_TRACK {
                    track.end = tick;
                    return Ok(track);
                }
                track.push(TrackEvent::meta(tick, kind, data));
            }
            0xF0 | 0xF7 => {
                r.byte()?;
                let len = r.vlq()? as usize;
                let mut data = r.take(len)?.to_vec();
                if data.last() == Some(&0xF7) {
                    data.pop();
                }
                track.push(TrackEvent {
                    tick,
                    kind: EventKind::SysEx(data),
                });
                running = None;
            }
            _ => {
                let status = if first & 0x80 != 0 {
                    r.byte()?;
                    if first >= 0xF0 {
                        return Err(MidiFileError::Malformed("system message in a track"));
                    }
                    running = Some(first);
                    first
                } else {
                    running.ok_or(MidiFileError::Malformed("data byte with no status"))?
                };
                let mut data = [0u8; 2];
                for d in data.iter_mut().take(data_len(status)) {
                    *d = r.byte()? & 0x7F;
                }
                track.push(TrackEvent {
                    tick,
                    kind: EventKind::Midi { status, data },
                });
            }
        }
    }
    track.end = tick;
    Ok(track)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn groove() -> MidiFile {
        let mut t = Track::default();
        t.push(TrackEvent::tempo(0, 112.0));
        t.push(TrackEvent::time_signature(0, 7, 8));
        for i in 0..4 {
            t.push(TrackEvent::note_on(i * 240, 9, 36 + i as u8, 90));
            t.push(TrackEvent::note_off(i * 240 + 30, 9, 36 + i as u8));
        }
        t.end = 1920;
        MidiFile::new(480, vec![t])
    }

    #[test]
    fn round_trips() {
        let file = groove();
        let bytes = file.to_bytes().unwrap();
        let back = MidiFile::parse(&bytes).unwrap();
        assert_eq!(back.format, 0);
        assert_eq!(back.ticks_per_quarter, 480);
        assert_eq!(back.tracks[0].end, 1920);
        assert!((back.tracks[0].events[0].as_tempo().unwrap() - 112.0).abs() < 1e-3);
        assert_eq!(back.tracks[0].events[1].as_time_signature(), Some((7, 8)));
        let notes: Vec<_> = back.tracks[0].notes().collect();
        assert_eq!(notes.len(), 4);
        assert_eq!(notes[2], (480, 30, 9, 38, 90));
    }

    #[test]
    fn reads_running_status_and_zero_velocity_offs() {
        // one track: note on 36, then (running status) note on 36 at velocity 0
        let track = [0x00, 0x99, 36, 100, 0x60, 36, 0, 0x00, 0xFF, 0x2F, 0x00];
        let mut bytes = b"MThd\0\0\0\x06\0\0\0\x01\x00\x60MTrk".to_vec();
        bytes.extend((track.len() as u32).to_be_bytes());
        bytes.extend(track);
        let file = MidiFile::parse(&bytes).unwrap();
        assert_eq!(file.ticks_per_quarter, 96);
        let notes: Vec<_> = file.tracks[0].notes().collect();
        assert_eq!(notes, vec![(0, 96, 9, 36, 100)]);
    }

    #[test]
    fn writes_note_offs_before_notes_on_the_same_tick() {
        let mut t = Track::default();
        t.push(TrackEvent::note_on(0, 0, 60, 100));
        t.push(TrackEvent::note_on(100, 0, 60, 100));
        t.push(TrackEvent::note_off(100, 0, 60));
        let back = MidiFile::parse(&MidiFile::new(96, vec![t]).to_bytes().unwrap()).unwrap();
        let notes: Vec<_> = back.tracks[0].notes().collect();
        assert_eq!(notes[0], (0, 100, 0, 60, 100));
        assert_eq!(notes[1].0, 100);
    }

    #[test]
    fn rejects_broken_files() {
        assert!(MidiFile::parse(b"RIFF").is_err());
        let bytes = groove().to_bytes().unwrap();
        assert!(MidiFile::parse(&bytes[..bytes.len() - 5]).is_err());
        let mut smpte = bytes.clone();
        smpte[12] = 0xE7;
        assert_eq!(
            MidiFile::parse(&smpte),
            Err(MidiFileError::Unsupported("SMPTE timing"))
        );
    }

    #[test]
    fn refuses_deltas_past_the_format() {
        let mut t = Track::default();
        t.push(TrackEvent::note_on(MAX_DELTA + 1, 0, 60, 1));
        assert_eq!(
            MidiFile::new(96, vec![t]).to_bytes(),
            Err(MidiFileError::TooLong)
        );
    }
}
