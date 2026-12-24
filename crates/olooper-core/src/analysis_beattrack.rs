//! Queen Mary `TempoTrackV2` beat tracking, migrated to Rust from the
//! published formulas (local reference copy under `.dev/mixxx-bpm-reference/`;
//! independent implementation, no third-party code compiled into the crate).
//!
//! Runs on an onset detection-function (DF) series:
//!
//! 1. `filter_df`: Butterworth order-2 low-pass (cutoff 0.4), applied
//!    forward and backward for zero phase.
//! 2. `calculateBeatPeriod`: per 512-frame windows (hop 128), adaptive
//!    threshold → autocorrelation → 4-element comb filter weighted by a
//!    Rayleigh curve centred on 120 BPM → adaptive threshold → normalisation,
//!    then Viterbi decoding with a Gaussian transition (σ=8, states 20..108)
//!    to obtain a smooth beat-period path.
//! 3. `calculateBeats`: dynamic programming (alpha=0.9, tightness=4) that
//!    picks beat positions, backtracking from a strong point near the end.
//!
//! Short loops are repeated until at least two analysis windows exist
//! (`specs/265` §5.2.1); loops are periodic, so repetition is faithful input.

use std::collections::BTreeSet;

const EPS: f64 = 0.0000008;
/// qm-dsp `winlen`: analysis window in DF frames (~6 s at ~86 Hz).
const WIN_LEN: usize = 512;
/// qm-dsp window hop in DF frames (~1.5 s).
const STEP: usize = 128;
/// Comb/period search length in DF frames.
const WV_LEN: usize = 128;
/// Viterbi transition Gaussian width (frames).
const SIGMA: f64 = 8.0;
/// First/last excluded states of the transition matrix.
const STATE_MIN: usize = 20;
/// Dynamic-programming parameters of `calculateBeats`.
const ALPHA: f64 = 0.9;
const TIGHTNESS: f64 = 4.0;
/// Two windows are the minimum Viterbi needs; short DFs are repeated to it.
const MIN_DF_LEN: usize = WIN_LEN + STEP + 1;
/// A beat this close to either loop edge may be the wrapped neighbour.
const EDGE_SECONDS: f64 = 0.05;

pub(super) struct Tracking {
    /// Median beat-period tempo of the window, in BPM.
    pub bpm: f64,
    /// Beat positions in DF frames.
    pub beats: Vec<f64>,
    /// Stable 4/4 bar count over this window (edge-tolerant), when the beat
    /// count agrees with the tracked period.
    #[allow(dead_code)] // A window's bar count is not the whole loop's bar count.
    pub bars: Option<usize>,
}

/// Zero-phase Butterworth(2, 0.4) smoothing of the DF, as qm-dsp documents it
/// (`b=[0.2066,0.4131,0.2066]`, `a=[1,−0.3695,0.1958]`).
fn filter_df(df: &mut [f64]) {
    const B: [f64; 3] = [0.2066, 0.4131, 0.2066];
    const A: [f64; 3] = [1.0, -0.3695, 0.1958];
    let mut forward = vec![0.0; df.len()];
    let (mut in1, mut in2, mut out1, mut out2) = (0.0, 0.0, 0.0, 0.0);
    for (i, &sample) in df.iter().enumerate() {
        forward[i] = B[0] * sample + B[1] * in1 + B[2] * in2 - A[1] * out1 - A[2] * out2;
        in2 = in1;
        in1 = sample;
        out2 = out1;
        out1 = forward[i];
    }
    let mut backward = vec![0.0; df.len()];
    let (mut in1, mut in2, mut out1, mut out2) = (0.0, 0.0, 0.0, 0.0);
    for (i, &sample) in forward.iter().rev().enumerate() {
        backward[i] = B[0] * sample + B[1] * in1 + B[2] * in2 - A[1] * out1 - A[2] * out2;
        in2 = in1;
        in1 = sample;
        out2 = out1;
        out1 = backward[i];
    }
    for (i, &sample) in backward.iter().rev().enumerate() {
        df[i] = sample;
    }
}

/// qm-dsp `MathUtilities::adaptiveThreshold`: subtract the local mean over
/// `[i−8, i+7]` and clamp at zero.
fn adaptive_threshold(data: &mut [f64]) {
    let len = data.len();
    if len == 0 {
        return;
    }
    let mut smoothed = vec![0.0; len];
    for i in 0..len {
        let first = i.saturating_sub(8);
        let last = (i + 7).min(len - 1);
        let count = last - first + 1;
        let sum: f64 = data[first..=last].iter().sum();
        smoothed[i] = sum / count as f64;
    }
    for (value, mean) in data.iter_mut().zip(smoothed) {
        *value = (*value - mean).max(0.0);
    }
}

/// Rayleigh weights over beat periods, centred on `input_tempo`. The magic
/// denominator is the fixed 44.1 kHz/512 constant of the original formula.
fn comb_weights(input_tempo: f64) -> Vec<f64> {
    const MAGIC: f64 = (60 * 44100 / 512) as f64;
    let rayparam = MAGIC / input_tempo;
    (0..WV_LEN)
        .map(|i| {
            let value = i as f64;
            (value / (rayparam * rayparam))
                * ((-(value * value)) / (2.0 * rayparam * rayparam)).exp()
        })
        .collect()
}

/// Adaptive-thresholded autocorrelation of one DF window, comb-filtered with
/// the Rayleigh weights, adaptively thresholded again and normalised to sum 1.
fn get_rcf(window: &[f64], weights: &[f64]) -> Vec<f64> {
    let mut frame = window.to_vec();
    adaptive_threshold(&mut frame);
    let len = frame.len();
    let mut acf = vec![0.0; len];
    for lag in 0..len {
        let mut sum = 0.0;
        for i in 0..(len - lag) {
            sum += frame[i] * frame[i + lag];
        }
        acf[lag] = sum / (len - lag) as f64;
    }
    let mut rcf = vec![0.0; WV_LEN];
    // Comb of up to four harmonics, normalised by the number of elements.
    for i in 2..WV_LEN {
        for a in 1..=4i32 {
            for b in (1 - a)..=(a - 1) {
                let index = (a * i as i32 + b - 1) as usize;
                rcf[i - 1] += (acf[index] * weights[i - 1]) / (2 * a - 1) as f64;
            }
        }
    }
    adaptive_threshold(&mut rcf);
    let mut sum = 0.0;
    for value in &mut rcf {
        *value += EPS;
        sum += *value;
    }
    for value in &mut rcf {
        *value /= sum + EPS;
    }
    rcf
}

/// Viterbi decoding of the comb-filter matrix. Returns the best path of beat
/// periods (state indices) per analysis column.
fn viterbi(columns: &[Vec<f64>], weights: &[f64]) -> Option<Vec<usize>> {
    let time = columns.len();
    if time < 2 {
        return None;
    }
    let states = weights.len();
    let mut delta = vec![vec![0.0; states]; time];
    let mut psi = vec![vec![0usize; states]; time];
    for state in 0..states {
        delta[0][state] = weights[state] * columns[0][state];
    }
    normalise_column(&mut delta[0]);
    let transition = |from: usize, to: usize| -> f64 {
        if (STATE_MIN..states - STATE_MIN).contains(&from)
            && (STATE_MIN..states - STATE_MIN).contains(&to)
        {
            (-(from as f64 - to as f64).powi(2) / (2.0 * SIGMA * SIGMA)).exp()
        } else {
            0.0
        }
    };
    for t in 1..time {
        for state in 0..states {
            let mut best = 0.0;
            let mut best_index = 0;
            for previous in 0..states {
                let candidate = delta[t - 1][previous] * transition(state, previous);
                if candidate > best {
                    best = candidate;
                    best_index = previous;
                }
            }
            delta[t][state] = best * columns[t][state];
            psi[t][state] = best_index;
        }
        normalise_column(&mut delta[t]);
    }
    // Backtrace from the strongest final state.
    let mut path = vec![0usize; time];
    path[time - 1] = delta[time - 1]
        .iter()
        .enumerate()
        .fold((0usize, 0.0f64), |(index, maximum), (i, &value)| {
            if value > maximum {
                (i, value)
            } else {
                (index, maximum)
            }
        })
        .0;
    for t in (1..time - 1).rev() {
        path[t] = psi[t + 1][path[t + 1]];
    }
    path[0] = psi[1][path[1]];
    Some(path)
}

fn normalise_column(column: &mut [f64]) {
    let sum: f64 = column.iter().sum();
    for value in column {
        *value /= sum + EPS;
    }
}

/// Per-frame beat period in DF frames: windowed comb filtering plus Viterbi.
fn beat_periods(df: &[f64], cancelled: &impl Fn() -> bool) -> Option<Vec<f64>> {
    let weights = comb_weights(120.0);
    let mut columns = Vec::new();
    let mut start = 0;
    while start + WIN_LEN < df.len() {
        if columns.len() % 8 == 0 && cancelled() {
            return None;
        }
        columns.push(get_rcf(&df[start..start + WIN_LEN], &weights));
        start += STEP;
    }
    if columns.len() < 2 {
        return None;
    }
    let path = viterbi(&columns, &weights)?;
    let mut periods = vec![0.0; df.len()];
    let mut last = 0usize;
    for (column, &state) in path.iter().enumerate() {
        for offset in 0..STEP {
            let index = column * STEP + offset;
            if index >= periods.len() {
                break;
            }
            periods[index] = state as f64;
            last = index;
        }
    }
    let fill = periods[last];
    for value in &mut periods[last + 1..] {
        *value = fill;
    }
    Some(periods)
}

/// Dynamic-programming beat placement (`calculateBeats`): score every frame
/// against plausible predecessors and backtrack from a strong late point.
fn calculate_beats(df: &[f64], period: &[f64]) -> Vec<f64> {
    let len = df.len();
    if len == 0 {
        return Vec::new();
    }
    let mut cumscore = vec![0.0; len];
    let mut backlink = vec![0i32; len];
    for i in 0..len {
        let mu = period[i];
        if !(mu > 0.0) {
            continue;
        }
        let prange_min = (-2.0 * mu) as i32;
        let prange_max = (-0.5 * mu).round() as i32;
        let txwt_len = (prange_max - prange_min + 1).max(0);
        let mut best_score = 0.0f64;
        let mut best_offset = 0i32;
        for j in 0..txwt_len {
            let ratio = (2.0 * mu).round() - j as f64;
            if ratio <= 0.0 {
                continue;
            }
            let weight = (-0.5 * (TIGHTNESS * (ratio / mu).ln()).powi(2)).exp();
            let index = i as i32 + prange_min + j as i32;
            let score = if index >= 0 {
                weight * cumscore[index as usize]
            } else {
                0.0
            };
            if score > best_score {
                best_score = score;
                best_offset = j as i32;
            }
        }
        cumscore[i] = ALPHA * best_score + (1.0 - ALPHA) * df[i];
        backlink[i] = i as i32 + prange_min + best_offset;
    }
    // Start from the strongest point within one beat period of the end.
    let start = ((len as f64 - period[len - 1]).max(0.0)) as usize;
    let startpoint = (start..len)
        .max_by(|&left, &right| {
            cumscore[left]
                .total_cmp(&cumscore[right])
                .then_with(|| right.cmp(&left))
        })
        .unwrap_or(len - 1);
    let mut beats = vec![startpoint];
    while backlink[*beats.last().expect("nonempty")] > 0 {
        let current = *beats.last().expect("nonempty");
        let previous = backlink[current];
        if previous as usize == current {
            break;
        }
        beats.push(previous as usize);
    }
    beats.reverse();
    beats.into_iter().map(|index| index as f64).collect()
}

/// Track one DF window. Returns the median period tempo, the beat positions
/// and, when the window spans a whole number of bars, a stable bar count.
pub(super) fn track(df: &[f64], df_rate: f64, cancelled: &impl Fn() -> bool) -> Option<Tracking> {
    if df.len() < 32 || !(df_rate > 0.0) || cancelled() {
        return None;
    }
    let mut filtered = df.to_vec();
    filter_df(&mut filtered);
    // Repeat short loops so Viterbi gets at least two windows (§5.2.1).
    let mut tiled = filtered.clone();
    while tiled.len() < MIN_DF_LEN {
        if cancelled() {
            return None;
        }
        tiled.extend_from_slice(&filtered);
        if tiled.len() > 8 * MIN_DF_LEN {
            break;
        }
    }
    let periods = beat_periods(&tiled, cancelled)?;
    let original = &periods[..df.len()];
    let beats = calculate_beats(&filtered, original);
    let mut sorted = original.to_vec();
    sorted.sort_by(f64::total_cmp);
    let median = sorted[sorted.len() / 2];
    if !(median > 0.0) {
        return None;
    }
    let bpm = 60.0 * df_rate / median;
    // Bar count from the beats inside the window. A beat within 50 ms of
    // each edge may be the same wrapped pulse; only accept the count when
    // both readings agree and match the tracked period (§5.2.4).
    let edge = EDGE_SECONDS * df_rate;
    let at_start = beats.iter().filter(|&&b| b < edge).count();
    let at_end = beats
        .iter()
        .filter(|&&b| b > df.len() as f64 - edge)
        .count();
    let mut variants = BTreeSet::new();
    variants.insert(beats.len());
    if at_start > 0 && at_end > 0 && !beats.is_empty() {
        variants.insert(beats.len() - 1);
    }
    let expected = df.len() as f64 / median;
    // Each reading must be within one pulse of a whole number of bars, and
    // all surviving readings must agree on that bar count.
    let readings: BTreeSet<usize> = variants
        .iter()
        .filter_map(|&count| {
            let bars = (count as f64 / 4.0).round() as usize;
            ((count as f64 - 4.0 * bars as f64).abs() <= 1.0 && bars >= 1).then_some(bars)
        })
        .collect();
    let bars = if readings.len() == 1 && (beats.len() as f64 - expected).abs() <= 1.5 {
        readings.iter().next().copied()
    } else {
        None
    };
    Some(Tracking { bpm, beats, bars })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// DF-like series: an impulse every `period` frames, `len` frames total.
    fn synthetic_df(len: usize, period: usize) -> Vec<f64> {
        (0..len)
            .map(|i| if i % period == 0 { 1.0 } else { 0.0 })
            .collect()
    }

    #[test]
    fn filter_df_is_zero_phase() {
        let mut impulse = vec![0.0; 257];
        impulse[128] = 1.0;
        filter_df(&mut impulse);
        let peak = impulse
            .iter()
            .enumerate()
            .max_by(|a, b| a.1.total_cmp(b.1))
            .expect("peak")
            .0;
        assert_eq!(peak, 128, "forward-backward filtering must not shift");
        for i in 0..128 {
            assert!(
                (impulse[i] - impulse[256 - i]).abs() <= 1e-12,
                "impulse response must be symmetric at {i}"
            );
        }
        assert!(impulse[128] > impulse[127]);
    }

    #[test]
    fn comb_filter_peaks_at_the_periodic_lag() {
        let window = synthetic_df(WIN_LEN, 43);
        let rcf = get_rcf(&window, &comb_weights(120.0));
        let peak = rcf
            .iter()
            .enumerate()
            .skip(2)
            .max_by(|a, b| a.1.total_cmp(b.1))
            .expect("rcf")
            .0;
        assert!(
            peak.abs_diff(43) <= 2,
            "expected a comb peak near lag 43, got {peak}"
        );
    }

    #[test]
    fn tracking_recovers_tempo_and_bars_from_a_periodic_df() {
        let df_rate = 44100.0 / 512.0;
        // 10 s of a 120 BPM pulse train: period 43 frames, ~20 beats, 5 bars.
        let df = synthetic_df((df_rate * 10.0) as usize, 43);
        let result = track(&df, df_rate, &|| false).expect("tracking");
        assert!(
            (result.bpm - 120.0).abs() <= 3.0,
            "expected ~120 BPM, got {}",
            result.bpm
        );
        assert_eq!(result.bars, Some(5), "beats: {:?}", result.beats);
        assert!((result.beats.len() as f64 - 20.0).abs() <= 1.5);
    }

    #[test]
    fn short_df_is_repeated_and_cancellation_is_respected() {
        let df_rate = 44100.0 / 512.0;
        let short = synthetic_df(100, 50); // ~103 BPM, under two windows
        let result = track(&short, df_rate, &|| false).expect("short tracking");
        assert!(
            (result.bpm - 103.4).abs() <= 4.0,
            "expected ~103 BPM, got {}",
            result.bpm
        );
        assert!(track(&short, df_rate, &|| true).is_none());
        assert_eq!(
            track(&short, df_rate, &|| false).map(|t| t.bpm),
            Some(result.bpm),
            "tracking must be deterministic"
        );
    }
}
