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

/// Sends a plugin's output events to a MIDI output port, from a thread of
/// its own: the audio thread only pushes them into a lock-free queue.
/// Stops when dropped.
pub(crate) struct MidiOut {
    stop: std::sync::Arc<std::sync::atomic::AtomicBool>,
    thread: Option<std::thread::JoinHandle<()>>,
}

impl Drop for MidiOut {
    fn drop(&mut self) {
        self.stop.store(true, std::sync::atomic::Ordering::Relaxed);
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

/// Names every MIDI output port, for `--list-devices`.
pub(crate) fn output_names(client: &str) -> Vec<String> {
    midir::MidiOutput::new(client).map_or_else(
        |_| Vec::new(),
        |out| {
            out.ports()
                .iter()
                .filter_map(|p| out.port_name(p).ok())
                .collect()
        },
    )
}

/// Opens the output port whose name contains `port`, or with no name, a
/// virtual port called `client` that other apps can connect to (macOS and
/// Linux; Windows has no virtual ports, so there a name is needed).
/// Returns the queue the audio thread sends into.
pub(crate) fn open_output(
    client: &str,
    port: Option<&str>,
) -> Result<(MidiOut, ichos_core::EventSender), String> {
    let output = midir::MidiOutput::new(client).map_err(|e| e.to_string())?;
    let mut connection = match port {
        Some(wanted) => {
            let ports = output.ports();
            let found = ports
                .iter()
                .find(|p| output.port_name(p).is_ok_and(|n| n.contains(wanted)))
                .ok_or_else(|| format!("no MIDI output called {wanted:?} (see --list-devices)"))?
                .clone();
            let name = output.port_name(&found).unwrap_or_default();
            let connection = output
                .connect(&found, &format!("{client} out"))
                .map_err(|e| e.to_string())?;
            println!("MIDI output: {name}");
            connection
        }
        None => virtual_output(output, client)?,
    };
    let (tx, mut rx) = ichos_core::event_queue(4096);
    let stop = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
    let stopped = stop.clone();
    let thread = std::thread::Builder::new()
        .name("ichos-midi-out".into())
        .spawn(move || {
            while !stopped.load(std::sync::atomic::Ordering::Relaxed) {
                while let Some(kind) = rx.try_recv() {
                    let (bytes, len) = kind.to_midi();
                    if len > 0 {
                        let _ = connection.send(&bytes[..len]);
                    }
                }
                std::thread::sleep(std::time::Duration::from_millis(1));
            }
        })
        .map_err(|e| e.to_string())?;
    Ok((
        MidiOut {
            stop,
            thread: Some(thread),
        },
        tx,
    ))
}

#[cfg(unix)]
fn virtual_output(
    output: midir::MidiOutput,
    client: &str,
) -> Result<midir::MidiOutputConnection, String> {
    use midir::os::unix::VirtualOutput;
    let connection = output.create_virtual(client).map_err(|e| e.to_string())?;
    println!("MIDI output: a virtual port called {client:?}; connect other apps to it");
    Ok(connection)
}

#[cfg(not(unix))]
fn virtual_output(_: midir::MidiOutput, _: &str) -> Result<midir::MidiOutputConnection, String> {
    Err("choose a port with --midi-output (see --list-devices)".into())
}
