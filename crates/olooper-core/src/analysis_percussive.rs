//! Short median-filter spectrogram masks for optional percussive onset evidence.
//! Each window is processed and discarded independently.
use crate::audio::LoopBuffer;
use std::f32::consts::PI;

const FFT: usize = 1024;
const BINS: usize = FFT / 2 + 1;
const SECONDS: usize = 16;

fn median(mut values: [f32; 5]) -> f32 {
    values.sort_unstable_by(f32::total_cmp);
    values[2]
}

fn flux(spectra: &[[f32; BINS]], cancelled: &impl Fn() -> bool) -> Option<Vec<f64>> {
    let mut result = vec![0.0; spectra.len()];
    let mut previous = [0.0f32; BINS];
    for (t, frame) in spectra.iter().enumerate() {
        if t % 64 == 0 && cancelled() {
            return None;
        }
        for f in 1..BINS - 2 {
            let horizontal = median(std::array::from_fn(|i| {
                spectra[(t + i).saturating_sub(2).min(spectra.len() - 1)][f]
            }));
            let vertical = median(std::array::from_fn(|i| frame[(f + i).saturating_sub(2)]));
            let h = horizontal * horizontal;
            let p = vertical * vertical;
            let masked = frame[f] * p / (p + h + 1e-12);
            result[t] += f64::from((masked - previous[f]).max(0.0));
            previous[f] = masked;
        }
    }
    if !result.is_empty() {
        result[0] = 0.0;
        let mean = result.iter().sum::<f64>() / result.len() as f64;
        result.iter_mut().for_each(|v| *v = (*v - mean).max(0.0));
    }
    Some(result)
}

pub(super) fn tracked_tempos(buf: &LoopBuffer, cancelled: &impl Fn() -> bool) -> Option<Vec<f64>> {
    let hop = (buf.rate as usize / 86).max(1);
    let length = (buf.rate as usize * SECONDS).min(buf.frames());
    let starts = if buf.frames() <= length {
        vec![0]
    } else {
        vec![0, (buf.frames() - length) / 2, buf.frames() - length]
    };
    let channels = usize::from(buf.channels);
    let taper: Vec<f32> = (0..FFT)
        .map(|i| 0.5 - 0.5 * (2.0 * PI * i as f32 / (FFT - 1) as f32).cos())
        .collect();
    let mut votes = Vec::new();
    for start in starts {
        let mut spectra = Vec::with_capacity(length.div_ceil(hop));
        for offset in (0..length).step_by(hop) {
            if spectra.len() % 64 == 0 && cancelled() {
                return None;
            }
            let mut magnitude = [0.0; BINS];
            for channel in 0..channels {
                let mut real = [0.0; FFT];
                let mut imag = [0.0; FFT];
                for i in 0..FFT.min(length - offset) {
                    real[i] = f32::from(buf.samples[(start + offset + i) * channels + channel])
                        / 32768.0
                        * taper[i];
                }
                super::spectral::fft(&mut real, &mut imag);
                for i in 0..BINS {
                    magnitude[i] +=
                        (real[i] * real[i] + imag[i] * imag[i]).sqrt() / channels as f32;
                }
            }
            spectra.push(magnitude);
        }
        let df = flux(&spectra, cancelled)?;
        if let Some(track) =
            super::beattrack::track(&df, f64::from(buf.rate) / hop as f64, cancelled)
        {
            if track.beats.len() >= 4 {
                votes.push(track.bpm);
            }
        }
    }
    Some(votes)
}

#[test]
fn mask_prefers_vertical_transients_and_respects_cancellation() {
    let mut spectra = vec![[0.0; BINS]; 20];
    for frame in &mut spectra {
        frame[100] = 10.0;
    }
    for f in 90..110 {
        spectra[10][f] += 5.0;
    }
    let df = flux(&spectra, &|| false).unwrap();
    assert!(df[10] > df[5]);
    assert!(flux(&spectra, &|| true).is_none());
}
