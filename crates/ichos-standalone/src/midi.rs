use ichos_core::{EventKind, EventReceiver, event_queue};
use midir::{MidiInput, MidiInputConnection};

/// Connects to every MIDI input port present at startup. Each port gets its
/// own lock-free queue to the audio thread. Failures are reported and skipped:
/// an app should still run with no MIDI hardware.
pub(crate) fn connect_all(client: &str) -> (Vec<MidiInputConnection<()>>, Vec<EventReceiver>) {
    let mut connections = Vec::new();
    let mut receivers = Vec::new();
    let ports = match MidiInput::new(client) {
        Ok(probe) => probe
            .ports()
            .into_iter()
            .map(|p| (probe.port_name(&p).unwrap_or_default(), p))
            .collect(),
        Err(e) => {
            eprintln!("warning: MIDI unavailable: {e}");
            Vec::new()
        }
    };
    for (name, port) in ports {
        let Ok(input) = MidiInput::new(client) else {
            continue;
        };
        let (mut tx, rx) = event_queue(1024);
        let callback = move |_time: u64, bytes: &[u8], _: &mut ()| {
            if let Some(event) = EventKind::from_midi(bytes) {
                tx.send(event);
            }
        };
        match input.connect(&port, &format!("{client} in"), callback, ()) {
            Ok(connection) => {
                println!("MIDI input: {name}");
                connections.push(connection);
                receivers.push(rx);
            }
            Err(e) => eprintln!("warning: couldn't open MIDI input {name:?}: {e}"),
        }
    }
    (connections, receivers)
}
