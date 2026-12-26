use crate::engine::Engine;
use crate::{StandaloneError, fail};
use cpal::traits::{DeviceTrait, HostTrait};
use cpal::{Device, FromSample, Host, SampleFormat, SizedSample, Stream, StreamConfig};
use ichos_core::Plugin;

pub(crate) fn print_devices(host: &Host) {
    let default_out = host.default_output_device().map(|d| d.to_string());
    let default_in = host.default_input_device().map(|d| d.to_string());
    println!("Audio host: {:?}", host.id());
    for (label, devices, default) in [
        (
            "Outputs",
            host.output_devices().map(|d| d.collect::<Vec<_>>()),
            default_out,
        ),
        (
            "Inputs",
            host.input_devices().map(|d| d.collect::<Vec<_>>()),
            default_in,
        ),
    ] {
        println!("{label}:");
        match devices {
            Ok(devices) if !devices.is_empty() => {
                for d in devices {
                    let name = d.to_string();
                    let mark = if Some(&name) == default.as_ref() {
                        " (default)"
                    } else {
                        ""
                    };
                    println!("  {name}{mark}");
                }
            }
            Ok(_) => println!("  (none)"),
            Err(e) => println!("  error: {e}"),
        }
    }
}

fn find(devices: impl Iterator<Item = Device>, name: &str) -> Option<Device> {
    let wanted = name.to_lowercase();
    devices
        .into_iter()
        .find(|d| d.to_string().to_lowercase().contains(&wanted))
}

pub(crate) fn output_device(host: &Host, name: Option<&str>) -> Result<Device, StandaloneError> {
    match name {
        Some(name) => host
            .output_devices()
            .ok()
            .and_then(|d| find(d, name))
            .ok_or_else(|| {
                fail(format!(
                    "no output device matching {name:?} (try --list-devices)"
                ))
            }),
        None => host
            .default_output_device()
            .ok_or_else(|| fail("no audio output device found")),
    }
}

/// Something that fills interleaved device buffers on the audio thread.
pub(crate) trait Render: Send + 'static {
    fn render<T: SizedSample + FromSample<f32>>(&mut self, out: &mut [T], channels: usize);

    /// How long until the sound of the next `render` is heard.
    fn set_latency(&mut self, _latency: std::time::Duration) {}
}

impl<P: Plugin> Render for Engine<P> {
    fn render<T: SizedSample + FromSample<f32>>(&mut self, out: &mut [T], channels: usize) {
        Engine::render(self, out, channels);
    }

    fn set_latency(&mut self, latency: std::time::Duration) {
        Engine::set_latency(self, latency);
    }
}

pub(crate) fn build_output_stream<R: Render>(
    device: &Device,
    config: &StreamConfig,
    format: SampleFormat,
    engine: R,
) -> Result<Stream, StandaloneError> {
    match format {
        SampleFormat::F32 => output_stream::<f32, R>(device, config, engine),
        SampleFormat::F64 => output_stream::<f64, R>(device, config, engine),
        SampleFormat::I16 => output_stream::<i16, R>(device, config, engine),
        SampleFormat::I32 => output_stream::<i32, R>(device, config, engine),
        SampleFormat::U16 => output_stream::<u16, R>(device, config, engine),
        other => Err(fail(format!("unsupported output sample format {other:?}"))),
    }
}

/// Every output device's name, default first.
pub(crate) fn output_names(host: &Host) -> Vec<String> {
    let default = host.default_output_device().map(|d| d.to_string());
    let mut names: Vec<String> = host
        .output_devices()
        .map(|d| d.map(|d| d.to_string()).collect())
        .unwrap_or_default();
    if let Some(default) = default {
        if let Some(i) = names.iter().position(|n| *n == default) {
            let d = names.remove(i);
            names.insert(0, d);
        }
    }
    names
}

fn output_stream<T, R>(
    device: &Device,
    config: &StreamConfig,
    mut engine: R,
) -> Result<Stream, StandaloneError>
where
    T: SizedSample + FromSample<f32>,
    R: Render,
{
    let channels = config.channels as usize;
    device
        .build_output_stream::<T, _, _>(
            *config,
            move |data: &mut [T], info: &cpal::OutputCallbackInfo| {
                let at = info.timestamp();
                engine.set_latency(at.playback.duration_since(at.callback));
                engine.render(data, channels);
            },
            |e| eprintln!("audio output error: {e}"),
            None,
        )
        .map_err(|e| fail(format!("couldn't open {device}: {e}")))
}

/// Interleaved input audio, plus the stream that keeps it flowing.
pub(crate) struct Input {
    pub stream: Stream,
    pub audio: InputAudio,
}

/// The audio-thread end of the input ring buffer.
pub(crate) struct InputAudio {
    pub samples: rtrb::Consumer<f32>,
    pub channels: usize,
}

pub(crate) fn open_input(
    host: &Host,
    name: Option<&str>,
    sample_rate: u32,
) -> Result<Input, StandaloneError> {
    let device = match name {
        Some(name) => host
            .input_devices()
            .ok()
            .and_then(|d| find(d, name))
            .ok_or_else(|| fail(format!("no input device matching {name:?}")))?,
        None => host
            .default_input_device()
            .ok_or_else(|| fail("no input device found"))?,
    };
    let supported = device
        .default_input_config()
        .map_err(|e| fail(format!("{device}: {e}")))?;
    let mut config = supported.config();
    // Input and output must run at the same rate; there is no resampler yet.
    config.sample_rate = sample_rate;
    let channels = config.channels as usize;
    // A quarter-second of headroom. The engine keeps the backlog small.
    let (tx, rx) = rtrb::RingBuffer::new(sample_rate as usize / 4 * channels);
    let stream = match supported.sample_format() {
        SampleFormat::F32 => input_stream::<f32>(&device, &config, tx),
        SampleFormat::I16 => input_stream::<i16>(&device, &config, tx),
        SampleFormat::I32 => input_stream::<i32>(&device, &config, tx),
        SampleFormat::U16 => input_stream::<u16>(&device, &config, tx),
        other => Err(fail(format!("unsupported input sample format {other:?}"))),
    }?;
    cpal::traits::StreamTrait::play(&stream)
        .map_err(|e| fail(format!("couldn't start input: {e}")))?;
    Ok(Input {
        stream,
        audio: InputAudio {
            samples: rx,
            channels,
        },
    })
}

fn input_stream<T>(
    device: &Device,
    config: &StreamConfig,
    mut tx: rtrb::Producer<f32>,
) -> Result<Stream, StandaloneError>
where
    T: SizedSample,
    f32: FromSample<T>,
{
    device
        .build_input_stream::<T, _, _>(
            *config,
            move |data: &[T], _| {
                for &s in data {
                    if tx.push(s.to_sample::<f32>()).is_err() {
                        break; // full: the output side has stalled, drop the rest
                    }
                }
            },
            |e| eprintln!("audio input error: {e}"),
            None,
        )
        .map_err(|e| {
            fail(format!(
                "couldn't open input {device} at {} Hz: {e}",
                config.sample_rate
            ))
        })
}
