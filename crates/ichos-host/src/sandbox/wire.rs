//! The messages between a host and its plugin helper: length-prefixed
//! frames of little-endian fields. Everything read is checked, so a helper
//! that goes wrong can't make the host misbehave.

use crate::{HostParam, ParamChange, PluginDescription, PluginFormat};
use ichos_core::{Event, EventKind, NoteExpression, Transport};
use std::io::{self, Read, Write};

/// The largest message either side accepts: 64 channels of 64k frames.
pub(crate) const MAX_MESSAGE: usize = 64 * 65_536 * 4 + (1 << 20);

// requests
pub(crate) const LOAD: u8 = 1;
pub(crate) const ACTIVATE: u8 = 2;
pub(crate) const DEACTIVATE: u8 = 3;
pub(crate) const SET_PARAM: u8 = 4;
pub(crate) const PARAM_TEXT: u8 = 5;
pub(crate) const PROCESS: u8 = 6;
pub(crate) const SAVE_STATE: u8 = 7;
pub(crate) const LOAD_STATE: u8 = 8;
pub(crate) const QUIT: u8 = 9;
// replies
pub(crate) const OK: u8 = 100;
pub(crate) const FAILED: u8 = 101;
pub(crate) const LOADED: u8 = 102;
pub(crate) const TEXT: u8 = 103;
pub(crate) const PROCESSED: u8 = 104;
pub(crate) const STATE: u8 = 105;

/// A message being written. Keeps its buffer between messages, so writing
/// one of a size seen before doesn't allocate.
#[derive(Debug, Default)]
pub(crate) struct Out {
    buf: Vec<u8>,
}

impl Out {
    pub(crate) fn with_capacity(n: usize) -> Self {
        Self {
            buf: Vec::with_capacity(n),
        }
    }

    pub(crate) fn start(&mut self, tag: u8) -> &mut Self {
        self.buf.clear();
        self.buf.extend_from_slice(&[0; 4]);
        self.buf.push(tag);
        self
    }

    pub(crate) fn u8(&mut self, v: u8) -> &mut Self {
        self.buf.push(v);
        self
    }

    pub(crate) fn bool(&mut self, v: bool) -> &mut Self {
        self.u8(v as u8)
    }

    pub(crate) fn u32(&mut self, v: u32) -> &mut Self {
        self.buf.extend_from_slice(&v.to_le_bytes());
        self
    }

    pub(crate) fn i32(&mut self, v: i32) -> &mut Self {
        self.buf.extend_from_slice(&v.to_le_bytes());
        self
    }

    pub(crate) fn i64(&mut self, v: i64) -> &mut Self {
        self.buf.extend_from_slice(&v.to_le_bytes());
        self
    }

    pub(crate) fn f32(&mut self, v: f32) -> &mut Self {
        self.buf.extend_from_slice(&v.to_le_bytes());
        self
    }

    pub(crate) fn f64(&mut self, v: f64) -> &mut Self {
        self.buf.extend_from_slice(&v.to_le_bytes());
        self
    }

    pub(crate) fn bytes(&mut self, v: &[u8]) -> &mut Self {
        self.u32(v.len() as u32);
        self.buf.extend_from_slice(v);
        self
    }

    pub(crate) fn str(&mut self, v: &str) -> &mut Self {
        self.bytes(v.as_bytes())
    }

    pub(crate) fn opt_f64(&mut self, v: Option<f64>) -> &mut Self {
        self.bool(v.is_some()).f64(v.unwrap_or(0.0))
    }

    /// Channels of audio: a count, then each channel's `frames` samples.
    pub(crate) fn audio<'a>(
        &mut self,
        channels: impl ExactSizeIterator<Item = &'a [f32]>,
        frames: usize,
    ) -> &mut Self {
        self.u32(channels.len() as u32);
        for ch in channels {
            for &s in &ch[..frames] {
                self.f32(s);
            }
        }
        self
    }

    pub(crate) fn transport(&mut self, t: &Transport) -> &mut Self {
        self.bool(t.playing)
            .bool(t.recording)
            .opt_f64(t.tempo)
            .bool(t.time_signature.is_some());
        let (n, d) = t.time_signature.unwrap_or((4, 4));
        self.u32(n as u32)
            .u32(d as u32)
            .bool(t.position_samples.is_some())
            .i64(t.position_samples.unwrap_or(0))
            .opt_f64(t.position_beats)
            .opt_f64(t.bar_start_beats)
    }

    /// Events, as many as can be written; the kinds this build doesn't
    /// know are left out.
    pub(crate) fn events(&mut self, events: &[Event]) -> &mut Self {
        let count_at = self.buf.len();
        self.u32(0);
        let mut n = 0u32;
        for e in events {
            if self.event(e) {
                n += 1;
            }
        }
        self.buf[count_at..count_at + 4].copy_from_slice(&n.to_le_bytes());
        self
    }

    fn event(&mut self, e: &Event) -> bool {
        let start = self.buf.len();
        self.u32(e.time);
        match e.kind {
            EventKind::NoteOn {
                channel,
                key,
                velocity,
                note_id,
            } => {
                self.u8(0).u8(channel).u8(key).f32(velocity).i32(note_id);
            }
            EventKind::NoteOff {
                channel,
                key,
                velocity,
                note_id,
            } => {
                self.u8(1).u8(channel).u8(key).f32(velocity).i32(note_id);
            }
            EventKind::PolyPressure {
                channel,
                key,
                pressure,
            } => {
                self.u8(2).u8(channel).u8(key).f32(pressure);
            }
            EventKind::ControlChange { channel, cc, value } => {
                self.u8(3).u8(channel).u8(cc).f32(value);
            }
            EventKind::ChannelPressure { channel, pressure } => {
                self.u8(4).u8(channel).f32(pressure);
            }
            EventKind::PitchBend { channel, value } => {
                self.u8(5).u8(channel).f32(value);
            }
            EventKind::ProgramChange { channel, program } => {
                self.u8(6).u8(channel).u8(program);
            }
            EventKind::NoteEnd {
                channel,
                key,
                note_id,
            } => {
                self.u8(7).u8(channel).u8(key).i32(note_id);
            }
            EventKind::ParamMod {
                param,
                note_id,
                channel,
                key,
                amount,
            } => {
                self.u8(8)
                    .u32(param)
                    .i32(note_id)
                    .i32(channel as i32)
                    .i32(key as i32)
                    .f32(amount);
            }
            EventKind::NoteExpression {
                note_id,
                channel,
                key,
                expression,
                value,
            } => {
                let x = match expression {
                    NoteExpression::Tuning => 0,
                    NoteExpression::Volume => 1,
                    NoteExpression::Pan => 2,
                    NoteExpression::Vibrato => 3,
                    NoteExpression::Expression => 4,
                    NoteExpression::Brightness => 5,
                    NoteExpression::Pressure => 6,
                };
                self.u8(9)
                    .i32(note_id)
                    .i32(channel as i32)
                    .i32(key as i32)
                    .u8(x)
                    .f32(value);
            }
            EventKind::PerNoteController {
                channel,
                key,
                controller,
                registered,
                value,
            } => {
                self.u8(10)
                    .u8(channel)
                    .u8(key)
                    .u8(controller)
                    .bool(registered)
                    .f32(value);
            }
            EventKind::ParameterNumber {
                channel,
                registered,
                number,
                value,
            } => {
                self.u8(11)
                    .u8(channel)
                    .bool(registered)
                    .u32(number as u32)
                    .f32(value);
            }
            #[allow(unreachable_patterns)]
            _ => {
                self.buf.truncate(start);
                return false;
            }
        }
        true
    }

    pub(crate) fn description(&mut self, d: &PluginDescription) -> &mut Self {
        self.u8(match d.format {
            PluginFormat::Clap => 0,
            PluginFormat::Vst3 => 1,
            PluginFormat::Lv2 => 2,
            PluginFormat::Au => 3,
        })
        .str(&d.path.to_string_lossy())
        .str(&d.id)
        .str(&d.name)
        .str(&d.vendor)
        .str(&d.version)
        .bool(d.instrument)
    }

    pub(crate) fn param(&mut self, p: &HostParam) -> &mut Self {
        self.u32(p.id)
            .str(&p.name)
            .f64(p.default)
            .u32(p.steps)
            .bool(p.automatable)
            .bool(p.bypass)
    }

    pub(crate) fn change(&mut self, c: &ParamChange) -> &mut Self {
        match *c {
            ParamChange::Begin(id) => self.u8(0).u32(id).f64(0.0),
            ParamChange::Set(id, v) => self.u8(1).u32(id).f64(v),
            ParamChange::End(id) => self.u8(2).u32(id).f64(0.0),
        }
    }

    /// Sends the message.
    pub(crate) fn send(&mut self, w: &mut impl Write) -> io::Result<()> {
        let len = (self.buf.len() - 4) as u32;
        self.buf[..4].copy_from_slice(&len.to_le_bytes());
        w.write_all(&self.buf)
    }
}

/// A message read. Keeps its buffer between messages, like [`Out`].
#[derive(Debug, Default)]
pub(crate) struct In {
    buf: Vec<u8>,
    at: usize,
}

fn bad() -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, "malformed message")
}

impl In {
    pub(crate) fn with_capacity(n: usize) -> Self {
        Self {
            buf: Vec::with_capacity(n),
            at: 0,
        }
    }

    /// Reads the next message and returns its tag.
    pub(crate) fn recv(&mut self, r: &mut impl Read) -> io::Result<u8> {
        let mut len = [0u8; 4];
        r.read_exact(&mut len)?;
        let len = u32::from_le_bytes(len) as usize;
        if len == 0 || len > MAX_MESSAGE {
            return Err(bad());
        }
        self.buf.resize(len, 0);
        r.read_exact(&mut self.buf)?;
        self.at = 1;
        Ok(self.buf[0])
    }

    fn take<const N: usize>(&mut self) -> io::Result<[u8; N]> {
        let end = self.at.checked_add(N).ok_or_else(bad)?;
        let bytes = self.buf.get(self.at..end).ok_or_else(bad)?;
        self.at = end;
        Ok(bytes.try_into().expect("N bytes"))
    }

    pub(crate) fn u8(&mut self) -> io::Result<u8> {
        Ok(self.take::<1>()?[0])
    }

    pub(crate) fn bool(&mut self) -> io::Result<bool> {
        Ok(self.u8()? != 0)
    }

    pub(crate) fn u32(&mut self) -> io::Result<u32> {
        Ok(u32::from_le_bytes(self.take()?))
    }

    pub(crate) fn i32(&mut self) -> io::Result<i32> {
        Ok(i32::from_le_bytes(self.take()?))
    }

    pub(crate) fn i64(&mut self) -> io::Result<i64> {
        Ok(i64::from_le_bytes(self.take()?))
    }

    pub(crate) fn f32(&mut self) -> io::Result<f32> {
        Ok(f32::from_le_bytes(self.take()?))
    }

    pub(crate) fn f64(&mut self) -> io::Result<f64> {
        Ok(f64::from_le_bytes(self.take()?))
    }

    pub(crate) fn bytes(&mut self) -> io::Result<&[u8]> {
        let n = self.u32()? as usize;
        let end = self.at.checked_add(n).ok_or_else(bad)?;
        let bytes = self.buf.get(self.at..end).ok_or_else(bad)?;
        self.at = end;
        Ok(bytes)
    }

    pub(crate) fn string(&mut self) -> io::Result<String> {
        Ok(String::from_utf8_lossy(self.bytes()?).into_owned())
    }

    pub(crate) fn opt_f64(&mut self) -> io::Result<Option<f64>> {
        let some = self.bool()?;
        let v = self.f64()?;
        Ok(some.then_some(v))
    }

    /// Audio written by [`Out::audio`] into `channels`, each `frames` long.
    /// Channels it has beyond `channels` are skipped; missing ones are
    /// silent.
    pub(crate) fn audio(&mut self, channels: &mut [&mut [f32]], frames: usize) -> io::Result<()> {
        let n = self.u32()? as usize;
        let need = n.checked_mul(frames).and_then(|s| s.checked_mul(4));
        if need.is_none_or(|need| self.at + need > self.buf.len()) {
            return Err(bad());
        }
        for c in 0..n {
            let target = channels.get_mut(c);
            match target {
                Some(ch) => {
                    for s in &mut ch[..frames] {
                        *s = self.f32()?;
                    }
                }
                None => self.at += frames * 4,
            }
        }
        for ch in channels.iter_mut().skip(n) {
            ch[..frames].fill(0.0);
        }
        Ok(())
    }

    /// Audio into owned channel buffers, sized to `frames`.
    pub(crate) fn audio_into(
        &mut self,
        channels: &mut [Vec<f32>],
        frames: usize,
    ) -> io::Result<usize> {
        let n = self.u32()? as usize;
        let need = n.checked_mul(frames).and_then(|s| s.checked_mul(4));
        if need.is_none_or(|need| self.at + need > self.buf.len()) {
            return Err(bad());
        }
        for c in 0..n {
            match channels.get_mut(c) {
                Some(ch) => {
                    for s in &mut ch[..frames] {
                        *s = self.f32()?;
                    }
                }
                None => self.at += frames * 4,
            }
        }
        for ch in channels.iter_mut().skip(n) {
            ch[..frames].fill(0.0);
        }
        Ok(n.min(channels.len()))
    }

    pub(crate) fn transport(&mut self) -> io::Result<Transport> {
        let playing = self.bool()?;
        let recording = self.bool()?;
        let tempo = self.opt_f64()?;
        let has_sig = self.bool()?;
        let (n, d) = (self.u32()?, self.u32()?);
        let has_pos = self.bool()?;
        let pos = self.i64()?;
        Ok(Transport {
            playing,
            recording,
            tempo,
            time_signature: has_sig.then_some((n as u16, d as u16)),
            position_samples: has_pos.then_some(pos),
            position_beats: self.opt_f64()?,
            bar_start_beats: self.opt_f64()?,
        })
    }

    /// Events written by [`Out::events`], appended to `out` up to its
    /// capacity (so it doesn't allocate).
    pub(crate) fn events(&mut self, out: &mut Vec<Event>) -> io::Result<()> {
        let n = self.u32()?;
        for _ in 0..n {
            let e = self.event()?;
            if out.len() < out.capacity() {
                out.push(e);
            }
        }
        Ok(())
    }

    fn event(&mut self) -> io::Result<Event> {
        let time = self.u32()?;
        let kind = match self.u8()? {
            0 => EventKind::NoteOn {
                channel: self.u8()?,
                key: self.u8()?,
                velocity: self.f32()?,
                note_id: self.i32()?,
            },
            1 => EventKind::NoteOff {
                channel: self.u8()?,
                key: self.u8()?,
                velocity: self.f32()?,
                note_id: self.i32()?,
            },
            2 => EventKind::PolyPressure {
                channel: self.u8()?,
                key: self.u8()?,
                pressure: self.f32()?,
            },
            3 => EventKind::ControlChange {
                channel: self.u8()?,
                cc: self.u8()?,
                value: self.f32()?,
            },
            4 => EventKind::ChannelPressure {
                channel: self.u8()?,
                pressure: self.f32()?,
            },
            5 => EventKind::PitchBend {
                channel: self.u8()?,
                value: self.f32()?,
            },
            6 => EventKind::ProgramChange {
                channel: self.u8()?,
                program: self.u8()?,
            },
            7 => EventKind::NoteEnd {
                channel: self.u8()?,
                key: self.u8()?,
                note_id: self.i32()?,
            },
            8 => EventKind::ParamMod {
                param: self.u32()?,
                note_id: self.i32()?,
                channel: self.i32()? as i16,
                key: self.i32()? as i16,
                amount: self.f32()?,
            },
            9 => EventKind::NoteExpression {
                note_id: self.i32()?,
                channel: self.i32()? as i16,
                key: self.i32()? as i16,
                expression: match self.u8()? {
                    0 => NoteExpression::Tuning,
                    1 => NoteExpression::Volume,
                    2 => NoteExpression::Pan,
                    3 => NoteExpression::Vibrato,
                    4 => NoteExpression::Expression,
                    5 => NoteExpression::Brightness,
                    6 => NoteExpression::Pressure,
                    _ => return Err(bad()),
                },
                value: self.f32()?,
            },
            10 => EventKind::PerNoteController {
                channel: self.u8()?,
                key: self.u8()?,
                controller: self.u8()?,
                registered: self.bool()?,
                value: self.f32()?,
            },
            11 => EventKind::ParameterNumber {
                channel: self.u8()?,
                registered: self.bool()?,
                number: self.u32()? as u16,
                value: self.f32()?,
            },
            _ => return Err(bad()),
        };
        Ok(Event::new(time, kind))
    }

    pub(crate) fn description(&mut self) -> io::Result<PluginDescription> {
        let format = match self.u8()? {
            0 => PluginFormat::Clap,
            1 => PluginFormat::Vst3,
            2 => PluginFormat::Lv2,
            3 => PluginFormat::Au,
            _ => return Err(bad()),
        };
        Ok(PluginDescription {
            format,
            path: self.string()?.into(),
            id: self.string()?,
            name: self.string()?,
            vendor: self.string()?,
            version: self.string()?,
            instrument: self.bool()?,
        })
    }

    pub(crate) fn param(&mut self) -> io::Result<HostParam> {
        Ok(HostParam {
            id: self.u32()?,
            name: self.string()?,
            default: self.f64()?,
            steps: self.u32()?,
            automatable: self.bool()?,
            bypass: self.bool()?,
        })
    }

    pub(crate) fn change(&mut self) -> io::Result<ParamChange> {
        let kind = self.u8()?;
        let id = self.u32()?;
        let v = self.f64()?;
        Ok(match kind {
            0 => ParamChange::Begin(id),
            1 => ParamChange::Set(id, v),
            2 => ParamChange::End(id),
            _ => return Err(bad()),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn everything_round_trips() {
        let events = [
            Event::new(
                3,
                EventKind::NoteOn {
                    channel: 1,
                    key: 64,
                    velocity: 0.5,
                    note_id: 9,
                },
            ),
            Event::new(
                7,
                EventKind::NoteExpression {
                    note_id: 9,
                    channel: -1,
                    key: 64,
                    expression: NoteExpression::Brightness,
                    value: 0.25,
                },
            ),
            Event::new(
                8,
                EventKind::ParameterNumber {
                    channel: 2,
                    registered: true,
                    number: 300,
                    value: 0.75,
                },
            ),
        ];
        let transport = Transport {
            playing: true,
            tempo: Some(128.0),
            time_signature: Some((7, 8)),
            position_samples: Some(-12),
            ..Transport::default()
        };
        let left = [0.1f32, 0.2, 0.3];
        let mut out = Out::default();
        out.start(PROCESS)
            .transport(&transport)
            .audio([&left[..], &left[..]].into_iter(), 3)
            .events(&events)
            .change(&ParamChange::Set(4, 0.5));
        let mut wire = Vec::new();
        out.send(&mut wire).unwrap();

        let mut r = In::default();
        assert_eq!(r.recv(&mut &wire[..]).unwrap(), PROCESS);
        assert_eq!(r.transport().unwrap(), transport);
        let (mut a, mut b, mut c) = ([0.0f32; 3], [0.0f32; 3], [9.0f32; 3]);
        r.audio(&mut [&mut a, &mut b, &mut c], 3).unwrap();
        assert_eq!((a, b, c), (left, left, [0.0; 3]));
        let mut got = Vec::with_capacity(8);
        r.events(&mut got).unwrap();
        assert_eq!(got, events);
        assert_eq!(r.change().unwrap(), ParamChange::Set(4, 0.5));
    }

    #[test]
    fn short_or_hostile_messages_are_errors() {
        let mut r = In::default();
        // claims 8 channels of a million frames in a tiny message
        let mut out = Out::default();
        out.start(PROCESSED).u32(8);
        let mut wire = Vec::new();
        out.send(&mut wire).unwrap();
        r.recv(&mut &wire[..]).unwrap();
        let mut ch = [0.0f32; 4];
        assert!(r.audio(&mut [&mut ch], 1_000_000).is_err());
        // an absurd length
        assert!(r.recv(&mut &u32::MAX.to_le_bytes()[..]).is_err());
        // a cut-off event
        out.start(PROCESS).u32(1).u32(0).u8(0);
        let mut wire = Vec::new();
        out.send(&mut wire).unwrap();
        r.recv(&mut &wire[..]).unwrap();
        assert!(r.events(&mut Vec::with_capacity(4)).is_err());
    }
}
