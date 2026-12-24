//! Bounded spectral-flux evidence for constant-tempo loop analysis.
//! This implementation is independent of third-party beat-tracker code.

use crate::audio::LoopBuffer;
use std::f32::consts::PI;

#[allow(dead_code)]
#[path = "analysis_circular.rs"]
mod circular;

const FFT_SIZE: usize = 1024;
const WINDOW_SECONDS: usize = 16;
const PHASE_BINS: usize = 24;
const BACKBEAT_NEIGHBORHOOD: usize = 5;

/// Iterative radix-two complex FFT, in place.
pub(super) fn fft(real: &mut [f32; FFT_SIZE], imag: &mut [f32; FFT_SIZE]) {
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
    backbeat_windows: Vec<Vec<f32>>,
    kick_windows: Vec<Vec<f32>>,
    hat_windows: Vec<Vec<f32>>,
    rate: f64,
}

impl SpectralEvidence {
    pub(super) fn meter_vote(
        &self,
        buf: &LoopBuffer,
        base: f64,
        cancelled: &impl Fn() -> bool,
    ) -> Option<f64> {
        circular::vote(buf, self, base, cancelled)
    }

    pub(super) fn tracked_tempos(&self, cancelled: &impl Fn() -> bool) -> Vec<f64> {
        self.windows
            .iter()
            .filter_map(|window| {
                let df: Vec<f64> = window.iter().map(|&value| f64::from(value)).collect();
                let result = super::beattrack::track(&df, self.rate, cancelled)?;
                (result.beats.len() >= 4).then_some(result.bpm)
            })
            .collect()
    }

    pub(super) fn phrase_repeat(&self, bpm: f64, beats: usize) -> f64 {
        let period = 60.0 * self.rate * beats as f64 / bpm;
        let lag = period.round() as usize;
        let mut total = 0.0;
        for window in &self.windows {
            let repeat = (lag.saturating_sub(1).max(1)..=lag + 1)
                .map(|k| super::autocorr(window, k))
                .fold(0.0, f64::max);
            total += repeat * ((window.len() as f64 / period - 1.0) / 2.0).clamp(0.0, 1.0);
        }
        total / self.windows.len() as f64
    }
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
        let mut backbeat_windows = Vec::new();
        let mut kick_windows = Vec::new();
        let mut hat_windows = Vec::new();
        let bins_per_hz = FFT_SIZE as f64 / f64::from(buf.rate);
        let kick_bins =
            (40.0 * bins_per_hz).ceil() as usize..=(150.0 * bins_per_hz).floor() as usize;
        let hat_bins =
            (6000.0 * bins_per_hz).ceil() as usize..=(14000.0 * bins_per_hz).floor() as usize;
        let body_bins =
            (180.0 * bins_per_hz).ceil() as usize..=(500.0 * bins_per_hz).floor() as usize;
        let snap_bins =
            (1500.0 * bins_per_hz).ceil() as usize..=(5000.0 * bins_per_hz).floor() as usize;
        for start in starts {
            let mut onset = Vec::new();
            let mut backbeat_onset = Vec::new();
            let mut kick_onset = Vec::new();
            let mut hat_onset = Vec::new();
            let mut previous = [0.0f32; FFT_SIZE / 2 + 1];
            for offset in (0..length).step_by(hop) {
                if onset.len() % 64 == 0 && cancelled() {
                    return None;
                }
                let mut magnitudes = [0.0f32; FFT_SIZE / 2 + 1];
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
                let mut body = 0.0;
                let mut snap = 0.0;
                let mut kick = 0.0;
                let mut hat = 0.0;
                for i in 1..magnitudes.len() {
                    let value = (1.0 + magnitudes[i] / channels as f32).ln();
                    let attack = (value - previous[i]).max(0.0);
                    flux += attack;
                    if kick_bins.contains(&i) {
                        kick += attack;
                    }
                    if hat_bins.contains(&i) {
                        hat += attack;
                    }
                    if body_bins.contains(&i) {
                        body += attack;
                    } else if snap_bins.contains(&i) {
                        snap += attack;
                    }
                    previous[i] = value;
                }
                onset.push(if offset == 0 { 0.0 } else { flux });
                // A snare-like transient has both body and snap. A kick or
                // hi-hat can dominate one band without dominating this product.
                backbeat_onset.push(if offset == 0 { 0.0 } else { body * snap });
                kick_onset.push(if offset == 0 { 0.0 } else { kick });
                hat_onset.push(if offset == 0 { 0.0 } else { hat });
            }
            if onset.is_empty() {
                return None;
            }
            for envelope in [
                &mut onset,
                &mut backbeat_onset,
                &mut kick_onset,
                &mut hat_onset,
            ] {
                let mean = envelope.iter().sum::<f32>() / envelope.len() as f32;
                for value in envelope {
                    *value = (*value - mean).max(0.0);
                }
            }
            windows.push(onset);
            backbeat_windows.push(backbeat_onset);
            kick_windows.push(kick_onset);
            hat_windows.push(hat_onset);
        }
        Some(Self {
            windows,
            backbeat_windows,
            kick_windows,
            hat_windows,
            rate: f64::from(buf.rate) / hop as f64,
        })
    }

    /// Compare each band with itself, without requiring the kick and snare
    /// to have a particular relative phase. A snare repeating every beat
    /// also repeats every two beats: only the excess is backbeat evidence.
    pub(super) fn band_periodicity(&self, bpm: f64) -> f64 {
        let beat = 60.0 * self.rate / bpm;
        let repeat = |band: &[f32], beats: f64| {
            let lag = (beat * beats).round() as usize;
            if lag < 2 || band.len() < 2 * lag {
                return 0.0;
            }
            let coverage = (band.len() as f64 / lag as f64 - 1.0).min(2.0) / 2.0;
            (lag - 1..=lag + 1)
                .map(|k| super::autocorr(band, k))
                .fold(0.0, f64::max)
                * coverage
        };
        let mut total = 0.0;
        for ((kick, snare), hat) in self
            .kick_windows
            .iter()
            .zip(&self.backbeat_windows)
            .zip(&self.hat_windows)
        {
            let backbeat = (repeat(snare, 2.0) - repeat(snare, 1.0)).max(0.0);
            if backbeat == 0.0 {
                continue;
            }
            let low = repeat(kick, 1.0).max(repeat(kick, 2.0));
            let subdivision = repeat(hat, 0.5);
            // Hats alone are ambiguous; absent treble is common at low rates.
            total += backbeat * low * (0.8 + 0.2 * subdivision);
        }
        total / self.kick_windows.len() as f64
    }

    /// A soft, phase-independent kick/backbeat template. This is spectral
    /// evidence, not instrument classification; missing bands contribute no
    /// vote. Hats are optional because low sample rates cannot represent them.
    pub(super) fn drum_pattern_support(&self, bpm: f64) -> f64 {
        const BINS: usize = 32;
        let bar = 240.0 * self.rate / bpm;
        let mut total = 0.0;
        for ((kick, snare), hat) in self
            .kick_windows
            .iter()
            .zip(&self.backbeat_windows)
            .zip(&self.hat_windows)
        {
            let fold = |envelope: &[f32]| {
                let mut bins = [0.0f64; BINS];
                for (i, &v) in envelope.iter().enumerate() {
                    let phase = ((i as f64 / bar).fract() * BINS as f64) as usize;
                    bins[phase.min(BINS - 1)] += f64::from(v);
                }
                let sum: f64 = bins.iter().sum();
                if sum > f64::EPSILON {
                    for v in &mut bins {
                        *v /= sum;
                    }
                }
                bins
            };
            let coverage = (kick.len() as f64 / (3.0 * bar)).min(1.0);
            let kick = fold(kick);
            let snare = fold(snare);
            let hat = fold(hat);
            if kick.iter().sum::<f64>() < 0.5 || snare.iter().sum::<f64>() < 0.5 {
                continue;
            }
            let around = |bins: &[f64; BINS], phase: usize| {
                bins[(phase + BINS - 1) % BINS] + bins[phase % BINS] + bins[(phase + 1) % BINS]
            };
            let has_hats = hat.iter().sum::<f64>() > 0.5;
            let mut best = 0.0f64;
            for phase in 0..BINS {
                // Kick on either of 1/3 and snare on 2/4, allowing rotation.
                let low = around(&kick, phase) + around(&kick, phase + 16);
                let back = around(&snare, phase + 8) + around(&snare, phase + 24);
                let hat_factor = if has_hats {
                    let hats = (0..8).map(|i| around(&hat, phase + 4 * i)).sum::<f64>();
                    0.75 + 0.25 * hats.min(1.0)
                } else {
                    1.0
                };
                best = best.max(low.min(1.0) * back.min(1.0) * hat_factor);
            }
            total += best * coverage;
        }
        total / self.kick_windows.len() as f64
    }

    /// In 4/4 a backbeat can fall on beats 2 and 4. Fold over two beats and
    /// compare the two parities. The window need not start on a downbeat.
    pub(super) fn backbeat_support(&self, bpm: f64) -> f64 {
        let pair_period = 120.0 * self.rate / bpm;
        const PAIR_BINS: usize = PHASE_BINS * 2;
        let mut support = 0.0;
        for window in &self.backbeat_windows {
            let mut phases = [0.0f64; PAIR_BINS];
            for (index, &value) in window.iter().enumerate() {
                let phase = ((index as f64 / pair_period).fract() * PAIR_BINS as f64) as usize;
                phases[phase.min(PAIR_BINS - 1)] += f64::from(value);
            }
            let energy = phases.iter().sum::<f64>();
            if energy <= f64::EPSILON {
                continue;
            }
            let mut strongest_pair = 0.0;
            let mut contrast = 0.0;
            for i in 0..PHASE_BINS {
                let first: f64 = (0..BACKBEAT_NEIGHBORHOOD)
                    .map(|j| phases[(i + j) % PAIR_BINS])
                    .sum();
                let second: f64 = (0..BACKBEAT_NEIGHBORHOOD)
                    .map(|j| phases[(i + j + PHASE_BINS) % PAIR_BINS])
                    .sum();
                if first + second > strongest_pair {
                    strongest_pair = first + second;
                    contrast = (first - second).abs();
                }
            }
            // A faster octave can put every second snare in the same phase
            // while leaving alternate pairs empty. Require a repeat at the
            // two-beat interval as well as consistent phase.
            let lag = pair_period.round() as usize;
            let repeat = (lag.saturating_sub(1).max(1)..=lag + 1)
                .map(|lag| super::autocorr(window, lag))
                .fold(0.0, f64::max);
            let coverage = (window.len() as f64 / (3.0 * pair_period)).min(1.0);
            support += coverage * repeat * contrast / energy;
        }
        support / self.backbeat_windows.len() as f64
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
    fn independent_band_periods_survive_displaced_snares_and_loud_hats() {
        let pattern = |start, step, amplitude| {
            let mut env = vec![0.0; 1600];
            for i in (start..1600).step_by(step) {
                env[i] = amplitude;
            }
            vec![env]
        };
        let mut evidence = SpectralEvidence {
            windows: vec![],
            kick_windows: pattern(9, 100, 0.01),
            backbeat_windows: pattern(138, 200, 1.0),
            hat_windows: pattern(20, 50, 100.0),
            rate: 200.0,
        };
        assert!(evidence.band_periodicity(120.) > 0.95);
        assert_eq!(evidence.band_periodicity(60.), 0.);
        assert_eq!(evidence.band_periodicity(240.), 0.);
        evidence.hat_windows[0].fill(0.);
        assert!(evidence.band_periodicity(120.) > 0.75);
        evidence.backbeat_windows = pattern(38, 100, 1.);
        assert_eq!(evidence.band_periodicity(120.), 0.);
    }

    #[test]
    fn drum_grid_handles_phase_shift_and_missing_bands() {
        let mut kick = vec![0.0; 1600];
        let mut snare = vec![0.0; 1600];
        let mut hat = vec![0.0; 1600];
        for beat in 0..16 {
            let start = 17 + beat * 100;
            if start >= kick.len() {
                break;
            }
            if beat % 2 == 0 {
                kick[start] = 1.0;
            } else {
                snare[start] = 1.0;
            }
            hat[start] = 1.0;
            if start + 50 < hat.len() {
                hat[start + 50] = 1.0;
            }
        }
        let evidence = SpectralEvidence {
            windows: vec![],
            backbeat_windows: vec![snare.clone()],
            kick_windows: vec![kick.clone()],
            hat_windows: vec![hat],
            rate: 200.0,
        };
        assert!(evidence.drum_pattern_support(120.0) > 0.4);
        assert!(evidence.drum_pattern_support(120.0) > evidence.drum_pattern_support(103.0));
        let no_hat = SpectralEvidence {
            windows: vec![],
            backbeat_windows: vec![snare],
            kick_windows: vec![kick],
            hat_windows: vec![vec![0.0; 1600]],
            rate: 200.0,
        };
        assert!(no_hat.drum_pattern_support(120.0) > 0.4);
        let missing = SpectralEvidence {
            kick_windows: vec![vec![0.0; 1600]],
            ..evidence
        };
        assert_eq!(missing.drum_pattern_support(120.0), 0.0);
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

    #[test]
    fn two_band_attacks_find_the_backbeat_among_kicks_and_hats() {
        check_drum_audio(12_000, 3500.0);
        check_drum_audio(24_000, 8000.0);
    }

    fn check_drum_audio(rate: usize, hat_hz: f32) {
        let beat = rate / 2;
        let mut samples = vec![0i16; 16 * beat];
        for n in 0..16 {
            for hit in 0..4 {
                let start = n * beat + hit * beat / 4;
                for i in 0..360 {
                    let t = i as f32 / rate as f32;
                    let wave = |hz: f32| (2.0 * PI * hz * t).sin();
                    let decay = (1.0 - i as f32 / 360.0).powi(2);
                    let mut sample = 7000.0 * wave(hat_hz);
                    if hit == 0 && n % 2 == 0 {
                        sample += 15_000.0 * wave(75.0);
                    }
                    if hit == 0 && n % 2 == 1 {
                        sample += 8000.0 * wave(250.0) + 6000.0 * wave(2000.0);
                    }
                    samples[start + i] = (decay * sample) as i16;
                }
            }
        }
        let buf = LoopBuffer {
            samples,
            rate: rate as u32,
            channels: 1,
        };
        let evidence = SpectralEvidence::analyze(&buf, &|| false).unwrap();
        let bands = evidence.band_periodicity(120.0);
        for alternative in [60., 240.] {
            let other = evidence.band_periodicity(alternative);
            assert!(
                bands > other,
                "{rate} Hz: {bands} vs {other} at {alternative}"
            );
        }
        let half = evidence.backbeat_support(60.0);
        let backbeat = evidence.backbeat_support(120.0);
        let double = evidence.backbeat_support(240.0);
        assert!(
            backbeat > half + 0.1 && backbeat > double + 0.1,
            "{half:.3} / {backbeat:.3} / {double:.3}"
        );
        let estimate =
            super::super::estimate_with_context(&buf, super::super::TempoContext::PerfectLoop4_4)
                .unwrap();
        assert_eq!(estimate.bpm, 120.0, "{estimate:?}");
    }
}
