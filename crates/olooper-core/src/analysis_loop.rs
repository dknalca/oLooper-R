//! Estimate BPM for loops expected to contain whole bars of four beats.
//!
//! First, derive possible tempos from the sample duration and bar count. Then
//! score each tempo against repeating attacks in the audio. Nearby rhythmic
//! peaks can correct a slightly inaccurate cut. Compare half/double-tempo
//! variants together and use the competition between families for confidence.
//! The time spent measuring attacks and correlating them is bounded by the
//! analysis windows, even for long loops.

use super::{BpmEstimate, DISPLAY_MAX_BPM, DISPLAY_MIN_BPM, ENVELOPE_HZ};
use crate::audio::{LoopBuffer, MAX_DURATION_MS};
use std::collections::BTreeMap;

const MIN_BPM: f64 = 20.0;
const MAX_BPM: f64 = 300.0;
const WINDOW_SECONDS: usize = 16;
// A small prior for ordinary 1/2/4/8/... bar phrases, not a confidence boost.
// An irregular phrase with clearly stronger rhythm must still win.
const REGULAR_PHRASE_PRIOR: f64 = 0.08;
const MIN_RHYTHM_SUPPORT: f64 = 0.15;
const CLEAR_FAMILY_MARGIN: f64 = 0.2;
const MAX_LOOP_LENGTH_ERROR: f64 = 0.04;
const MIN_CORRECTION_PEAK: f64 = 0.45;
const MIN_CORRECTION_GAIN: f64 = 0.18;
const MIN_REPEAT_SUPPORT: f64 = 0.33;
const CORRECTED_TEMPO_WEIGHT: f64 = 0.85;
// Complementary Mixxx-inspired signals (specs/265 §6, Fase 4). Duration
// candidates remain the only source of BPM: these weights can only re-rank
// them, never invent a tempo outside the candidate set.
#[cfg(test)]
const WEIGHT_CORRELATION: f64 = 0.50;
#[cfg(test)]
const WEIGHT_SPECTRAL: f64 = 0.20;
#[cfg(test)]
const WEIGHT_ONSET: f64 = 0.20;
#[cfg(test)]
const WEIGHT_XCORR_VOTE: f64 = 0.05;
#[cfg(test)]
const WEIGHT_TRACK_VOTE: f64 = 0.05;
/// A global BPM vote counts for a candidate within this relative distance.
#[cfg(test)]
const VOTE_TOLERANCE: f64 = 0.03;

#[derive(Clone, Copy)]
struct Candidate {
    bars: usize,
    bpm: f64,
    support: f64,
}

struct Family {
    // Removing factors of two groups octave equivalents (3, 6, 12 bars).
    odd_bars: usize,
    representative: Candidate,
    support: f64,
    octave_support: f64,
}

impl Family {
    fn rank(&self) -> f64 {
        self.support
            + if self.odd_bars == 1 {
                REGULAR_PHRASE_PRIOR
            } else {
                0.0
            }
    }
}

/// Build one centered onset envelope per sampled window of at most 16 seconds.
/// Summing channel energies avoids phase cancellation in stereo material.
fn envelopes(
    buf: &LoopBuffer,
    hop: usize,
    cancelled: &impl Fn() -> bool,
) -> Option<(Vec<Vec<f32>>, bool)> {
    let frames = buf.frames();
    let channels = usize::from(buf.channels);
    let window_frames = (buf.rate as usize * WINDOW_SECONDS).min(frames);
    let starts = if frames <= window_frames {
        vec![0]
    } else {
        vec![0, (frames - window_frames) / 2, frames - window_frames]
    };
    let mut result = Vec::new();
    let mut audible = false;
    for start in starts {
        if cancelled() {
            return None;
        }
        let mut envelope = Vec::with_capacity(window_frames.div_ceil(hop));
        let mut previous_energy = 0.0f32;
        let mut previous_bright_energy = 0.0f32;
        let mut previous_samples = vec![0.0; channels];
        for (index, chunk) in buf.samples[start * channels..(start + window_frames) * channels]
            .chunks(hop * channels)
            .enumerate()
        {
            if index % 128 == 0 {
                if cancelled() {
                    return None;
                }
            }
            let mut energy = 0.0;
            let mut bright_energy = 0.0;
            for frame in chunk.chunks_exact(channels) {
                for (sample, previous) in frame.iter().zip(&mut previous_samples) {
                    let value = f32::from(*sample) / 32768.0;
                    energy += value * value;
                    let change = value - *previous;
                    bright_energy += change * change;
                    *previous = value;
                }
            }
            energy /= chunk.len() as f32;
            bright_energy /= chunk.len() as f32;
            audible |= energy > 0.0;
            // Window boundaries are not onsets. In particular, constant energy
            // must not appear rhythmic just because analysis began here.
            envelope.push(if index == 0 {
                0.0
            } else {
                // First differences emphasize sharp transients (snares and
                // claps) without requiring a drum classifier. Keep broadband
                // attacks dominant so kick-only loops still work.
                (energy - previous_energy).max(0.0)
                    + 0.25 * (bright_energy - previous_bright_energy).max(0.0)
            });
            previous_energy = energy;
            previous_bright_energy = bright_energy;
        }
        // Spread an attack by one bin on either side. Drum layers and swung
        // performances rarely place corresponding attacks in the exact same
        // five-millisecond bin, even when the loop duration is exact.
        super::smooth_attacks(&mut envelope);
        let mean = envelope.iter().sum::<f32>() / envelope.len() as f32;
        for value in &mut envelope {
            *value -= mean;
        }
        result.push(envelope);
    }
    Some((result, audible))
}

#[cfg(test)]
#[test]
fn sharp_backbeats_supply_tempo_when_block_energy_does_not_change() {
    let rate = 8000;
    let beat_frames = 5120;
    let samples = (0..16 * beat_frames)
        .map(|frame| {
            let backbeat = frame / beat_frames % 2 == 1 && frame % beat_frames < 160;
            // Same sample magnitudes throughout: a low-frequency bed with short
            // high-frequency bursts on beats 2 and 4.
            let period = if backbeat { 1 } else { 40 };
            if frame / period % 2 == 0 {
                9000i16
            } else {
                -9000i16
            }
        })
        .collect();
    let buffer = LoopBuffer {
        samples,
        rate,
        channels: 1,
    };
    let result = estimate(&buffer, &|| false).expect("backbeat tempo");
    assert!((result.bpm - 93.75).abs() < 0.2, "{}", result.bpm);
    assert!(result.confidence > 0.2, "{}", result.confidence);
}

fn correlations(
    windows: &[Vec<f32>],
    max_lag: usize,
    cancelled: &impl Fn() -> bool,
) -> Option<Vec<f64>> {
    let mut scores = vec![0.0; max_lag + 1];
    let import_id = crate::cancellation::IMPORT_CONTEXT.with(|context| context.borrow().clone());
    // Both workers read the same small envelopes. Keep one decoder/PCM buffer
    // at a time, and avoid starting a thread for short or interactive analyses.
    if let Some(id) = import_id.filter(|_| {
        windows.iter().map(Vec::len).sum::<usize>() >= 1600
            && std::thread::available_parallelism().is_ok_and(|cpus| cpus.get() > 1)
    }) {
        if let Ok(result) = parallel_correlations(windows, &mut scores[1..], cancelled, || {
            crate::cancellation::import_cancelled(&id)
        }) {
            result?;
            return Some(scores);
        }
    }
    fill_correlations(windows, 1, &mut scores[1..], cancelled)?;
    Some(scores)
}

// If the worker could not start, the caller can still run serially.
fn parallel_correlations(
    windows: &[Vec<f32>],
    scores: &mut [f64],
    cancelled: &impl Fn() -> bool,
    import_cancelled: impl Fn() -> bool + Send,
) -> std::io::Result<Option<()>> {
    std::thread::scope(|scope| {
        // Smaller lags compare more samples, so give that half fewer bins.
        let middle = scores.len() * 2 / 5;
        let (first, last) = scores.split_at_mut(middle);
        let worker = std::thread::Builder::new()
            .name("olooper-import-tempo".into())
            .spawn_scoped(scope, move || {
                fill_correlations(windows, middle + 1, last, &import_cancelled)
            })?;
        let first = fill_correlations(windows, 1, first, cancelled);
        let last = worker
            .join()
            .unwrap_or_else(|panic| std::panic::resume_unwind(panic));
        Ok(first.and(last))
    })
}

#[cfg(test)]
#[test]
fn import_correlations_match_serial_scores_and_check_worker_cancellation() {
    let windows = vec![(0..1800).map(|i| (i % 71) as f32).collect::<Vec<_>>()];
    let mut serial = [0.0; 601];
    let mut parallel = [0.0; 601];
    assert_eq!(
        fill_correlations(&windows, 1, &mut serial, &|| false),
        Some(())
    );
    assert_eq!(
        parallel_correlations(&windows, &mut parallel, &|| false, || false).unwrap(),
        Some(())
    );
    assert_eq!(parallel, serial);
    assert_eq!(
        parallel_correlations(&windows, &mut parallel, &|| false, || true).unwrap(),
        None
    );
}

fn fill_correlations(
    windows: &[Vec<f32>],
    first_lag: usize,
    scores: &mut [f64],
    cancelled: &impl Fn() -> bool,
) -> Option<()> {
    for (offset, score) in scores.iter_mut().enumerate() {
        if offset % 16 == 0 && cancelled() {
            return None;
        }
        let lag = first_lag + offset;
        *score = correlation_at(windows, lag);
    }
    Some(())
}

fn correlation_at(windows: &[Vec<f32>], lag: usize) -> f64 {
    let mut sum = 0.0;
    let mut minimum = 1.0f64;
    for window in windows {
        // A high correlation over less than two periods can come from
        // just one matching attack near the ends of a short loop.
        let overlap = window.len().saturating_sub(lag);
        let coverage = (overlap as f64 / (2 * lag) as f64).min(1.0);
        let support = super::autocorr(window, lag) * coverage;
        sum += support;
        minimum = minimum.min(support);
    }
    // A periodic intro alone must not make an entire long loop certain.
    (sum / windows.len() as f64 + minimum) / 2.0
}

fn support_at(scores: &[f64], lag: f64) -> f64 {
    // A pulse can land on either side of an envelope bin. Permit that one-bin
    // uncertainty, without searching a broad interval that merges nearby tempi.
    let lower = lag.floor() as usize;
    [lower, lower + 1]
        .into_iter()
        .filter_map(|index| {
            scores
                .get(index)
                .map(|score| score * (1.0 - 0.15 * (index as f64 - lag).abs()))
        })
        .fold(0.0, f64::max)
}

fn rhythmic_tempo(
    scores: &[f64],
    windows: &[Vec<f32>],
    bpm: f64,
    bins_per_minute: f64,
) -> (f64, f64) {
    let lag = bins_per_minute / bpm;
    let duration_support = support_at(scores, lag);
    // Keep sample-accurate duration when it agrees with the rhythm. Search
    // nearby only for small export padding or imperfect cuts.
    let first = (lag / (1.0 + MAX_LOOP_LENGTH_ERROR)).ceil() as usize;
    let last = (lag / (1.0 - MAX_LOOP_LENGTH_ERROR)).floor() as usize;
    let peak = (first.max(1)..=last.min(scores.len() - 2))
        .filter(|&i| {
            scores[i] >= MIN_CORRECTION_PEAK
                && scores[i] >= duration_support + MIN_CORRECTION_GAIN
                // Differences this small can be caused by binning alone.
                && (i as f64 - lag).abs() >= 1.5
                && scores[i] > scores[i - 1]
                && scores[i] >= scores[i + 1]
        })
        .max_by(|&left, &right| scores[left].total_cmp(&scores[right]));
    let Some(peak) = peak else {
        return (bpm, duration_support);
    };
    let peak_support = scores[peak];
    let refined_lag =
        peak as f64 + super::peak_offset(scores[peak - 1], peak_support, scores[peak + 1]);
    let refined_bpm = bins_per_minute / refined_lag;
    // A repeat over a longer interval helps distinguish a sustained pulse
    // from a local coincidence. Accents may repeat only every fourth beat.
    if !(MIN_BPM..=MAX_BPM).contains(&refined_bpm)
        || (refined_bpm / bpm - 1.0).abs() > MAX_LOOP_LENGTH_ERROR
    {
        return (bpm, duration_support);
    }
    let has_repeat = (2..=4).any(|beats| {
        let lower = (f64::from(beats) * refined_lag).floor() as usize;
        // Multi-beat repeats can exceed the lag table for candidate tempos.
        // Compute just the required bins without widening the tempo search.
        [lower, lower + 1].into_iter().any(|bin| {
            scores
                .get(bin)
                .copied()
                .unwrap_or_else(|| correlation_at(windows, bin))
                >= MIN_REPEAT_SUPPORT
        })
    });
    if !has_repeat {
        return (bpm, duration_support);
    }
    // When candidates have similar evidence, favor the one that fits the file.
    (refined_bpm, peak_support * CORRECTED_TEMPO_WEIGHT)
}

fn preferred(bpm: f64) -> bool {
    (DISPLAY_MIN_BPM..=DISPLAY_MAX_BPM).contains(&bpm)
}

/// True when a global vote (SoundTouch BPM or tracked tempo) lands on this
/// candidate instead of its half or double.
#[cfg(test)]
fn votes_for(candidate: f64, vote: f64) -> bool {
    (candidate / vote - 1.0).abs() <= VOTE_TOLERANCE
}

/// Combine the original correlation/spectral evidence with the Mixxx-inspired
/// onset DF and the two global votes. Missing signals simply drop out of the
/// weighted mean, so the scale stays comparable when they are unavailable.
#[cfg(test)]
fn fused_support(
    correlation: f64,
    spectral: f64,
    onset: Option<f64>,
    xcorr: Option<(f64, f64)>,
    tracks: &[super::beattrack::Tracking],
    bpm: f64,
    bars: usize,
) -> f64 {
    let mut numerator = WEIGHT_CORRELATION * correlation + WEIGHT_SPECTRAL * spectral;
    let mut weight = WEIGHT_CORRELATION + WEIGHT_SPECTRAL;
    if let Some(onset) = onset {
        numerator += WEIGHT_ONSET * onset;
        weight += WEIGHT_ONSET;
    }
    if let Some((vote, strength)) = xcorr {
        weight += WEIGHT_XCORR_VOTE;
        if votes_for(bpm, vote) {
            numerator += WEIGHT_XCORR_VOTE * strength.clamp(0.0, 1.0);
        }
    }
    if !tracks.is_empty() {
        weight += WEIGHT_TRACK_VOTE;
        // A pulse count that matches this candidate's bar count is the
        // strongest hint (specs/265 §5.2.4); a tempo-only agreement counts
        // less because it cannot break the half/double ambiguity by itself.
        let mut vote = 0.0f64;
        for track in tracks {
            if track.bars == Some(bars) {
                vote = 1.0;
                break;
            }
            if votes_for(bpm, track.bpm) {
                vote = vote.max(0.6);
            }
        }
        numerator += WEIGHT_TRACK_VOTE * vote;
    }
    numerator / weight
}

#[test]
fn fusion_handles_missing_evidence_and_limits_votes_to_matching_candidates() {
    let baseline = fused_support(0.7, 0.3, None, None, &[], 120.0, 4);
    assert!((baseline - (0.50 * 0.7 + 0.20 * 0.3) / 0.70).abs() < 1e-12);
    let track = super::beattrack::Tracking {
        bpm: 120.0,
        beats: vec![],
        bars: Some(4),
    };
    let tracks = [track];
    let matched = fused_support(0.7, 0.3, Some(0.5), Some((120.0, 1.0)), &tracks, 120.0, 4);
    let other = fused_support(0.7, 0.3, Some(0.5), Some((120.0, 1.0)), &tracks, 60.0, 2);
    assert!(matched > other);
}

fn choose_representative(candidates: &[Candidate]) -> Candidate {
    // Prefer a DJ-facing tempo where the family provides one. Otherwise keep
    // its actual candidate rather than inventing a fractional number of bars.
    let has_preferred = candidates.iter().any(|candidate| preferred(candidate.bpm));
    *candidates
        .iter()
        .filter(|candidate| !has_preferred || preferred(candidate.bpm))
        .max_by(|left, right| {
            left.support
                .total_cmp(&right.support)
                .then_with(|| {
                    (right.bpm / 100.0)
                        .ln()
                        .abs()
                        .total_cmp(&(left.bpm / 100.0).ln().abs())
                })
                .then_with(|| right.bars.cmp(&left.bars))
        })
        .expect("a tempo family is nonempty")
}

pub(super) fn estimate(buf: &LoopBuffer, cancelled: &impl Fn() -> bool) -> Option<BpmEstimate> {
    let frames = buf.frames();
    if buf.rate == 0
        || frames == 0
        || buf.channels == 0
        || !buf.samples.len().is_multiple_of(usize::from(buf.channels))
        || buf.samples.len() > crate::memory::MAX_PCM_BYTES / 2
    {
        return None;
    }
    let duration = frames as f64 / f64::from(buf.rate);
    if duration > MAX_DURATION_MS as f64 / 1000.0 {
        return None;
    }
    if cancelled() {
        return None;
    }
    const BEATS_PER_BAR_TIMES_SECONDS_PER_MINUTE: f64 = 4.0 * 60.0;
    let min_bars =
        ((MIN_BPM * duration / BEATS_PER_BAR_TIMES_SECONDS_PER_MINUTE).ceil() as usize).max(1);
    let max_bars = (MAX_BPM * duration / BEATS_PER_BAR_TIMES_SECONDS_PER_MINUTE).floor() as usize;
    if min_bars > max_bars {
        return None;
    }
    let _work = crate::memory::work_guard();
    let hop = (buf.rate / ENVELOPE_HZ).max(1) as usize;
    let envelope_rate = f64::from(buf.rate) / hop as f64;
    let (windows, audible) = envelopes(buf, hop, cancelled)?;
    if !audible {
        return None;
    }
    let scores = correlations(
        &windows,
        (60.0 * envelope_rate / MIN_BPM).ceil() as usize + 1,
        cancelled,
    )?;
    let spectral = super::spectral::SpectralEvidence::analyze(buf, cancelled)?;
    let mut candidates: BTreeMap<usize, Vec<Candidate>> = BTreeMap::new();
    for bars in min_bars..=max_bars {
        let bpm = BEATS_PER_BAR_TIMES_SECONDS_PER_MINUTE * bars as f64 / duration;
        if !(MIN_BPM..=MAX_BPM).contains(&bpm) {
            continue;
        }
        let odd_bars = bars >> bars.trailing_zeros();
        let (bpm, support) = rhythmic_tempo(&scores, &windows, bpm, 60.0 * envelope_rate);
        let support = support * 0.7 + spectral.pulse_support(bpm) * 0.3;
        candidates
            .entry(odd_bars)
            .or_default()
            .push(Candidate { bars, bpm, support });
    }
    let mut families: Vec<Family> = candidates
        .into_iter()
        .map(|(odd_bars, candidates)| {
            let mut representative = choose_representative(&candidates);
            // Only immediate half/double-time alternatives count as support. A
            // three-beat subharmonic at 30 BPM is not evidence for a 120 BPM loop.
            let adjacent_octaves = candidates.iter().filter(|candidate| {
                candidate.bars == representative.bars * 2
                    || candidate.bars * 2 == representative.bars
            });
            // With an odd number of bars there is no half-tempo candidate.
            // A late snare can still repeat precisely every two beats even
            // when the intervening kick is too early to match it. Count this
            // as indirect evidence, never as another candidate bar count.
            let backbeat = if representative.bars % 2 == 1 {
                support_at(&scores, 120.0 * envelope_rate / representative.bpm)
            } else {
                0.0
            };
            let octave_support = adjacent_octaves
                .clone()
                .map(|candidate| candidate.support)
                .fold(backbeat, f64::max);
            let duration_bpm =
                BEATS_PER_BAR_TIMES_SECONDS_PER_MINUTE * representative.bars as f64 / duration;
            if representative.bpm == duration_bpm {
                // An octave can confirm the correction even when the displayed
                // pulse has little direct evidence (for instance double time).
                if let Some(corrected) = adjacent_octaves
                    .filter(|candidate| {
                        let nominal = BEATS_PER_BAR_TIMES_SECONDS_PER_MINUTE
                            * candidate.bars as f64
                            / duration;
                        candidate.bpm != nominal
                            && candidate.support >= representative.support + MIN_CORRECTION_GAIN
                    })
                    .max_by(|left, right| left.support.total_cmp(&right.support))
                {
                    let bpm = corrected.bpm * representative.bars as f64 / corrected.bars as f64;
                    if (MIN_BPM..=MAX_BPM).contains(&bpm) {
                        representative.bpm = bpm;
                    }
                }
            }
            Family {
                odd_bars,
                representative,
                // Indirect evidence alone should not beat a well-supported
                // competing pulse. For example, a correlation every three
                // beats is not as strong as a match at the displayed tempo.
                support: representative.support.max(octave_support * 0.75),
                octave_support,
            }
        })
        .collect();
    families.sort_by(|left, right| {
        right
            .rank()
            .total_cmp(&left.rank())
            .then_with(|| left.odd_bars.cmp(&right.odd_bars))
    });
    let best = families.first()?;
    let competing_support = families
        .iter()
        .skip(1)
        .map(|family| family.support)
        .fold(0.0, f64::max);
    // The preference for common bar counts may break a tie, but it does not
    // count as evidence that the audio supports the resulting tempo.
    let margin = ((best.support - competing_support) / CLEAR_FAMILY_MARGIN).clamp(0.0, 1.0);
    let mut confidence = 0.25 + 0.65 * best.support * margin;
    let lag = 60.0 * envelope_rate / best.representative.bpm;
    let raw_support = [lag, lag * 2.0, lag / 2.0]
        .into_iter()
        .map(|lag| support_at(&scores, lag))
        .fold(0.0, f64::max);
    if best.support < MIN_RHYTHM_SUPPORT || raw_support < MIN_RHYTHM_SUPPORT {
        confidence = confidence.min(0.2);
    }
    if best.representative.support < MIN_RHYTHM_SUPPORT
        // Quantized onset bins and the missing first boundary attack can lower
        // the two-beat peak even for identical quarter notes. A 25% tolerance
        // keeps such plain pulses honestly half/double-time ambiguous.
        || best.octave_support >= best.representative.support * 0.75
    {
        confidence = confidence.min(0.49);
    }
    Some(BpmEstimate {
        bpm: (best.representative.bpm * 10.0).round() / 10.0,
        confidence: confidence.clamp(0.0, 1.0),
    })
}
