# MIDI effects and MIDI 2.0

## MIDI effects

A MIDI effect changes notes rather than audio: an arpeggiator, a chord
generator, a transposer, a randomiser. Start its `PluginInfo` from
`PluginInfo::midi_effect()`: notes and MIDI in and out, no audio channels.

```rust,ignore
const INFO: PluginInfo = PluginInfo {
    name: "Chords",
    vendor: "Me",
    id: "com.example.chords",
    ..PluginInfo::midi_effect()
};
```

`process` still runs once per block and the buffer still knows the block's
length (`buffer.frames()`), but it has no channels. Read `context.events`
and send what you make to `context.output_events`, at the sample each event
should happen:

```rust,ignore
for event in context.events {
    match event.kind {
        EventKind::NoteOn { channel, key, velocity, note_id } => {
            let up = EventKind::NoteOn { channel, key: key + 12, velocity, note_id };
            context.output_events.push(Event::new(event.time, up));
        }
        // note-offs, controllers and the rest
        other => {
            context.output_events.push(Event::new(event.time, other));
        }
    }
}
```

Remember which notes each played note started, so its note-off ends the same
ones even if the settings change while it's held. The `chords` example shows
that, and how to keep two chords that share a note from cutting each other
off.

Where it shows up:

| Format | Listed as |
|---|---|
| CLAP | `note-effect` |
| AU | a MIDI processor (`aumi`); set `au-type = "aumi"` |
| LV2 | `lv2:MIDIPlugin` |
| VST3 | `Fx`: VST3 has no MIDI effect category, so hosts differ in how they offer it |

When the user bypasses it, the events go through untouched. As a standalone
app, its output goes to a virtual MIDI port named after the plugin (macOS and
Linux) that other apps can connect to, or to the port `--midi-output <name>`
names.

## MIDI 2.0

MIDI 2.0 sends 16-bit velocities and 32-bit controllers, pressure and pitch
bend. Ichos's events carry values as `f32`s, so that resolution reaches your
plugin in the same events as MIDI 1.0: a `ControlChange`'s `value` just has
far finer steps.

It also has messages MIDI 1.0 lacks, which arrive as:

- `EventKind::PerNoteController`: one of 256 controllers for a single note,
  registered (meanings set by the standard) or assignable (yours to define).
- `EventKind::ParameterNumber`: an RPN or NRPN and its value in one message.
- Per-note pitch bend, and note-ons carrying an exact microtonal pitch: both
  arrive as `NoteExpression::Tuning`, so `Voices` plays them in tune.

CLAP hosts that send MIDI 2.0 get all of this. `ichos::ump` converts
Universal MIDI Packets to events and back, for MIDI 2.0 devices or your own
host.
