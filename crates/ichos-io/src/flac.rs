use crate::{AudioData, IoError, Result};

pub(crate) fn decode(bytes: &[u8]) -> Result<AudioData> {
    let mut reader = claxon::FlacReader::new(std::io::Cursor::new(bytes))
        .map_err(|e| IoError::Malformed(e.to_string()))?;
    let info = reader.streaminfo();
    let channels = info.channels as usize;
    let scale = 1.0 / (1u64 << (info.bits_per_sample - 1)) as f32;
    let mut out = vec![Vec::with_capacity(info.samples.unwrap_or(0) as usize); channels];
    for (i, sample) in reader.samples().enumerate() {
        let s = sample.map_err(|e| IoError::Malformed(e.to_string()))?;
        out[i % channels].push(s as f32 * scale);
    }
    Ok(AudioData {
        sample_rate: info.sample_rate,
        channels: out,
    })
}

pub(crate) fn encode(audio: &AudioData, bits: u8) -> Result<Vec<u8>> {
    use flacenc::component::BitRepr;
    use flacenc::error::Verify;

    if !matches!(bits, 16 | 24) {
        return Err(IoError::Unsupported(format!(
            "{bits}-bit FLAC (use 16 or 24)"
        )));
    }
    let channels = audio.channels.len();
    let max = ((1i64 << (bits - 1)) - 1) as f32;
    let mut interleaved = Vec::with_capacity(audio.frames() * channels);
    for i in 0..audio.frames() {
        for c in &audio.channels {
            let s = c.get(i).copied().filter(|s| s.is_finite()).unwrap_or(0.0);
            interleaved.push((s * max).round().clamp(-max - 1.0, max) as i32);
        }
    }
    let config = flacenc::config::Encoder::default()
        .into_verified()
        .map_err(|(_, e)| IoError::Unsupported(format!("FLAC encoder config: {e:?}")))?;
    let source = flacenc::source::MemSource::from_samples(
        &interleaved,
        channels,
        bits as usize,
        audio.sample_rate as usize,
    );
    let stream = flacenc::encode_with_fixed_block_size(&config, source, config.block_size)
        .map_err(|e| IoError::Unsupported(format!("FLAC encode: {e:?}")))?;
    let mut sink = flacenc::bitsink::ByteSink::new();
    stream
        .write(&mut sink)
        .map_err(|e| IoError::Unsupported(format!("FLAC write: {e:?}")))?;
    Ok(sink.as_slice().to_vec())
}
