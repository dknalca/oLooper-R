//! Tempo estimation: duration-constrained 4/4 loops, or generic onset analysis.
//!
//! An assistant, never an authority: returns a value + confidence, or
//! `None` when there is no usable signal. A 4/4 loop can still get a
//! low-confidence suggestion from its length alone. The library stores manual
//! corrections separately and protects them from automatic reanalysis.

use serde::{Deserialize, Serialize};

#[path = "analysis_beattrack.rs"]
#[cfg(test)]
mod beattrack;
#[path = "analysis_loop.rs"]
mod loop_tempo;
pub(crate) use loop_tempo::refine_sequence;
#[path = "analysis_onset.rs"]
#[cfg(test)]
mod onset;
#[path = "analysis_spectral.rs"]
mod spectral;
#[path = "analysis_xcorr.rs"]
#[cfg(test)]
mod xcorr;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TempoContext {
    /// Full tracks or recordings whose duration need not match whole bars.
    GeneralAudio,
    /// Loops expected to span whole bars of four beats.
    PerfectLoop4_4,
}

/// Analysis window and search range.
const ENVELOPE_HZ: u32 = 200;
const MIN_BPM: f64 = 60.0;
const MAX_BPM: f64 = 200.0;
const DISPLAY_MIN_BPM: f64 = 65.0;
const DISPLAY_MAX_BPM: f64 = 150.0;
/// Below this normalized autocorrelation peak there is no estimate.
const MIN_PEAK: f64 = 0.15;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct BpmEstimate {
    /// Estimated musical tempo, rounded to one decimal place.
    pub bpm: f64,
    /// Strength and clarity of the evidence, from 0 to 1; not a probability.
    pub confidence: f64,
}

/// Measure energy before combining channels: opposite polarity does not
/// mean silence. Only retain one value per ~5 ms, not another PCM buffer.
fn onset_envelope(
    buf: &crate::audio::LoopBuffer,
    hop: usize,
    cancelled: &impl Fn() -> bool,
) -> Option<Vec<f32>> {
    let mut env = Vec::with_capacity(buf.frames().div_ceil(hop));
    let mut prev = 0f32;
    for (index, frame) in buf
        .samples
        .chunks(hop * usize::from(buf.channels))
        .enumerate()
    {
        if index % 128 == 0 && cancelled() {
            return None;
        }
        let e: f32 = frame.iter().map(|&x| f32::from(x).powi(2)).sum();
        env.push((e - prev).max(0.0));
        prev = e;
    }
    smooth_attacks(&mut env);
    Some(env)
}

/// Soften the bin boundary for beats that fall between successive hops.
fn smooth_attacks(env: &mut [f32]) {
    let mut previous = 0.0;
    for i in 0..env.len() {
        let current = env[i];
        let next = env.get(i + 1).copied().unwrap_or_default();
        env[i] = (previous + 2.0 * current + next) * 0.25;
        previous = current;
    }
}

/// Compare an onset envelope with a copy shifted by `lag` bins. Normalize by
/// the energy of the overlapping slices so volume does not set the score.
fn autocorr(env: &[f32], lag: usize) -> f64 {
    let paired = env.len().saturating_sub(lag);
    if paired == 0 {
        return 0.0;
    }
    let mut dot_product = 0f64;
    let mut left_energy = 0f64;
    let mut right_energy = 0f64;
    for i in 0..paired {
        let left = f64::from(env[i]);
        let right = f64::from(env[i + lag]);
        dot_product += left * right;
        left_energy += left * left;
        right_energy += right * right;
    }
    let energy_scale = (left_energy * right_energy).sqrt();
    if energy_scale <= f64::EPSILON {
        0.0
    } else {
        (dot_product / energy_scale).clamp(0.0, 1.0)
    }
}

/// Estimate the fractional-bin position of a peak from its immediate
/// neighbors. A flat peak gives no information beyond its center bin.
fn peak_offset(left: f64, center: f64, right: f64) -> f64 {
    let curvature = left - 2.0 * center + right;
    if curvature.abs() <= f64::EPSILON {
        return 0.0;
    }
    0.5 * (left - right) / curvature
}

/// Move an automatically detected tempo by octaves into the DJ-facing range.
/// The autocorrelation remains broad so it can recognize double/half-time
/// material before this presentation normalization is applied.
fn normalize_bpm(mut bpm: f64) -> Option<f64> {
    while bpm < DISPLAY_MIN_BPM {
        bpm *= 2.0;
    }
    while bpm > DISPLAY_MAX_BPM {
        bpm /= 2.0;
    }
    (DISPLAY_MIN_BPM..=DISPLAY_MAX_BPM)
        .contains(&bpm)
        .then(|| (bpm * 10.0).round() / 10.0)
}

/// Estimate a track without making any assumption about its duration.
pub fn estimate(buf: &crate::audio::LoopBuffer) -> Option<BpmEstimate> {
    estimate_with_context(buf, TempoContext::GeneralAudio)
}

/// Estimate a track or loop using the caller's knowledge of the material.
pub fn estimate_with_context(
    buf: &crate::audio::LoopBuffer,
    context: TempoContext,
) -> Option<BpmEstimate> {
    estimate_checked(buf, context, || false)
}

/// Estimate tempo while allowing the caller to cancel expensive work.
pub fn estimate_checked(
    buf: &crate::audio::LoopBuffer,
    context: TempoContext,
    cancelled: impl Fn() -> bool,
) -> Option<BpmEstimate> {
    match context {
        TempoContext::GeneralAudio => estimate_general(buf, &cancelled),
        TempoContext::PerfectLoop4_4 => loop_tempo::estimate(buf, &cancelled),
    }
}

fn estimate_general(
    buf: &crate::audio::LoopBuffer,
    cancelled: &impl Fn() -> bool,
) -> Option<BpmEstimate> {
    if buf.rate == 0
        || buf.frames() < buf.rate as usize
        || !buf.samples.len().is_multiple_of(usize::from(buf.channels))
        || buf.samples.len() > crate::memory::MAX_PCM_BYTES / 2
        || buf.duration_ms() > crate::audio::MAX_DURATION_MS
    {
        return None; // need ~1 s minimum
    }
    let hop = (buf.rate / ENVELOPE_HZ).max(1) as usize;
    let env = onset_envelope(buf, hop, cancelled)?;
    if env.iter().all(|&v| v <= 0.0) {
        return None; // silence
    }
    let env_rate = buf.rate as f64 / hop as f64;
    let lag_for = |bpm: f64| (60.0 * env_rate / bpm).round() as usize;
    let lo = lag_for(MAX_BPM).max(1);
    let hi = lag_for(MIN_BPM).min(env.len() - 1);
    if hi <= lo + 1 {
        return None;
    }
    let mut ac = Vec::with_capacity(hi - lo + 1);
    for lag in lo..=hi {
        if cancelled() {
            return None;
        }
        let coverage = ((env.len() - lag) as f64 / (2 * lag) as f64).min(1.0);
        ac.push(autocorr(&env, lag) * coverage);
    }
    let (best, &peak) = ac
        .iter()
        .enumerate()
        .max_by(|a, b| a.1.partial_cmp(b.1).unwrap_or(std::cmp::Ordering::Equal))?;
    if peak < MIN_PEAK {
        return None;
    }
    // Fit a parabola around the winning bin for finer tempo resolution.
    let lag = (lo + best) as f64;
    let refined = if best > 0 && best + 1 < ac.len() {
        lag + peak_offset(ac[best - 1], ac[best], ac[best + 1])
    } else {
        lag
    };
    // The nearest bin for the minimum tempo may round just below 60 BPM.
    let raw_bpm = (60.0 * env_rate / refined).clamp(MIN_BPM, MAX_BPM);
    // A strong beat often also correlates at half- and double-time. Do not
    // arbitrarily treat the strongest octave-related peak as certain: use the
    // alternative tempos to lower confidence when the audio cannot distinguish
    // the intended beat. The UI can then invite a manual correction.
    let octave_peak = [raw_bpm / 2.0, raw_bpm * 2.0]
        .into_iter()
        .filter(|candidate| (MIN_BPM..=MAX_BPM).contains(candidate))
        .map(|candidate| autocorr(&env, lag_for(candidate).max(1)))
        .fold(0.0, f64::max);
    let confidence = (peak.clamp(0.0, 1.0) * (1.0 - 0.7 * octave_peak)).clamp(0.0, 1.0);
    Some(BpmEstimate {
        bpm: normalize_bpm(raw_bpm)?,
        confidence,
    })
}

#[cfg(test)]
#[path = "analysis_tests.rs"]
mod tests;
