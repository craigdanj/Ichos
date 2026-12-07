use crate::{Event, OwnedBuffer, Plugin, ProcessConfig, ProcessContext, Transport};

/// Runs a plugin offline and returns its output, one `Vec` per channel.
///
/// Events are delivered at their `time`, counted from the start of the render.
/// Useful in tests and for bouncing audio without a device.
///
/// # Panics
/// If `block_frames` is zero or the plugin rejects the configuration.
pub fn render<P: Plugin>(
    plugin: &mut P,
    sample_rate: f64,
    block_frames: usize,
    total_frames: usize,
    events: &[Event],
) -> Vec<Vec<f32>> {
    assert!(block_frames > 0, "block_frames must be at least 1");
    let channels = P::INFO.output_channels as usize;
    let config = ProcessConfig {
        sample_rate,
        max_block_frames: block_frames,
        input_channels: P::INFO.input_channels as usize,
        output_channels: channels,
        realtime: false,
    };
    assert!(plugin.prepare(&config), "plugin rejected {config:?}");
    plugin.reset();

    let mut sorted = events.to_vec();
    sorted.sort_by_key(|e| e.time);
    let mut block_events = Vec::with_capacity(sorted.len());
    let mut out = vec![Vec::with_capacity(total_frames); channels];
    let mut scratch = OwnedBuffer::new(channels, block_frames);
    let mut start = 0usize;
    let mut next_event = 0usize;

    while start < total_frames {
        let frames = block_frames.min(total_frames - start);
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
        let context = ProcessContext {
            events: &block_events,
            transport: Transport {
                position_samples: Some(start as i64),
                ..Transport::default()
            },
            sample_rate,
        };
        scratch.with_buffer(frames, |buffer| {
            buffer.clear();
            plugin.process(buffer, &context);
            for (dst, src) in out.iter_mut().zip(buffer.channels()) {
                dst.extend_from_slice(src);
            }
        });
        start += frames;
    }
    out
}
