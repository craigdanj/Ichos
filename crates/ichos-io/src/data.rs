use crate::wav::{SampleFormat, WavReader, WavWriter};
use crate::{IoError, Result, resample};
use std::fs::File;
use std::io::BufWriter;
use std::path::Path;

/// Decoded audio: planar `f32` at a sample rate.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct AudioData {
    pub sample_rate: u32,
    /// One `Vec` per channel, all the same length.
    pub channels: Vec<Vec<f32>>,
}

impl AudioData {
    pub fn frames(&self) -> usize {
        self.channels.first().map_or(0, Vec::len)
    }

    pub fn duration_secs(&self) -> f64 {
        if self.sample_rate == 0 {
            0.0
        } else {
            self.frames() as f64 / self.sample_rate as f64
        }
    }

    /// A copy at `sample_rate`, using [`resample`]. Returns a clone if it's already there.
    pub fn resampled(&self, sample_rate: u32) -> Self {
        if sample_rate == self.sample_rate || self.sample_rate == 0 {
            return self.clone();
        }
        Self {
            sample_rate,
            channels: self
                .channels
                .iter()
                .map(|c| resample(c, self.sample_rate, sample_rate))
                .collect(),
        }
    }
}

/// File formats [`write_file`] can produce.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FileFormat {
    Wav(SampleFormat),
    /// 16- or 24-bit FLAC (feature `flac`).
    Flac {
        bits: u8,
    },
}

/// Reads a WAV, AIFF, FLAC or MP3 file (detected from its contents, not its name).
pub fn read_file(path: impl AsRef<Path>) -> Result<AudioData> {
    let bytes = std::fs::read(path.as_ref())?;
    if bytes.starts_with(b"RIFF") {
        let (spec, channels) = WavReader::parse(&bytes)?;
        return Ok(AudioData {
            sample_rate: spec.sample_rate,
            channels,
        });
    }
    if bytes.starts_with(b"FORM") {
        return crate::aiff::decode(&bytes);
    }
    if bytes.starts_with(b"fLaC") {
        #[cfg(feature = "flac")]
        return crate::flac::decode(&bytes);
        #[cfg(not(feature = "flac"))]
        return Err(IoError::Unsupported(
            "FLAC support is disabled (feature `flac`)".into(),
        ));
    }
    if crate::mp3::is_mp3(&bytes) {
        return crate::mp3::decode(&bytes);
    }
    Err(IoError::Unsupported(format!(
        "{}: not WAV, AIFF, FLAC or MP3",
        path.as_ref().display()
    )))
}

/// Below this, relative to the peak (-120 dB), an IR's tail is cut off.
const IR_FLOOR: f32 = 1e-6;

/// Reads an impulse response (WAV or FLAC) for convolution at `sample_rate`:
/// resampled if the file is at another rate, and with the inaudible tail
/// (below -120 dB of the peak) trimmed, since every sample of an IR costs CPU.
/// Hand the channels to `ichos_dsp::fx::Impulse::new`. Allocates: call off the
/// audio thread.
pub fn read_impulse_response(path: impl AsRef<Path>, sample_rate: u32) -> Result<AudioData> {
    let audio = read_file(path)?.resampled(sample_rate);
    Ok(audio.trimmed_tail(IR_FLOOR))
}

impl AudioData {
    /// A copy without the trailing frames whose every channel is below
    /// `floor` times the loudest sample. Keeps at least one frame.
    pub fn trimmed_tail(&self, floor: f32) -> Self {
        let peak = self
            .channels
            .iter()
            .flatten()
            .fold(0.0f32, |m, v| m.max(v.abs()));
        let limit = peak * floor;
        let end = (0..self.frames())
            .rev()
            .find(|&i| self.channels.iter().any(|c| c[i].abs() > limit))
            .map_or(1, |i| i + 1)
            .min(self.frames());
        Self {
            sample_rate: self.sample_rate,
            channels: self.channels.iter().map(|c| c[..end].to_vec()).collect(),
        }
    }
}

/// Writes `audio` to `path` in `format`, replacing any existing file.
pub fn write_file(path: impl AsRef<Path>, audio: &AudioData, format: FileFormat) -> Result<()> {
    let channels = audio.channels.len();
    if channels == 0 || channels > u16::MAX as usize {
        return Err(IoError::Unsupported("need at least one channel".into()));
    }
    match format {
        FileFormat::Wav(sample_format) => {
            let file = BufWriter::new(File::create(path)?);
            let mut writer =
                WavWriter::new(file, audio.sample_rate, channels as u16, sample_format)?;
            let refs: Vec<&[f32]> = audio.channels.iter().map(Vec::as_slice).collect();
            writer.write_planar(&refs)?;
            writer.finish()?;
            Ok(())
        }
        #[cfg(feature = "flac")]
        FileFormat::Flac { bits } => {
            let bytes = crate::flac::encode(audio, bits)?;
            std::fs::write(path, bytes)?;
            Ok(())
        }
        #[cfg(not(feature = "flac"))]
        FileFormat::Flac { .. } => Err(IoError::Unsupported(
            "FLAC support is disabled (feature `flac`)".into(),
        )),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn files_round_trip() {
        let dir = std::env::temp_dir().join(format!("ichos-io-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let audio = AudioData {
            sample_rate: 48_000,
            channels: vec![
                (0..4800).map(|i| (i as f32 * 0.05).sin() * 0.5).collect(),
                vec![0.25; 4800],
            ],
        };
        let wav = dir.join("a.wav");
        write_file(&wav, &audio, FileFormat::Wav(SampleFormat::Float32)).unwrap();
        assert_eq!(read_file(&wav).unwrap(), audio);

        #[cfg(feature = "flac")]
        {
            let flac = dir.join("a.flac");
            write_file(&flac, &audio, FileFormat::Flac { bits: 24 }).unwrap();
            let back = read_file(&flac).unwrap();
            assert_eq!(back.sample_rate, 48_000);
            assert_eq!(back.frames(), 4800);
            for (a, b) in audio.channels[0].iter().zip(&back.channels[0]) {
                assert!((a - b).abs() < 1e-6, "{a} vs {b}");
            }
        }

        std::fs::write(dir.join("x.txt"), "hello").unwrap();
        assert!(matches!(
            read_file(dir.join("x.txt")),
            Err(IoError::Unsupported(_))
        ));
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn impulse_responses_are_resampled_and_trimmed() {
        let dir = std::env::temp_dir().join(format!("ichos-ir-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        // 0.5 s of decay, then 0.5 s of near-silence on both channels
        let decay = |i: usize| (i as f32 * 0.3).sin() * (-(i as f32) / 2000.0).exp();
        let left: Vec<f32> = (0..44_100)
            .map(|i| if i < 22_050 { decay(i) } else { 1e-8 })
            .collect();
        let right: Vec<f32> = (0..44_100)
            .map(|i| if i < 11_025 { decay(i) * 0.5 } else { 0.0 })
            .collect();
        let audio = AudioData {
            sample_rate: 44_100,
            channels: vec![left, right],
        };
        let path = dir.join("ir.wav");
        write_file(&path, &audio, FileFormat::Wav(SampleFormat::Float32)).unwrap();

        let same_rate = read_impulse_response(&path, 44_100).unwrap();
        // the 1e-8 floor after the decay is below -120 dB of the peak, so it's cut
        assert_eq!(same_rate.frames(), 22_050);
        assert_eq!(same_rate.channels.len(), 2);

        let resampled = read_impulse_response(&path, 48_000).unwrap();
        assert_eq!(resampled.sample_rate, 48_000);
        assert!(
            (23_900..24_100).contains(&resampled.frames()),
            "{}",
            resampled.frames()
        );

        let silent = AudioData {
            sample_rate: 48_000,
            channels: vec![vec![0.0; 10]],
        };
        assert_eq!(silent.trimmed_tail(IR_FLOOR).frames(), 1);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn resampled_changes_length() {
        let audio = AudioData {
            sample_rate: 44_100,
            channels: vec![vec![0.0; 44_100]],
        };
        assert_eq!(audio.resampled(48_000).frames(), 48_000);
        assert_eq!(audio.resampled(44_100), audio);
    }
}
