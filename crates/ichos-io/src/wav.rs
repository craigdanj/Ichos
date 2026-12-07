//! WAV reading and writing with no dependencies.

use crate::{IoError, Result};
use std::io::{Read, Seek, SeekFrom, Write};

/// How samples are stored in a file.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SampleFormat {
    /// 16-bit integer, with TPDF dither when writing.
    Int16,
    /// 24-bit integer.
    Int24,
    /// 32-bit float. Lossless for anything the engine produces.
    Float32,
}

impl SampleFormat {
    pub fn bits(self) -> u16 {
        match self {
            Self::Int16 => 16,
            Self::Int24 => 24,
            Self::Float32 => 32,
        }
    }
}

/// What's in a WAV file.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct WavSpec {
    pub sample_rate: u32,
    pub channels: u16,
    pub bits_per_sample: u16,
    pub float: bool,
}

const PCM: u16 = 1;
const FLOAT: u16 = 3;
const EXTENSIBLE: u16 = 0xFFFE;

/// Reads a WAV file into planar `f32`, scaled to `-1.0..=1.0`.
#[derive(Debug)]
pub struct WavReader;

impl WavReader {
    pub fn read(mut input: impl Read) -> Result<(WavSpec, Vec<Vec<f32>>)> {
        let mut bytes = Vec::new();
        input.read_to_end(&mut bytes)?;
        Self::parse(&bytes)
    }

    pub fn parse(bytes: &[u8]) -> Result<(WavSpec, Vec<Vec<f32>>)> {
        let bad = |m: &str| IoError::Malformed(m.into());
        if bytes.len() < 12 || &bytes[0..4] != b"RIFF" || &bytes[8..12] != b"WAVE" {
            return Err(IoError::Unsupported("not a RIFF/WAVE file".into()));
        }
        let u16_at = |i: usize| u16::from_le_bytes([bytes[i], bytes[i + 1]]);
        let u32_at =
            |i: usize| u32::from_le_bytes([bytes[i], bytes[i + 1], bytes[i + 2], bytes[i + 3]]);

        let mut pos = 12;
        let mut spec = None;
        let mut data = None;
        while pos + 8 <= bytes.len() {
            let id = &bytes[pos..pos + 4];
            let len = u32_at(pos + 4) as usize;
            let body = pos + 8;
            let end = body
                .checked_add(len)
                .ok_or_else(|| bad("chunk size overflow"))?;
            match id {
                b"fmt " => {
                    if len < 16 || end > bytes.len() {
                        return Err(bad("short fmt chunk"));
                    }
                    let mut tag = u16_at(body);
                    let channels = u16_at(body + 2);
                    let sample_rate = u32_at(body + 4);
                    let bits = u16_at(body + 14);
                    if tag == EXTENSIBLE {
                        if len < 40 {
                            return Err(bad("short extensible fmt chunk"));
                        }
                        tag = u16_at(body + 24); // first two bytes of the sub-format GUID
                    }
                    let float = match (tag, bits) {
                        (PCM, 8 | 16 | 24 | 32) => false,
                        (FLOAT, 32 | 64) => true,
                        _ => {
                            return Err(IoError::Unsupported(format!(
                                "WAV format {tag} with {bits}-bit samples"
                            )));
                        }
                    };
                    if channels == 0 || sample_rate == 0 {
                        return Err(bad("zero channels or sample rate"));
                    }
                    spec = Some(WavSpec {
                        sample_rate,
                        channels,
                        bits_per_sample: bits,
                        float,
                    });
                }
                b"data" => {
                    // Some writers leave the size at 0 or too large when streaming; clamp.
                    let end = if len == 0 || end > bytes.len() {
                        bytes.len()
                    } else {
                        end
                    };
                    data = Some(&bytes[body..end]);
                }
                _ => {}
            }
            pos = end + (len & 1); // chunks are padded to even sizes
        }
        let spec = spec.ok_or_else(|| bad("no fmt chunk"))?;
        let data = data.ok_or_else(|| bad("no data chunk"))?;
        Ok((spec, decode(spec, data)))
    }
}

fn decode(spec: WavSpec, data: &[u8]) -> Vec<Vec<f32>> {
    let channels = spec.channels as usize;
    let width = spec.bits_per_sample as usize / 8;
    let frames = data.len() / (width * channels);
    let mut out = vec![Vec::with_capacity(frames); channels];
    for frame in data.chunks_exact(width * channels).take(frames) {
        for (c, s) in frame.chunks_exact(width).enumerate() {
            let v = match (spec.float, width) {
                (false, 1) => (s[0] as f32 - 128.0) / 128.0,
                (false, 2) => i16::from_le_bytes([s[0], s[1]]) as f32 / 32_768.0,
                (false, 3) => (i32::from_le_bytes([0, s[0], s[1], s[2]]) >> 8) as f32 / 8_388_608.0,
                (false, 4) => i32::from_le_bytes([s[0], s[1], s[2], s[3]]) as f32 / 2_147_483_648.0,
                (true, 4) => f32::from_le_bytes([s[0], s[1], s[2], s[3]]),
                (true, 8) => f64::from_le_bytes(s.try_into().unwrap_or([0; 8])) as f32,
                _ => 0.0,
            };
            out[c].push(if v.is_finite() { v } else { 0.0 });
        }
    }
    out
}

/// Streams interleaved samples into a WAV file. Call [`WavWriter::finish`] to
/// fix up the header; until then the sizes in it are placeholders.
#[derive(Debug)]
pub struct WavWriter<W: Write + Seek> {
    out: W,
    format: SampleFormat,
    channels: u16,
    data_bytes: u64,
    dither: u32,
}

/// Size of the header we write; the data chunk starts right after it.
const HEADER_LEN: u64 = 68;

impl<W: Write + Seek> WavWriter<W> {
    pub fn new(mut out: W, sample_rate: u32, channels: u16, format: SampleFormat) -> Result<Self> {
        if channels == 0 || sample_rate == 0 {
            return Err(IoError::Unsupported("zero channels or sample rate".into()));
        }
        write_header(&mut out, sample_rate, channels, format, 0)?;
        Ok(Self {
            out,
            format,
            channels,
            data_bytes: 0,
            dither: 0x1234_5678,
        })
    }

    pub fn channels(&self) -> u16 {
        self.channels
    }

    /// Writes interleaved samples. The length should be a multiple of the channel count.
    pub fn write_interleaved(&mut self, samples: &[f32]) -> Result<()> {
        let mut buf = Vec::with_capacity(samples.len() * 4);
        for &s in samples {
            let s = if s.is_finite() { s } else { 0.0 };
            match self.format {
                SampleFormat::Int16 => {
                    // TPDF dither: the sum of two uniform values, ±1 LSB.
                    let d = (self.rand() - self.rand()) / 32_768.0;
                    let v = ((s + d) * 32_767.0).round().clamp(-32_768.0, 32_767.0) as i16;
                    buf.extend_from_slice(&v.to_le_bytes());
                }
                SampleFormat::Int24 => {
                    let v = (s * 8_388_607.0).round().clamp(-8_388_608.0, 8_388_607.0) as i32;
                    buf.extend_from_slice(&v.to_le_bytes()[..3]);
                }
                SampleFormat::Float32 => buf.extend_from_slice(&s.to_le_bytes()),
            }
        }
        self.out.write_all(&buf)?;
        self.data_bytes += buf.len() as u64;
        Ok(())
    }

    /// Writes planar channels (all the same length).
    pub fn write_planar(&mut self, channels: &[&[f32]]) -> Result<()> {
        let frames = channels.first().map_or(0, |c| c.len());
        let mut interleaved = Vec::with_capacity(frames * channels.len());
        for i in 0..frames {
            interleaved.extend(channels.iter().map(|c| c.get(i).copied().unwrap_or(0.0)));
        }
        self.write_interleaved(&interleaved)
    }

    fn rand(&mut self) -> f32 {
        // xorshift32: cheap, good enough for dither.
        let mut x = self.dither;
        x ^= x << 13;
        x ^= x >> 17;
        x ^= x << 5;
        self.dither = x;
        x as f32 / u32::MAX as f32
    }

    /// Pads the data chunk, writes the real sizes and returns the writer.
    pub fn finish(mut self) -> Result<W> {
        if self.data_bytes & 1 == 1 {
            self.out.write_all(&[0])?;
        }
        let riff_len =
            (HEADER_LEN - 8 + self.data_bytes + (self.data_bytes & 1)).min(u32::MAX as u64) as u32;
        self.out.seek(SeekFrom::Start(4))?;
        self.out.write_all(&riff_len.to_le_bytes())?;
        self.out.seek(SeekFrom::Start(HEADER_LEN - 4))?;
        self.out
            .write_all(&(self.data_bytes.min(u32::MAX as u64) as u32).to_le_bytes())?;
        self.out.seek(SeekFrom::End(0))?;
        self.out.flush()?;
        Ok(self.out)
    }
}

/// RIFF header with a WAVE_FORMAT_EXTENSIBLE fmt chunk (what modern tools
/// expect for 24-bit, float and multichannel files).
fn write_header(
    out: &mut impl Write,
    sample_rate: u32,
    channels: u16,
    format: SampleFormat,
    data_len: u32,
) -> Result<()> {
    let bits = format.bits();
    let block_align = channels * bits / 8;
    let sub_format: u16 = if format == SampleFormat::Float32 {
        FLOAT
    } else {
        PCM
    };
    let channel_mask: u32 = match channels {
        1 => 0x4,
        2 => 0x3,
        n if n <= 18 => (1u32 << n) - 1,
        _ => 0,
    };
    let mut h = Vec::with_capacity(HEADER_LEN as usize);
    h.extend_from_slice(b"RIFF");
    h.extend_from_slice(&(HEADER_LEN as u32 - 8 + data_len).to_le_bytes());
    h.extend_from_slice(b"WAVEfmt ");
    h.extend_from_slice(&40u32.to_le_bytes());
    h.extend_from_slice(&EXTENSIBLE.to_le_bytes());
    h.extend_from_slice(&channels.to_le_bytes());
    h.extend_from_slice(&sample_rate.to_le_bytes());
    h.extend_from_slice(&(sample_rate * block_align as u32).to_le_bytes());
    h.extend_from_slice(&block_align.to_le_bytes());
    h.extend_from_slice(&bits.to_le_bytes());
    h.extend_from_slice(&22u16.to_le_bytes()); // extension size
    h.extend_from_slice(&bits.to_le_bytes()); // valid bits
    h.extend_from_slice(&channel_mask.to_le_bytes());
    h.extend_from_slice(&sub_format.to_le_bytes());
    h.extend_from_slice(&[
        0x00, 0x00, 0x00, 0x00, 0x10, 0x00, 0x80, 0x00, 0x00, 0xAA, 0x00, 0x38, 0x9B, 0x71,
    ]);
    h.extend_from_slice(b"data");
    h.extend_from_slice(&data_len.to_le_bytes());
    debug_assert_eq!(h.len() as u64, HEADER_LEN);
    out.write_all(&h)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Cursor;

    fn round_trip(format: SampleFormat) -> (WavSpec, Vec<Vec<f32>>) {
        let left: Vec<f32> = (0..1000).map(|i| (i as f32 * 0.01).sin() * 0.8).collect();
        let right: Vec<f32> = left.iter().map(|s| -s).collect();
        let mut w = WavWriter::new(Cursor::new(Vec::new()), 44_100, 2, format).unwrap();
        w.write_planar(&[&left[..600], &right[..600]]).unwrap();
        w.write_planar(&[&left[600..], &right[600..]]).unwrap();
        let bytes = w.finish().unwrap().into_inner();
        let (spec, data) = WavReader::parse(&bytes).unwrap();
        let tolerance = match format {
            SampleFormat::Int16 => 3.0 / 32_768.0, // dither (±1 LSB) + rounding + scale
            SampleFormat::Int24 => 1.0 / 8_000_000.0,
            SampleFormat::Float32 => 0.0,
        };
        for (a, b) in left.iter().zip(&data[0]) {
            assert!((a - b).abs() <= tolerance, "{format:?}: {a} vs {b}");
        }
        for (a, b) in right.iter().zip(&data[1]) {
            assert!((a - b).abs() <= tolerance);
        }
        (spec, data)
    }

    #[test]
    fn all_formats_round_trip() {
        let (spec, data) = round_trip(SampleFormat::Int16);
        assert_eq!(
            (
                spec.sample_rate,
                spec.channels,
                spec.bits_per_sample,
                spec.float
            ),
            (44_100, 2, 16, false)
        );
        assert_eq!(data[0].len(), 1000);
        assert!(round_trip(SampleFormat::Int24).0.bits_per_sample == 24);
        assert!(round_trip(SampleFormat::Float32).0.float);
    }

    #[test]
    fn reads_plain_pcm_and_odd_chunks() {
        // A minimal 8-bit mono file with an odd-sized LIST chunk before data.
        let mut f = Vec::new();
        f.extend_from_slice(b"RIFF\0\0\0\0WAVEfmt ");
        f.extend_from_slice(&16u32.to_le_bytes());
        f.extend_from_slice(&[1, 0, 1, 0]);
        f.extend_from_slice(&8000u32.to_le_bytes());
        f.extend_from_slice(&8000u32.to_le_bytes());
        f.extend_from_slice(&[1, 0, 8, 0]);
        f.extend_from_slice(b"LIST");
        f.extend_from_slice(&3u32.to_le_bytes());
        f.extend_from_slice(&[1, 2, 3, 0]); // 3 bytes + pad
        f.extend_from_slice(b"data");
        f.extend_from_slice(&3u32.to_le_bytes());
        f.extend_from_slice(&[128, 255, 0]);
        let (spec, data) = WavReader::parse(&f).unwrap();
        assert_eq!(spec.bits_per_sample, 8);
        assert_eq!(data[0], vec![0.0, 127.0 / 128.0, -1.0]);
    }

    #[test]
    fn rejects_garbage() {
        assert!(matches!(
            WavReader::parse(b"hello"),
            Err(IoError::Unsupported(_))
        ));
        assert!(matches!(
            WavReader::parse(b"RIFF\0\0\0\0WAVEdata\0\0\0\0"),
            Err(IoError::Malformed(_))
        ));
        let mut huge = b"RIFF\0\0\0\0WAVEfmt ".to_vec();
        huge.extend_from_slice(&u32::MAX.to_le_bytes());
        assert!(WavReader::parse(&huge).is_err());
    }
}
