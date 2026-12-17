//! Bounded spectral-flux evidence for constant-tempo loop analysis.
//! This implementation is independent of third-party beat-tracker code.

use crate::audio::LoopBuffer;
use std::f32::consts::PI;

const FFT_SIZE: usize = 1024;
const WINDOW_SECONDS: usize = 16;
const PHASE_BINS: usize = 24;

/// Iterative radix-two complex FFT, in place. `real` and `imag` must have the
/// same power-of-two length, so the onset detector can use its own frame size.
pub(super) fn fft(real: &mut [f32], imag: &mut [f32]) {
    let size = real.len();
    debug_assert_eq!(size, imag.len());
    debug_assert!(size.is_power_of_two());
    let mut reversed = 0usize;
    for i in 1..size {
        let mut bit = size >> 1;
        while reversed & bit != 0 {
            reversed ^= bit;
            bit >>= 1;
        }
        reversed ^= bit;
        if i < reversed {
            real.swap(i, reversed);
            imag.swap(i, reversed);
        }
    }
    let mut width = 2;
    while width <= size {
        let angle = -2.0 * PI / width as f32;
        let (step_im, step_re) = angle.sin_cos();
        for base in (0..size).step_by(width) {
            let (mut wr, mut wi) = (1.0, 0.0);
            for j in 0..width / 2 {
                let i = base + j;
                let k = i + width / 2;
                let tr = wr * real[k] - wi * imag[k];
                let ti = wr * imag[k] + wi * real[k];
                real[k] = real[i] - tr;
                imag[k] = imag[i] - ti;
                real[i] += tr;
                imag[i] += ti;
                (wr, wi) = (wr * step_re - wi * step_im, wr * step_im + wi * step_re);
            }
        }
        width *= 2;
    }
}

pub(super) struct SpectralEvidence {
    windows: Vec<Vec<f32>>,
    rate: f64,
}

impl SpectralEvidence {
    pub(super) fn analyze(buf: &LoopBuffer, cancelled: &impl Fn() -> bool) -> Option<Self> {
        let channels = usize::from(buf.channels);
        let hop = (buf.rate as usize / 86).max(1);
        let frames = buf.frames();
        let length = (buf.rate as usize * WINDOW_SECONDS).min(frames);
        let starts = if frames <= length {
            vec![0]
        } else {
            vec![0, (frames - length) / 2, frames - length]
        };
        let taper: Vec<f32> = (0..FFT_SIZE)
            .map(|i| 0.5 - 0.5 * (2.0 * PI * i as f32 / (FFT_SIZE - 1) as f32).cos())
            .collect();
        let mut windows = Vec::new();
        for start in starts {
            let mut onset = Vec::new();
            let mut previous = vec![0.0f32; FFT_SIZE / 2 + 1];
            for offset in (0..length).step_by(hop) {
                if onset.len() % 64 == 0 && cancelled() {
                    return None;
                }
                let mut magnitudes = vec![0.0f32; FFT_SIZE / 2 + 1];
                for channel in 0..channels {
                    let mut real = [0.0f32; FFT_SIZE];
                    let mut imag = [0.0f32; FFT_SIZE];
                    for i in 0..FFT_SIZE {
                        if offset + i < length {
                            real[i] =
                                f32::from(buf.samples[(start + offset + i) * channels + channel])
                                    / 32768.0
                                    * taper[i];
                        }
                    }
                    fft(&mut real, &mut imag);
                    for i in 1..magnitudes.len() {
                        magnitudes[i] += (real[i] * real[i] + imag[i] * imag[i]).sqrt();
                    }
                }
                // Log compression prevents loud bass bins from masking snare attacks.
                let mut flux = 0.0;
                for i in 1..magnitudes.len() {
                    let value = (1.0 + magnitudes[i] / channels as f32).ln();
                    flux += (value - previous[i]).max(0.0);
                    previous[i] = value;
                }
                onset.push(if offset == 0 { 0.0 } else { flux });
            }
            if onset.is_empty() {
                return None;
            }
            let mean = onset.iter().sum::<f32>() / onset.len() as f32;
            for v in &mut onset {
                *v = (*v - mean).max(0.0);
            }
            windows.push(onset);
        }
        Some(Self {
            windows,
            rate: f64::from(buf.rate) / hop as f64,
        })
    }

    /// Fold detected attacks onto possible beat phases; a stable phase
    /// across repeated beats is stronger evidence than one local coincidence.
    pub(super) fn pulse_support(&self, bpm: f64) -> f64 {
        let period = 60.0 * self.rate / bpm;
        let mut total = 0.0;
        for window in &self.windows {
            let mut phases = [0.0f64; PHASE_BINS];
            let mut energy = 0.0;
            for (index, &value) in window.iter().enumerate() {
                let phase = ((index as f64 / period).fract() * PHASE_BINS as f64) as usize;
                phases[phase.min(PHASE_BINS - 1)] += f64::from(value);
                energy += f64::from(value);
            }
            if energy > f64::EPSILON {
                // A three-bin neighborhood tolerates swing and detector jitter.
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

    #[test]
    fn fft_finds_a_bin_centered_tone() {
        let mut real = [0.0; FFT_SIZE];
        let mut imag = [0.0; FFT_SIZE];
        for (i, sample) in real.iter_mut().enumerate() {
            *sample = (2.0 * PI * 20.0 * i as f32 / FFT_SIZE as f32).cos();
        }
        fft(&mut real, &mut imag);
        assert!(real[20] > 500.0);
        assert!(real[19].abs() < 0.01);
    }

    #[test]
    fn pulse_grid_prefers_regular_attacks_and_respects_cancellation() {
        let rate = 8000;
        let mut samples = vec![0i16; rate * 8];
        for beat in 0..16 {
            let start = beat * rate / 2;
            for i in 0..80 {
                samples[start + i] = if i % 2 == 0 { 18000 } else { -18000 };
            }
        }
        let buf = LoopBuffer {
            samples,
            rate: rate as u32,
            channels: 1,
        };
        assert!(SpectralEvidence::analyze(&buf, &|| true).is_none());
        let evidence = SpectralEvidence::analyze(&buf, &|| false).unwrap();
        assert!(evidence.pulse_support(120.0) > evidence.pulse_support(103.0));
    }
}
