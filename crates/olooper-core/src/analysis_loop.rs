//! Musical duration supplies the tempo candidates; onset periodicity ranks them.
//! Scratch space and correlation work are bounded independently of track length.

use super::BpmEstimate;
use crate::audio::{LoopBuffer, MAX_DURATION_MS};
use std::collections::BTreeMap;

const MIN_BPM: f64 = 20.0;
const MAX_BPM: f64 = 300.0;
const PREFERRED_MIN_BPM: f64 = 59.0;
const PREFERRED_MAX_BPM: f64 = 175.0;
const ENVELOPE_HZ: u32 = 200;
const WINDOW_SECONDS: usize = 16;
// A small prior for ordinary 1/2/4/8/... bar phrases, not a confidence boost.
// An irregular phrase with clearly stronger rhythm must still win.
const REGULAR_PHRASE_PRIOR: f64 = 0.08;
const MIN_RHYTHM_SUPPORT: f64 = 0.15;
const CLEAR_FAMILY_MARGIN: f64 = 0.2;

#[derive(Clone, Copy)]
struct Candidate {
    bars: usize,
    bpm: f64,
    support: f64,
}

struct Family {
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

/// Each spectrum is a centered onset envelope of at most sixteen seconds.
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
        for (index, chunk) in buf.samples[start * channels..(start + window_frames) * channels]
            .chunks(hop * channels)
            .enumerate()
        {
            if index % 128 == 0 {
                if cancelled() {
                    return None;
                }
            }
            let energy = chunk
                .iter()
                .map(|sample| {
                    let value = f32::from(*sample) / 32768.0;
                    value * value
                })
                .sum::<f32>()
                / chunk.len() as f32;
            audible |= energy > 0.0;
            // Window boundaries are not onsets. In particular, constant energy
            // must not appear rhythmic just because analysis began here.
            envelope.push(if index == 0 {
                0.0
            } else {
                (energy - previous_energy).max(0.0)
            });
            previous_energy = energy;
        }
        // Spread an attack by one bin on either side. Drum layers and swung
        // performances rarely place corresponding attacks in the exact same
        // five-millisecond bin, even when the loop duration is exact.
        let mut previous = 0.0;
        for index in 0..envelope.len() {
            let current = envelope[index];
            let next = envelope.get(index + 1).copied().unwrap_or_default();
            envelope[index] = (previous + 2.0 * current + next) * 0.25;
            previous = current;
        }
        let mean = envelope.iter().sum::<f32>() / envelope.len() as f32;
        for value in &mut envelope {
            *value -= mean;
        }
        result.push(envelope);
    }
    Some((result, audible))
}

fn correlations(
    windows: &[Vec<f32>],
    max_lag: usize,
    cancelled: &impl Fn() -> bool,
) -> Option<Vec<f64>> {
    let mut scores = vec![0.0; max_lag + 1];
    for (lag, score) in scores.iter_mut().enumerate().skip(1) {
        if lag % 16 == 0 {
            if cancelled() {
                return None;
            }
        }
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
        *score = (sum / windows.len() as f64 + minimum) / 2.0;
    }
    Some(scores)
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

fn preferred(bpm: f64) -> bool {
    (PREFERRED_MIN_BPM..=PREFERRED_MAX_BPM).contains(&bpm)
}

/// Refine a weak loop estimate against an established tempo trend from the
/// same container. Callers must provide only prior, analyzed tracks.
pub(crate) fn refine_sequence(estimate: &mut BpmEstimate, duration: f64, recent: &[f64]) {
    if estimate.confidence > 0.49
        || recent.len() != 5
        || !duration.is_finite()
        || duration <= 0.0
        || duration > MAX_DURATION_MS as f64 / 1000.0
        || !recent.iter().copied().all(preferred)
        || recent
            .windows(2)
            .any(|w| !(0.90..=1.15).contains(&(w[0] / w[1])))
        || recent[0] < recent[4]
    {
        return;
    }
    let relative = estimate.bpm / recent[0];
    let near_octave = (relative * 2.0 - 1.0).abs() <= 0.12 || (relative / 2.0 - 1.0).abs() <= 0.12;
    if estimate.confidence <= 0.33 && !near_octave && !(0.75..=1.25).contains(&relative) {
        let expected = recent[0] * duration / 240.0;
        let first = (expected * 0.92).ceil() as usize;
        let last = (expected * 1.08).floor() as usize;
        let mut alternatives = (first.max(1)..=last)
            .filter(|&bars| {
                bars.is_power_of_two() || (bars.is_multiple_of(3) && (bars / 3).is_power_of_two())
            })
            .map(|bars| bars as f64 * 240.0 / duration)
            .filter(|&bpm| preferred(bpm));
        if let (Some(bpm), None) = (alternatives.next(), alternatives.next()) {
            estimate.bpm = (bpm * 10.0).round() / 10.0;
            estimate.confidence = estimate.confidence.min(0.30);
            return;
        }
    }
    if !preferred(estimate.bpm) || (0.75..=1.30).contains(&relative) {
        return;
    }
    for ratio in [2.0, 0.5, 2.0 / 3.0, 0.75] {
        let target = estimate.bpm * ratio;
        let bars = (target * duration / 240.0).round();
        let bpm = bars * 240.0 / duration;
        let octave = ratio == 2.0 || ratio == 0.5;
        let tolerance = if octave { 0.12 } else { 0.04 };
        if preferred(bpm)
            && (bpm / target - 1.0).abs() <= 0.002
            && (bpm / recent[0] - 1.0).abs() <= tolerance
            && (octave || estimate.confidence <= 0.30)
        {
            estimate.bpm = (bpm * 10.0).round() / 10.0;
            estimate.confidence = estimate.confidence.min(0.30);
            return;
        }
    }
}

fn choose_representative(candidates: &[Candidate]) -> Candidate {
    let has_preferred = candidates.iter().any(|candidate| preferred(candidate.bpm));
    // When a one-bar candidate competes with a supported two-bar octave, use
    // the faster reading as the conservative default. A one-bar slow loop is
    // inherently ambiguous from duration and attacks alone; container context
    // may still refine it later. The family confidence remains ambiguity-capped.
    let score = |candidate: &Candidate| {
        let short_phrase_penalty = if candidate.bars <= usize::MAX / 2
            && candidates.iter().any(|other| {
                other.bars == candidate.bars.saturating_mul(2)
                    && other.support >= MIN_RHYTHM_SUPPORT
            }) {
            0.50
        } else {
            0.0
        };
        candidate.support - short_phrase_penalty
    };
    *candidates
        .iter()
        .filter(|candidate| !has_preferred || preferred(candidate.bpm))
        .max_by(|left, right| {
            score(left)
                .total_cmp(&score(right))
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
    let min_bars = ((MIN_BPM * duration / 240.0).ceil() as usize).max(1);
    let max_bars = (MAX_BPM * duration / 240.0).floor() as usize;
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
    let mut candidates: BTreeMap<usize, Vec<Candidate>> = BTreeMap::new();
    for bars in min_bars..=max_bars {
        let bpm = 240.0 * bars as f64 / duration;
        if !(MIN_BPM..=MAX_BPM).contains(&bpm) {
            continue;
        }
        let odd_bars = bars >> bars.trailing_zeros();
        candidates.entry(odd_bars).or_default().push(Candidate {
            bars,
            bpm,
            support: support_at(&scores, 60.0 * envelope_rate / bpm),
        });
    }
    let mut families: Vec<Family> = candidates
        .into_iter()
        .map(|(odd_bars, candidates)| {
            let representative = choose_representative(&candidates);
            // Only immediate half/double-time alternatives count as support. A
            // three-beat subharmonic at 30 BPM is not evidence for a 120 BPM loop.
            let octave_support = candidates
                .iter()
                .filter(|candidate| {
                    candidate.bars == representative.bars * 2
                        || candidate.bars * 2 == representative.bars
                })
                .map(|candidate| candidate.support)
                .fold(0.0, f64::max);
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
    let margin = ((best.support - competing_support) / CLEAR_FAMILY_MARGIN).clamp(0.0, 1.0);
    let mut confidence = 0.25 + 0.65 * best.support * margin;
    if best.support < MIN_RHYTHM_SUPPORT {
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
