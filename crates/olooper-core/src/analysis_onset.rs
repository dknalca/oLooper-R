//! Complex-domain onset detection function (DF), migrated to Rust from the
//! published Queen Mary / Mixxx formulas (see `specs/265-mixxx-bpm-detection-plan.md`
//! §2.1 and the local reference copies under `.dev/mixxx-bpm-reference/`).
//!
//! For every frequency bin with magnitude `m[t]` and phase `θ[t]`:
//!
//! ```text
//! dev   = princarg(θ[t] − 2·θ[t−1] + θ[t−2])
//! value += | m[t−1] − m[t]·e^(j·dev) |
//! ```
//!
//! Phase-discontinuities at attacks make the predicted and actual magnitudes
//! diverge. This module is an independent implementation; no third-party code
//! is compiled into the crate.

use crate::audio::LoopBuffer;
use std::f32::consts::PI;

/// Mixxx `kStepSecs`: one DF value every ~11.61 ms (~86 Hz at any rate).
const STEP_SECS: f64 = 0.01161;
/// Mixxx `kMaximumBinSizeHz`: FFT size is the next power of two of rate/50.
const MAX_BIN_HZ: u32 = 50;
/// Longest analyzed slice, matching the other loop evidence.
const WINDOW_SECONDS: usize = 16;
/// Phase-fold bins for `pulse_support`, shared with the spectral module.
const PHASE_BINS: usize = 24;

pub(super) struct OnsetEvidence {
    /// One DF series (mean-removed, clamped) per analysis window.
    windows: Vec<Vec<f64>>,
    /// DF frames per second (`rate / step`).
    rate: f64,
}

impl OnsetEvidence {
    pub(super) fn analyze(buf: &LoopBuffer, cancelled: &impl Fn() -> bool) -> Option<Self> {
        let channels = usize::from(buf.channels);
        if channels == 0 || buf.rate == 0 {
            return None;
        }
        let frames = buf.frames();
        let step = ((f64::from(buf.rate) * STEP_SECS) as usize).max(1);
        let frame = ((buf.rate / MAX_BIN_HZ).max(1) as usize).next_power_of_two();
        let length = (buf.rate as usize * WINDOW_SECONDS).min(frames);
        let starts = if frames <= length {
            vec![0]
        } else {
            vec![0, (frames - length) / 2, frames - length]
        };
        // Hann taper, symmetric definition.
        let taper: Vec<f32> = (0..frame)
            .map(|i| 0.5 - 0.5 * (2.0 * PI * i as f32 / (frame - 1) as f32).cos())
            .collect();
        let bins = frame / 2 + 1;
        let mut windows = Vec::with_capacity(starts.len());
        for start in starts {
            let mut values: Vec<f64> = Vec::with_capacity(length.div_ceil(step) + 1);
            let mut magnitude_history = vec![0.0f64; bins];
            let mut magnitude_old = vec![0.0f64; bins];
            let mut phase_history = vec![0.0f64; bins];
            let mut phase_old = vec![0.0f64; bins];
            let mut offset = 0usize;
            while offset < length {
                if values.len() % 64 == 0 && cancelled() {
                    return None;
                }
                let mut real = vec![0.0f32; frame];
                let mut imag = vec![0.0f32; frame];
                for channel in 0..channels {
                    for i in 0..frame {
                        if offset + i < length {
                            // Mixxx averages channels before the window.
                            real[i] +=
                                f32::from(buf.samples[(start + offset + i) * channels + channel])
                                    / 32768.0
                                    / channels as f32
                                    * taper[i];
                        }
                    }
                }
                super::spectral::fft(&mut real, &mut imag);
                let mut value = 0.0f64;
                for bin in 1..bins {
                    let magnitude = (f64::from(real[bin]) * f64::from(real[bin])
                        + f64::from(imag[bin]) * f64::from(imag[bin]))
                    .sqrt();
                    let phase = f64::from(imag[bin]).atan2(f64::from(real[bin]));
                    // Second phase difference wrapped to (−π, π].
                    let dev =
                        (phase - 2.0 * phase_history[bin] + phase_old[bin] + std::f64::consts::PI)
                            .rem_euclid(2.0 * std::f64::consts::PI)
                            - std::f64::consts::PI;
                    // | m[t−1] − m[t]·e^(j·dev) | without a per-bin exp().
                    let delta_real = magnitude_history[bin] - magnitude * dev.cos();
                    let delta_imag = -magnitude * dev.sin();
                    value += (delta_real * delta_real + delta_imag * delta_imag).sqrt();
                    magnitude_old[bin] = magnitude_history[bin];
                    magnitude_history[bin] = magnitude;
                    phase_old[bin] = phase_history[bin];
                    phase_history[bin] = phase;
                }
                values.push(value);
                offset += step;
            }
            // Like Mixxx: drop the first two frames (startup noise against the
            // zeroed history) and trailing all-zero frames of a padded tail.
            while values.last() == Some(&0.0) {
                values.pop();
            }
            if values.len() > 2 {
                values.drain(..2);
            } else {
                continue;
            }
            let mean = values.iter().sum::<f64>() / values.len() as f64;
            for entry in &mut values {
                *entry = (*entry - mean).max(0.0);
            }
            windows.push(values);
        }
        if windows.is_empty() {
            return None;
        }
        Some(Self {
            windows,
            rate: f64::from(buf.rate) / step as f64,
        })
    }

    /// DF frames per second.
    pub(super) fn rate(&self) -> f64 {
        self.rate
    }

    /// The DF series per analysis window, for the beat tracker.
    pub(super) fn windows(&self) -> &[Vec<f64>] {
        &self.windows
    }

    /// Fold detected attacks onto possible beat phases; a stable phase across
    /// repeated beats is stronger evidence than one local coincidence.
    pub(super) fn pulse_support(&self, bpm: f64) -> f64 {
        let period = 60.0 * self.rate / bpm;
        if !period.is_finite() || period < 1.0 {
            return 0.0;
        }
        let mut total = 0.0;
        for window in &self.windows {
            let mut phases = [0.0f64; PHASE_BINS];
            let mut energy = 0.0;
            for (index, &value) in window.iter().enumerate() {
                let phase = ((index as f64 / period).fract() * PHASE_BINS as f64) as usize;
                phases[phase.min(PHASE_BINS - 1)] += value;
                energy += value;
            }
            if energy > f64::EPSILON {
                let peak = (0..PHASE_BINS)
                    .map(|i| {
                        phases[i] + phases[(i + 1) % PHASE_BINS] + phases[(i + 2) % PHASE_BINS]
                    })
                    .fold(0.0f64, f64::max);
                total += ((peak / energy - 3.0 / PHASE_BINS as f64)
                    / (1.0 - 3.0 / PHASE_BINS as f64))
                    .clamp(0.0, 1.0);
            }
        }
        total / self.windows.len() as f64
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn clicks(bpm: f64, rate: u32, seconds: usize) -> LoopBuffer {
        let period = rate as f64 * 60.0 / bpm;
        let mut samples = vec![0i16; rate as usize * seconds];
        let mut position = 0.0;
        while position < samples.len() as f64 {
            let start = position as usize;
            for i in 0..40 {
                if start + i < samples.len() {
                    samples[start + i] = if i % 2 == 0 { 20000 } else { -20000 };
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

    fn tone(rate: u32, seconds: usize) -> LoopBuffer {
        let samples = (0..rate as usize * seconds)
            .map(|i| {
                (15000.0 * (2.0 * std::f64::consts::PI * 440.0 * i as f64 / f64::from(rate)).sin())
                    as i16
            })
            .collect();
        LoopBuffer {
            samples,
            rate,
            channels: 1,
        }
    }

    #[test]
    fn clicks_score_higher_than_a_steady_tone() {
        let clicked = OnsetEvidence::analyze(&clicks(120.0, 8000, 8), &|| false).unwrap();
        let steady = OnsetEvidence::analyze(&tone(8000, 8), &|| false).unwrap();
        let click_energy: f64 = clicked.windows[0].iter().sum();
        let tone_energy: f64 = steady.windows[0].iter().sum();
        assert!(
            click_energy > 10.0 * tone_energy.max(1.0),
            "click {click_energy} vs tone {tone_energy}"
        );
        assert!(clicked.pulse_support(120.0) > clicked.pulse_support(103.0));
    }

    #[test]
    fn analysis_is_deterministic_and_respects_cancellation() {
        let buffer = clicks(90.0, 8000, 6);
        assert!(OnsetEvidence::analyze(&buffer, &|| true).is_none());
        let first = OnsetEvidence::analyze(&buffer, &|| false).unwrap();
        let second = OnsetEvidence::analyze(&buffer, &|| false).unwrap();
        assert_eq!(first.windows, second.windows);
    }

    #[test]
    fn long_input_is_analyzed_in_bounded_windows() {
        // 15 minutes at a low rate keeps the fixture small: only up to three
        // 16-second windows may be analyzed regardless of the buffer length.
        let rate = 4000u32;
        let mut samples = vec![0i16; rate as usize * 15 * 60];
        let mut position = 0usize;
        while position < samples.len() {
            for i in 0..40 {
                samples[position + i] = 12000;
            }
            position += rate as usize / 2;
        }
        let buffer = LoopBuffer {
            samples,
            rate,
            channels: 1,
        };
        let evidence = OnsetEvidence::analyze(&buffer, &|| false).unwrap();
        assert!(evidence.windows.len() <= 3);
        let step = ((f64::from(rate) * STEP_SECS) as usize).max(1);
        let max_values = (rate as usize * WINDOW_SECONDS).div_ceil(step) + 1;
        assert!(evidence.windows.iter().all(|w| w.len() <= max_values));
    }
}
