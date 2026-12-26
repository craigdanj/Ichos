//! MPE: expressive controllers such as the Seaboard, LinnStrument or
//! Continuum, which bend, press and slide each finger on its own.
//!
//! They send every note on its own MIDI channel, so that the channel's pitch
//! bend, pressure and controller 74 belong to that note. [`MpeReader`] turns
//! those into [`EventKind::NoteExpression`] events, the same ones a DAW's own
//! note expressions arrive as, so a plugin that handles these (as
//! [`Voices`](crate::voices::Voices) does) needs nothing more for MPE.
//!
//! The wrappers and the standalone app run one for each plugin with
//! [`PluginInfo::note_expressions`](crate::PluginInfo::note_expressions).
//! [`MidiMap::set_mpe`](crate::MidiMap::set_mpe) says when, and the editor can
//! let the user choose.

use crate::{Event, EventKind, NoteExpression};

/// When channels are read as MPE.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
#[repr(u8)]
pub enum MpeMode {
    /// Once the controller says it's sending MPE, or plays like it: some DAWs
    /// don't pass the message on.
    #[default]
    Auto = 0,
    /// Always. Channel 1 is for the whole instrument and 2 to 16 for notes,
    /// unless the controller says otherwise.
    On = 1,
    Off = 2,
}

impl MpeMode {
    pub const ALL: [Self; 3] = [Self::Auto, Self::On, Self::Off];

    pub fn name(self) -> &'static str {
        match self {
            Self::Auto => "Auto",
            Self::On => "On",
            Self::Off => "Off",
        }
    }
}

/// Notes followed at once; MPE has room for 15.
const MAX_HELD: usize = 64;
/// Semitones, until the controller says otherwise.
const NOTE_BEND: f32 = 48.0;
const MASTER_BEND: f32 = 2.0;

/// A master channel and the channels for notes next to it.
#[derive(Debug, Clone, Copy)]
struct Zone {
    /// Note channels; 0 when the zone isn't in use.
    members: u8,
    /// Bend ranges in semitones.
    note_bend: f32,
    master_bend: f32,
}

impl Zone {
    fn new(members: u8) -> Self {
        Self {
            members,
            note_bend: NOTE_BEND,
            master_bend: MASTER_BEND,
        }
    }
}

#[derive(Debug, Clone, Copy, Default)]
struct Channel {
    bend: f32,
    pressure: f32,
    /// Controller 74, once it's been sent.
    timbre: Option<f32>,
    /// The parameter number controllers 101 and 100 chose.
    number: (u8, u8),
    /// Which of the three have come since the channel's last note.
    fresh: u8,
}

const BEND: u8 = 1;
const PRESSURE: u8 = 2;
const TIMBRE: u8 = 4;

#[derive(Debug, Clone, Copy, PartialEq)]
struct Held {
    channel: u8,
    key: u8,
    note_id: i32,
}

/// Turns the channels of an MPE controller into note expressions. Real-time
/// safe.
#[derive(Debug)]
pub struct MpeReader {
    mode: MpeMode,
    /// The lower (master channel 1) and upper (master channel 16).
    zones: [Zone; 2],
    channels: [Channel; 16],
    held: [Held; MAX_HELD],
    held_count: usize,
    /// A note that came with all three controllers, which is how MPE sends
    /// them, was on this channel.
    suspect: Option<u8>,
}

impl Default for MpeReader {
    fn default() -> Self {
        Self::new()
    }
}

/// What a channel is for.
#[derive(Clone, Copy, PartialEq)]
enum Role {
    Master(usize),
    Note(usize),
    /// Not part of a zone.
    Plain,
}

impl MpeReader {
    pub fn new() -> Self {
        let none = Held {
            channel: 0,
            key: 0,
            note_id: -1,
        };
        Self {
            mode: MpeMode::Auto,
            zones: [Zone::new(0); 2],
            channels: [Channel::default(); 16],
            held: [none; MAX_HELD],
            held_count: 0,
            suspect: None,
        }
    }

    pub fn mode(&self) -> MpeMode {
        self.mode
    }

    /// Changing the mode forgets what the controller said about itself.
    pub fn set_mode(&mut self, mode: MpeMode) {
        if mode != self.mode {
            self.mode = mode;
            self.zones = [
                Zone::new(if mode == MpeMode::On { 15 } else { 0 }),
                Zone::new(0),
            ];
            self.suspect = None;
        }
    }

    /// Whether channels are being read as MPE.
    pub fn is_active(&self) -> bool {
        self.zones.iter().any(|z| z.members > 0)
    }

    /// Forgets the notes being held (playback stopped).
    pub fn reset(&mut self) {
        self.held_count = 0;
    }

    fn role(&self, channel: u8) -> Role {
        let [lower, upper] = self.zones.map(|z| z.members);
        match channel {
            0 if lower > 0 => Role::Master(0),
            15 if upper > 0 => Role::Master(1),
            c if c > 0 && c <= lower => Role::Note(0),
            c if c < 15 && c + upper >= 15 => Role::Note(1),
            _ => Role::Plain,
        }
    }

    fn members(&self, zone: usize) -> std::ops::RangeInclusive<u8> {
        let n = self.zones[zone].members;
        if zone == 0 { 1..=n } else { 15 - n..=14 }
    }

    /// Reads an event and passes on what the plugin should get instead: the
    /// same one, one or more others, or nothing.
    pub fn read(&mut self, event: Event, out: &mut impl FnMut(Event)) {
        if self.mode == MpeMode::Off {
            return out(event);
        }
        let mut send = |kind| {
            out(Event {
                time: event.time,
                kind,
            })
        };
        match event.kind {
            EventKind::NoteOn {
                channel,
                key,
                note_id,
                ..
            } => {
                let ch = channel & 15;
                self.suspect_mpe(ch, &mut send);
                self.channels[ch as usize].fresh = 0;
                let note = Held {
                    channel: ch,
                    key,
                    note_id,
                };
                if self.held_count < MAX_HELD {
                    self.held[self.held_count] = note;
                    self.held_count += 1;
                }
                send(event.kind);
                if let Role::Note(zone) = self.role(ch) {
                    self.express(note, zone, BEND | PRESSURE | TIMBRE, true, &mut send);
                }
            }
            EventKind::NoteOff {
                channel,
                key,
                note_id,
                ..
            } => {
                let is = |h: &Held| {
                    h.channel == channel & 15
                        && h.key == key
                        && (note_id < 0 || h.note_id < 0 || h.note_id == note_id)
                };
                if let Some(i) = self.held[..self.held_count].iter().position(is) {
                    self.held.copy_within(i + 1..self.held_count, i);
                    self.held_count -= 1;
                }
                send(event.kind);
            }
            EventKind::PitchBend { channel, value } => {
                self.channels[channel as usize & 15].bend = value;
                self.moved(channel & 15, BEND, event.kind, &mut send);
            }
            EventKind::ChannelPressure { channel, pressure } => {
                self.channels[channel as usize & 15].pressure = pressure;
                self.moved(channel & 15, PRESSURE, event.kind, &mut send);
            }
            EventKind::ControlChange { channel, cc, value } => {
                let ch = channel & 15;
                match cc {
                    74 => {
                        self.channels[ch as usize].timbre = Some(value);
                        return self.moved(ch, TIMBRE, event.kind, &mut send);
                    }
                    101 => self.channels[ch as usize].number.0 = seven(value),
                    100 => self.channels[ch as usize].number.1 = seven(value),
                    6 | 38 => self.data_entry(ch, cc == 38, seven(value), &mut send),
                    _ => {}
                }
                send(event.kind);
                // Pedals and "all notes off" on the master channel are for
                // every note.
                if let (Role::Master(zone), 64 | 66 | 120 | 123) = (self.role(ch), cc) {
                    for channel in self.members(zone) {
                        send(EventKind::ControlChange { channel, cc, value });
                    }
                }
            }
            EventKind::ParameterNumber {
                channel,
                registered: true,
                number,
                value,
            } => {
                // 14 bits: the coarse part, then the fine one
                let data = (value.clamp(0.0, 1.0) * 16_384.0).min(16_383.0) as u16;
                let coarse = (data >> 7) as u8;
                match number {
                    0 => self.set_bend_range(channel & 15, f32::from(data) / 128.0, &mut send),
                    6 => self.configure(channel & 15, coarse, &mut send),
                    _ => {}
                }
                send(event.kind);
            }
            _ => send(event.kind),
        }
    }

    /// The channel's bend, pressure or timbre changed.
    fn moved(&mut self, ch: u8, what: u8, event: EventKind, send: &mut impl FnMut(EventKind)) {
        self.channels[ch as usize].fresh |= what;
        let zone = match self.role(ch) {
            Role::Note(zone) => {
                self.express_channel(ch, zone, what, send);
                return;
            }
            role => {
                send(event);
                match role {
                    Role::Master(zone) if what != TIMBRE => zone,
                    _ => return,
                }
            }
        };
        for ch in self.members(zone) {
            self.express_channel(ch, zone, what, send);
        }
    }

    fn express_channel(&self, ch: u8, zone: usize, what: u8, send: &mut impl FnMut(EventKind)) {
        for &note in self.held[..self.held_count]
            .iter()
            .filter(|h| h.channel == ch)
        {
            self.express(note, zone, what, false, send);
        }
    }

    /// Sends a note where its finger is. A new one has the usual values, so
    /// those needn't be sent.
    fn express(
        &self,
        note: Held,
        zone: usize,
        what: u8,
        new: bool,
        send: &mut impl FnMut(EventKind),
    ) {
        let own = &self.channels[note.channel as usize];
        let master = &self.channels[if zone == 0 { 0 } else { 15 }];
        let z = &self.zones[zone];
        let bend = own.bend * z.note_bend + master.bend * z.master_bend;
        let values = [
            (BEND, NoteExpression::Tuning, Some(bend)),
            (
                PRESSURE,
                NoteExpression::Pressure,
                Some(own.pressure.max(master.pressure)),
            ),
            (TIMBRE, NoteExpression::Brightness, own.timbre),
        ];
        for (bit, expression, value) in values {
            let Some(value) = value.filter(|_| what & bit != 0) else {
                continue;
            };
            if !(new && value == expression.default_value()) {
                send(EventKind::NoteExpression {
                    note_id: note.note_id,
                    channel: i16::from(note.channel),
                    key: i16::from(note.key),
                    expression,
                    value,
                });
            }
        }
    }

    /// A value for the parameter number the channel chose.
    fn data_entry(&mut self, ch: u8, fine: bool, value: u8, send: &mut impl FnMut(EventKind)) {
        match self.channels[ch as usize].number {
            (0, 0) => {
                let range = match self.role(ch) {
                    Role::Master(z) => self.zones[z].master_bend,
                    Role::Note(z) => self.zones[z].note_bend,
                    Role::Plain => return,
                };
                let range = if fine {
                    range.trunc() + f32::from(value) / 100.0
                } else {
                    f32::from(value)
                };
                self.set_bend_range(ch, range, send);
            }
            (0, 6) if !fine => self.configure(ch, value, send),
            _ => {}
        }
    }

    fn set_bend_range(&mut self, ch: u8, semitones: f32, send: &mut impl FnMut(EventKind)) {
        let semitones = semitones.clamp(0.0, 96.0);
        let zone = match self.role(ch) {
            Role::Master(zone) => {
                self.zones[zone].master_bend = semitones;
                zone
            }
            Role::Note(zone) => {
                self.zones[zone].note_bend = semitones;
                zone
            }
            Role::Plain => return,
        };
        for ch in self.members(zone) {
            self.express_channel(ch, zone, BEND, send);
        }
    }

    /// The MPE Configuration Message: `members` note channels for the zone
    /// whose master channel this is.
    fn configure(&mut self, ch: u8, members: u8, send: &mut impl FnMut(EventKind)) {
        let zone = match ch {
            0 => 0,
            15 => 1,
            _ => return,
        };
        let members = members.min(15);
        self.zones[zone] = Zone::new(members);
        // the newer one wins where they overlap
        let other = &mut self.zones[1 - zone];
        other.members = other.members.min(14u8.saturating_sub(members));
        if self.mode == MpeMode::On && !self.is_active() {
            self.zones[0] = Zone::new(15);
        }
        self.take_over(send);
    }

    /// Notes on two channels in a row, each with its own bend, pressure and
    /// timbre sent just before: an ordinary keyboard doesn't do that.
    fn suspect_mpe(&mut self, ch: u8, send: &mut impl FnMut(EventKind)) {
        if self.is_active() || !(1..15).contains(&ch) {
            return;
        }
        if self.channels[ch as usize].fresh != BEND | PRESSURE | TIMBRE {
            self.suspect = None;
        } else if self.suspect.is_some_and(|c| c != ch) {
            self.zones[0] = Zone::new(15);
            self.take_over(send);
        } else {
            self.suspect = Some(ch);
        }
    }

    /// Takes back what the plugin was told about channels that now belong to
    /// notes, and says it about the notes.
    fn take_over(&mut self, send: &mut impl FnMut(EventKind)) {
        for channel in 0..16u8 {
            let Role::Note(zone) = self.role(channel) else {
                continue;
            };
            let c = &self.channels[channel as usize];
            if c.bend != 0.0 {
                send(EventKind::PitchBend {
                    channel,
                    value: 0.0,
                });
            }
            if c.pressure != 0.0 {
                send(EventKind::ChannelPressure {
                    channel,
                    pressure: 0.0,
                });
            }
            self.express_channel(channel, zone, BEND | PRESSURE | TIMBRE, send);
        }
    }
}

/// A controller value as the seven bits it was sent as.
fn seven(value: f32) -> u8 {
    (value.clamp(0.0, 1.0) * 127.0).round() as u8
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::voices::{NoteState, Voice, VoiceConfig, Voices};

    #[derive(Default)]
    struct Quiet(bool);
    impl Voice for Quiet {
        fn start(&mut self, _: &NoteState) {
            self.0 = true;
        }
        fn release(&mut self, _: &NoteState) {
            self.0 = false;
        }
        fn is_active(&self) -> bool {
            self.0
        }
        fn reset(&mut self) {
            self.0 = false;
        }
    }

    /// A reader and a synth's voices after it, played with MIDI bytes.
    struct Rig(MpeReader, Voices<Quiet>, usize);
    impl Rig {
        fn new(mode: MpeMode) -> Self {
            let mut reader = MpeReader::new();
            reader.set_mode(mode);
            let voices = Voices::new(VoiceConfig::default(), 48_000.0, |_| Quiet::default());
            Self(reader, voices, 0)
        }
        fn play(&mut self, messages: &[[u8; 3]]) {
            for m in messages {
                let n = if matches!(m[0] & 0xF0, 0xC0 | 0xD0) {
                    2
                } else {
                    3
                };
                let kind = EventKind::from_midi(&m[..n]).unwrap();
                self.0.read(Event::new(0, kind), &mut |e| {
                    self.1.handle(&e.kind);
                    self.2 += 1;
                });
            }
        }
        /// (key, pitch, pressure, brightness) of what sounds, by key.
        fn notes(&mut self) -> Vec<(u8, f32, f32, f32)> {
            let round = |v: f32| (v * 100.0).round() / 100.0;
            let mut all: Vec<_> = self
                .1
                .active_mut()
                .filter(|(v, _)| v.0)
                .map(|(_, n)| {
                    let bright = n.expression(NoteExpression::Brightness);
                    (n.key, round(n.pitch()), round(n.pressure()), round(bright))
                })
                .collect();
            all.sort_by_key(|n| n.0);
            all
        }
    }

    /// What a controller sends for a new finger: centred bend, timbre and
    /// pressure, then the note.
    fn finger(channel: u8, key: u8) -> [[u8; 3]; 4] {
        [
            [0xE0 | channel, 0, 64],
            [0xB0 | channel, 74, 64],
            [0xD0 | channel, 0, 0],
            [0x90 | channel, key, 100],
        ]
    }

    #[test]
    fn each_finger_moves_its_own_note() {
        let mut r = Rig::new(MpeMode::On);
        r.play(&finger(1, 60));
        r.play(&finger(2, 64));
        // a quarter of 48 semitones up on one, pressure and slide on the other
        r.play(&[[0xE1, 0, 80], [0xD2, 127, 0], [0xB2, 74, 127]]);
        assert_eq!(r.notes(), [(60, 72.0, 0.0, 0.5), (64, 64.0, 1.0, 1.0)]);
        // the master channel bends both, by its own range
        r.play(&[[0xE0, 0, 0]]);
        assert_eq!(r.notes()[0].1, 70.0);
        assert_eq!(r.notes()[1].1, 62.0);
        // a bend sent before the note is there when it starts
        r.play(&[[0xE0, 0, 64], [0xE3, 0, 96], [0x93, 50, 90]]);
        assert_eq!(r.notes()[0], (50, 74.0, 0.0, 0.5));
    }

    #[test]
    fn a_lifted_finger_leaves_its_note_alone() {
        let mut r = Rig::new(MpeMode::On);
        // the pedal on the master channel holds every note
        r.play(&[[0xB0, 64, 127]]);
        r.play(&finger(1, 60));
        r.play(&[[0xE1, 0, 80], [0x81, 60, 0], [0xE1, 0, 64]]);
        assert_eq!(r.notes()[0].1, 72.0, "held by the pedal where it was");
        r.play(&[[0xB0, 64, 0]]);
        assert!(r.notes().is_empty());
        // two notes that share a channel move together
        r.play(&[[0x91, 40, 90], [0x91, 45, 90], [0xE1, 0, 80]]);
        assert_eq!((r.notes()[0].1, r.notes()[1].1), (52.0, 57.0));
    }

    #[test]
    fn the_controller_says_which_channels_and_ranges() {
        let mut r = Rig::new(MpeMode::Auto);
        let number = |ch: u8, msb, lsb, value| {
            [
                [0xB0 | ch, 101, msb],
                [0xB0 | ch, 100, lsb],
                [0xB0 | ch, 6, value],
            ]
        };
        // an upper zone with three note channels: 13, 14 and 15
        r.play(&number(15, 0, 6, 3));
        assert!(r.0.is_active());
        r.play(&number(12, 0, 0, 24));
        r.play(&finger(12, 60));
        r.play(&finger(11, 70)); // not one of them: an ordinary channel
        r.play(&[[0xEC, 0, 96], [0xEB, 0, 96]]);
        assert_eq!((r.notes()[0].1, r.notes()[1].1), (72.0, 71.0));
        // a lower zone of 13 leaves the upper one channel
        r.play(&number(0, 0, 6, 13));
        let range = |z| r.0.members(z);
        assert_eq!((range(0), range(1)), (1..=13, 14..=14));
        // none in either: back to ordinary MIDI
        r.play(&number(0, 0, 6, 0));
        r.play(&number(15, 0, 6, 0));
        assert!(!r.0.is_active());

        // MIDI 2.0 says it in one message
        let zone = EventKind::ParameterNumber {
            channel: 0,
            registered: true,
            number: 6,
            value: (15u32 << 25) as f32 / u32::MAX as f32,
        };
        r.0.read(Event::new(0, zone), &mut |_| {});
        assert_eq!(r.0.members(0), 1..=15);
    }

    #[test]
    fn auto_recognises_playing_but_not_an_ordinary_keyboard() {
        let mut r = Rig::new(MpeMode::Auto);
        r.play(&finger(1, 60));
        r.play(&[[0xE1, 0, 80]]);
        assert!(!r.0.is_active());
        assert_eq!(r.notes()[0].1, 60.5, "an ordinary bend so far");
        r.play(&finger(2, 64));
        assert!(r.0.is_active());
        assert_eq!((r.notes()[0].1, r.notes()[1].1), (72.0, 64.0));

        // one with all of them on its one channel, and parts on many without
        let mut r = Rig::new(MpeMode::Auto);
        for key in [60, 62, 64] {
            r.play(&finger(3, key));
        }
        for ch in 1..14 {
            r.play(&[[0xE0 | ch, 0, 90], [0x90 | ch, 70, 90], [0xB0 | ch, 74, 30]]);
        }
        assert!(!r.0.is_active());
        // off is off
        let mut r = Rig::new(MpeMode::Off);
        r.play(&[[0xB0, 101, 0], [0xB0, 100, 6], [0xB0, 6, 15]]);
        r.play(&finger(1, 60));
        r.play(&finger(2, 64));
        assert!(!r.0.is_active());
        assert_eq!(r.2, 11, "everything passes as it is");
    }

    #[test]
    fn more_notes_than_it_follows_still_sound() {
        let mut r = Rig::new(MpeMode::On);
        for key in 0..100 {
            r.play(&[[0x91, key, 90]]);
        }
        for key in 0..100 {
            r.play(&[[0x81, key, 0]]);
        }
        assert_eq!(r.0.held_count, 0);
        assert_eq!(r.2, 200);
    }
}
