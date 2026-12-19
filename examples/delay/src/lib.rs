//! A stereo delay with feedback, ping-pong and a dry/wet mix.
//!
//! Shows what effects typically need: memory allocated in `prepare`, smoothed
//! parameters (the delay time glides instead of clicking), a declared tail so
//! hosts keep processing while echoes ring out, and a generic editor. With
//! Sync on, the time is a note length (1/8 dotted, say) at the host's tempo.

use ichos::dsp::Smoother;
#[cfg(not(feature = "vello"))]
use ichos::gui::{create_editor, generic_ui, undo_buttons};
use ichos::prelude::*;
use ichos::tempo::{BeatClock, NoteValue};

/// Longest delay time, in seconds.
const MAX_SECONDS: f64 = 2.0;

#[derive(Debug, Params)]
pub struct DelayParams {
    pub time: FloatParam,
    pub feedback: FloatParam,
    pub mix: FloatParam,
    pub ping_pong: BoolParam,
    /// Time follows the host's tempo as [`note`](Self::note).
    pub sync: BoolParam,
    pub note: EnumParam<NoteValue>,
}

impl Default for DelayParams {
    fn default() -> Self {
        Self {
            time: FloatParam::new(
                "time",
                "Time",
                350.0,
                FloatRange::skewed_around(1.0, 2000.0, 300.0),
            )
            .with_unit(" ms")
            .with_decimals(1),
            feedback: FloatParam::new(
                "feedback",
                "Feedback",
                0.45,
                FloatRange::Linear {
                    min: 0.0,
                    max: 0.95,
                },
            ),
            mix: FloatParam::new(
                "mix",
                "Mix",
                0.35,
                FloatRange::Linear { min: 0.0, max: 1.0 },
            ),
            ping_pong: BoolParam::new("ping_pong", "Ping-pong", false),
            sync: BoolParam::new("sync", "Sync", false),
            note: EnumParam::new(
                "note",
                "Note",
                NoteValue::new(1, 8, ichos::tempo::Feel::Dotted),
            ),
        }
    }
}

#[derive(Debug)]
pub struct Delay {
    params: Arc<DelayParams>,
    lines: [Vec<f32>; 2],
    write: usize,
    sample_rate: f64,
    clock: BeatClock,
    time: Smoother,
    feedback: Smoother,
    mix: Smoother,
    /// Set by `reset`: the next block starts at the parameter values instead of
    /// gliding to them (hosts often set parameters just before playback).
    snap: bool,
}

impl Default for Delay {
    fn default() -> Self {
        Self {
            params: Arc::new(DelayParams::default()),
            lines: [Vec::new(), Vec::new()],
            write: 0,
            sample_rate: 48_000.0,
            clock: BeatClock::new(48_000.0),
            time: Smoother::new(80.0),
            feedback: Smoother::new(20.0),
            mix: Smoother::new(20.0),
            snap: true,
        }
    }
}

impl Delay {
    /// Reads `delay` samples back from the write head, interpolating between samples.
    fn read(line: &[f32], write: usize, delay: f32) -> f32 {
        let len = line.len();
        let pos = write as f32 - delay;
        let pos = if pos < 0.0 { pos + len as f32 } else { pos };
        let i = pos.floor() as usize % len;
        let frac = pos - pos.floor();
        line[i] + (line[(i + 1) % len] - line[i]) * frac
    }
}

impl Plugin for Delay {
    const INFO: PluginInfo = PluginInfo {
        name: "Ichos Delay",
        vendor: "Ichos",
        id: "dev.ichos.delay",
        version: env!("CARGO_PKG_VERSION"),
        ..PluginInfo::effect()
    };
    type Params = DelayParams;

    fn params(&self) -> Arc<DelayParams> {
        self.params.clone()
    }

    fn prepare(&mut self, config: &ProcessConfig) -> bool {
        self.sample_rate = config.sample_rate;
        self.clock.set_sample_rate(config.sample_rate);
        let len = (MAX_SECONDS * config.sample_rate) as usize + 2;
        self.lines = [vec![0.0; len], vec![0.0; len]];
        for s in [&mut self.time, &mut self.feedback, &mut self.mix] {
            s.set_sample_rate(config.sample_rate);
        }
        true
    }

    fn reset(&mut self) {
        self.lines.iter_mut().for_each(|l| l.fill(0.0));
        self.write = 0;
        self.snap = true;
    }

    fn process(
        &mut self,
        buffer: &mut Buffer<'_, '_>,
        context: &mut ProcessContext<'_>,
    ) -> ProcessStatus {
        if self.lines[0].is_empty() || buffer.channel_count() < 2 {
            return ProcessStatus::Error("not prepared for stereo");
        }
        let p = &self.params;
        self.clock.sync(&context.transport);
        let time_ms = if p.sync.value() {
            (p.note.value().seconds(self.clock.tempo()) * 1000.0).min(MAX_SECONDS * 1000.0) as f32
        } else {
            p.time.value()
        };
        if std::mem::take(&mut self.snap) {
            self.time.reset(time_ms);
            self.feedback.reset(p.feedback.value());
            self.mix.reset(p.mix.value());
        }
        self.time.set_target(time_ms);
        self.feedback.set_target(p.feedback.value());
        self.mix.set_target(p.mix.value());
        let ping_pong = self.params.ping_pong.value();
        let max_delay = (self.lines[0].len() - 2) as f32;
        let len = self.lines[0].len();

        for i in 0..buffer.frames() {
            let delay =
                (self.time.next_sample() * 0.001 * self.sample_rate as f32).clamp(1.0, max_delay);
            let (feedback, mix) = (self.feedback.next_sample(), self.mix.next_sample());
            let dry = [buffer.channel(0)[i], buffer.channel(1)[i]];
            let wet = [
                Self::read(&self.lines[0], self.write, delay),
                Self::read(&self.lines[1], self.write, delay),
            ];
            if ping_pong {
                // Input enters on the left; each echo crosses to the other side.
                self.lines[0][self.write] = (dry[0] + dry[1]) * 0.5 + wet[1] * feedback;
                self.lines[1][self.write] = wet[0] * feedback;
            } else {
                for c in 0..2 {
                    self.lines[c][self.write] = dry[c] + wet[c] * feedback;
                }
            }
            for c in 0..2 {
                buffer.channel_mut(c)[i] = dry[c] * (1.0 - mix) + wet[c] * mix;
            }
            self.write = (self.write + 1) % len;
        }
        ProcessStatus::Normal
    }

    /// Echoes fade below -60 dB after time × ln(0.001) / ln(feedback); use the
    /// longest possible case so hosts never cut a tail short.
    fn tail(&self) -> Tail {
        let echoes = (0.001f64).ln() / (0.95f64).ln();
        Tail::Samples((MAX_SECONDS * echoes * self.sample_rate) as u32)
    }

    #[cfg(not(feature = "vello"))]
    fn editor(&mut self) -> Option<Box<dyn Editor>> {
        Some(create_editor(
            (380, 250),
            self.params.clone(),
            |ui, params| {
                ui.horizontal(|ui| {
                    ui.heading("Ichos Delay");
                    undo_buttons(ui, &**params);
                });
                generic_ui(ui, &**params);
            },
        ))
    }

    /// A Vello editor (build with `--features vello`): knobs for time,
    /// feedback, mix and the synced note length. Labels and switches for
    /// ping-pong and sync come with the next widgets.
    #[cfg(feature = "vello")]
    fn editor(&mut self) -> Option<Box<dyn Editor>> {
        use ichos::vello::kurbo::{Affine, RoundedRect};
        use ichos::vello::peniko::{Color, Fill, Gradient};
        use ichos::vello::{Knob, KnobStyle, VelloEditor};

        let params = self.params.clone();
        Some(
            VelloEditor::new((460, 180), params, |ui, params| {
                let (w, h) = (ui.width(), ui.height());
                let panel = RoundedRect::new(10.0, 10.0, w - 10.0, h - 10.0, 14.0);
                let shade = Gradient::new_linear((0.0, 10.0), (0.0, h - 10.0)).with_stops([
                    Color::from_rgb8(0x2f, 0x3a, 0x44),
                    Color::from_rgb8(0x1d, 0x23, 0x29),
                ]);
                ui.scene()
                    .fill(Fill::NonZero, Affine::IDENTITY, &shade, None, &panel);

                let y = h / 2.0;
                let teal = KnobStyle {
                    fill: Color::from_rgb8(0x2c, 0xc4, 0xb0),
                    ..Default::default()
                };
                Knob::new(&params.time)
                    .radius(44.0)
                    .style(teal)
                    .show(ui, (w * 0.16, y));
                ui.knob(&params.feedback, (w * 0.39, y), 38.0);
                ui.knob(&params.mix, (w * 0.61, y), 38.0);
                Knob::new(&params.note)
                    .radius(26.0)
                    .style(teal)
                    .show(ui, (w * 0.84, y));
            })
            .boxed(),
        )
    }
}

ichos::clap::export_clap!(Delay);
ichos::vst3::export_vst3!(Delay);
ichos::lv2::export_lv2!(Delay);
