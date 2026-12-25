//! Runs a plugin's `process` at its [`Plugin::OVERSAMPLING`] rate, for every
//! wrapper, the standalone app and offline rendering alike.

use crate::{
    Buffer, Event, EventOutput, MAX_CHANNELS, OwnedBuffer, Plugin, ProcessConfig, ProcessContext,
    ProcessStatus, Tail,
};
use ichos_dsp::{Downsampler, Upsampler};

/// Most events passed through per block.
const MAX_EVENTS: usize = 1024;

/// Upsamples a block, runs the plugin on it and downsamples the result.
/// With no oversampling it just calls `process`. Allocates in
/// [`OversampledRunner::prepare`] only.
pub struct OversampledRunner {
    factor: usize,
    up: Vec<Upsampler>,
    side_up: Vec<Upsampler>,
    down: Vec<Downsampler>,
    main: OwnedBuffer,
    side: OwnedBuffer,
    events: Vec<Event>,
    output: EventOutput,
    /// Base-rate delay of the filters the signal goes through.
    filter_latency: u32,
}

impl std::fmt::Debug for OversampledRunner {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("OversampledRunner")
            .field("factor", &self.factor)
            .finish_non_exhaustive()
    }
}

impl Default for OversampledRunner {
    fn default() -> Self {
        Self::new()
    }
}

impl OversampledRunner {
    /// Not oversampling until [`prepare`](Self::prepare)d.
    pub fn new() -> Self {
        Self {
            factor: 1,
            up: Vec::new(),
            side_up: Vec::new(),
            down: Vec::new(),
            main: OwnedBuffer::new(0, 0),
            side: OwnedBuffer::new(0, 0),
            events: Vec::new(),
            output: EventOutput::with_capacity(0),
            filter_latency: 0,
        }
    }

    /// The factor `process` runs at.
    pub fn factor(&self) -> usize {
        self.factor
    }

    /// Sets up for a session the host described in `host`, and returns the
    /// configuration to prepare the plugin with (at the oversampled rate).
    /// Allocates: main thread, audio stopped.
    pub fn prepare<P: Plugin>(&mut self, host: &ProcessConfig) -> ProcessConfig {
        let os = P::OVERSAMPLING;
        self.factor = os.factor();
        if self.factor == 1 {
            *self = Self::new();
            return *host;
        }
        let f = self.factor;
        let frames = host.max_block_frames.max(1) * f;
        let channels = host
            .input_channels
            .max(host.output_channels)
            .min(MAX_CHANNELS);
        let side = (P::INFO.sidechain_channels as usize).min(MAX_CHANNELS);
        self.up = (0..host.input_channels.min(channels))
            .map(|_| Upsampler::new(f, f, os.phase()))
            .collect();
        self.side_up = (0..side)
            .map(|_| Upsampler::new(f, f, os.phase()))
            .collect();
        self.down = (0..host.output_channels.min(channels))
            .map(|_| Downsampler::new(f, f, os.phase()))
            .collect();
        self.main = OwnedBuffer::new(channels, frames);
        self.side = OwnedBuffer::new(side, frames);
        self.events = Vec::with_capacity(MAX_EVENTS);
        self.output = EventOutput::with_capacity(MAX_EVENTS);
        let up = if host.input_channels > 0 {
            Upsampler::new(f, f, os.phase()).latency()
        } else {
            0
        };
        let down = Downsampler::new(f, f, os.phase()).latency();
        self.filter_latency = (up + down) as u32;
        ProcessConfig {
            sample_rate: host.sample_rate * f as f64,
            max_block_frames: frames,
            ..*host
        }
    }

    /// The latency to report, in host samples, for a plugin reporting
    /// `plugin_latency` at its own rate.
    pub fn latency(&self, plugin_latency: u32) -> u32 {
        let f = self.factor as u32;
        if f == 1 {
            plugin_latency
        } else {
            (plugin_latency + f / 2) / f + self.filter_latency
        }
    }

    /// The tail to report, in host samples.
    pub fn tail(&self, plugin_tail: Tail) -> Tail {
        match plugin_tail {
            Tail::Samples(n) if self.factor > 1 => {
                Tail::Samples(n.div_ceil(self.factor as u32) + self.filter_latency)
            }
            other => other,
        }
    }

    /// Clears the filters' history.
    pub fn reset(&mut self) {
        self.up
            .iter_mut()
            .chain(&mut self.side_up)
            .for_each(Upsampler::reset);
        self.down.iter_mut().for_each(Downsampler::reset);
    }

    /// Runs `plugin` on one host block. Real-time safe.
    pub fn process<P: Plugin>(
        &mut self,
        plugin: &mut P,
        buffer: &mut Buffer<'_, '_>,
        context: &mut ProcessContext<'_>,
    ) -> ProcessStatus {
        let f = self.factor;
        if f == 1 {
            return plugin.process(buffer, context);
        }
        let frames = buffer.frames().min(self.main.max_frames() / f);
        let os_frames = frames * f;
        let Self {
            up,
            side_up,
            down,
            main,
            side,
            events,
            output,
            ..
        } = self;

        // up: the input channels; the rest start silent, as at the host rate
        for c in 0..main.channel_count() {
            let dst = &mut main.channel_mut(c)[..os_frames];
            match (up.get_mut(c), c < buffer.channel_count()) {
                (Some(up), true) => {
                    for (x, chunk) in buffer.channel(c)[..frames]
                        .iter()
                        .zip(dst.chunks_exact_mut(f))
                    {
                        up.process(*x, chunk);
                    }
                }
                _ => dst.fill(0.0),
            }
        }
        let mut side_table: [&[f32]; MAX_CHANNELS] = [&[]; MAX_CHANNELS];
        let side_count = side_up.len().min(context.sidechain.len());
        for (c, up) in side_up.iter_mut().enumerate().take(side_count) {
            let dst = &mut side.channel_mut(c)[..os_frames];
            for (x, chunk) in context.sidechain[c]
                .iter()
                .take(frames)
                .zip(dst.chunks_exact_mut(f))
            {
                up.process(*x, chunk);
            }
        }
        for (c, slot) in side_table.iter_mut().enumerate().take(side_count) {
            *slot = &side.channel(c)[..os_frames];
        }

        events.clear();
        for e in context.events.iter().take(events.capacity()) {
            events.push(Event {
                time: e.time.saturating_mul(f as u32),
                kind: e.kind,
            });
        }
        output.clear();
        let mut transport = context.transport;
        transport.position_samples = transport.position_samples.map(|p| p * f as i64);
        let status = main.with_range(0..os_frames, |os_buffer| {
            let mut os_context = ProcessContext {
                events,
                output_events: output,
                sidechain: &side_table[..side_count],
                transport,
                sample_rate: context.sample_rate * f as f64,
                realtime: context.realtime,
            };
            plugin.process(os_buffer, &mut os_context)
        });

        // down: the output channels
        for (c, down) in down.iter_mut().enumerate().take(buffer.channel_count()) {
            let src = &main.channel(c)[..os_frames];
            for (y, chunk) in buffer.channel_mut(c)[..frames]
                .iter_mut()
                .zip(src.chunks_exact(f))
            {
                *y = down.process(chunk);
            }
        }
        for e in output.events() {
            context.output_events.push(Event {
                time: e.time / f as u32,
                kind: e.kind,
            });
        }
        status
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{EventKind, OfflineRender, Oversampling, PluginInfo, render_offline};
    use std::sync::Arc;
    use std::sync::atomic::{AtomicU64, Ordering};

    /// Hard-clips its input, at 4× or not, and notes what it was given.
    #[derive(Default)]
    struct Clip<const OS: usize> {
        rate: Arc<AtomicU64>,
        biggest_block: usize,
        clip: bool,
    }

    impl<const OS: usize> crate::Plugin for Clip<OS> {
        const INFO: PluginInfo = PluginInfo {
            name: "Clip",
            vendor: "t",
            id: "t.clip",
            input_channels: 1,
            output_channels: 1,
            ..PluginInfo::effect()
        };
        const OVERSAMPLING: Oversampling = Oversampling::linear(OS);
        type Params = ichos_params::NoParams;
        fn params(&self) -> Arc<ichos_params::NoParams> {
            Arc::default()
        }
        fn prepare(&mut self, config: &ProcessConfig) -> bool {
            self.rate
                .store(config.sample_rate as u64, Ordering::Relaxed);
            self.biggest_block = config.max_block_frames;
            true
        }
        fn process(
            &mut self,
            buffer: &mut Buffer<'_, '_>,
            context: &mut ProcessContext<'_>,
        ) -> ProcessStatus {
            assert!(buffer.frames() <= self.biggest_block);
            assert_eq!(
                context.sample_rate as u64,
                self.rate.load(Ordering::Relaxed)
            );
            for e in context.events {
                // echo each event back at the same moment
                context.output_events.push(*e);
            }
            if self.clip {
                for s in buffer.channel_mut(0) {
                    *s = (*s * 4.0).clamp(-1.0, 1.0);
                }
            }
            ProcessStatus::Normal
        }
    }

    fn sine(hz: f32, frames: usize) -> Vec<Vec<f32>> {
        vec![
            (0..frames)
                .map(|i| (std::f32::consts::TAU * hz * i as f32 / 48_000.0).sin())
                .collect(),
        ]
    }

    #[test]
    fn the_plugin_runs_at_the_higher_rate_and_events_keep_their_moment() {
        let mut plugin = Clip::<4>::default();
        let rate = plugin.rate.clone();
        let note = EventKind::NoteOn {
            channel: 0,
            key: 60,
            velocity: 1.0,
            note_id: -1,
        };
        let out = render_offline(
            &mut plugin,
            &OfflineRender {
                frames: 1000,
                block_frames: 256,
                input: &sine(100.0, 1000),
                events: &[Event::new(700, note)],
                ..OfflineRender::default()
            },
        );
        assert_eq!(rate.load(Ordering::Relaxed), 192_000);
        assert_eq!(plugin.biggest_block, 1024);
        assert_eq!(
            out.events,
            [Event::new(700, note)],
            "times scaled up and back down"
        );
    }

    #[test]
    fn linear_phase_delays_by_exactly_the_reported_latency() {
        let mut runner = OversampledRunner::new();
        runner.prepare::<Clip<4>>(&ProcessConfig {
            input_channels: 1,
            output_channels: 1,
            ..ProcessConfig::default()
        });
        let latency = runner.latency(0) as usize;
        assert!(latency > 0);
        let input = sine(1_000.0, 4_000);
        let out = render_offline(
            &mut Clip::<4>::default(),
            &OfflineRender {
                frames: 4_000,
                block_frames: 128,
                input: &input,
                ..OfflineRender::default()
            },
        );
        let worst = (1_000..4_000)
            .map(|i| (out.audio[0][i] - input[0][i - latency]).abs())
            .fold(0.0, f32::max);
        assert!(worst < 1e-3, "off by {worst} after {latency} samples");
    }

    /// How much of the clipped 7 kHz sine's energy lands away from its
    /// harmonics (7, 21 kHz): aliasing, in dB below the fundamental.
    fn aliasing_db<const OS: usize>() -> f32 {
        let n = 8192;
        let input = sine(7_031.25, n + 4096); // on an FFT bin
        let mut plugin = Clip::<OS> {
            clip: true,
            ..Clip::default()
        };
        let out = render_offline(
            &mut plugin,
            &OfflineRender {
                frames: n + 4096,
                input: &input,
                ..OfflineRender::default()
            },
        );
        let mut fft = ichos_dsp::Fft::new(n).unwrap();
        let mut bins: Vec<_> = out.audio[0][4096..]
            .iter()
            .enumerate()
            .map(|(i, &s)| {
                let w = 0.5 - 0.5 * (std::f32::consts::TAU * i as f32 / n as f32).cos();
                ichos_dsp::Complex32::new(s * w, 0.0)
            })
            .collect();
        fft.forward(&mut bins).unwrap();
        let power: Vec<f32> = bins[..n / 2].iter().map(|c| c.norm_sqr()).collect();
        let hz = |b: usize| b as f32 * 48_000.0 / n as f32;
        let near = |b: usize, f: f32| (hz(b) - f).abs() < 40.0;
        let fundamental: f32 = (0..n / 2)
            .filter(|&b| near(b, 7_031.25))
            .map(|b| power[b])
            .sum();
        // aliasing below 20 kHz, away from the real harmonics
        let alias: f32 = (0..n / 2)
            .filter(|&b| hz(b) > 100.0 && hz(b) < 20_000.0 && !near(b, 7_031.25))
            .map(|b| power[b])
            .sum();
        10.0 * (alias / fundamental).log10()
    }

    /// `cargo test --release -p ichos-core oversampling_cost -- --ignored --nocapture`
    #[test]
    #[ignore = "a measurement, for release builds"]
    fn oversampling_cost() {
        let input = sine(440.0, 480_000);
        fn run<const OS: usize>(input: &[Vec<f32>]) -> f32 {
            let job = OfflineRender {
                frames: 480_000,
                block_frames: 256,
                input,
                ..OfflineRender::default()
            };
            let out = render_offline(
                &mut Clip::<OS> {
                    clip: true,
                    ..Clip::default()
                },
                &job,
            );
            out.load.average * 100.0
        }
        for (os, load) in [
            (1, run::<1>(&input)),
            (2, run::<2>(&input)),
            (4, run::<4>(&input)),
            (8, run::<8>(&input)),
        ] {
            println!("{os}x: {load:.2} % of one core, mono");
        }
    }

    #[test]
    fn oversampling_cuts_aliasing() {
        let (plain, four) = (aliasing_db::<1>(), aliasing_db::<4>());
        println!("aliasing: {plain:.1} dB at 1x, {four:.1} dB at 4x");
        assert!(four < plain - 20.0, "1x {plain:.1} dB, 4x {four:.1} dB");
    }
}
