//! Global autocorrelation BPM vote, migrated from the SoundTouch `BPMDetect`
//! algorithm description (local reference copy under `.dev/mixxx-bpm-reference/`;
//! independent implementation, no third-party code compiled into the crate).
//!
//! Pipeline: mono downmix + box-average decimation to ~1 kHz, amplitude
//! envelope with an adaptive RMS gate and exponential smoothing, then
//! autocorrelation restricted to lags of 29–200 BPM, bias removal and a
//! parabolic peak. Returns one global BPM plus a relative peak strength.

use crate::audio::LoopBuffer;

/// SoundTouch `MIN_BPM`: shortest lag considered (longest period).
const MIN_BPM: f64 = 29.0;
/// SoundTouch `MAX_BPM`: longest lag considered (shortest period).
const MAX_BPM: f64 = 200.0;
/// SoundTouch `avgdecay`: ~10 s sliding RMS time constant.
const RMS_DECAY: f64 = 0.99986;
/// SoundTouch envelope smoothing constant.
const ENVELOPE_DECAY: f64 = 0.7;
/// Longest analyzed slice, matching the other loop evidence.
const WINDOW_SECONDS: usize = 16;
const EPS: f64 = 1e-12;

/// Estimate a global tempo from the amplitude envelope. Returns
/// `(bpm, strength)` where strength is 0 for a flat envelope and approaches 1
/// for a dominant periodic peak. Bounded to three windows of at most 16 s.
pub(super) fn global_tempo(buf: &LoopBuffer, cancelled: &impl Fn() -> bool) -> Option<(f64, f64)> {
    let channels = usize::from(buf.channels);
    if channels == 0 || buf.rate == 0 {
        return None;
    }
    let frames = buf.frames();
    let decimate_by = (buf.rate / 1000).max(1) as usize;
    let slice_frames = (buf.rate as usize * WINDOW_SECONDS).min(frames);
    if slice_frames / decimate_by == 0 {
        return None;
    }
    if cancelled() {
        return None;
    }
    // Lag range in decimated samples, as in BPMDetect's constructor.
    let rate = u64::from(buf.rate);
    let decimated_rate = buf.rate as f64 / decimate_by as f64;
    let window_len = ((60 * rate) / (decimate_by as u64 * MIN_BPM as u64)).max(2) as usize;
    let window_start = ((60 * rate) / (decimate_by as u64 * MAX_BPM as u64)) as usize;
    let analysis_len = window_len.min(slice_frames / decimate_by);
    if analysis_len <= window_start + 2 {
        return None;
    }
    // Up to three windows of at most 16 s, as in the other evidence modules.
    let starts = if frames <= slice_frames {
        vec![0usize]
    } else {
        vec![0, (frames - slice_frames) / 2, frames - slice_frames]
    };
    let mut xcorr = vec![0.0f64; analysis_len];
    for start in starts {
        let rms_norm = 1.0 - RMS_DECAY;
        let mut rms_accu = 0.045 * 0.045 / rms_norm;
        let mut envelope_accu = 0.0;
        let mut envelope = Vec::with_capacity(slice_frames / decimate_by);
        let samples = &buf.samples[start * channels..(start + slice_frames) * channels];
        for (index, chunk) in samples.chunks_exact(decimate_by * channels).enumerate() {
            if index % 512 == 0 && cancelled() {
                return None;
            }
            let sample = chunk.iter().map(|&s| f64::from(s)).sum::<f64>()
                / (decimate_by * channels) as f64
                / 32768.0;
            let value = sample.abs();
            rms_accu = rms_accu * RMS_DECAY + value * value;
            let value = if value < 0.5 * (rms_accu * rms_norm).sqrt() {
                0.0
            } else {
                value
            };
            envelope_accu = envelope_accu * ENVELOPE_DECAY + value;
            envelope.push(envelope_accu * (1.0 - ENVELOPE_DECAY));
        }
        let length = envelope.len();
        let lag_hi = analysis_len.min(length);
        for lag in window_start..lag_hi {
            if lag % 64 == 0 && cancelled() {
                return None;
            }
            let mut sum = 0.0f64;
            for i in 0..(length - lag) {
                sum += envelope[i] * envelope[i + lag];
            }
            xcorr[lag] += sum;
        }
    }
    let range = &xcorr[window_start..analysis_len];
    let minimum = range.iter().copied().fold(f64::INFINITY, f64::min);
    if !minimum.is_finite() {
        return None;
    }
    // removeBias: subtract the minimum so only relative peaks remain.
    let biased: Vec<f64> = range.iter().map(|value| value - minimum).collect();
    let (peak_index, peak) = biased
        .iter()
        .enumerate()
        .max_by(|left, right| left.1.total_cmp(right.1))?;
    if *peak <= EPS {
        return None; // silence or a flat envelope carries no tempo
    }
    // Parabolic interpolation around the winning lag.
    let position = window_start as f64 + peak_index as f64;
    let refined = if peak_index > 0 && peak_index + 1 < biased.len() {
        position + super::peak_offset(biased[peak_index - 1], *peak, biased[peak_index + 1])
    } else {
        position
    };
    if refined <= 0.0 {
        return None;
    }
    let bpm = 60.0 * decimated_rate / refined;
    let mean = biased.iter().sum::<f64>() / biased.len() as f64;
    let strength = (1.0 - mean / (peak + EPS)).clamp(0.0, 1.0);
    Some((bpm, strength))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn clicks(bpm: f64, rate: u32, seconds: usize) -> LoopBuffer {
        let period = f64::from(rate) * 60.0 / bpm;
        let mut samples = vec![0i16; rate as usize * seconds];
        let mut position = 0.0;
        while position < samples.len() as f64 {
            let start = position as usize;
            for i in 0..64 {
                if start + i < samples.len() {
                    samples[start + i] = 24000;
                }
            }
            position += period;
        }
        LoopBuffer {
            samples,
            rate,
            channels: 1,
        }
    }

    #[test]
    fn click_tracks_recover_their_tempo() {
        for bpm in [60.0, 90.0, 120.0, 174.0] {
            let buffer = clicks(bpm, 8000, 8);
            let (estimate, strength) =
                global_tempo(&buffer, &|| false).unwrap_or_else(|| panic!("{bpm} BPM"));
            assert!(
                (estimate - bpm).abs() <= bpm * 0.05,
                "expected {bpm}, got {estimate} (strength {strength})"
            );
            assert!(strength > 0.2, "weak peak for {bpm}: {strength}");
        }
    }

    #[test]
    fn silence_and_cancellation_produce_no_vote() {
        let silent = LoopBuffer {
            samples: vec![0i16; 8000 * 4],
            rate: 8000,
            channels: 1,
        };
        assert!(global_tempo(&silent, &|| false).is_none());
        let buffer = clicks(120.0, 8000, 4);
        assert!(global_tempo(&buffer, &|| true).is_none());
        assert_eq!(
            global_tempo(&buffer, &|| false),
            global_tempo(&buffer, &|| false)
        );
    }

    #[test]
    fn long_input_is_analyzed_in_bounded_windows() {
        // 15 minutes must not cost more than three 16-second windows of
        // autocorrelation; the envelope pass stays linear and cheap.
        let rate = 4000u32;
        let mut samples = vec![0i16; rate as usize * 15 * 60];
        let mut position = 0usize;
        while position < samples.len() {
            for i in 0..48 {
                samples[position + i] = 20000;
            }
            position += rate as usize / 2; // 120 BPM
        }
        let buffer = LoopBuffer {
            samples,
            rate,
            channels: 1,
        };
        let (bpm, _) = global_tempo(&buffer, &|| false).expect("long click track");
        assert!((bpm - 120.0).abs() <= 6.0, "{bpm}");
    }
}
