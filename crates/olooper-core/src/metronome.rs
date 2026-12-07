//! Device-independent four-beat metronome buffer.

use crate::audio::LoopBuffer;

pub fn metronome_buffer(sample_rate: u32, bpm: f32) -> Result<LoopBuffer, String> {
    if sample_rate == 0 || !bpm.is_finite() || !(30.0..=300.0).contains(&bpm) {
        return Err("metronome BPM must be between 30 and 300".to_string());
    }
    let beat_frames = (f64::from(sample_rate) * 60.0 / f64::from(bpm)).round() as usize;
    let bar_frames = beat_frames
        .checked_mul(4)
        .ok_or_else(|| "metronome buffer is too large".to_string())?;
    let max_bar_frames = sample_rate as usize * 8;
    if beat_frames == 0 || bar_frames > max_bar_frames {
        return Err("metronome buffer is outside supported limits".to_string());
    }
    let mut samples = vec![0i16; bar_frames * 2];
    let click_frames = ((sample_rate as usize * 32) / 1000).max(1).min(beat_frames);
    for beat in 0..4 {
        let frequency = if beat == 0 { 1_760.0 } else { 1_180.0 };
        let amplitude = if beat == 0 { 0.68 } else { 0.44 };
        for frame in 0..click_frames {
            let time = frame as f32 / sample_rate as f32;
            let envelope = (-(frame as f32) / (sample_rate as f32 * 0.009)).exp();
            let value = (time * frequency * std::f32::consts::TAU).sin()
                * envelope
                * amplitude
                * i16::MAX as f32;
            let sample = value as i16;
            let index = (beat * beat_frames + frame) * 2;
            samples[index] = sample;
            samples[index + 1] = sample;
        }
    }
    Ok(LoopBuffer {
        samples,
        channels: 2,
        rate: sample_rate,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn four_beats_can_be_generated_without_audio_hardware() {
        let buffer = metronome_buffer(44_100, 120.0).unwrap();
        assert_eq!(buffer.frames(), 88_200);
        assert_eq!(buffer.channels, 2);
        for beat in 0..4 {
            assert!(buffer.samples[beat * 44_100..beat * 44_100 + 2_000]
                .iter()
                .any(|sample| *sample != 0));
        }
        assert!(metronome_buffer(44_100, f32::NAN).is_err());
    }
}
