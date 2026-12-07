//! The part of the standalone app that runs on the audio thread.

use crate::MAX_BLOCK_FRAMES;
use crate::devices::InputAudio;
use cpal::{FromSample, SizedSample};
use ichos_core::{
    Event, EventOutput, EventReceiver, OwnedBuffer, Plugin, ProcessConfig, ProcessContext,
    ProcessStatus, Transport,
};
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

/// Most events delivered per device callback. Extra events wait in their
/// queues for the next callback rather than being dropped.
const MAX_EVENTS: usize = 1024;

pub(crate) struct Engine<P: Plugin> {
    plugin: P,
    scratch: OwnedBuffer,
    events: Vec<Event>,
    output_events: EventOutput,
    midi: Vec<EventReceiver>,
    input: Option<InputAudio>,
    plugin_inputs: usize,
    sample_rate: f64,
    position: i64,
    failed: Arc<AtomicBool>,
}

impl<P: Plugin> Engine<P> {
    pub fn new(
        plugin: P,
        config: ProcessConfig,
        midi: Vec<EventReceiver>,
        input: Option<InputAudio>,
    ) -> Self {
        Self {
            plugin,
            scratch: OwnedBuffer::new(config.output_channels, MAX_BLOCK_FRAMES),
            events: Vec::with_capacity(MAX_EVENTS),
            output_events: EventOutput::with_capacity(MAX_EVENTS),
            midi,
            input,
            plugin_inputs: config.input_channels.min(config.output_channels),
            sample_rate: config.sample_rate,
            position: 0,
            failed: Arc::new(AtomicBool::new(false)),
        }
    }

    /// Set once the plugin panics. After that the engine outputs silence.
    pub fn failed_flag(&self) -> Arc<AtomicBool> {
        self.failed.clone()
    }

    /// Fills one interleaved device buffer. Never allocates or locks.
    pub fn render<T: SizedSample + FromSample<f32>>(
        &mut self,
        out: &mut [T],
        device_channels: usize,
    ) {
        let _denormals = ichos_core::wrapper::DenormalGuard::new();
        let total_frames = out.len() / device_channels.max(1);
        self.collect_events();
        self.trim_input_backlog(total_frames);

        let Self {
            plugin,
            scratch,
            events,
            output_events,
            input,
            plugin_inputs,
            sample_rate,
            position,
            failed,
            ..
        } = self;
        let mut done = 0;
        while done < total_frames {
            let frames = (total_frames - done).min(MAX_BLOCK_FRAMES);
            let block_events = if done == 0 { &events[..] } else { &[] };
            scratch.with_buffer(frames, |buffer| {
                buffer.clear();
                if let Some(input) = input.as_mut() {
                    read_input(input, buffer, *plugin_inputs);
                }
                if !failed.load(Ordering::Relaxed) {
                    output_events.clear();
                    let mut context = ProcessContext {
                        events: block_events,
                        output_events: &mut *output_events,
                        sidechain: &[],
                        transport: Transport {
                            position_samples: Some(*position),
                            ..Transport::default()
                        },
                        sample_rate: *sample_rate,
                    };
                    match catch_unwind(AssertUnwindSafe(|| plugin.process(buffer, &mut context))) {
                        Ok(ProcessStatus::Error(_)) => buffer.clear(),
                        Ok(_) => {}
                        Err(_) => {
                            failed.store(true, Ordering::Relaxed);
                            buffer.clear();
                        }
                    }
                } else {
                    buffer.clear();
                }
                write_interleaved(buffer, &mut out[done * device_channels..], device_channels);
            });
            *position += frames as i64;
            done += frames;
        }
        // Leftover samples if the device buffer isn't a whole number of frames.
        out[total_frames * device_channels..]
            .iter_mut()
            .for_each(|s| *s = T::from_sample(0.0));
    }

    fn collect_events(&mut self) {
        self.events.clear();
        for rx in &mut self.midi {
            while self.events.len() < MAX_EVENTS {
                match rx.try_recv() {
                    Some(kind) => self.events.push(Event::new(0, kind)),
                    None => break,
                }
            }
        }
    }

    /// Input and output devices run on separate clocks. If input piles up
    /// (output started late or drifts slow), drop the oldest audio so latency
    /// stays at about two device buffers.
    fn trim_input_backlog(&mut self, frames: usize) {
        if let Some(input) = self.input.as_mut() {
            let keep = frames * 2 * input.channels;
            let excess = input.samples.slots().saturating_sub(keep);
            let excess = excess - excess % input.channels.max(1);
            if excess > 0 {
                if let Ok(chunk) = input.samples.read_chunk(excess) {
                    chunk.commit_all();
                }
            }
        }
    }
}

fn read_input(
    input: &mut InputAudio,
    buffer: &mut ichos_core::Buffer<'_, '_>,
    plugin_inputs: usize,
) {
    let channels = input.channels.max(1);
    for frame in 0..buffer.frames() {
        if input.samples.slots() < channels {
            break; // underrun: the rest of the block stays silent
        }
        for c in 0..channels {
            let sample = input.samples.pop().unwrap_or(0.0);
            if c < plugin_inputs {
                buffer.channel_mut(c)[frame] = sample;
            }
        }
    }
}

/// Copies planar plugin output into an interleaved device buffer. A mono plugin
/// is sent to every device channel; extra device channels get silence.
fn write_interleaved<T: SizedSample + FromSample<f32>>(
    buffer: &ichos_core::Buffer<'_, '_>,
    out: &mut [T],
    device_channels: usize,
) {
    let plugin_channels = buffer.channel_count();
    for frame in 0..buffer.frames() {
        for c in 0..device_channels {
            let source = match plugin_channels {
                0 => None,
                1 => Some(0),
                n if c < n => Some(c),
                _ => None,
            };
            let sample = source.map_or(0.0, |s| buffer.channel(s)[frame]);
            // Never send NaN, infinity or wild values to the speakers.
            let sample = if sample.is_finite() {
                sample.clamp(-2.0, 2.0)
            } else {
                0.0
            };
            out[frame * device_channels + c] = T::from_sample(sample);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ichos_core::{Buffer, EventKind, PluginInfo, PluginKind, event_queue};
    use ichos_params::NoParams;

    /// Outputs 0.5 on the left, NaN on the right, and counts note-ons.
    #[derive(Default)]
    struct Probe {
        notes: usize,
        panic_on_note: bool,
    }

    impl Plugin for Probe {
        const INFO: PluginInfo = PluginInfo {
            name: "Probe",
            vendor: "Ichos",
            id: "dev.ichos.probe",
            version: "0.0.0",
            url: "",
            kind: PluginKind::Instrument,
            input_channels: 0,
            output_channels: 2,
            sidechain_channels: 0,
            wants_midi: true,
            produces_midi: false,
        };
        type Params = NoParams;
        fn params(&self) -> Arc<NoParams> {
            Arc::new(NoParams)
        }
        fn process(
            &mut self,
            buffer: &mut Buffer<'_, '_>,
            ctx: &mut ProcessContext<'_>,
        ) -> ProcessStatus {
            self.notes += ctx.events.len();
            if self.panic_on_note && !ctx.events.is_empty() {
                panic!("test panic");
            }
            buffer.channel_mut(0).fill(0.5);
            buffer.channel_mut(1).fill(f32::NAN);
            ProcessStatus::Normal
        }
    }

    fn config() -> ProcessConfig {
        ProcessConfig {
            sample_rate: 48_000.0,
            max_block_frames: MAX_BLOCK_FRAMES,
            input_channels: 0,
            output_channels: 2,
            realtime: true,
        }
    }

    #[test]
    fn interleaves_sanitizes_and_splits_large_callbacks() {
        let mut engine = Engine::new(Probe::default(), config(), Vec::new(), None);
        let mut out = vec![1.0f32; (MAX_BLOCK_FRAMES * 2 + 10) * 3]; // 3-channel device
        engine.render(&mut out, 3);
        for frame in out.chunks(3) {
            assert_eq!(frame, &[0.5, 0.0, 0.0]);
        }
        assert_eq!(engine.position, (MAX_BLOCK_FRAMES * 2 + 10) as i64);
    }

    #[test]
    fn delivers_midi_and_survives_a_panicking_plugin() {
        let (mut tx, rx) = event_queue(8);
        let plugin = Probe {
            panic_on_note: true,
            ..Probe::default()
        };
        let mut engine = Engine::new(plugin, config(), vec![rx], None);
        let mut out = vec![0.0f32; 64 * 2];
        engine.render(&mut out, 2);
        assert!(out.iter().step_by(2).all(|s| *s == 0.5));

        tx.send(EventKind::NoteOn {
            channel: 0,
            key: 60,
            velocity: 1.0,
            note_id: -1,
        });
        let hook = std::panic::take_hook();
        std::panic::set_hook(Box::new(|_| {}));
        engine.render(&mut out, 2);
        std::panic::set_hook(hook);

        assert!(engine.failed.load(Ordering::Relaxed));
        assert!(
            out.iter().all(|s| *s == 0.0),
            "a panicking plugin must be silenced"
        );
        engine.render(&mut out, 2);
        assert!(out.iter().all(|s| *s == 0.0));
    }
}
