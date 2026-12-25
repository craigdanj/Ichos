use crate::{Event, EventOutput, OwnedBuffer, Plugin, ProcessConfig, ProcessContext, Transport};

/// Settings for [`render_offline`].
#[derive(Debug, Clone, Copy)]
pub struct OfflineRender<'a> {
    pub sample_rate: f64,
    pub block_frames: usize,
    /// Frames to render.
    pub frames: usize,
    /// Events, timed from the start of the render.
    pub events: &'a [Event],
    /// Main input, one `Vec` per channel. Missing channels or samples are silent.
    pub input: &'a [Vec<f32>],
    /// Sidechain input, one `Vec` per channel.
    pub sidechain: &'a [Vec<f32>],
    /// The transport at the start (to play at a tempo, say); each block gets
    /// it moved on to where that block starts.
    pub transport: Transport,
}

impl Default for OfflineRender<'_> {
    fn default() -> Self {
        Self {
            sample_rate: 48_000.0,
            block_frames: 512,
            frames: 0,
            events: &[],
            input: &[],
            sidechain: &[],
            transport: Transport::default(),
        }
    }
}

/// Output of [`render_offline`].
#[derive(Debug, Clone, Default)]
pub struct Rendered {
    /// One `Vec` per output channel.
    pub audio: Vec<Vec<f32>>,
    /// Events the plugin sent, timed from the start of the render.
    pub events: Vec<Event>,
    /// How long `process` took against the audio it made (meaningful in
    /// release builds).
    pub load: crate::LoadStats,
    /// The latency the plugin reported at the end, in samples at the job's
    /// rate, oversampling filters included: how far its output lags.
    pub latency: u32,
}

/// Runs a plugin offline. Useful in tests and for bouncing without a device.
///
/// # Panics
/// If `block_frames` is zero or the plugin rejects the configuration.
pub fn render_offline<P: Plugin>(plugin: &mut P, job: &OfflineRender<'_>) -> Rendered {
    assert!(job.block_frames > 0, "block_frames must be at least 1");
    let channels = P::INFO.output_channels as usize;
    let inputs = (P::INFO.input_channels as usize).min(channels);
    let config = ProcessConfig {
        sample_rate: job.sample_rate,
        max_block_frames: job.block_frames,
        input_channels: P::INFO.input_channels as usize,
        output_channels: channels,
        realtime: false,
    };
    let mut runner = crate::wrapper::OversampledRunner::new();
    let plugin_config = runner.prepare::<P>(&config);
    assert!(
        plugin.prepare(&plugin_config),
        "plugin rejected {plugin_config:?}"
    );
    plugin.reset();

    let mut sorted = job.events.to_vec();
    sorted.sort_by_key(|e| e.time);
    let mut block_events = Vec::with_capacity(sorted.len());
    let mut output_events = EventOutput::with_capacity(1024);
    let mut rendered = Rendered {
        audio: vec![Vec::with_capacity(job.frames); channels],
        events: Vec::new(),
        load: crate::LoadStats::default(),
        latency: 0,
    };
    let load = crate::ProcessLoad::new();
    let mut scratch = OwnedBuffer::new(channels, job.block_frames);
    let side_channels = (P::INFO.sidechain_channels as usize).min(job.sidechain.len());
    let mut side = OwnedBuffer::new(side_channels, job.block_frames);
    let mut start = 0usize;
    let mut next_event = 0usize;

    while start < job.frames {
        let frames = job.block_frames.min(job.frames - start);
        block_events.clear();
        while let Some(e) = sorted
            .get(next_event)
            .filter(|e| (e.time as usize) < start + frames)
        {
            block_events.push(Event {
                time: e.time.saturating_sub(start as u32),
                kind: e.kind,
            });
            next_event += 1;
        }
        for (c, source) in job.sidechain.iter().enumerate().take(side_channels) {
            copy_window(source, start, &mut side.channel_mut(c)[..frames]);
        }
        let side_slices: Vec<&[f32]> = (0..side_channels)
            .map(|c| &side.channel(c)[..frames])
            .collect();
        output_events.clear();
        scratch.with_buffer(frames, |buffer| {
            buffer.clear();
            for (c, source) in job.input.iter().enumerate().take(inputs) {
                copy_window(source, start, buffer.channel_mut(c));
            }
            let mut context = ProcessContext {
                events: &block_events,
                output_events: &mut output_events,
                sidechain: &side_slices,
                transport: Transport {
                    position_samples: Some(
                        job.transport.position_samples.unwrap_or(0) + start as i64,
                    ),
                    ..job.transport.advanced(start, job.sample_rate)
                },
                sample_rate: job.sample_rate,
                realtime: false,
            };
            {
                let _audio_thread = crate::audio_thread::enter();
                load.measure(frames, job.sample_rate, || {
                    runner.process(plugin, buffer, &mut context)
                });
            }
            for (dst, src) in rendered.audio.iter_mut().zip(buffer.channels()) {
                dst.extend_from_slice(src);
            }
        });
        rendered
            .events
            .extend(output_events.events().iter().map(|e| Event {
                time: e.time + start as u32,
                kind: e.kind,
            }));
        start += frames;
    }
    rendered.load = load.stats();
    rendered.latency = runner.latency(plugin.latency_samples());
    rendered
}

/// Shorthand for [`render_offline`] with events only (instruments).
pub fn render<P: Plugin>(
    plugin: &mut P,
    sample_rate: f64,
    block_frames: usize,
    total_frames: usize,
    events: &[Event],
) -> Vec<Vec<f32>> {
    render_offline(
        plugin,
        &OfflineRender {
            sample_rate,
            block_frames,
            frames: total_frames,
            events,
            ..Default::default()
        },
    )
    .audio
}

fn copy_window(source: &[f32], start: usize, dest: &mut [f32]) {
    for (i, d) in dest.iter_mut().enumerate() {
        *d = source.get(start + i).copied().unwrap_or(0.0);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Buffer, EventKind, PluginInfo, ProcessStatus};
    use ichos_params::NoParams;
    use std::sync::Arc;

    /// Ducks the input by the sidechain level and echoes events one sample later.
    #[derive(Default)]
    struct Ducker;

    impl Plugin for Ducker {
        const INFO: PluginInfo = PluginInfo {
            name: "Ducker",
            vendor: "Ichos",
            id: "dev.ichos.test.ducker",
            input_channels: 1,
            output_channels: 1,
            sidechain_channels: 1,
            wants_midi: true,
            produces_midi: true,
            ..PluginInfo::effect()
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
            let side = ctx.sidechain.first().copied().unwrap_or(&[]);
            for (i, s) in buffer.channel_mut(0).iter_mut().enumerate() {
                *s *= 1.0 - side.get(i).map_or(0.0, |x| x.abs());
            }
            for e in ctx.events {
                ctx.output_events.push(Event::new(e.time + 1, e.kind));
            }
            ProcessStatus::Normal
        }
    }

    #[test]
    fn effects_get_input_sidechain_and_can_send_events() {
        let input = vec![vec![1.0; 10]];
        let sidechain = vec![vec![0.0, 0.5, 1.0]];
        let note = EventKind::NoteOn {
            channel: 0,
            key: 60,
            velocity: 1.0,
            note_id: -1,
        };
        let out = render_offline(
            &mut Ducker,
            &OfflineRender {
                block_frames: 4,
                frames: 10,
                input: &input,
                sidechain: &sidechain,
                events: &[Event::new(5, note)],
                ..Default::default()
            },
        );
        assert_eq!(out.audio[0][..4], [1.0, 0.5, 0.0, 1.0]);
        assert_eq!(out.audio[0][9], 1.0);
        assert_eq!(out.events, vec![Event::new(6, note)]);
        // three blocks (4, 4 and 2 frames) timed against 10 frames of audio
        assert_eq!(out.load.blocks, 3);
        assert_eq!(
            out.load.audio.as_nanos(),
            208_332,
            "10 frames at 48 kHz, in whole ns per block"
        );
    }
}
