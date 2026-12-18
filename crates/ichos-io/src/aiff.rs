//! AIFF and AIFF-C: 8- to 32-bit PCM (big- or little-endian) and 32/64-bit
//! float. Compressed AIFF-C (IMA, µ-law, …) is refused.

use crate::{AudioData, IoError, Result};

fn be_u16(b: &[u8]) -> u16 {
    u16::from_be_bytes([b[0], b[1]])
}

fn be_u32(b: &[u8]) -> u32 {
    u32::from_be_bytes([b[0], b[1], b[2], b[3]])
}

/// An 80-bit IEEE extended float, as AIFF stores the sample rate.
fn extended(b: &[u8]) -> f64 {
    let exp = (be_u16(&b[0..2]) & 0x7FFF) as i32;
    let sign = if b[0] & 0x80 != 0 { -1.0 } else { 1.0 };
    let mantissa = u64::from_be_bytes([b[2], b[3], b[4], b[5], b[6], b[7], b[8], b[9]]);
    if exp == 0 && mantissa == 0 {
        return 0.0;
    }
    sign * mantissa as f64 * 2f64.powi(exp - 16383 - 63)
}

/// How the sample data is stored.
#[derive(Debug, Clone, Copy, PartialEq)]
enum Encoding {
    /// Two's complement integers, big-endian (`NONE`, `twos`) or little (`sowt`).
    Int {
        little: bool,
    },
    Float32,
    Float64,
}

fn malformed(m: &str) -> IoError {
    IoError::Malformed(format!("AIFF: {m}"))
}

pub(crate) fn decode(bytes: &[u8]) -> Result<AudioData> {
    if bytes.len() < 12 || &bytes[0..4] != b"FORM" {
        return Err(malformed("no FORM header"));
    }
    let aifc = match &bytes[8..12] {
        b"AIFF" => false,
        b"AIFC" => true,
        _ => return Err(malformed("not AIFF or AIFF-C")),
    };
    let mut comm: Option<(usize, usize, usize, f64, Encoding)> = None;
    let mut ssnd: Option<&[u8]> = None;
    let mut at = 12;
    while at + 8 <= bytes.len() {
        let id = &bytes[at..at + 4];
        let size = be_u32(&bytes[at + 4..at + 8]) as usize;
        let body = &bytes[at + 8..at.saturating_add(8).saturating_add(size).min(bytes.len())];
        match id {
            b"COMM" if body.len() >= 18 => {
                let encoding = if aifc && body.len() >= 22 {
                    match &body[18..22] {
                        b"NONE" | b"twos" => Encoding::Int { little: false },
                        b"sowt" => Encoding::Int { little: true },
                        b"fl32" | b"FL32" => Encoding::Float32,
                        b"fl64" | b"FL64" => Encoding::Float64,
                        other => {
                            return Err(IoError::Unsupported(format!(
                                "compressed AIFF-C ({})",
                                String::from_utf8_lossy(other)
                            )));
                        }
                    }
                } else {
                    Encoding::Int { little: false }
                };
                comm = Some((
                    be_u16(&body[0..2]) as usize,
                    be_u32(&body[2..6]) as usize,
                    be_u16(&body[6..8]) as usize,
                    extended(&body[8..18]),
                    encoding,
                ));
            }
            b"SSND" if body.len() >= 8 => {
                let offset = be_u32(&body[0..4]) as usize;
                ssnd = Some(&body[8usize.saturating_add(offset).min(body.len())..]);
            }
            _ => {}
        }
        // chunks are padded to an even length
        at = at
            .saturating_add(8)
            .saturating_add(size)
            .saturating_add(size & 1);
    }
    let (channels, frames, bits, rate, encoding) =
        comm.ok_or_else(|| malformed("no COMM chunk"))?;
    let data = ssnd.unwrap_or(&[]);
    let width = match encoding {
        Encoding::Float32 => 4,
        Encoding::Float64 => 8,
        Encoding::Int { .. } if (1..=32).contains(&bits) => bits.div_ceil(8),
        Encoding::Int { .. } => {
            return Err(IoError::Unsupported(format!("{bits}-bit AIFF")));
        }
    };
    if channels == 0 {
        return Err(malformed("no channels"));
    }
    if !(rate.is_finite() && rate >= 1.0) {
        return Err(malformed("bad sample rate"));
    }
    // a truncated file plays what's there
    let frames = frames.min(data.len() / (width * channels));
    // integers are left-justified in their bytes: scale by the container
    let scale = 1.0 / (1u64 << (width * 8 - 1)) as f32;
    let mut out = vec![Vec::with_capacity(frames); channels];
    for f in 0..frames {
        for (c, ch) in out.iter_mut().enumerate() {
            let p = (f * channels + c) * width;
            let s = &data[p..p + width];
            ch.push(match encoding {
                Encoding::Int { little } => {
                    let mut v: i32 = 0;
                    let mut push = |b: u8| v = (v << 8) | b as i32;
                    if little {
                        s.iter().rev().for_each(|&b| push(b));
                    } else {
                        s.iter().for_each(|&b| push(b));
                    }
                    // sign-extend from the container's top bit
                    let shift = 32 - 8 * width as u32;
                    ((v << shift) >> shift) as f32 * scale
                }
                Encoding::Float32 => f32::from_be_bytes([s[0], s[1], s[2], s[3]]),
                Encoding::Float64 => {
                    f64::from_be_bytes([s[0], s[1], s[2], s[3], s[4], s[5], s[6], s[7]]) as f32
                }
            });
        }
    }
    Ok(AudioData {
        sample_rate: rate.round() as u32,
        channels: out,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 44100 Hz as an 80-bit extended float.
    const RATE: [u8; 10] = [0x40, 0x0E, 0xAC, 0x44, 0, 0, 0, 0, 0, 0];

    fn file(kind: &[u8; 4], comm: &[u8], ssnd: &[u8]) -> Vec<u8> {
        let mut f = b"FORM\0\0\0\0".to_vec();
        f.extend_from_slice(kind);
        f.extend_from_slice(b"COMM");
        f.extend_from_slice(&(comm.len() as u32).to_be_bytes());
        f.extend_from_slice(comm);
        if comm.len() % 2 == 1 {
            f.push(0);
        }
        f.extend_from_slice(b"SSND");
        f.extend_from_slice(&(ssnd.len() as u32 + 8).to_be_bytes());
        f.extend_from_slice(&[0; 8]);
        f.extend_from_slice(ssnd);
        f
    }

    fn comm(channels: u16, frames: u32, bits: u16, compression: Option<&[u8; 4]>) -> Vec<u8> {
        let mut c = channels.to_be_bytes().to_vec();
        c.extend_from_slice(&frames.to_be_bytes());
        c.extend_from_slice(&bits.to_be_bytes());
        c.extend_from_slice(&RATE);
        if let Some(k) = compression {
            c.extend_from_slice(k);
            c.extend_from_slice(&[0, 0]); // empty pascal-string name
        }
        c
    }

    #[test]
    fn reads_16_bit_stereo() {
        let a = decode(&file(
            b"AIFF",
            &comm(2, 2, 16, None),
            &[0x40, 0x00, 0xC0, 0x00, 0x00, 0x01, 0xFF, 0xFF],
        ))
        .unwrap();
        assert_eq!(a.sample_rate, 44_100);
        assert_eq!(a.channels[0], vec![0.5, 1.0 / 32768.0]);
        assert_eq!(a.channels[1], vec![-0.5, -1.0 / 32768.0]);
    }

    #[test]
    fn reads_24_bit_and_little_endian_aifc() {
        let a = decode(&file(
            b"AIFF",
            &comm(1, 2, 24, None),
            &[0x80, 0, 0, 0x40, 0, 0],
        ))
        .unwrap();
        assert_eq!(a.channels[0], vec![-1.0, 0.5]);
        let a = decode(&file(
            b"AIFC",
            &comm(1, 2, 16, Some(b"sowt")),
            &[0x00, 0x40, 0x00, 0xC0],
        ))
        .unwrap();
        assert_eq!(a.channels[0], vec![0.5, -0.5]);
    }

    #[test]
    fn reads_float_aifc() {
        let mut data = 0.25f32.to_be_bytes().to_vec();
        data.extend_from_slice(&(-1.0f32).to_be_bytes());
        let a = decode(&file(b"AIFC", &comm(1, 2, 32, Some(b"fl32")), &data)).unwrap();
        assert_eq!(a.channels[0], vec![0.25, -1.0]);
    }

    #[test]
    fn refuses_compressed_and_broken_files() {
        let ima = file(b"AIFC", &comm(1, 2, 16, Some(b"ima4")), &[0; 4]);
        assert!(matches!(decode(&ima), Err(IoError::Unsupported(_))));
        assert!(decode(b"FORM\0\0\0\0WAVE").is_err());
        let mut no_comm = b"FORM\0\0\0\0AIFF".to_vec();
        no_comm.extend_from_slice(b"SSND\0\0\0\x08\0\0\0\0\0\0\0\0");
        assert!(decode(&no_comm).is_err());
        // a chunk claiming to run past the end doesn't panic
        let mut huge = file(b"AIFF", &comm(1, 1000, 16, None), &[0, 1]);
        huge.extend_from_slice(b"JUNK\xFF\xFF\xFF\xFF");
        assert_eq!(decode(&huge).unwrap().frames(), 1);
    }
}
