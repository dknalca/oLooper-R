use crate::audio::LoopBuffer;

/// Encode decoded mono/stereo audio to constant-bitrate 320 kbps MP3.
/// Common MP3 MPEG-1 sample rates are preserved; other supported PCM rates are
/// converted to 44.1 kHz before encoding.
pub fn wav_pcm_to_mp3_320(buffer: &LoopBuffer) -> Result<Vec<u8>, String> {
    if buffer.rate == 0 || buffer.frames() == 0 {
        return Err("WAV contains no decodable audio".to_string());
    }
    if !matches!(buffer.channels, 1 | 2) {
        return Err("MP3 conversion supports mono or stereo WAV files".to_string());
    }

    let output_rate = if matches!(buffer.rate, 32_000 | 44_100 | 48_000) {
        buffer.rate
    } else {
        44_100
    };
    let samples: std::borrow::Cow<'_, [i16]> = if output_rate == buffer.rate {
        std::borrow::Cow::Borrowed(&buffer.samples)
    } else {
        let source =
            rodio::buffer::SamplesBuffer::new(buffer.channels, buffer.rate, buffer.samples.clone());
        std::borrow::Cow::Owned(
            rodio::source::UniformSourceIterator::<_, i16>::new(
                source,
                buffer.channels,
                output_rate,
            )
            .collect::<Vec<_>>(),
        )
    };
    if samples.is_empty() || !samples.len().is_multiple_of(buffer.channels as usize) {
        return Err("WAV could not be prepared for MP3 encoding".to_string());
    }

    let mut encoder = rusty_mp3::Mp3Encoder::new(rusty_mp3::Mp3EncoderConfig {
        bitrate_kbps: 320,
        vbr_quality: None,
    });
    encoder
        .push_pcm_s16(&samples, buffer.channels, output_rate)
        .map_err(|error| format!("cannot encode MP3 audio: {error}"))?;
    encoder.finish();

    let mut encoded = Vec::new();
    loop {
        match encoder.next_packet() {
            Ok(packet) => encoded.extend_from_slice(&packet),
            Err(rusty_mp3::Error::Eof) => break,
            Err(rusty_mp3::Error::Again) => {
                return Err("MP3 encoder needs more samples after flush".to_string());
            }
            Err(error) => return Err(format!("cannot finish MP3 encoding: {error}")),
        }
    }
    if encoded.is_empty() {
        return Err("MP3 encoder returned an empty file".to_string());
    }
    Ok(encoded)
}

#[cfg(test)]
mod tests {
    use super::*;
    use rodio::Source;

    #[test]
    fn encodes_and_resamples_without_a_frontend() {
        let buffer = LoopBuffer {
            samples: (0..22_050)
                .map(|frame| ((frame as f32 * 0.1).sin() * 12_000.0) as i16)
                .collect(),
            channels: 1,
            rate: 22_050,
        };
        let encoded = wav_pcm_to_mp3_320(&buffer).unwrap();
        let decoded = rodio::Decoder::new(std::io::Cursor::new(encoded)).unwrap();
        assert_eq!(decoded.channels(), 1);
        assert_eq!(decoded.sample_rate(), 44_100);
        assert!((39_000..=55_000).contains(&decoded.count()));
    }
}
