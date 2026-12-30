//! Bounded, cancellable audio decoding without an audio device.
use std::io::Cursor;

use rodio::{Decoder, Source as _};

use crate::audio::{LoopBuffer, MAX_DURATION_MINUTES, MAX_DURATION_MS};

/// Decode any supported audio bytes into interleaved PCM.
pub fn decode_bytes(data: &[u8]) -> Result<LoopBuffer, String> {
    crate::check_cancelled()?;
    let _work = crate::memory::work_guard();
    crate::check_cancelled()?;
    decode_buffer(data.to_vec())
}

/// Decode owned bytes without copying them.
pub fn decode_owned_bytes(data: Vec<u8>) -> Result<LoopBuffer, String> {
    crate::check_cancelled()?;
    let _work = crate::memory::work_guard();
    crate::check_cancelled()?;
    decode_buffer(data)
}

fn decode_buffer(data: Vec<u8>) -> Result<LoopBuffer, String> {
    // Rodio's MP4 adapter can panic on initialization seeks, so use
    // Symphonia directly for ISO BMFF.
    if data.get(4..8) == Some(b"ftyp") {
        return decode_packets(data, "m4a");
    }
    if data.starts_with(b"FORM") && matches!(data.get(8..12), Some(b"AIFF" | b"AIFC")) {
        return decode_packets(data, "aiff");
    }
    decode_owned(data)
}

/// Remove only bounded AAC encoder pre-roll/padding near-silence in place.
pub fn trim_aac_edge_silence(mut buffer: LoopBuffer) -> LoopBuffer {
    const WINDOW_MS: usize = 10;
    const MAX_PRIMING_MS: usize = 150;
    const SILENCE_PEAK: i32 = 64;

    let channels = buffer.channels.max(1) as usize;
    let rate = buffer.rate as usize;
    let frames = buffer.frames();
    if rate == 0 || frames == 0 {
        return buffer;
    }
    let window_frames = (rate.saturating_mul(WINDOW_MS) / 1000).max(1);
    let search_frames = (rate.saturating_mul(MAX_PRIMING_MS) / 1000).min(frames);
    let frame_has_audio = |frame: usize| {
        (0..channels)
            .any(|channel| (buffer.samples[frame * channels + channel] as i32).abs() > SILENCE_PEAK)
    };
    let leading_window = (0..search_frames)
        .step_by(window_frames)
        .find(|&start| (start..(start + window_frames).min(frames)).any(frame_has_audio));
    let trim_start = leading_window
        .and_then(|start| {
            (start..(start + window_frames).min(frames)).find(|&frame| frame_has_audio(frame))
        })
        .filter(|&start| start > 0)
        .unwrap_or(0);
    let trim_end = (0..search_frames)
        .step_by(window_frames)
        .find_map(|trimmed| {
            let end = frames - trimmed;
            let start = end
                .saturating_sub(window_frames)
                .max(frames - search_frames);
            (start..end)
                .rev()
                .find(|&frame| frame_has_audio(frame))
                .map(|frame| frame + 1)
        })
        .unwrap_or(frames);
    if trim_start == 0 && trim_end == frames || trim_end <= trim_start {
        return buffer;
    }
    let start_sample = trim_start * channels;
    let end_sample = trim_end * channels;
    buffer.samples.copy_within(start_sample..end_sample, 0);
    buffer.samples.truncate(end_sample - start_sample);
    buffer
}

fn decode_packets(data: Vec<u8>, extension: &str) -> Result<LoopBuffer, String> {
    use symphonia::core::{
        audio::SampleBuffer, codecs::DecoderOptions, errors::Error as SymphoniaError,
        formats::FormatOptions, io::MediaSourceStream, meta::MetadataOptions, probe::Hint,
    };

    let source = MediaSourceStream::new(Box::new(Cursor::new(data)), Default::default());
    let mut hint = Hint::new();
    hint.with_extension(extension);
    let format_options = FormatOptions {
        enable_gapless: true,
        ..FormatOptions::default()
    };
    let mut probed = symphonia::default::get_probe()
        .format(&hint, source, &format_options, &MetadataOptions::default())
        .map_err(|error| format!("cannot inspect {extension} audio: {error}"))?;
    let codecs = symphonia::default::get_codecs();
    let track = probed
        .format
        .tracks()
        .iter()
        .find(|track| codecs.get_codec(track.codec_params.codec).is_some())
        .ok_or_else(|| format!("{extension} has no supported audio track"))?;
    let is_aac = track.codec_params.codec == symphonia::core::codecs::CODEC_TYPE_AAC;
    let track_id = track.id;
    let mut decoder = codecs
        .make(&track.codec_params, &DecoderOptions::default())
        .map_err(|error| format!("cannot initialize {extension} decoder: {error}"))?;

    let mut samples = Vec::new();
    let mut scratch: Option<SampleBuffer<i16>> = None;
    let (mut channels, mut rate) = (0u16, 0u32);
    loop {
        crate::check_cancelled()?;
        let packet = match probed.format.next_packet() {
            Ok(packet) => packet,
            Err(SymphoniaError::IoError(e)) if e.kind() == std::io::ErrorKind::UnexpectedEof => {
                break
            }
            Err(error) => return Err(format!("cannot read {extension} packet: {error}")),
        };
        if packet.track_id() != track_id {
            continue;
        }
        let decoded = decoder
            .decode(&packet)
            .map_err(|error| format!("cannot decode {extension} packet: {error}"))?;
        if rate != 0
            && (decoded.spec().rate != rate || decoded.spec().channels.count() != channels as usize)
        {
            return Err("audio layout changed during decoding".into());
        }
        channels = decoded.spec().channels.count() as u16;
        rate = decoded.spec().rate;
        if channels == 0
            || channels > 8
            || rate == 0
            || rate > 192_000
            || decoded
                .capacity()
                .saturating_mul(channels as usize)
                .saturating_mul(2)
                > crate::memory::MAX_PCM_BYTES
        {
            return Err("decoded audio layout exceeds the resource limit".into());
        }
        let needed = decoded.frames() * channels as usize;
        if scratch
            .as_ref()
            .is_none_or(|buffer| buffer.capacity() < needed)
        {
            scratch = Some(SampleBuffer::new(
                decoded.capacity() as u64,
                *decoded.spec(),
            ));
        }
        let interleaved = scratch.as_mut().expect("scratch allocated for this packet");
        interleaved.copy_interleaved_ref(decoded);
        let decoded_samples = interleaved.samples();
        let channels = channels.max(1) as usize;
        let frame_count = decoded_samples.len() / channels;
        let trim_start = (packet.trim_start() as usize).min(frame_count);
        let trim_end = (packet.trim_end() as usize).min(frame_count - trim_start);
        let start_sample = trim_start * channels;
        let end_sample = (frame_count - trim_end) * channels;
        let max_samples =
            (MAX_DURATION_MS as u128 * rate as u128 / 1000).saturating_mul(channels as u128);
        if samples.len().saturating_add(end_sample - start_sample)
            > crate::memory::working_budget(crate::memory::MAX_PCM_BYTES) / 2
        {
            return Err("decoded audio exceeds the PCM memory budget".into());
        }
        if samples.len() as u128 + (end_sample - start_sample) as u128 > max_samples {
            return Err(format!(
                "track is over the {MAX_DURATION_MINUTES} min practice limit"
            ));
        }
        samples.extend_from_slice(&decoded_samples[start_sample..end_sample]);
    }
    if samples.is_empty() || channels == 0 || rate == 0 {
        return Err(format!(
            "{extension} stream contains no decodable audio frames"
        ));
    }
    let buffer = LoopBuffer {
        samples,
        channels,
        rate,
    };
    if buffer.duration_ms() > MAX_DURATION_MS {
        return Err(format!(
            "track is {} min, over the {MAX_DURATION_MINUTES} min practice limit",
            buffer.duration_ms() / 60_000
        ));
    }
    Ok(if is_aac {
        trim_aac_edge_silence(buffer)
    } else {
        buffer
    })
}

fn decode_owned(data: Vec<u8>) -> Result<LoopBuffer, String> {
    let dec = Decoder::new(Cursor::new(data)).map_err(|e| format!("cannot decode audio: {e}"))?;
    let (channels, rate) = (dec.channels(), dec.sample_rate());
    if channels == 0 || channels > 8 || rate == 0 || rate > 192_000 {
        return Err("decoded stream has no channels or rate".to_string());
    }
    let max_samples =
        (MAX_DURATION_MS as u128 * rate as u128 / 1000).saturating_mul(channels as u128) as usize;
    let pcm_budget = crate::memory::working_budget(crate::memory::MAX_PCM_BYTES) / 2;
    let sample_limit = max_samples.min(pcm_budget);
    let mut samples = Vec::new();
    for sample in dec.take(sample_limit.saturating_add(1)) {
        if samples.len() % 65536 == 0 {
            crate::check_cancelled()?;
        }
        samples.push(sample);
    }
    if samples.len() > max_samples {
        return Err(format!(
            "track is over the {MAX_DURATION_MINUTES} min practice limit"
        ));
    }
    if samples.len() > pcm_budget {
        return Err("decoded audio exceeds the PCM memory budget".into());
    }
    if samples.is_empty() {
        return Err("audio contains no decodable frames".into());
    }
    let buf = LoopBuffer {
        samples,
        channels,
        rate,
    };
    if buf.duration_ms() > MAX_DURATION_MS {
        return Err(format!(
            "track is {} min, over the {MAX_DURATION_MINUTES} min practice limit",
            buf.duration_ms() / 60_000
        ));
    }
    Ok(buf)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn wav() -> Vec<u8> {
        let samples = [1000i16, -1000, 123, -123];
        let mut bytes = Vec::new();
        bytes.extend_from_slice(b"RIFF");
        bytes.extend_from_slice(&(36u32 + samples.len() as u32 * 2).to_le_bytes());
        bytes.extend_from_slice(b"WAVEfmt ");
        bytes.extend_from_slice(&16u32.to_le_bytes());
        bytes.extend_from_slice(&1u16.to_le_bytes());
        bytes.extend_from_slice(&1u16.to_le_bytes());
        bytes.extend_from_slice(&44100u32.to_le_bytes());
        bytes.extend_from_slice(&88200u32.to_le_bytes());
        bytes.extend_from_slice(&2u16.to_le_bytes());
        bytes.extend_from_slice(&16u16.to_le_bytes());
        bytes.extend_from_slice(b"data");
        bytes.extend_from_slice(&(samples.len() as u32 * 2).to_le_bytes());
        for sample in samples {
            bytes.extend_from_slice(&sample.to_le_bytes());
        }
        bytes
    }

    #[test]
    fn decodes_owned_and_borrowed_wav_without_frontend() {
        let bytes = wav();
        let borrowed = decode_bytes(&bytes).unwrap();
        let owned = decode_owned_bytes(bytes).unwrap();
        assert_eq!(borrowed.samples, vec![1000, -1000, 123, -123]);
        assert_eq!(borrowed.samples, owned.samples);
        assert_eq!(owned.channels, 1);
        assert_eq!(owned.rate, 44100);
    }

    #[test]
    fn aiff_preserves_pcm_and_quiet_edges() {
        let mut bytes = b"FORM\0\0\0\x36AIFFCOMM\0\0\0\x12\0\x01\0\0\0\x04\0\x10\x40\x0e\xac\x44\0\0\0\0\0\0SSND\0\0\0\x10\0\0\0\0\0\0\0\0".to_vec();
        let pcm = [0i16, -1000, 1000, 0];
        for sample in pcm {
            bytes.extend_from_slice(&sample.to_be_bytes());
        }
        let decoded = decode_bytes(&bytes).unwrap();
        assert_eq!((decoded.rate, decoded.channels), (44100, 1));
        assert_eq!(decoded.samples, pcm);
        assert!(decode_bytes(&bytes[..22]).is_err());
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn apple_lossless_round_trip_preserves_multiple_packets() {
        let temp = tempfile::tempdir().unwrap();
        let input = temp.path().join("test.wav");
        let output = temp.path().join("test.m4a");
        let mut bytes = wav();
        let samples = bytes.split_off(44).repeat(3000);
        bytes[4..8].copy_from_slice(&(36 + samples.len() as u32).to_le_bytes());
        bytes[40..44].copy_from_slice(&(samples.len() as u32).to_le_bytes());
        bytes.extend(samples);
        std::fs::write(&input, &bytes).unwrap();
        assert!(std::process::Command::new("/usr/bin/afconvert")
            .args(["-f", "m4af", "-d", "alac"])
            .arg(input)
            .arg(&output)
            .status()
            .unwrap()
            .success());
        let decoded = decode_owned_bytes(std::fs::read(output).unwrap()).unwrap();
        assert_eq!(decoded.samples, decode_bytes(&bytes).unwrap().samples);
    }

    #[test]
    fn malformed_input_is_rejected_without_frontend() {
        assert!(decode_bytes(b"not audio").is_err());
        assert!(decode_owned_bytes(b"\0\0\0\x10ftyp".to_vec()).is_err());
    }
}
/// Apply SWF MP3 seek and sample-count metadata, preserving signed padding.
pub fn trim_mp3_buffer(
    buf: &crate::audio::LoopBuffer,
    seek_samples: i16,
    sample_count: u32,
) -> Option<crate::audio::LoopBuffer> {
    if seek_samples == 0 && sample_count == 0 {
        return None;
    }
    let total = buf.frames();
    let channels = buf.channels as usize;
    let start = seek_samples.max(0) as usize;
    let padding = (-(seek_samples as i32)).max(0) as usize;
    let padding = if sample_count > 0 {
        padding.min(sample_count as usize)
    } else {
        padding
    };
    let end = if sample_count > 0 {
        (start + (sample_count as usize).saturating_sub(padding)).min(total)
    } else {
        total
    };
    if start >= total || (end <= start && padding == 0) {
        return None;
    }
    let mut samples = vec![0; padding * channels];
    samples.extend_from_slice(&buf.samples[start * channels..end * channels]);
    Some(crate::audio::LoopBuffer {
        samples,
        channels: buf.channels,
        rate: buf.rate,
    })
}
